//! Chunk schemas from the original numeric sections through 1.17.1.
//!
//! The palette algorithms work on one chunk at a time. No world-wide lookup is
//! required: neighbour-dependent repairs are recorded in `UpgradeData`, exactly
//! as in DataConverter's V1451/V1496 implementations.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use super::loss::{self, JavaException, LossKind, Severity, report_java_throw};
use super::registry::RegistryBuilder;
use super::java_text::java_parse_int;
use super::types::{MapExt, ObjectType, ValueExt};
use super::version::{CHUNK_PADDED_STORAGE_VERSION, CHUNK_VOLUME_BIOMES_VERSION};
use super::walker;
use crate::nbt::{NbtMap, NbtValue};

pub(super) fn packed_bits(size: usize, minimum: usize) -> usize {
    minimum.max(usize::BITS as usize - size.saturating_sub(1).leading_zeros() as usize)
}

pub(super) fn unpack_dense(raw: &[i64], count: usize, bits: usize) -> Vec<u32> {
    let mask = (1u64 << bits) - 1;
    (0..count)
        .map(|index| {
            let bit = index * bits;
            let word = bit / 64;
            let shift = bit % 64;
            let mut value = (raw.get(word).copied().unwrap_or(0) as u64) >> shift;
            if shift + bits > 64 {
                value |= (raw.get(word + 1).copied().unwrap_or(0) as u64) << (64 - shift);
            }
            (value & mask) as u32
        })
        .collect()
}

pub(super) fn pack_dense(values: &[u32], bits: usize) -> Vec<i64> {
    let mut words = vec![0i64; (values.len() * bits).div_ceil(64)];
    let mask = (1u64 << bits) - 1;
    for (index, &value) in values.iter().enumerate() {
        let value = value as u64 & mask;
        let bit = index * bits;
        let word = bit / 64;
        let shift = bit % 64;
        words[word] = (words[word] as u64 | value << shift) as i64;
        if shift + bits > 64 {
            words[word + 1] = (words[word + 1] as u64 | value >> (64 - shift)) as i64;
        }
    }
    words
}

pub(super) fn unpack_padded(raw: &[i64], count: usize, bits: usize) -> Vec<u32> {
    let per_word = 64 / bits;
    let mask = (1u64 << bits) - 1;
    (0..count)
        .map(|index| {
            ((raw.get(index / per_word).copied().unwrap_or(0) as u64
                >> ((index % per_word) * bits))
                & mask) as u32
        })
        .collect()
}

pub(super) fn pack_padded(values: &[u32], bits: usize) -> Vec<i64> {
    let per_word = 64 / bits;
    let mask = (1u64 << bits) - 1;
    let mut words = vec![0i64; values.len().div_ceil(per_word)];
    for (index, &value) in values.iter().enumerate() {
        let word = &mut words[index / per_word];
        *word = (*word as u64 | ((value as u64 & mask) << ((index % per_word) * bits))) as i64;
    }
    words
}

fn loss(version: i32, detail: &str) {
    loss::report_loss(version, LossKind::Other, Severity::Loss, detail);
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    reg.chunk
        .add_structure_walker(99, 0, chunk_walker(false, false));
    reg.chunk
        .add_structure_converter(1125, 0, Box::new(|data, _, _| add_beds(data)));
    reg.chunk
        .add_reverse_converter(1125, 0, Box::new(|data, _, _| remove_beds(data)));

    reg.chunk.add_structure_converter(
        1451,
        1,
        Box::new(|data, _, _| super::full_chunk_flatten::flatten(data)),
    );
    reg.chunk.add_reverse_converter(
        1451,
        1,
        Box::new(|data, _, _| super::full_chunk_flatten::reverse(data)),
    );
    reg.chunk
        .add_structure_walker(1451, 1, chunk_walker(true, false));

    reg.chunk
        .add_structure_converter(1466, 0, Box::new(|data, _, _| status_and_proto_ticks(data)));
    reg.chunk.add_reverse_converter(
        1466,
        0,
        Box::new(|data, _, _| undo_status_and_proto_ticks(data)),
    );
    reg.chunk
        .add_structure_walker(1466, 0, chunk_walker(true, true));

    reg.chunk
        .add_structure_converter(1484, 0, Box::new(|data, _, _| heightmap_names(data, false)));
    reg.chunk
        .add_reverse_converter(1484, 0, Box::new(|data, _, _| heightmap_names(data, true)));
    reg.chunk
        .add_structure_converter(1496, 0, Box::new(|data, _, _| leaf_distances(data)));
    reg.chunk
        .add_reverse_converter(1496, 0, Box::new(|data, _, _| undo_leaves(data)));
    reg.chunk
        .add_structure_converter(1624, 0, Box::new(|data, _, _| trapped_chests(data, false)));
    reg.chunk
        .add_reverse_converter(1624, 0, Box::new(|data, _, _| trapped_chests(data, true)));

    reg.chunk.add_structure_converter(
        1905,
        0,
        Box::new(|data, _, _| {
            if let Some(level) = data.get_map_mut("Level") {
                if level.get_java_string("Status").and_then(nbt::JavaString::as_str) == Some("postprocessed") {
                    level.set_string("Status", "fullchunk");
                }
            }
        }),
    );
    // `fullchunk` was already a legal status before V1905; preserving it is an
    // exact valid downgrade, whereas inventing `postprocessed` is not.
    reg.chunk
        .add_structure_converter(1911, 0, Box::new(|data, _, _| status_names(data, false)));
    reg.chunk
        .add_reverse_converter(1911, 0, Box::new(|data, _, _| status_names(data, true)));
    reg.chunk
        .add_structure_converter(1920, 0, Box::new(|data, _, _| village_keys(data, false)));
    reg.chunk
        .add_reverse_converter(1920, 0, Box::new(|data, _, _| village_keys(data, true)));
    reg.chunk.add_structure_converter(
        1961,
        0,
        Box::new(|data, _, _| {
            if let Some(level) = data.get_map_mut("Level") {
                level.take("isLightOn");
            }
        }),
    );
    reg.chunk.add_structure_converter(
        CHUNK_VOLUME_BIOMES_VERSION,
        0,
        Box::new(|data, _, _| biome_volume(data, false)),
    );
    reg.chunk.add_reverse_converter(
        CHUNK_VOLUME_BIOMES_VERSION,
        0,
        Box::new(|data, _, _| biome_volume(data, true)),
    );
    reg.chunk.add_structure_converter(
        CHUNK_PADDED_STORAGE_VERSION,
        0,
        Box::new(|data, _, _| palette_padding(data, false)),
    );
    reg.chunk.add_reverse_converter(
        CHUNK_PADDED_STORAGE_VERSION,
        0,
        Box::new(|data, _, _| palette_padding(data, true)),
    );
}

