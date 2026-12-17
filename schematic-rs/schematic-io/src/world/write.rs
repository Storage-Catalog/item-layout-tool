//! A changed chunk is rebuilt from its retained source compound. Unselected cells/records stay intact.
use super::{
    chunk::{self, Chunk, Section},
    constants::*,
    selection::{Bounds, EntityLocation, SavedTick},
};
use crate::{
    convert,
    dataconverter::{
        CANONICAL_DATA_VERSION, LossReport,
        types::{MapExt, ValueExt},
        version::{CHUNK_FLUID_TICKS_VERSION, CHUNK_NOISE_BIOMES_VERSION, CHUNK_VOLUME_BIOMES_VERSION, FLUID_NAME_VERSION},
    },
    formats,
    model::{BlockState, Entity, Schematic},
    nbt::{NbtMap, NbtValue, binary},
};
use std::collections::BTreeMap;
/// The source records a world copy may rewrite: the import's receipt (R3/R4). `records` names each root the import
/// admitted by where it was saved, so a later record saved with the same UUID (refused at load, as the game refuses
/// it) is never the simulation's, in the same chunk or another; `uuids` are those roots' saved identities, the records
/// the simulation emits back. An owned root owns its whole subtree: its emitted record writes back its live riders and
/// the unsimulated riders it kept.
#[derive(Clone, Debug, Default)]
pub struct Ownership {
    pub records: std::collections::HashSet<EntityLocation>,
    pub uuids: std::collections::HashSet<String>,
}
pub fn compress_nbt(root: &NbtMap) -> Result<Vec<u8>, String> {
    let bytes = binary::write_compound("", root, binary::Endian::Big).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_CHUNK_BYTES {
        return Err("exported chunk exceeds its byte budget".into());
    }
    Ok(miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 3))
}
pub fn terrain(
    original: Option<Chunk>,
    x: i32,
    z: i32,
    scene: Schematic,
    bounds: Bounds,
    ticks: &[SavedTick],
    game_time: i64,
    target_version: i32,
    owned: &Ownership,
) -> Result<(Vec<u8>, LossReport), String> {
    use crate::dataconverter::registry::{ConversionType, convert_data};
    let version = original
        .as_ref()
        .map_or(target_version, |chunk| chunk.version);
    let (mut root, losses) = if version < MIN_PALETTED_DATA_VERSION {
        // Edit a bounded palette projection, then apply only its semantic delta
        // back to the source schema. The original world never gets upgraded as
        // a side effect of changing one block.
        let source = original.map(|chunk| chunk.root);
        let mut baseline = match &source {
            Some(root) => {
                let mut root = root.clone();
                convert_data(
                    ConversionType::Chunk,
                    &mut root,
                    version,
                    MIN_PALETTED_DATA_VERSION,
                )?;
                root.set_i32("DataVersion", MIN_PALETTED_DATA_VERSION);
                Some(root)
            }
            None => None,
        };
        let working = baseline
            .as_ref()
            .map(|root| Chunk::from_root(root.clone()))
            .transpose()?;
        let (mut changed, mut losses) = terrain_root(
            working,
            x,
            z,
            scene,
            bounds,
            ticks,
            game_time,
            MIN_PALETTED_DATA_VERSION,
            owned,
        )?;
        losses.entries.extend(
            convert_data(
                ConversionType::Chunk,
                &mut changed,
                MIN_PALETTED_DATA_VERSION,
                version,
            )?
            .entries,
        );
        changed.set_i32("DataVersion", version);
        if let (Some(source), Some(mut baseline)) = (source, baseline.take()) {
            // Baseline inverse losses describe untouched source data, not a
            // user edit; only the changed projection's losses are surfaced.
            let _ = convert_data(
                ConversionType::Chunk,
                &mut baseline,
                MIN_PALETTED_DATA_VERSION,
                version,
            )?;
            baseline.set_i32("DataVersion", version);
            let mut merged = nbt::merge::compound(&source, &baseline, &changed);
            preserve_legacy_outside(&source, &mut merged, bounds, x, z, owned);
            (merged, losses)
        } else {
            (changed, losses)
        }
    } else {
        terrain_root(
            original,
            x,
            z,
            scene,
            bounds,
            ticks,
            game_time,
            target_version,
            owned,
        )?
    };
    if version < MIN_PALETTED_DATA_VERSION {
        collapse_legacy_fluid_ticks(&mut root);
    }
    Ok((compress_nbt(&root)?, losses))
}
fn terrain_root(
    original: Option<Chunk>,
    x: i32,
    z: i32,
    mut scene: Schematic,
    bounds: Bounds,
    ticks: &[SavedTick],
    game_time: i64,
    target_version: i32,
    owned: &Ownership,
) -> Result<(NbtMap, LossReport), String> {
    let version = original.as_ref().map_or(target_version, |c| c.version);
    if version > crate::dataconverter::DATACONVERTER_FORWARD_MAX {
        return Err("cannot rewrite a world chunk newer than the audited converters".into());
    }
    if version < MIN_PALETTED_DATA_VERSION {
        return Err("cannot write a pre-flattening chunk".into());
    }
    let mut losses = convert::convert_to(&mut scene, version).map_err(|e| e.to_string())?;
    let present = original.is_some();
    let (mut root, mut sections) = match original {
        Some(chunk) => (chunk.root, chunk.sections),
        None => (NbtMap::new(), BTreeMap::new()),
    };
    if !present && version < FLAT_CHUNK_DATA_VERSION {
        root.set_map("Level", NbtMap::new());
    }
    let layout = chunk::ChunkLayout::at(version);
    let legacy = layout.level_wrapped();
    let new_states: std::collections::HashMap<[i32; 3], &BlockState> = (0..scene.cells.len())
        .map(|i| {
            (
                [scene.cells.x[i], scene.cells.y[i], scene.cells.z[i]],
                &scene.palette[scene.cells.state[i] as usize],
            )
        })
        .collect();
    let modeled_be: std::collections::HashSet<_> =
        scene.block_entities.iter().map(|be| be.pos).collect();
    let mut preserve_unsupported = std::collections::HashSet::new();
    let source_data = layout.terrain(&root);
    for raw in source_data
        .get_list_unchecked(if legacy {
            "TileEntities"
        } else {
            "block_entities"
        })
        .unwrap_or(&[])
    {
        let Some(map) = raw.as_compound_ref() else {
            continue;
        };
        let p = formats::block_entity_position(map);
        if modeled_be.contains(&p) {
            continue;
        }
        if let (Some(old), Some(new)) = (sections.get(&p[1].div_euclid(16)), new_states.get(&p)) {
            let old = old.state(
                (p[0] & 15) as usize,
                (p[1] & 15) as usize,
                (p[2] & 15) as usize,
            );
            if old.name == new.name
                && old
                    .properties
                    .iter()
                    .all(|(k, v)| new.property(k) == Some(v))
            {
                preserve_unsupported.insert(p);
            }
        }
    }
    // Clearing the imported bounds includes air. Original cells outside the selection are never erased.
    for section in sections.values_mut() {
        if section.y * 16 > bounds.max[1] || section.y * 16 + 15 < bounds.min[1] {
            continue;
        }
        let air = section
            .palette
            .iter()
            .position(BlockState::is_air)
            .unwrap_or_else(|| {
                section.palette.push(BlockState::new("minecraft:air"));
                section.palette.len() - 1
            }) as u16;
        for li in 0..4096 {
            let p = [
                x * 16 + (li & 15) as i32,
                section.y * 16 + (li >> 8) as i32,
                z * 16 + ((li >> 4) & 15) as i32,
            ];
            if bounds.contains(p) {
                section.entries[li] = air;
            }
        }
    }
    // Intern only states actually written in each section. A chunk palette is not
    // a section palette: copying it wholesale can overflow u16 and reject valid
    // 4096-cell sections merely because other sections use different states.
    let mut remaps: BTreeMap<i32, std::collections::HashMap<BlockState, u16>> = BTreeMap::new();
    for i in 0..scene.cells.len() {
        let p = [scene.cells.x[i], scene.cells.y[i], scene.cells.z[i]];
        if p[0].div_euclid(16) != x || p[2].div_euclid(16) != z {
            return Err("export cell indexed under the wrong chunk".into());
        }
        let sy = p[1].div_euclid(16);
        let section = sections.entry(sy).or_insert_with(|| Section {
            y: sy,
            palette: vec![BlockState::new("minecraft:air")],
            entries: vec![0; 4096],
        });
        let map = remaps.entry(sy).or_insert_with(|| {
            section
                .palette
                .iter()
                .cloned()
                .enumerate()
                .map(|(i, state)| (state, i as u16))
                .collect()
        });
        let state = &scene.palette[scene.cells.state[i] as usize];
        let index = *map.entry(state.clone()).or_insert_with(|| {
            section.palette.push(state.clone());
            (section.palette.len() - 1) as u16
        });
        section.entries[((p[1] & 15) << 8 | (p[2] & 15) << 4 | (p[0] & 15)) as usize] = index;
    }
    let data = layout.terrain_mut(&mut root);
    let mut old_sections: BTreeMap<i32, NbtMap> = data
        .get_list_unchecked(if legacy { "Sections" } else { "sections" })
        .unwrap_or(&[])
        .iter()
        .filter_map(|v| {
            v.as_compound_ref()
                .map(|m| (m.get_int("Y").unwrap_or(0), m.clone()))
        })
        .collect();
    let mut list = Vec::new();
    for (sy, section) in sections {
        let mut tag = old_sections.remove(&sy).unwrap_or_default();
        tag.set_byte("Y", sy as i8);
        // Compact referenced states, excluding retired original palette entries.
        let mut unique = Vec::new();
        let mut indices = std::collections::HashMap::<&BlockState, u16>::new();
        let entries: Vec<_> = section
            .entries
            .iter()
            .map(|&index| {
                let state = &section.palette[index as usize];
                *indices.entry(state).or_insert_with(|| {
                    let index = unique.len() as u16;
                    unique.push(state.clone());
                    index
                })
            })
            .collect();
        let words = chunk::PackedLayout::block_states(version).pack(&entries, unique.len());
        let palette: Vec<_> = unique
            .iter()
            .map(|s| formats::block_state_to_nbt(s, version))
            .collect();
        if version < NESTED_STATES_DATA_VERSION {
            tag.set_list("Palette", palette);
            tag.set_generic("BlockStates", NbtValue::LongArray(words));
        } else {
            let mut states = NbtMap::new();
            states.set_list("palette", palette);
            if unique.len() > 1 {
                states.set_generic("data", NbtValue::LongArray(words));
            }
            tag.set_map("block_states", states);
            // From 26.4 (V5116) a generated section's `biomes` are per block, and only an unfinished chunk keeps
            // `noise_biomes`; a single-entry palette is valid at either resolution.
            if !tag.has_key("biomes") && !tag.has_key("noise_biomes") {
                let mut biome = NbtMap::new();
                biome.set_list("palette", vec![NbtValue::String("minecraft:plains".into())]);
                tag.set_map("biomes", biome);
            }
        }
        tag.take("BlockLight");
        tag.take("SkyLight");
        list.push(NbtValue::Compound(tag));
    }
    // Preserve light-only sections' biome/metadata too, while invalidating light derived from changed terrain.
    for (_, mut tag) in old_sections {
        tag.take("BlockLight");
        tag.take("SkyLight");
        list.push(NbtValue::Compound(tag));
    }
    list.sort_by_key(|s| {
        s.as_compound_ref()
            .and_then(|m| m.get_int("Y"))
            .unwrap_or(0)
    });
    data.set_list(if legacy { "Sections" } else { "sections" }, list);
    data.set_i32("xPos", x);
    data.set_i32("zPos", z);
    if version < STATUS_CHUNK_DATA_VERSION {
        data.set_bool("TerrainPopulated", true);
        data.set_bool("LightPopulated", false);
        data.take("Status");
    } else if version >= CHUNK_NOISE_BIOMES_VERSION {
        // 26.4 (V5116) spells the status `status`.
        if !data.has_key("status") {
            data.set_string("status", "minecraft:full");
        }
    } else if !data.has_key("Status") {
        data.set_string(
            "Status",
            if version < FULLCHUNK_STATUS_VERSION {
                "postprocessed"
            } else if version < FULL_STATUS_VERSION {
                "fullchunk"
            } else {
                "minecraft:full"
            },
        );
    }
    if version < super::metadata::SEPARATE_ENTITY_VERSION {
        let rows = entity_records(
            data.get_list_unchecked("Entities").unwrap_or(&[]),
            std::mem::take(&mut scene.entities),
            version,
            owned,
            [x, z],
            false,
        );
        data.set_list("Entities", rows);
    } else {
        // A chunk saved since separate entity storage can still carry an inline entity list, which the game loads
        // with the chunk (`ChunkSerializer`'s `entities`, read as the import reads it). The import admits from it too,
        // and the simulation writes those entities to the entity container, so each admitted record leaves the inline
        // list (nothing is written twice); the records it did not admit stay as they were.
        let key = if data.get_list_unchecked("entities").is_some() { "entities" } else { "Entities" };
        let kept = data.get_list_unchecked(key).map(|list| split_owned(list, owned, [x, z], false).0);
        if let Some(kept) = kept {
            data.set_list(key, kept);
        }
    }
    data.set_i64("LastUpdate", game_time);
    data.set_bool("isLightOn", false);
    data.set_map("Heightmaps", NbtMap::new());
    let key = if legacy {
        "TileEntities"
    } else {
        "block_entities"
    };
    let original_be: std::collections::HashMap<_, _> = data
        .get_list_unchecked(key)
        .unwrap_or(&[])
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .map(|m| (formats::block_entity_position(m), m))
        .collect();
    let mut be: Vec<_> = data
        .get_list_unchecked(key)
        .unwrap_or(&[])
        .iter()
        .filter(|raw| {
            raw.as_compound_ref().is_none_or(|m| {
                let p = formats::block_entity_position(m);
                preserve_unsupported.contains(&p)
                    || (!bounds.contains(p) && !new_states.contains_key(&p))
            })
        })
        .cloned()
        .collect();
    for value in scene.block_entities {
        let original = original_be.get(&value.pos).copied();
        let mut tag = value.nbt;
        tag.set_string("id", value.id);
        tag.set_i32("x", value.pos[0]);
        tag.set_i32("y", value.pos[1]);
        tag.set_i32("z", value.pos[2]);
        if let Some(original) = original {
            let mut baseline = empty_scene();
            baseline.meta.data_version = Some(version);
            baseline
                .block_entities
                .push(formats::block_entity_from_nbt(original.clone()));
            convert::convert_to(&mut baseline, CANONICAL_DATA_VERSION).map_err(|e| e.to_string())?;
            convert::convert_to(&mut baseline, version).map_err(|e| e.to_string())?;
            if let Some(base) = baseline.block_entities.first() {
                let mut projection = base.nbt.clone();
                projection.set_string("id", base.id.clone());
                projection.set_i32("x", base.pos[0]);
                projection.set_i32("y", base.pos[1]);
                projection.set_i32("z", base.pos[2]);
                tag = nbt::merge::compound(original, &projection, &tag);
            }
        }
        be.push(NbtValue::Compound(tag));
    }
    data.set_list(key, be);
    if version < NESTED_STATES_DATA_VERSION && !data.has_key("Biomes") {
        data.set_generic(
            "Biomes",
            if version < STATUS_CHUNK_DATA_VERSION {
                NbtValue::ByteArray(vec![1; 256])
            } else {
                NbtValue::IntArray(vec![
                    1;
                    if version < CHUNK_VOLUME_BIOMES_VERSION {
                        256
                    } else {
                        1024
                    }
                ])
            },
        );
    }
    for (key, old, fluid) in [
        ("block_ticks", "TileTicks", false),
        ("fluid_ticks", "LiquidTicks", true),
    ] {
        let renamed_at = if fluid {
            CHUNK_FLUID_TICKS_VERSION
        } else {
            FLAT_CHUNK_DATA_VERSION
        };
        let key = if version < renamed_at { old } else { key };
        let mut rows: Vec<_> = data
            .get_list_unchecked(key)
            .unwrap_or(&[])
            .iter()
            .filter(|v| {
                v.as_compound_ref().is_none_or(|m| {
                    let p = [
                        m.get_int("x").unwrap_or(0),
                        m.get_int("y").unwrap_or(0),
                        m.get_int("z").unwrap_or(0),
                    ];
                    !bounds.contains(p) && !new_states.contains_key(&p)
                })
            })
            .cloned()
            .collect();
        for tick in ticks.iter().filter(|t| t.fluid == fluid) {
            let mut t = NbtMap::new();
            let mut id = NbtValue::String(tick.id.clone().into());
            if !tick.fluid {
                losses.entries.extend(
                    crate::dataconverter::registry::convert_world_identity(
                        &mut id,
                        CANONICAL_DATA_VERSION,
                        version,
                        false,
                    )
                    .entries,
                );
            } else if version >= MIN_PALETTED_DATA_VERSION {
                // The FLUID_NAME leaves merge the flowing fluids from 26.4 (V5123). Written for an older chunk, a
                // merged fluid is the still or flowing fluid of the block the tick runs on, as the chunk downgrade
                // resolves it; the older game runs a fluid tick only on its own fluid.
                losses.entries.extend(
                    crate::dataconverter::registry::convert_fluid_identity(&mut id, CANONICAL_DATA_VERSION, version)
                        .entries,
                );
                if version < FLUID_NAME_VERSION && CANONICAL_DATA_VERSION >= FLUID_NAME_VERSION {
                    let block = new_states.get(&tick.pos);
                    let property = |key: &str| block.and_then(|state| state.property(key));
                    let liquid = crate::dataconverter::liquid_id(
                        block.map(|state| state.name.as_str()),
                        property("level"),
                        property("waterlogged"),
                    );
                    let flowing = match id.as_string() {
                        Some("minecraft:water") => Some("minecraft:flowing_water"),
                        Some("minecraft:lava") => Some("minecraft:flowing_lava"),
                        _ => None,
                    };
                    if flowing.is_some_and(|flowing| flowing == liquid) {
                        id = NbtValue::String(liquid.into());
                    }
                }
            }
            t.set_generic("i", id);
            for a in 0..3 {
                t.set_i32(["x", "y", "z"][a], tick.pos[a]);
            }
            t.set_i32("t", tick.delay);
            t.set_i32("p", tick.priority);
            rows.push(NbtValue::Compound(t));
        }
        data.set_list(key, rows);
    }
    root.set_i32("DataVersion", version);
    Ok((root, losses))
}
/// Before the Flattening, liquids shared the block scheduler and TileTicks.
/// Match the actual preserved numeric block (flowing/still) at each position;
/// an old game discards scheduled ticks whose block identity does not match.
fn collapse_legacy_fluid_ticks(root: &mut NbtMap) {
    let level = chunk::ChunkLayout::LEGACY.terrain_mut(root);
    let Some(NbtValue::List(mut fluids)) = level.take("LiquidTicks") else {
        return;
    };
    let mut ticks = match level.take("TileTicks") {
        Some(NbtValue::List(list)) => list.items,
        _ => Vec::new(),
    };
    let sections: BTreeMap<_, _> = level
        .get_list_unchecked("Sections")
        .unwrap_or(&[])
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .filter_map(|section| Some((section.get_int("Y")?, section)))
        .collect();
    for tick in fluids.iter_mut().filter_map(ValueExt::as_compound_mut) {
        let x = tick.get_int("x").unwrap_or(0);
        let y = tick.get_int("y").unwrap_or(0);
        let z = tick.get_int("z").unwrap_or(0);
        let cell = (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize;
        let actual = sections.get(&y.div_euclid(16)).and_then(|section| {
            let Some(NbtValue::ByteArray(blocks)) = section.get("Blocks") else {
                return None;
            };
            let mut block = *blocks.get(cell)? as u8 as u16;
            if let Some(NbtValue::ByteArray(extra)) = section.get("Add") {
                block |= (((*extra.get(cell >> 1)? as u8 >> ((cell & 1) * 4)) & 15) as u16) << 8;
            }
            Some(block)
        });
        let old_id = match (tick.get_java_string("i").and_then(nbt::JavaString::as_str), actual) {
            (Some("minecraft:water" | "minecraft:flowing_water"), Some(9)) => "minecraft:water",
            (Some("minecraft:water" | "minecraft:flowing_water"), _) => "minecraft:flowing_water",
            (Some("minecraft:lava" | "minecraft:flowing_lava"), Some(11)) => "minecraft:lava",
            (Some("minecraft:lava" | "minecraft:flowing_lava"), _) => "minecraft:flowing_lava",
            _ => continue,
        };
        tick.set_string("i", old_id);
    }
    ticks.extend(fluids.items);
    level.set_list("TileTicks", ticks);
}

/// Keep bytes and opaque records outside the selected legacy footprint exact,
/// even when a flattening table has no representation for a modded numeric id.
fn preserve_legacy_outside(
    source: &NbtMap,
    changed: &mut NbtMap,
    bounds: Bounds,
    x: i32,
    z: i32,
    owned: &Ownership,
) {
    let source = chunk::ChunkLayout::LEGACY.terrain(source);
    let changed = chunk::ChunkLayout::LEGACY.terrain_mut(changed);
    let old_sections: BTreeMap<_, _> = source
        .get_list_unchecked("Sections")
        .unwrap_or(&[])
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .filter_map(|section| Some((section.get_int("Y")?, section)))
        .collect();
    if let Some(sections) = changed.get_list_unchecked_mut("Sections") {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            let Some(y) = section.get_int("Y") else {
                continue;
            };
            let Some(old) = old_sections.get(&y) else {
                continue;
            };
            for (key, nibbles) in [("Blocks", false), ("Data", true), ("Add", true)] {
                let Some(NbtValue::ByteArray(before)) = old.get(key) else {
                    continue;
                };
                let count = if nibbles { 2048 } else { 4096 };
                if before.len() != count {
                    continue;
                }
                if section.get(key).is_none() {
                    section.set_generic(key, NbtValue::ByteArray(vec![0; count]));
                }
                let Some(NbtValue::ByteArray(after)) = section.get_mut(key) else {
                    continue;
                };
                if after.len() != count {
                    continue;
                }
                for cell in 0..4096 {
                    let p = [
                        x * 16 + (cell & 15) as i32,
                        y * 16 + (cell >> 8) as i32,
                        z * 16 + ((cell >> 4) & 15) as i32,
                    ];
                    if bounds.contains(p) {
                        continue;
                    }
                    if nibbles {
                        let shift = (cell & 1) * 4;
                        let mask = 15u8 << shift;
                        after[cell >> 1] = ((after[cell >> 1] as u8 & !mask)
                            | (before[cell >> 1] as u8 & mask))
                            as i8;
                    } else {
                        after[cell] = before[cell];
                    }
                }
            }
        }
    }
    for key in ["TileEntities", "TileTicks", "LiquidTicks"] {
        let position = |row: &NbtValue| {
            row.as_compound_ref()
                .and_then(|m| Some([m.get_int("x")?, m.get_int("y")?, m.get_int("z")?]))
        };
        let mut rows: Vec<_> = source
            .get_list_unchecked(key)
            .unwrap_or(&[])
            .iter()
            .filter(|row| position(row).is_none_or(|p| !bounds.contains(p)))
            .cloned()
            .collect();
        rows.extend(
            changed
                .get_list_unchecked(key)
                .unwrap_or(&[])
                .iter()
                .filter(|row| position(row).is_some_and(|p| bounds.contains(p)))
                .cloned(),
        );
        if source.get(key).is_some() || changed.get(key).is_some() {
            changed.set_list(key, rows);
        }
    }
    let old_entities = source.get_list_unchecked("Entities").unwrap_or(&[]);
    let old_ids: std::collections::HashSet<_> = old_entities
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .map(uuid_key)
        .filter(|id| !id.is_empty())
        .collect();
    let (mut rows, _) = split_owned(old_entities, owned, [x, z], false);
    rows.extend(
        changed
            .get_list_unchecked("Entities")
            .unwrap_or(&[])
            .iter()
            .filter(|row| {
                row.as_compound_ref().is_some_and(|m| {
                    let id = uuid_key(m);
                    !id.is_empty() && (owned.uuids.contains(&id) || !old_ids.contains(&id))
                })
            })
            .cloned(),
    );
    if source.get("Entities").is_some() || changed.get("Entities").is_some() {
        changed.set_list("Entities", rows);
    }
}
pub fn entities(
    original: Option<NbtMap>,
    x: i32,
    z: i32,
    mut scene: Schematic,
    _bounds: Bounds,
    owned: &Ownership,
    target_version: i32,
) -> Result<(Vec<u8>, LossReport), String> {
    let mut root = original.unwrap_or_default();
    let version = root.get_int("DataVersion").unwrap_or(target_version);
    let losses = convert::convert_to(&mut scene, version).map_err(|e| e.to_string())?;
    let rows = entity_records(
        root.get_list_unchecked("Entities").unwrap_or(&[]),
        scene.entities,
        version,
        owned,
        [x, z],
        true,
    );
    root.set_i32("DataVersion", version);
    root.set_generic("Position", NbtValue::IntArray(vec![x, z]));
    root.set_list("Entities", rows);
    Ok((compress_nbt(&root)?, losses))
}
/// One entity merge for inline (pre-1.17) and separate entity containers, over the list saved for chunk `chunk`
/// (`separate`: the entity container). Opaque source fields survive.
fn entity_records(
    original: &[NbtValue],
    entities: Vec<Entity>,
    version: i32,
    owned: &Ownership,
    chunk: [i32; 2],
    separate: bool,
) -> Vec<NbtValue> {
    let (mut rows, owned_records) = split_owned(original, owned, chunk, separate);
    for e in entities {
        let mut tag = formats::entity_to_nbt(&e);
        let id = uuid_key(&tag);
        if let Some(original) = owned_records.get(&id).copied() {
            let mut baseline = empty_scene();
            baseline.meta.data_version = Some(version);
            if let Some(e) = formats::entity_from_nbt(original) {
                baseline.entities.push(e);
            }
            // A baseline the converters refuse leaves the simulated record unmerged.
            let converted = convert::convert_to(&mut baseline, CANONICAL_DATA_VERSION).is_ok()
                && convert::convert_to(&mut baseline, version).is_ok();
            if let Some(e) = baseline.entities.first().filter(|_| converted) {
                tag = nbt::merge::compound(original, &formats::entity_to_nbt(e), &tag);
            }
        }
        rows.push(NbtValue::Compound(tag));
    }
    rows
}
/// Split one saved entity list: the records a copy keeps as they are, and the owned ones (the roots the import
/// admitted from this list, each by its saved UUID, the baseline its emitted record merges against). Ownership is by
/// location, so an unadmitted record saved with an owned UUID stays as it was.
fn split_owned<'a>(
    original: &'a [NbtValue],
    owned: &Ownership,
    chunk: [i32; 2],
    separate: bool,
) -> (Vec<NbtValue>, std::collections::HashMap<String, &'a NbtMap>) {
    let mut kept = Vec::new();
    let mut owned_records = std::collections::HashMap::new();
    for (index, row) in original.iter().enumerate() {
        match row.as_compound_ref() {
            Some(m) if owned.records.contains(&EntityLocation { chunk, separate, index }) => {
                owned_records.entry(uuid_key(m)).or_insert(m);
            }
            _ => kept.push(row.clone()),
        }
    }
    (kept, owned_records)
}
pub fn uuid_key(map: &NbtMap) -> String {
    match map.get("UUID") {
        Some(NbtValue::IntArray(a)) if a.len() == 4 => {
            a.iter().map(|n| format!("{:08x}", *n as u32)).collect()
        }
        Some(NbtValue::String(s)) => s
            .as_str()
            .unwrap_or("")
            .replace('-', "")
            .to_ascii_lowercase(),
        _ => match (map.get_long("UUIDMost"), map.get_long("UUIDLeast")) {
            (Some(a), Some(b)) => format!("{:016x}{:016x}", a as u64, b as u64),
            _ => String::new(),
        },
    }
}