fn chunk_walker(palettes: bool, structures: bool) -> super::engine::Walker {
    Arc::new(move |reg, data, from, to| {
        let Some(level) = data.get_map_mut("Level") else {
            return;
        };
        walker::convert_list(reg, &reg.entity, level, "Entities", from, to);
        walker::convert_list(reg, &reg.tile_entity, level, "TileEntities", from, to);
        // V99, V1451 and V1466 read `getList("TileTicks", MAP)`; V1451 and V1466 also `getList("Sections", MAP)`.
        if let Some(ticks) = level.get_list_of_mut("TileTicks", ObjectType::Map) {
            for tick in ticks {
                if let Some(tick) = tick.as_compound_mut() {
                    walker::convert_value(&reg.block_name, tick, "i", from, to);
                }
            }
        }
        if palettes {
            if let Some(sections) = level.get_list_of_mut("Sections", ObjectType::Map) {
                for section in sections {
                    if let Some(section) = section.as_compound_mut() {
                        walker::convert_list(reg, &reg.block_state, section, "Palette", from, to);
                    }
                }
            }
        }
        if structures {
            if let Some(starts) = level
                .get_map_mut("Structures")
                .and_then(|s| s.get_map_mut("Starts"))
            {
                for key in starts.keys() {
                    if let Some(start) = starts.get_map_mut(&key) {
                        reg.structure_feature.convert(reg, start, from, to);
                    }
                }
            }
        }
    })
}

/// `V1125`'s CHUNK converter: every numeric bed block (id 26) gets a red bed tile entity.
fn add_beds(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    let chunk_x = level.get_int("xPos").unwrap_or(0).wrapping_shl(4);
    let chunk_z = level.get_int("zPos").unwrap_or(0).wrapping_shl(4);
    let Some(sections) = level.get_list_of("Sections", ObjectType::Map) else {
        return;
    };
    let mut beds = Vec::new();
    for section in sections.iter().filter_map(ValueExt::as_compound_ref) {
        let y = i32::from(section.get_byte("Y").unwrap_or(0));
        let Some(NbtValue::ByteArray(blocks)) = section.get("Blocks") else {
            continue;
        };
        for (index, &block) in blocks.iter().enumerate() {
            if block as u8 != 26 {
                continue;
            }
            let mut bed = NbtMap::new();
            bed.set_string("id", "minecraft:bed");
            bed.set_i32("x", chunk_x.wrapping_add((index & 15) as i32));
            bed.set_i32("y", (y << 4) + ((index >> 8) & 15) as i32);
            bed.set_i32("z", chunk_z.wrapping_add(((index >> 4) & 15) as i32));
            bed.set_short("color", 14);
            beds.push(NbtValue::Compound(bed));
        }
    }
    level.get_or_create_list_of("TileEntities", ObjectType::Map).extend(beds);
}

fn remove_beds(data: &mut NbtMap) {
    let Some(tiles) = data
        .get_map_mut("Level")
        .and_then(|l| l.get_list_unchecked_mut("TileEntities"))
    else {
        return;
    };
    let mut lost_color = false;
    tiles.retain(|tile| {
        let Some(tile) = tile.as_compound_ref() else {
            return true;
        };
        if tile.get_java_string("id").and_then(nbt::JavaString::as_str) != Some("minecraft:bed") {
            return true;
        }
        lost_color |= tile.get_int("color").unwrap_or(14) != 14;
        false
    });
    if lost_color {
        loss(1125, "pre-V1125 bed blocks cannot retain non-red colours");
    }
}

fn status_and_proto_ticks(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    let populated = level.get_boolean("TerrainPopulated").unwrap_or(false);
    let lit = level.get_boolean("LightPopulated").unwrap_or(true);
    level.set_string(
        "Status",
        if !populated {
            "carved"
        } else if lit {
            "mobs_spawned"
        } else {
            "decorated"
        },
    );
    level.set_bool("hasLegacyStructureData", true);
    if let Some(NbtValue::ByteArray(biomes)) = level.get("Biomes") {
        let mut ints = vec![0; 256];
        for (out, &value) in ints.iter_mut().zip(biomes) {
            *out = value as u8 as i32;
        }
        level.set_generic("Biomes", NbtValue::IntArray(ints));
    }
    // `getList("TileTicks", MAP)`: ProtoChunks keep their own packed tick lists.
    if let Some(ticks) = level.get_list_of("TileTicks", ObjectType::Map) {
        let mut sections: Vec<Vec<NbtValue>> = (0..16).map(|_| Vec::new()).collect();
        for tick in ticks.iter().filter_map(ValueExt::as_compound_ref) {
            let y = tick.get_int("y").unwrap_or(0);
            // `sectionAccess[y >> 4]`.
            let Some(section) = usize::try_from(y >> 4).ok().and_then(|index| sections.get_mut(index)) else {
                return report_java_throw(1466, JavaException::ArrayIndexOutOfBounds, format!("TileTicks y {y}"));
            };
            let x = tick.get_int("x").unwrap_or(0);
            let z = tick.get_int("z").unwrap_or(0);
            section.push(NbtValue::Short(
                ((x & 15) | ((y & 15) << 4) | ((z & 15) << 8)) as i16,
            ));
        }
        level.set_list(
            "ToBeTicked",
            sections
                .into_iter()
                .map(|s| NbtValue::List(s.into()))
                .collect::<Vec<_>>(),
        );
    }
}

fn undo_status_and_proto_ticks(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    if let Some(status) = level.get_java_string("Status") {
        let (populated, lit) = match status.as_str() {
            Some("carved" | "base" | "empty") => (false, false),
            Some("decorated") => (true, false),
            _ => (true, true),
        };
        level.set_bool("TerrainPopulated", populated);
        level.set_bool("LightPopulated", lit);
    }
    level.take("Status");
    level.take("hasLegacyStructureData");
    // TileTicks was retained by the forward converter; do not fabricate tick
    // identifiers from ToBeTicked, whose packed coordinates contain no ID.
    if level.get_list_unchecked("ToBeTicked").is_some_and(|sections| {
        sections
            .iter()
            .any(|v| v.as_list_ref().is_some_and(|v| !v.is_empty()))
    }) && !level.has_key("TileTicks")
    {
        loss(
            1466,
            "packed proto-chunk ticks contain no block IDs or delay and cannot restore legacy TileTicks",
        );
    }
    level.take("ToBeTicked");
    if let Some(NbtValue::IntArray(biomes)) = level.get("Biomes") {
        if biomes.iter().any(|&id| !(0..=255).contains(&id)) {
            loss(
                1466,
                "biome IDs outside the legacy unsigned-byte range were truncated",
            );
        }
        level.set_generic(
            "Biomes",
            NbtValue::ByteArray(biomes.iter().map(|&id| id as i8).collect()),
        );
    }
}

fn heightmap_names(data: &mut NbtMap, reverse: bool) {
    let Some(maps) = data
        .get_map_mut("Level")
        .and_then(|l| l.get_map_mut("Heightmaps"))
    else {
        return;
    };
    for (old, new, duplicate) in [
        ("LIQUID", "WORLD_SURFACE_WG", None),
        ("SOLID", "OCEAN_FLOOR_WG", Some("OCEAN_FLOOR")),
        ("LIGHT", "LIGHT_BLOCKING", None),
        ("RAIN", "MOTION_BLOCKING", Some("MOTION_BLOCKING_NO_LEAVES")),
    ] {
        if reverse {
            if let Some(value) = maps.take(new) {
                if let Some(duplicate) = duplicate {
                    if let Some(other) = maps.take(duplicate) {
                        if other != value {
                            loss(
                                1484,
                                "legacy heightmap merges two distinct modern heightmaps",
                            );
                        }
                    }
                }
                maps.set_generic(old, value);
            } else if let Some(duplicate) = duplicate {
                maps.rename_key(duplicate, old);
            }
        } else if let Some(value) = maps.take(old) {
            if let Some(duplicate) = duplicate {
                maps.set_generic(duplicate, value.clone());
            }
            maps.set_generic(new, value);
        }
    }
}

const LEAVES: &[&str] = &[
    "minecraft:acacia_leaves",
    "minecraft:birch_leaves",
    "minecraft:dark_oak_leaves",
    "minecraft:jungle_leaves",
    "minecraft:oak_leaves",
    "minecraft:spruce_leaves",
];
const WOODS: &[&str] = &["acacia", "birch", "dark_oak", "jungle", "oak", "spruce"];

fn is_log(name: &str) -> bool {
    let Some(name) = name.strip_prefix("minecraft:") else {
        return false;
    };
    let wood = name.strip_suffix("_bark").or_else(|| {
        name.strip_suffix("_log")
            .map(|wood| wood.strip_prefix("stripped_").unwrap_or(wood))
    });
    wood.is_some_and(|wood| WOODS.contains(&wood))
}

/// A reference converter throw: the exception and what triggered it (see `loss::report_java_throw`).
type JavaThrow = (JavaException, String);

/// `V1496.Section`'s constructor: `getList("Palette", MAP)`, which `initSkippable` dereferences (a section without a
/// compound palette throws `NullPointerException`).
fn section_palette(section: &NbtMap) -> Result<&[NbtValue], JavaThrow> {
    section
        .get_list_of("Palette", ObjectType::Map)
        .ok_or_else(|| (JavaException::NullPointer, "section Palette is not a compound list".into()))
}

/// `V1496.Section.readStorage` for a section that is not skippable: `new PackedBitStorage(bits, 4096, states)` with
/// `bits = max(4, ceillog2(palette size))`, which throws for absent `BlockStates` and for any length other than the
/// `64 * bits` words 4096 entries fill.
fn section_storage(section: &NbtMap, palette_len: usize) -> Result<&[i64], JavaThrow> {
    let bits = packed_bits(palette_len, 4);
    match section.get("BlockStates") {
        Some(NbtValue::LongArray(raw)) if raw.len() == 64 * bits => Ok(raw),
        Some(NbtValue::LongArray(raw)) => Err((
            JavaException::IllegalArgument,
            format!("section BlockStates holds {} words, not {} for {bits}-bit storage", raw.len(), 64 * bits),
        )),
        _ => Err((JavaException::NullPointer, "section BlockStates is not a long array".into())),
    }
}

struct LeavesSection {
    palette: Vec<NbtValue>,
    blocks: Vec<u32>,
    leaves: HashSet<u32>,
    logs: HashSet<u32>,
    states: HashMap<(usize, bool, u8), u32>,
}