pub fn invalidate_poi(mut root: NbtMap) -> Result<Vec<u8>, String> {
    let data = if root.get_map("data").is_some() {
        root.get_map_mut("data").unwrap()
    } else {
        &mut root
    };
    if let Some(sections) = data.get_map_mut("Sections") {
        for (_, v) in sections.iter_mut() {
            if let Some(m) = v.as_compound_mut() {
                m.set_bool("Valid", false);
            }
        }
    }
    compress_nbt(&root)
}
pub fn empty_scene() -> Schematic {
    let mut s = Schematic::default();
    s.meta.data_version = Some(CANONICAL_DATA_VERSION);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_chunk_storage_matches_converter_schema_boundaries() {
        for (version, expected_biomes, expected_words) in [
            (2201, 256, 320),
            (2202, 1024, 320),
            (2526, 1024, 320),
            (2527, 1024, 342),
            (2528, 1024, 342),
            (2529, 1024, 342),
        ] {
            let mut scene = empty_scene();
            for index in 0..17 {
                let mut block = BlockState::new("minecraft:stone");
                block.properties.push(("test".into(), index.to_string()));
                scene.palette.push(block);
                scene.cells.push(index % 16, 0, index / 16, index as u32);
            }
            let (bytes, _) = terrain(
                None,
                0,
                0,
                scene,
                Bounds {
                    min: [0, 0, 0],
                    max: [15, 0, 1],
                },
                &[],
                0,
                version,
                &Default::default(),
            )
            .unwrap();
            let chunk = Chunk::read(&bytes, 2, false).unwrap();
            let Some(NbtValue::IntArray(biomes)) = chunk.data().get("Biomes") else {
                panic!("missing biomes at {version}");
            };
            assert_eq!(biomes.len(), expected_biomes, "biomes at {version}");
            let section = chunk.data().get_list_unchecked("Sections").unwrap()[0]
                .as_compound_ref()
                .unwrap();
            let Some(NbtValue::LongArray(words)) = section.get("BlockStates") else {
                panic!("missing section storage at {version}");
            };
            assert_eq!(words.len(), expected_words, "block words at {version}");
            // The converter's independently versioned storage must remain readable.
            let mut converted = chunk.root;
            crate::dataconverter::convert_data(
                crate::dataconverter::ConversionType::Chunk,
                &mut converted,
                version,
                2529,
            )
            .unwrap();
            converted.set_i32("DataVersion", 2529);
            let converted = Chunk::from_root(converted).unwrap();
            assert_eq!(
                converted.sections[&0].state(0, 0, 1).property("test"),
                Some("16")
            );
        }
    }
    #[test]
    fn fluid_tick_rename_is_independent_of_level_wrapper() {
        for version in [2840, 2841, 2842] {
            let key = if version < 2841 {
                "LiquidTicks"
            } else {
                "fluid_ticks"
            };
            let mut data = NbtMap::new();
            data.set_i32("xPos", 0);
            data.set_i32("zPos", 0);
            data.set_string("Status", "full");
            let rows = [0, 1].map(|x| {
                let mut row = NbtMap::new();
                row.set_string("i", "minecraft:lava");
                row.set_i32("x", x);
                row.set_i32("y", 0);
                row.set_i32("z", 0);
                row.set_i32("t", 99);
                NbtValue::Compound(row)
            });
            data.set_list(key, rows.to_vec());
            let mut root = if version < 2842 {
                let mut root = NbtMap::new();
                root.set_map("Level", data);
                root
            } else {
                data
            };
            root.set_i32("DataVersion", version);
            let (bytes, _) = terrain(
                Some(Chunk::from_root(root).unwrap()),
                0,
                0,
                empty_scene(),
                Bounds {
                    min: [0, 0, 0],
                    max: [0, 0, 0],
                },
                &[SavedTick {
                    pos: [0, 0, 0],
                    id: "minecraft:water".into(),
                    delay: 7,
                    priority: -1,
                    fluid: true,
                }],
                0,
                version,
                &Default::default(),
            )
            .unwrap();
            let chunk = Chunk::read(&bytes, 2, false).unwrap();
            let rows = chunk.data().get_list_unchecked(key).unwrap();
            assert_eq!(rows.len(), 2, "tick count at {version}");
            let outside = rows[0].as_compound_ref().unwrap();
            assert_eq!(outside.get_int("x"), Some(1));
            assert_eq!(outside.get_int("t"), Some(99));
            let replacement = rows[1].as_compound_ref().unwrap();
            assert_eq!(replacement.get_java_string("i").and_then(nbt::JavaString::as_str), Some("minecraft:water"));
            assert_eq!(replacement.get_int("t"), Some(7));
            if version >= 2841 {
                assert!(!chunk.data().has_key("LiquidTicks"));
            }
        }
    }
    #[test]
    fn replacing_a_full_section_palette_compacts_retired_states() {
        let palette: Vec<_> = (0..4096)
            .map(|i| {
                let mut state = BlockState::new("minecraft:stone");
                state.properties.push(("test".into(), i.to_string()));
                state
            })
            .collect();
        let original = Chunk {
            root: NbtMap::new(),
            version: CANONICAL_DATA_VERSION,
            x: 0,
            z: 0,
            sections: [(
                0,
                Section {
                    y: 0,
                    palette,
                    entries: (0..4096).collect(),
                },
            )]
            .into(),
        };
        let mut scene = empty_scene();
        scene
            .palette
            .push(BlockState::new("minecraft:diamond_block"));
        scene.cells.push(0, 0, 0, 0);
        let (bytes, _) = terrain(
            Some(original),
            0,
            0,
            scene,
            Bounds {
                min: [0, 0, 0],
                max: [0, 0, 0],
            },
            &[],
            0,
            CANONICAL_DATA_VERSION,
            &Default::default(),
        )
        .unwrap();
        let chunk = Chunk::read(&bytes, 2, false).unwrap();
        assert_eq!(chunk.sections[&0].palette.len(), 4096);
        assert_eq!(
            chunk.sections[&0].state(0, 0, 0).name,
            "minecraft:diamond_block"
        );
        assert_eq!(
            chunk.sections[&0].state(1, 0, 0).property("test"),
            Some("1")
        );
    }
    #[test]
    fn partial_negative_chunk_edit_deletes_air_and_preserves_unselected_sections_and_metadata() {
        for version in [1451, 2529, 2842, 5023] {
            let legacy = version < FLAT_CHUNK_DATA_VERSION;
            let mut root = NbtMap::new();
            root.set_i32("DataVersion", version);
            let mut data = NbtMap::new();
            data.set_i32("xPos", -1);
            data.set_i32("zPos", 0);
            data.set_string("untouched", "opaque chunk data");
            let mut rows = Vec::new();
            for y in [0, 2] {
                let mut section = NbtMap::new();
                section.set_byte("Y", y);
                let palette = vec![formats::block_state_to_nbt(
                    &BlockState::new("minecraft:stone"),
                    version,
                )];
                if version < NESTED_STATES_DATA_VERSION {
                    section.set_list("Palette", palette);
                    section.set_generic("BlockStates", NbtValue::LongArray(vec![0; 256]));
                } else {
                    let mut states = NbtMap::new();
                    states.set_list("palette", palette);
                    section.set_map("block_states", states);
                }
                rows.push(NbtValue::Compound(section));
            }
            data.set_list(if legacy { "Sections" } else { "sections" }, rows);
            if legacy {
                root.set_map("Level", data);
            } else {
                for (key, value) in data {
                    root.insert(key, value);
                }
            }
            let bounds = Bounds {
                min: [-15, 0, 0],
                max: [-15, 0, 0],
            };
            let (bytes, _) = terrain(
                Some(Chunk::from_root(root).unwrap()),
                -1,
                0,
                empty_scene(),
                bounds,
                &[],
                12345,
                version,
                &Default::default(),
            )
            .unwrap();
            let plain = super::super::compression::decode(&bytes, 2).unwrap();
            let (_, root) = binary::read_compound(&plain, binary::Endian::Big).unwrap();
            assert_eq!(
                root.get_map("Level")
                    .unwrap_or(&root)
                    .get_java_string("untouched").and_then(nbt::JavaString::as_str),
                Some("opaque chunk data")
            );
            let chunk = Chunk::from_root(root).unwrap();
            assert!(chunk.sections[&0].state(1, 0, 0).is_air());
            assert_eq!(chunk.sections[&0].state(0, 0, 0).name, "minecraft:stone");
            assert_eq!(chunk.sections[&2].state(1, 0, 0).name, "minecraft:stone");
            assert_eq!(chunk.version, version);
        }
    }
    #[test]
    fn numeric_chunk_edit_preserves_unselected_bytes_and_source_version() {
        let mut blocks = vec![0; 4096];
        blocks[0] = 1;
        blocks[1] = -1;
        let mut extra = vec![0; 2048];
        extra[0] = -16; // unknown numeric id 4095 at cell 1
        let mut data = vec![0; 2048];
        data[0] = -32; // opaque metadata 14 at cell 1
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_string("opaque", "section metadata");
        section.set_generic("Blocks", NbtValue::ByteArray(blocks.clone()));
        section.set_generic("Data", NbtValue::ByteArray(data));
        section.set_generic("Add", NbtValue::ByteArray(extra));
        let mut outside_tile = NbtMap::new();
        outside_tile.set_string("id", "custom:tile");
        outside_tile.set_i32("x", 2);
        outside_tile.set_i32("y", 0);
        outside_tile.set_i32("z", 0);
        outside_tile.set_string("opaque", "authored state");
        let mut level = NbtMap::new();
        level.set_i32("xPos", 0);
        level.set_i32("zPos", 0);
        level.set_bool("TerrainPopulated", true);
        level.set_string("opaque", "root metadata");
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        level.set_list(
            "TileEntities",
            vec![NbtValue::Compound(outside_tile.clone())],
        );
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", 1343);
        root.set_map("Level", level);
        let mut scene = empty_scene();
        scene
            .palette
            .push(BlockState::new("minecraft:diamond_block"));
        scene.cells.push(0, 0, 0, 0);
        let (bytes, _) = terrain(
            Some(Chunk::from_root(root).unwrap()),
            0,
            0,
            scene,
            Bounds {
                min: [0, 0, 0],
                max: [0, 0, 0],
            },
            &[],
            42,
            1343,
            &Default::default(),
        )
        .unwrap();
        let plain = super::super::compression::decode(&bytes, 2).unwrap();
        let (_, root) = binary::read_compound(&plain, binary::Endian::Big).unwrap();
        assert_eq!(root.get_int("DataVersion"), Some(1343));
        let level = root.get_map("Level").unwrap();
        assert_eq!(level.get_java_string("opaque").and_then(nbt::JavaString::as_str), Some("root metadata"));
        assert_eq!(
            level.get_list_unchecked("TileEntities").unwrap()[0].as_compound_ref(),
            Some(&outside_tile)
        );
        let section = level.get_list_unchecked("Sections").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(section.get_java_string("opaque").and_then(nbt::JavaString::as_str), Some("section metadata"));
        let Some(NbtValue::ByteArray(blocks)) = section.get("Blocks") else {
            panic!()
        };
        assert_eq!(blocks[0], 57);
        assert_eq!(blocks[1], -1);
        let Some(NbtValue::ByteArray(data)) = section.get("Data") else {
            panic!()
        };
        assert_eq!(data[0] as u8 >> 4, 14);
        let Some(NbtValue::ByteArray(extra)) = section.get("Add") else {
            panic!()
        };
        assert_eq!(extra[0] as u8 >> 4, 15);
        assert!(section.get("Palette").is_none());
    }
    #[test]
    fn new_preflatten_world_has_populated_flags_byte_biomes_and_shared_fluid_ticks() {
        let mut scene = empty_scene();
        for (x, name) in [
            (0, "minecraft:water"),
            (1, "minecraft:lava"),
            (2, "minecraft:stone"),
        ] {
            let mut state = BlockState::new(name);
            if x < 2 {
                state.properties.push(("level".into(), "0".into()));
            }
            scene.palette.push(state);
            scene.cells.push(x, 0, 0, x as u32);
        }
        let ticks = vec![
            SavedTick {
                pos: [0, 0, 0],
                id: "minecraft:water".into(),
                delay: 7,
                priority: 0,
                fluid: true,
            },
            SavedTick {
                pos: [1, 0, 0],
                id: "minecraft:lava".into(),
                delay: 13,
                priority: 0,
                fluid: true,
            },
            SavedTick {
                pos: [2, 0, 0],
                id: "minecraft:stone".into(),
                delay: 3,
                priority: 0,
                fluid: false,
            },
        ];
        let bounds = Bounds {
            min: [0, 0, 0],
            max: [2, 0, 0],
        };
        let (bytes, _) = terrain(
            None,
            0,
            0,
            scene,
            bounds,
            &ticks,
            0,
            1343,
            &Default::default(),
        )
        .unwrap();
        let chunk = Chunk::read(&bytes, 2, false).unwrap();
        assert_eq!(chunk.version, 1343);
        assert!(chunk.fully_generated());
        assert_eq!(chunk.data().get_boolean("TerrainPopulated"), Some(true));
        assert_eq!(chunk.data().get_boolean("LightPopulated"), Some(false));
        assert!(!chunk.data().has_key("Status"));
        assert!(
            matches!(chunk.data().get("Biomes"), Some(NbtValue::ByteArray(values)) if values.len() == 256)
        );
        assert!(!chunk.data().has_key("LiquidTicks"));
        assert_eq!(chunk.data().get_list_unchecked("TileTicks").unwrap().len(), 3);
        let selection = super::super::selection::import(
            "old world",
            bounds,
            super::super::chunk::ConversionContext {
                dimension: "minecraft:overworld",
                generator: "minecraft:noise",
            },
            [Ok((chunk, None))],
        )
        .unwrap();
        assert_eq!(selection.ticks.len(), 3);
        assert_eq!(selection.ticks.iter().filter(|tick| tick.fluid).count(), 2);
        assert!(
            selection
                .ticks
                .iter()
                .any(|tick| tick.fluid && tick.pos == [0, 0, 0] && tick.delay == 7)
        );
        assert!(
            selection
                .ticks
                .iter()
                .any(|tick| tick.fluid && tick.pos == [1, 0, 0] && tick.delay == 13)
        );
        assert!(
            selection
                .ticks
                .iter()
                .any(|tick| !tick.fluid && tick.id == "minecraft:stone" && tick.delay == 3)
        );
    }
}