impl LeavesSection {
    /// `new LeavesSection(section)`: `None` for a skippable section (no leaves and no logs).
    fn read(section: &NbtMap) -> Result<Option<Self>, JavaThrow> {
        let palette = section_palette(section)?;
        let mut leaves = HashSet::new();
        let mut logs = HashSet::new();
        let mut states = HashMap::new();
        let mut converted = Vec::with_capacity(palette.len());
        for (index, state) in palette.iter().enumerate() {
            let Some(state_map) = state.as_compound_ref() else {
                converted.push(state.clone());
                continue;
            };
            let name = state_map.get_java_string("Name").and_then(nbt::JavaString::as_str).unwrap_or("");
            if let Some(kind) = LEAVES.iter().position(|&leaf| leaf == name) {
                let persistent = state_map
                    .get_map("Properties")
                    .and_then(|p| p.get_java_string("decayable").and_then(nbt::JavaString::as_str))
                    == Some("false");
                converted.push(NbtValue::Compound(leaf_tag(kind, persistent, 7)));
                leaves.insert(index as u32);
                states.insert((kind, persistent, 7), index as u32);
            } else {
                if is_log(name) {
                    logs.insert(index as u32);
                }
                converted.push(state.clone());
            }
        }
        if leaves.is_empty() && logs.is_empty() {
            return Ok(None);
        }
        let raw = section_storage(section, palette.len())?;
        Ok(Some(Self {
            blocks: unpack_dense(raw, 4096, packed_bits(palette.len(), 4)),
            palette: converted,
            leaves,
            logs,
            states,
        }))
    }

    fn distance(&self, block: u32) -> u8 {
        self.palette
            .get(block as usize)
            .and_then(ValueExt::as_compound_ref)
            .and_then(|s| s.get_map("Properties"))
            .and_then(|p| p.get_java_string("distance"))
            // `Integer.parseInt(distance)` over text this converter wrote itself (every leaf state is rebuilt by
            // `makeNewLeafTag`), so it always parses.
            .and_then(java_parse_int)
            .and_then(|d| u8::try_from(d).ok())
            .unwrap_or(7)
    }

    fn set_distance(&mut self, index: usize, old: u32, distance: u8) {
        let Some(state) = self
            .palette
            .get(old as usize)
            .and_then(ValueExt::as_compound_ref)
        else {
            return;
        };
        let Some(kind) = LEAVES
            .iter()
            .position(|&leaf| Some(leaf) == state.get_java_string("Name").and_then(nbt::JavaString::as_str))
        else {
            return;
        };
        let persistent = state
            .get_map("Properties")
            .and_then(|p| p.get_java_string("persistent").and_then(nbt::JavaString::as_str))
            == Some("true");
        let key = (kind, persistent, distance);
        let new = match self.states.get(&key) {
            Some(&index) => index,
            None => {
                let index = self.palette.len() as u32;
                self.palette
                    .push(NbtValue::Compound(leaf_tag(kind, persistent, distance)));
                self.leaves.insert(index);
                self.states.insert(key, index);
                index
            }
        };
        self.blocks[index] = new;
    }
}

fn leaf_tag(kind: usize, persistent: bool, distance: u8) -> NbtMap {
    let mut state = NbtMap::new();
    state.set_string("Name", LEAVES[kind]);
    let mut props = NbtMap::new();
    props.set_string("persistent", if persistent { "true" } else { "false" });
    props.set_string("distance", distance.to_string());
    state.set_map("Properties", props);
    state
}

pub(super) fn side_mask(x: usize, z: usize) -> u8 {
    if z == 0 {
        if x == 15 {
            2
        } else if x == 0 {
            128
        } else {
            1
        }
    } else if z == 15 {
        if x == 0 {
            32
        } else if x == 15 {
            8
        } else {
            16
        }
    } else if x == 15 {
        4
    } else if x == 0 {
        64
    } else {
        0
    }
}

fn leaf_distances(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    // `V1496`: `getList("Sections", MAP)`.
    let Some(sections) = level.get_list_of_mut("Sections", ObjectType::Map) else {
        return;
    };
    let mut decoded: Vec<Option<LeavesSection>> = (0..16).map(|_| None).collect();
    for section in sections.iter().filter_map(ValueExt::as_compound_ref) {
        let read = match LeavesSection::read(section) {
            Ok(read) => read,
            Err((exception, detail)) => return report_java_throw(1496, exception, detail),
        };
        // `sections[section.sectionY] = section`.
        let y = section.get_int("Y").unwrap_or(0);
        let Some(slot) = usize::try_from(y).ok().and_then(|y| decoded.get_mut(y)) else {
            return report_java_throw(1496, JavaException::ArrayIndexOutOfBounds, format!("section Y {y}"));
        };
        *slot = read;
    }
    let mut queue = VecDeque::new();
    let mut sides = 0;
    for (y, section) in decoded.iter().enumerate() {
        let Some(section) = section else { continue };
        for (index, block) in section.blocks.iter().enumerate() {
            if section.logs.contains(block) {
                queue.push_back((y * 4096 + index, 0u8));
            } else if section.leaves.contains(block) {
                sides |= side_mask(index & 15, index >> 4 & 15);
            }
        }
    }
    while let Some((position, distance)) = queue.pop_front() {
        if distance >= 6 {
            continue;
        }
        let x = (position & 15) as i32;
        let y = (position >> 8) as i32;
        let z = (position >> 4 & 15) as i32;
        for (dx, dy, dz) in [
            (-1, 0, 0),
            (1, 0, 0),
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
        ] {
            let (x, y, z) = (x + dx, y + dy, z + dz);
            if !(0..16).contains(&x) || !(0..256).contains(&y) || !(0..16).contains(&z) {
                continue;
            }
            let position = ((y << 8) | (z << 4) | x) as usize;
            let Some(section) = decoded[y as usize >> 4].as_mut() else {
                continue;
            };
            let index = position & 4095;
            let block = section.blocks[index];
            if section.leaves.contains(&block) && section.distance(block) > distance + 1 {
                section.set_distance(index, block, distance + 1);
                queue.push_back((position, distance + 1));
            }
        }
    }
    for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
        let Some(y) = section.get_int("Y").filter(|&y| (0..16).contains(&y)) else {
            continue;
        };
        let Some(decoded) = decoded[y as usize].take() else {
            continue;
        };
        let bits = packed_bits(decoded.palette.len(), 4);
        section.set_list("Palette", decoded.palette);
        section.set_generic(
            "BlockStates",
            NbtValue::LongArray(pack_dense(&decoded.blocks, bits)),
        );
    }
    if sides != 0 {
        if level.get_map("UpgradeData").is_none() {
            level.set_map("UpgradeData", NbtMap::new());
        }
        let upgrade = level.get_map_mut("UpgradeData").unwrap();
        upgrade.set_byte(
            "Sides",
            // `upgradeData.getByte("Sides") | newSides`.
            (upgrade.get_byte("Sides").unwrap_or(0) as u8 | sides) as i8,
        );
    }
}

fn undo_leaves(data: &mut NbtMap) {
    let Some(sections) = data
        .get_map_mut("Level")
        .and_then(|l| l.get_list_unchecked_mut("Sections"))
    else {
        return;
    };
    let mut approximated = false;
    for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
        let Some(palette) = section.get_list_unchecked_mut("Palette") else {
            continue;
        };
        for state in palette.iter_mut().filter_map(ValueExt::as_compound_mut) {
            if !state
                .get_java_string("Name").and_then(nbt::JavaString::as_str)
                .is_some_and(|name| LEAVES.contains(&name))
            {
                continue;
            }
            if let Some(props) = state.get_map_mut("Properties") {
                let persistent = props.get_java_string("persistent").and_then(nbt::JavaString::as_str) == Some("true");
                props.take("distance");
                props.take("persistent");
                props.set_string("decayable", if persistent { "false" } else { "true" });
                props.set_string("check_decay", "false");
                approximated = true;
            }
        }
    }
    if approximated {
        loss::report_loss(
            1496,
            LossKind::Other,
            Severity::Approximated,
            "leaf check_decay was removed by V1496; the legacy flag defaults to false and distances are recalculated by the older game",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(level: NbtMap) -> NbtMap {
        let mut root = NbtMap::new();
        root.set_map("Level", level);
        root
    }

    fn state(name: &str) -> NbtValue {
        let mut state = NbtMap::new();
        state.set_string("Name", name);
        NbtValue::Compound(state)
    }

    fn section(y: i8, palette: Vec<NbtValue>, blocks: &[u32]) -> NbtValue {
        let mut section = NbtMap::new();
        section.set_byte("Y", y);
        let bits = packed_bits(palette.len(), 4);
        section.set_list("Palette", palette);
        section.set_generic("BlockStates", NbtValue::LongArray(pack_dense(blocks, bits)));
        NbtValue::Compound(section)
    }

    #[test]
    fn dense_and_padded_storage_round_trip_word_boundaries() {
        for bits in [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 32] {
            let mask = (1u64 << bits) - 1;
            let values: Vec<_> = (0..4096)
                .map(|i| ((i as u64 * 971) & mask) as u32)
                .collect();
            assert_eq!(
                unpack_dense(&pack_dense(&values, bits), values.len(), bits),
                values
            );
            assert_eq!(
                unpack_padded(&pack_padded(&values, bits), values.len(), bits),
                values
            );
        }
    }

    #[test]
    fn v1125_beds_use_section_height_and_negative_chunk_coordinates() {
        let mut section = NbtMap::new();
        section.set_byte("Y", 3);
        let mut blocks = vec![0; 4096];
        blocks[0x7a5] = 26;
        section.set_generic("Blocks", NbtValue::ByteArray(blocks));
        let mut level = NbtMap::new();
        level.set_i32("xPos", -2);
        level.set_i32("zPos", 7);
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        let mut root = root(level);
        add_beds(&mut root);
        let bed = root
            .get_map("Level")
            .unwrap()
            .get_list_unchecked("TileEntities")
            .unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(bed.get_int("x"), Some(-27));
        assert_eq!(bed.get_int("y"), Some(55));
        assert_eq!(bed.get_int("z"), Some(122));
        assert_eq!(bed.get_int("color"), Some(14));
    }

    #[test]
    fn v1466_preserves_populated_unlit_chunk_and_unsigned_biomes() {
        let mut level = NbtMap::new();
        level.set_bool("TerrainPopulated", true);
        level.set_bool("LightPopulated", false);
        level.set_generic("Biomes", NbtValue::ByteArray(vec![-1, -128, 1]));
        let mut tick = NbtMap::new();
        tick.set_i32("x", -1);
        tick.set_i32("y", 35);
        tick.set_i32("z", 18);
        level.set_list("TileTicks", vec![NbtValue::Compound(tick)]);
        let mut data = root(level);
        status_and_proto_ticks(&mut data);
        let level = data.get_map("Level").unwrap();
        assert_eq!(level.get_java_string("Status").and_then(nbt::JavaString::as_str), Some("decorated"));
        let Some(NbtValue::IntArray(biomes)) = level.get("Biomes") else {
            panic!()
        };
        assert_eq!(&biomes[..4], &[255, 128, 1, 0]);
        let ticks = level.get_list_unchecked("ToBeTicked").unwrap()[2]
            .as_list_ref()
            .unwrap();
        assert_eq!(ticks[0], NbtValue::Short(0x23f));
        undo_status_and_proto_ticks(&mut data);
        assert_eq!(
            data.get_map("Level").unwrap().get_boolean("LightPopulated"),
            Some(false)
        );
    }

    #[test]
    fn v1496_leaf_distances_cross_section_boundary_and_preserve_persistence() {
        let mut leaves = NbtMap::new();
        leaves.set_string("Name", "minecraft:oak_leaves");
        let mut props = NbtMap::new();
        props.set_string("decayable", "false");
        leaves.set_map("Properties", props);
        let mut lower = vec![0; 4096];
        lower[15 * 256 + 8 * 16 + 8] = 1;
        let mut upper = vec![0; 4096];
        upper[8 * 16 + 8] = 1;
        upper[256 + 8 * 16 + 8] = 1;
        let mut level = NbtMap::new();
        level.set_list(
            "Sections",
            vec![
                section(
                    0,
                    vec![state("minecraft:air"), state("minecraft:oak_log")],
                    &lower,
                ),
                section(
                    1,
                    vec![state("minecraft:air"), NbtValue::Compound(leaves)],
                    &upper,
                ),
            ],
        );
        let mut data = root(level);
        leaf_distances(&mut data);
        let upper = data.get_map("Level").unwrap().get_list_unchecked("Sections").unwrap()[1]
            .as_compound_ref()
            .unwrap();
        let palette = upper.get_list_unchecked("Palette").unwrap();
        let Some(NbtValue::LongArray(raw)) = upper.get("BlockStates") else {
            panic!()
        };
        let values = unpack_dense(raw, 4096, packed_bits(palette.len(), 4));
        for (index, distance) in [(136, "1"), (392, "2")] {
            let props = palette[values[index] as usize]
                .as_compound_ref()
                .unwrap()
                .get_map("Properties")
                .unwrap();
            assert_eq!(props.get_java_string("distance").and_then(nbt::JavaString::as_str), Some(distance));
            assert_eq!(props.get_java_string("persistent").and_then(nbt::JavaString::as_str), Some("true"));
        }
    }

    #[test]
    fn v1496_border_leaves_add_upgrade_sides_without_erasing_existing_flags() {
        let mut blocks = vec![0; 4096];
        blocks[0] = 1;
        let mut level = NbtMap::new();
        level.set_list(
            "Sections",
            vec![section(
                0,
                vec![state("minecraft:air"), state("minecraft:oak_leaves")],
                &blocks,
            )],
        );
        let mut upgrade = NbtMap::new();
        upgrade.set_byte("Sides", 4);
        level.set_map("UpgradeData", upgrade);
        let mut data = root(level);
        leaf_distances(&mut data);
        assert_eq!(
            data.get_map("Level")
                .unwrap()
                .get_map("UpgradeData")
                .unwrap()
                .get_int("Sides"),
            Some(-124)
        );
    }

    #[test]
    fn v1624_identifies_actual_trapped_chest_positions_only() {
        let mut blocks = vec![0; 4096];
        blocks[0x752] = 1;
        let mut level = NbtMap::new();
        level.set_i32("xPos", -1);
        level.set_i32("zPos", 2);
        level.set_list(
            "Sections",
            vec![section(
                2,
                vec![state("minecraft:air"), state("minecraft:trapped_chest")],
                &blocks,
            )],
        );
        let mut tiles = Vec::new();
        for x in [-14, -13] {
            let mut tile = NbtMap::new();
            tile.set_string("id", "minecraft:chest");
            tile.set_i32("x", x);
            tile.set_i32("y", 39);
            tile.set_i32("z", 37);
            tiles.push(NbtValue::Compound(tile));
        }
        level.set_list("TileEntities", tiles);
        let mut data = root(level);
        trapped_chests(&mut data, false);
        let tiles = data
            .get_map("Level")
            .unwrap()
            .get_list_unchecked("TileEntities")
            .unwrap();
        assert_eq!(
            tiles[0].as_compound_ref().unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:trapped_chest")
        );
        assert_eq!(
            tiles[1].as_compound_ref().unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:chest")
        );
    }

    #[test]
    fn v2202_samples_centres_and_reports_loss_for_vertical_biomes_on_downgrade() {
        let mut level = NbtMap::new();
        level.set_generic("Biomes", NbtValue::IntArray((0..256).collect()));
        let mut data = root(level);
        biome_volume(&mut data, false);
        let Some(NbtValue::IntArray(biomes)) = data.get_map("Level").unwrap().get("Biomes") else {
            panic!()
        };
        assert_eq!(&biomes[..4], &[34, 38, 42, 46]);
        assert_eq!(&biomes[..16], &biomes[1008..]);
        let Some(NbtValue::IntArray(biomes)) = data.get_map_mut("Level").unwrap().get_mut("Biomes")
        else {
            panic!()
        };
        biomes[16] = 999;
        let (_, report) = loss::run_reverse(|| biome_volume(&mut data, true));
        assert_eq!(report.loss_count(), 1);
        let Some(NbtValue::IntArray(biomes)) = data.get_map("Level").unwrap().get("Biomes") else {
            panic!()
        };
        assert_eq!(biomes.len(), 256);
    }

    #[test]
    fn v2527_repacking_preserves_5_bit_blocks_and_9_bit_heightmaps() {
        let blocks: Vec<u32> = (0..4096).map(|i| (i % 17) as u32).collect();
        let palette = (0..17).map(|_| state("minecraft:stone")).collect();
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![section(0, palette, &blocks)]);
        let heights: Vec<u32> = (0..256).map(|i| (i * 7 % 512) as u32).collect();
        let mut maps = NbtMap::new();
        maps.set_generic(
            "WORLD_SURFACE",
            NbtValue::LongArray(pack_dense(&heights, 9)),
        );
        level.set_map("Heightmaps", maps);
        let original = root(level);
        let mut data = original.clone();
        palette_padding(&mut data, false);
        let section = data.get_map("Level").unwrap().get_list_unchecked("Sections").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        let Some(NbtValue::LongArray(raw)) = section.get("BlockStates") else {
            panic!()
        };
        assert_eq!(raw.len(), 342);
        assert_eq!(unpack_padded(raw, 4096, 5), blocks);
        palette_padding(&mut data, true);
        assert_eq!(data, original);
    }

    /// V2527 reads `getList("Palette", MAP)`: a 17-entry palette of strings is no palette, so its 5-bit
    /// block states are not repacked (an unchecked read would pad them).
    #[test]
    fn v2527_padding_skips_a_palette_that_is_not_a_compound_list() {
        let blocks: Vec<u32> = (0..4096).map(|i| (i % 17) as u32).collect();
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_list("Palette", (0..17).map(|_| NbtValue::String("minecraft:stone".into())).collect::<Vec<_>>());
        section.set_generic("BlockStates", NbtValue::LongArray(pack_dense(&blocks, 5)));
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        let original = root(level);
        let mut data = original.clone();
        palette_padding(&mut data, false);
        assert_eq!(data, original);
    }

    /// A reference throw refuses the chunk: the game's chunk load fails, so the port reports a typed refusal at
    /// the checked boundary rather than converting the rest.
    fn refusal(convert: impl FnOnce()) -> (i32, JavaException) {
        match loss::run_checked(convert) {
            Err(loss::ConversionError::JavaThrows { version, exception, .. }) => (version, exception),
            other => panic!("expected a Java throw, got {other:?}"),
        }
    }

    #[test]
    fn v1466_a_tick_outside_the_chunk_height_refuses_the_chunk() {
        for y in [-1, 256] {
            let mut tick = NbtMap::new();
            tick.set_i32("y", y);
            let mut level = NbtMap::new();
            level.set_list("TileTicks", vec![NbtValue::Compound(tick)]);
            let mut data = root(level);
            assert_eq!(refusal(|| status_and_proto_ticks(&mut data)), (1466, JavaException::ArrayIndexOutOfBounds), "y={y}");
        }
    }

    #[test]
    fn v1496_sections_the_reference_cannot_read_refuse_the_chunk() {
        let log = || vec![state("minecraft:oak_log")];
        // A section Y outside the 16-slot array.
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![section(16, log(), &[0; 4096])]);
        let mut data = root(level);
        assert_eq!(refusal(|| leaf_distances(&mut data)), (1496, JavaException::ArrayIndexOutOfBounds));
        // A section without a compound palette.
        let mut bare = NbtMap::new();
        bare.set_byte("Y", 0);
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![NbtValue::Compound(bare)]);
        let mut data = root(level);
        assert_eq!(refusal(|| leaf_distances(&mut data)), (1496, JavaException::NullPointer));
        // Block states of the wrong length for a section holding logs.
        let NbtValue::Compound(mut short) = section(0, log(), &[0; 4096]) else { unreachable!() };
        short.set_generic("BlockStates", NbtValue::LongArray(vec![0; 3]));
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![NbtValue::Compound(short)]);
        let mut data = root(level);
        assert_eq!(refusal(|| leaf_distances(&mut data)), (1496, JavaException::IllegalArgument));
    }

    #[test]
    fn v1624_a_chest_section_without_block_states_refuses_the_chunk() {
        let NbtValue::Compound(mut chest) = section(0, vec![state("minecraft:trapped_chest")], &[0; 4096]) else {
            unreachable!()
        };
        chest.take("BlockStates");
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![NbtValue::Compound(chest)]);
        let mut data = root(level);
        assert_eq!(refusal(|| trapped_chests(&mut data, false)), (1624, JavaException::NullPointer));
    }

    /// V1466 converts `getList("TileTicks", MAP)` into proto-chunk `ToBeTicked`; a tick list that is not a
    /// compound list is absent, so no empty section lists are invented.
    #[test]
    fn v1466_proto_ticks_need_a_compound_tick_list() {
        let mut level = NbtMap::new();
        level.set_list("TileTicks", vec![NbtValue::Int(7)]);
        let mut data = root(level);
        status_and_proto_ticks(&mut data);
        let level = data.get_map("Level").unwrap();
        assert!(level.get("ToBeTicked").is_none());
        assert_eq!(level.get_list_unchecked("TileTicks").map(<[NbtValue]>::len), Some(1));
    }
}

fn trapped_chests(data: &mut NbtMap, reverse: bool) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    if reverse {
        if let Some(tiles) = level.get_list_unchecked_mut("TileEntities") {
            for tile in tiles.iter_mut().filter_map(ValueExt::as_compound_mut) {
                if tile.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:trapped_chest") {
                    tile.set_string("id", "minecraft:chest");
                }
            }
        }
        return;
    }
    // `V1624`: `getList("Sections", MAP)`, each `V1496.Section` over `getList("Palette", MAP)`, then
    // `getList("TileEntities", MAP)`.
    let mut positions = HashSet::new();
    if let Some(sections) = level.get_list_of("Sections", ObjectType::Map) {
        for section in sections.iter().filter_map(ValueExt::as_compound_ref) {
            let palette = match section_palette(section) {
                Ok(palette) => palette,
                Err((exception, detail)) => return report_java_throw(1624, exception, detail),
            };
            let chest_ids: HashSet<u32> = palette
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    (s.as_compound_ref()?.get_java_string("Name").and_then(nbt::JavaString::as_str) == Some("minecraft:trapped_chest"))
                        .then_some(i as u32)
                })
                .collect();
            if chest_ids.is_empty() {
                continue;
            }
            let raw = match section_storage(section, palette.len()) {
                Ok(raw) => raw,
                Err((exception, detail)) => return report_java_throw(1624, exception, detail),
            };
            let y = section.get_int("Y").unwrap_or(0);
            for (index, block) in unpack_dense(raw, 4096, packed_bits(palette.len(), 4))
                .into_iter()
                .enumerate()
            {
                if chest_ids.contains(&block) {
                    positions.insert(y.wrapping_shl(12) | index as i32);
                }
            }
        }
    }
    let x = level.get_int("xPos").unwrap_or(0).wrapping_shl(4);
    let z = level.get_int("zPos").unwrap_or(0).wrapping_shl(4);
    if let Some(tiles) = level.get_list_of_mut("TileEntities", ObjectType::Map) {
        for tile in tiles.iter_mut().filter_map(ValueExt::as_compound_mut) {
            let index = tile.get_int("y").unwrap_or(0).wrapping_shl(8)
                | tile
                    .get_int("z")
                    .unwrap_or(0)
                    .wrapping_sub(z)
                    .wrapping_shl(4)
                | tile.get_int("x").unwrap_or(0).wrapping_sub(x);
            if positions.contains(&index) {
                tile.set_string("id", "minecraft:trapped_chest");
            }
        }
    }
}

fn status_names(data: &mut NbtMap, reverse: bool) {
    const NAMES: &[(&str, &str)] = &[
        ("structure_references", "empty"),
        ("biomes", "empty"),
        ("base", "surface"),
        ("carved", "carvers"),
        ("liquid_carved", "liquid_carvers"),
        ("decorated", "features"),
        ("lighted", "light"),
        ("mobs_spawned", "spawn"),
        ("finalized", "heightmaps"),
        ("fullchunk", "full"),
    ];
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    // `V1911`: `CHUNK_STATUS_REMAP.getOrDefault(getString("Status", "empty"), "empty")`. Present text that is
    // no status name (including non-scalar text) is a status that maps to nothing, not an absent one.
    let status = level
        .get_java_string("Status")
        .cloned()
        .unwrap_or_else(|| "empty".into());
    let text = status.as_str();
    if reverse && status != "empty" && !NAMES.iter().any(|&(_, new)| Some(new) == text) {
        loss(
            1911,
            "chunk status has no pre-V1911 equivalent and was reset to empty",
        );
    }
    let name = if reverse {
        if status == "empty" {
            "empty"
        } else {
            NAMES
                .iter()
                .find_map(|&(old, new)| (Some(new) == text).then_some(old))
                .unwrap_or("empty")
        }
    } else {
        NAMES
            .iter()
            .find_map(|&(old, new)| (Some(old) == text).then_some(new))
            .unwrap_or("empty")
    };
    level.set_string("Status", name);
}

fn village_keys(data: &mut NbtMap, reverse: bool) {
    let Some(structures) = data
        .get_map_mut("Level")
        .and_then(|l| l.get_map_mut("Structures"))
    else {
        return;
    };
    for key in ["Starts", "References"] {
        let Some(entries) = structures.get_map_mut(key) else {
            continue;
        };
        if reverse {
            entries.rename_key("Village", "New_Village");
        } else if entries.get_map("New_Village").is_some() {
            entries.rename_key("New_Village", "Village");
        } else {
            entries.take("Village");
        }
    }
}

fn biome_volume(data: &mut NbtMap, reverse: bool) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    let Some(NbtValue::IntArray(biomes)) = level.get("Biomes") else {
        return;
    };
    if reverse {
        if biomes.len() != 1024 {
            return;
        }
        let mut out = vec![0; 256];
        for z in 0..16 {
            for x in 0..16 {
                out[z * 16 + x] = biomes[(z / 4) * 4 + x / 4];
            }
        }
        let varying_height = biomes[16..]
            .iter()
            .enumerate()
            .any(|(index, &id)| id != biomes[index % 16]);
        if varying_height {
            loss(
                2202,
                "legacy two-dimensional biomes cannot retain vertical biome variation",
            );
        }
        level.set_generic("Biomes", NbtValue::IntArray(out));
    } else {
        if biomes.len() != 256 {
            return;
        }
        let mut out = vec![0; 1024];
        for y in 0..64 {
            for z in 0..4 {
                for x in 0..4 {
                    out[y * 16 + z * 4 + x] = biomes[(z * 4 + 2) * 16 + x * 4 + 2];
                }
            }
        }
        level.set_generic("Biomes", NbtValue::IntArray(out));
    }
}

fn palette_padding(data: &mut NbtMap, reverse: bool) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    // `V2527`: `getList("Sections", MAP)` and each `getList("Palette", MAP)`; the inverse admits the same lists.
    if let Some(sections) = level.get_list_of_mut("Sections", ObjectType::Map) {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            let Some(palette) = section.get_list_of("Palette", ObjectType::Map) else {
                continue;
            };
            let bits = packed_bits(palette.len(), 4);
            if bits.is_power_of_two() {
                continue;
            }
            if let Some(NbtValue::LongArray(raw)) = section.get("BlockStates") {
                if raw.is_empty() {
                    continue;
                }
                let converted = if reverse {
                    pack_dense(&unpack_padded(raw, 4096, bits), bits)
                } else {
                    pack_padded(&unpack_dense(raw, 4096, bits), bits)
                };
                section.set_generic("BlockStates", NbtValue::LongArray(converted));
            }
        }
    }
    if let Some(maps) = level.get_map_mut("Heightmaps") {
        for key in maps.keys() {
            if let Some(NbtValue::LongArray(raw)) = maps.get(&key) {
                if raw.is_empty() {
                    continue;
                }
                let converted = if reverse {
                    pack_dense(&unpack_padded(raw, 256, 9), 9)
                } else {
                    pack_padded(&unpack_dense(raw, 256, 9), 9)
                };
                maps.set_generic(key, NbtValue::LongArray(converted));
            }
        }
    }
}
