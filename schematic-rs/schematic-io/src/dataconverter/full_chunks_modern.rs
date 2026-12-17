//! Chunk schema migrations after 1.17.1, including the 1.18 height transition.
//! Context is supplied by chunk storage as `__context.{dimension,generator}`;
//! it is not part of the serialized chunk. All packed indices use the common
//! chunk palette algebra, including Lithium's historical palette-width repair.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::full_chunks_legacy::{pack_padded, packed_bits, unpack_padded};
use super::loss::{JavaException, LossKind, Severity, report_java_throw, report_loss};
use super::registry::{Registry, RegistryBuilder};
use super::helpers::{correct_namespace, ensure_namespaced};
use super::java_text::{java_parse_int, java_to_lower_case_root};
use super::types::{MapExt, ObjectType, ValueExt};
use super::version::{
    CHUNK_FLUID_TICKS_VERSION, CHUNK_NOISE_BIOMES_VERSION, CLEARED_HEIGHTMAPS_VERSION, EncodedVersion, FLUID_NAME_VERSION,
};
use super::walker::{convert_list, convert_value, convert_value_list};
use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;
use nbt::open_hash::OpenHashKeys;

#[path = "full_chunks_tables.rs"]
mod tables;

fn unsupported(version: i32, detail: impl Into<String>) {
    report_loss(
        version,
        LossKind::UnsupportedInTarget,
        Severity::Loss,
        detail,
    );
}
fn biome_name(id: i32) -> &'static str {
    tables::BIOMES
        .iter()
        .find(|(key, _)| *key == id)
        .map_or("minecraft:plains", |(_, name)| *name)
}
fn biome_id(name: &str) -> Option<i32> {
    tables::BIOMES
        .iter()
        .find(|(_, value)| *value == name)
        .map(|(id, _)| *id)
}
fn ints<'a>(map: &'a NbtMap, key: &str) -> Option<&'a [i32]> {
    match map.get(key) {
        Some(NbtValue::IntArray(v)) => Some(v),
        _ => None,
    }
}
fn longs<'a>(map: &'a NbtMap, key: &str) -> Option<&'a [i64]> {
    match map.get(key) {
        Some(NbtValue::LongArray(v)) => Some(v),
        _ => None,
    }
}
fn wrapped(palette: Vec<NbtValue>, data: Option<Vec<i64>>) -> NbtMap {
    let mut out = NbtMap::new();
    out.set_list("palette", palette);
    if let Some(data) = data {
        out.set_generic("data", NbtValue::LongArray(data));
    }
    out
}
fn air() -> NbtMap {
    let mut state = NbtMap::new();
    state.set_string("Name", "minecraft:air");
    wrapped(vec![NbtValue::Compound(state)], None)
}
fn biome_section(values: &[i32], offset: usize, mask: usize) -> NbtMap {
    let mut palette_ids = Vec::new();
    let mut packed = Vec::with_capacity(64);
    for i in 0..64 {
        let id = values.get(offset + (i & mask)).copied().unwrap_or(1);
        let index = palette_ids
            .iter()
            .position(|v| *v == id)
            .unwrap_or_else(|| {
                palette_ids.push(id);
                palette_ids.len() - 1
            });
        packed.push(index as u32);
    }
    let bits = packed_bits(palette_ids.len(), 0);
    wrapped(
        palette_ids
            .into_iter()
            .map(|id| NbtValue::String(biome_name(id).into()))
            .collect(),
        (bits != 0).then(|| pack_padded(&packed, bits)),
    )
}
fn biome_sections(level: &NbtMap, extended: bool) -> (Vec<NbtMap>, bool) {
    let count = if extended { 24 } else { 16 };
    let Some(values) = ints(level, "Biomes") else {
        return (
            (0..count)
                .map(|_| biome_section(&[1; 64], 0, usize::MAX))
                .collect(),
            false,
        );
    };
    if values.len() == 1536 {
        return (
            (0..count)
                .map(|i| biome_section(values, i * 64, usize::MAX))
                .collect(),
            true,
        );
    }
    if values.len() == 1024 {
        return (
            (0..count)
                .map(|i| {
                    if extended && i < 4 {
                        biome_section(values, 0, 15)
                    } else if extended && i >= 20 {
                        biome_section(values, 1008, 15)
                    } else {
                        biome_section(values, (i - if extended { 4 } else { 0 }) * 64, usize::MAX)
                    }
                })
                .collect(),
            false,
        );
    }
    (
        (0..count)
            .map(|_| biome_section(&[1; 64], 0, usize::MAX))
            .collect(),
        false,
    )
}
/// `V2841.SimplePaletteReader` over `getList("palette", MAP)` and the packed `data`.
fn palette_state(container: &NbtMap, index: usize, minimum_bits: usize) -> Option<&NbtMap> {
    let palette = container.get_list_of("palette", ObjectType::Map)?;
    let entry = if palette.len() == 1 {
        0
    } else {
        let bits = packed_bits(palette.len(), minimum_bits);
        if bits == 0 || bits > 32 {
            return None;
        }
        let per_word = 64 / bits;
        let word = *longs(container, "data")?.get(index / per_word)? as u64;
        ((word >> ((index % per_word) * bits)) & ((1u64 << bits) - 1)) as usize
    };
    palette.get(entry)?.as_compound_ref()
}
/// `V2841.getBlockId`: the state's exact `Name` (`getString("Name", "minecraft:air")`), air for no state.
fn block_name(state: Option<&NbtMap>) -> JavaString {
    state
        .and_then(|s| s.get_java_string("Name"))
        .cloned()
        .unwrap_or_else(|| "minecraft:air".into())
}
/// `V2841.getLiquidId`.
fn liquid_name(state: Option<&NbtMap>) -> &'static str {
    let Some(state) = state else {
        return "minecraft:empty";
    };
    let properties = state.get_map("Properties");
    let property = |key: &str| properties.and_then(|p| p.get_java_string(key).and_then(JavaString::as_str));
    liquid_id(state.get_java_string("Name").and_then(JavaString::as_str), property("level"), property("waterlogged"))
}
/// `V2841.getLiquidId` over a block's name and its `level`/`waterlogged` properties: the fluid of the older schemas
/// (still and flowing fluids apart) a block holds. Shared with the world writer, which resolves a 26.4 fluid tick
/// for an older chunk the same way.
pub(crate) fn liquid_id(name: Option<&str>, level: Option<&str>, waterlogged: Option<&str>) -> &'static str {
    if matches!(
        name,
        Some(
            "minecraft:bubble_column"
                | "minecraft:kelp"
                | "minecraft:kelp_plant"
                | "minecraft:seagrass"
                | "minecraft:tall_seagrass"
        )
    ) {
        return "minecraft:water";
    }
    let source = level == Some("0");
    match name.unwrap_or_default() {
        "minecraft:water" => {
            if source {
                "minecraft:water"
            } else {
                "minecraft:flowing_water"
            }
        }
        "minecraft:lava" => {
            if source {
                "minecraft:lava"
            } else {
                "minecraft:flowing_lava"
            }
        }
        _ => {
            if waterlogged == Some("true") {
                "minecraft:water"
            } else {
                "minecraft:empty"
            }
        }
    }
}
/// `V2832.fixLithiumChunks` for one section: `getList("Palette", MAP)` sizes the expected width.
fn repair_lithium(section: &mut NbtMap) {
    let Some(palette) = section.get_list_of("Palette", ObjectType::Map) else {
        return;
    };
    let bits = packed_bits(palette.len(), 4);
    let Some(words) = longs(section, "BlockStates") else {
        return;
    };
    if words.is_empty() {
        return;
    }
    let objects = 4096usize.div_ceil(words.len());
    if objects == 0 || objects > 64 {
        return;
    }
    let old_bits = 64 / objects;
    if old_bits == bits
        || old_bits == 0
        || old_bits > 32
        || words.len() != 4096usize.div_ceil(64 / old_bits)
    {
        return;
    }
    let values = unpack_padded(words, 4096, old_bits);
    if values.iter().all(|v| (*v as u64) < (1u64 << bits)) {
        section.set_generic(
            "BlockStates",
            NbtValue::LongArray(pack_padded(&values, bits)),
        );
    }
}
const SURFACE: &[&str] = &[
    "surface",
    "carvers",
    "liquid_carvers",
    "features",
    "light",
    "spawn",
    "heightmaps",
    "full",
];
const NOISE: &[&str] = &[
    "noise",
    "surface",
    "carvers",
    "liquid_carvers",
    "features",
    "light",
    "spawn",
    "heightmaps",
    "full",
];
fn before_features(block: &str) -> bool {
    matches!(
        block,
        "minecraft:air"
            | "minecraft:basalt"
            | "minecraft:bedrock"
            | "minecraft:blackstone"
            | "minecraft:calcite"
            | "minecraft:cave_air"
            | "minecraft:coarse_dirt"
            | "minecraft:crimson_nylium"
            | "minecraft:dirt"
            | "minecraft:end_stone"
            | "minecraft:grass_block"
            | "minecraft:gravel"
            | "minecraft:ice"
            | "minecraft:lava"
            | "minecraft:mycelium"
            | "minecraft:nether_wart_block"
            | "minecraft:netherrack"
            | "minecraft:orange_terracotta"
            | "minecraft:packed_ice"
            | "minecraft:podzol"
            | "minecraft:powder_snow"
            | "minecraft:red_sand"
            | "minecraft:red_sandstone"
            | "minecraft:sand"
            | "minecraft:sandstone"
            | "minecraft:snow_block"
            | "minecraft:soul_sand"
            | "minecraft:soul_soil"
            | "minecraft:stone"
            | "minecraft:terracotta"
            | "minecraft:warped_nylium"
            | "minecraft:warped_wart_block"
            | "minecraft:water"
            | "minecraft:white_terracotta"
    )
}
fn shift_heightmaps(level: &mut NbtMap, shift: i32) {
    let Some(heightmaps) = level.get_map_mut("Heightmaps") else {
        return;
    };
    for key in [
        "WORLD_SURFACE_WG",
        "WORLD_SURFACE",
        "WORLD_SURFACE_IGNORE_SNOW",
        "OCEAN_FLOOR_WG",
        "OCEAN_FLOOR",
        "MOTION_BLOCKING",
        "MOTION_BLOCKING_NO_LEAVES",
    ] {
        if let Some(NbtValue::LongArray(words)) = heightmaps.get_mut(key) {
            for word in words {
                let mut result = 0u64;
                for shift_bits in (0..=54).step_by(9) {
                    let old = ((*word as u64 >> shift_bits) & 511) as i32;
                    let next = if old == 0 {
                        0
                    } else {
                        (old + shift).clamp(0, 511)
                    };
                    result |= (next as u64) << shift_bits;
                }
                *word = result as i64;
            }
        }
    }
}
fn shift_upgrade(level: &mut NbtMap, shift: i32) {
    let Some(indices) = level
        .get_map_mut("UpgradeData")
        .and_then(|u| u.get_map_mut("Indices"))
    else {
        return;
    };
    // `V2832.shiftUpgradeData`: `renameKeys` to `Integer.toString(Integer.parseInt(key) + shift)`, which throws on a
    // key that is not a decimal int.
    if let Some(key) = indices.iter().map(|(key, _)| key).find(|key| java_parse_int(key).is_none()) {
        return report_java_throw(2832, JavaException::NumberFormat, format!("UpgradeData.Indices key {}", key.diagnostic()));
    }
    indices.rename_keys_batch(|key| {
        java_parse_int(key).map(|index| index.wrapping_add(shift).to_string().into())
    });
}
fn pad_carving(level: &mut NbtMap, count: usize, offset: usize) {
    if level.get_map("CarvingMasks").is_none() {
        level.set_map("CarvingMasks", NbtMap::new());
    }
    let masks = level.get_map_mut("CarvingMasks").unwrap();
    for (_, value) in masks.iter_mut() {
        if let NbtValue::ByteArray(bytes) = value {
            let mut words = vec![0i64; count * 64];
            for (i, chunk) in bytes.chunks(8).enumerate() {
                let Some(word) = words.get_mut(offset * 64 + i) else {
                    break;
                };
                let mut raw = [0u8; 8];
                for (target, b) in raw.iter_mut().zip(chunk) {
                    *target = *b as u8;
                }
                *word = i64::from_le_bytes(raw);
            }
            *value = NbtValue::LongArray(words);
        }
    }
}
fn forward_height(root: &mut NbtMap) {
    let overworld = root
        .get_map("__context")
        .and_then(|c| c.get_java_string("dimension").and_then(nbt::JavaString::as_str))
        == Some("minecraft:overworld");
    let noise = root
        .get_map("__context")
        .and_then(|c| c.get_java_string("generator").and_then(nbt::JavaString::as_str))
        == Some("minecraft:noise");
    let Some(level) = root.get_map_mut("Level") else {
        return;
    };
    let min_section = if overworld { -4 } else { 0 };
    let (biomes, already_extended) = biome_sections(level, overworld);
    // `getOrCreateList("Sections", MAP)`: a list of anything but compounds is replaced by a new list.
    let mut sections = std::mem::take(level.get_or_create_list_of("Sections", ObjectType::Map));
    level.take("Sections");
    let mut existing = HashSet::new();
    let mut has_blocks = false;
    let mut has_features = false;
    for value in &mut sections {
        let Some(section) = value.as_compound_mut() else {
            continue;
        };
        repair_lithium(section);
        let y = section.get_int("Y").unwrap_or(0);
        existing.insert(y);
        if let Some(biome) = biomes.get((y - min_section) as usize) {
            section.set_map("biomes", biome.clone());
        }
        // `getList("Palette", MAP)`: any other palette counts as absent.
        let palette = section
            .take("Palette")
            .filter(|palette| palette.as_list_of(ObjectType::Map).is_some());
        let data = section.take("BlockStates");
        if let Some(NbtValue::List(palette)) = &palette {
            for state in palette.iter().filter_map(ValueExt::as_compound_ref) {
                let name = block_name(Some(state));
                has_blocks |= name != "minecraft:air";
                has_features |= !name.as_str().is_some_and(before_features);
            }
        }
        let container = match (palette, data) {
            (Some(NbtValue::List(palette)), Some(NbtValue::LongArray(data))) => {
                let singleton = palette.len() == 1;
                wrapped(palette.items, (!singleton).then_some(data))
            }
            _ => air(),
        };
        section.set_map("block_states", container);
    }
    for (i, biome) in biomes.into_iter().enumerate() {
        let y = i as i32 + min_section;
        if existing.insert(y) {
            let mut section = NbtMap::new();
            section.set_byte("Y", y as i8);
            section.set_map("block_states", air());
            section.set_map("biomes", biome);
            sections.push(NbtValue::Compound(section));
        }
    }
    // `V2832.predictChunkStatusBeforeSurface` over `getString("Status", "empty")`, keeping exact text.
    let status = level
        .get_java_string("Status")
        .cloned()
        .unwrap_or_else(|| "empty".into());
    if !status.as_str().is_some_and(|status| SURFACE.contains(&status)) {
        let next = if has_features {
            "liquid_carvers".into()
        } else if status != "noise" && !has_blocks {
            if status == "biomes" {
                "structure_references".into()
            } else {
                status
            }
        } else {
            "noise".into()
        };
        level.set_string("Status", next);
    }
    level.take("Biomes");
    if !overworld || already_extended {
        pad_carving(level, if overworld { 24 } else { 16 }, 0);
    } else {
        shift_heightmaps(level, 64);
        for key in [
            "Lights",
            "LiquidsToBeTicked",
            "PostProcessing",
            "ToBeTicked",
        ] {
            if let Some(list) = level.get_list_unchecked_mut(key) {
                if list.len() != 24 {
                    list.splice(0..0, (0..4).map(|_| NbtValue::List(Vec::new().into())));
                    list.extend((0..4).map(|_| NbtValue::List(Vec::new().into())));
                }
            }
        }
        shift_upgrade(level, 4);
        pad_carving(level, 24, 4);
        // `V2832.updateChunkData`: an absent or `empty` status ends here; any other text, exactly.
        let status = level.get_java_string("Status").cloned();
        if let Some(status) = status.filter(|status| noise && status != "empty") {
            {
                let mut blending = NbtMap::new();
                blending.set_bool(
                    "old_noise",
                    status.as_str().is_some_and(|status| NOISE.contains(&status)),
                );
                level.set_map("blending_data", blending);
                if let Some(bottom) = sections
                    .iter()
                    .filter_map(ValueExt::as_compound_ref)
                    .find(|s| s.get_int("Y") == Some(0))
                    .and_then(|s| s.get_map("block_states"))
                {
                    let mut missing = [0i64; 4];
                    let mut has_bedrock = status == "noise";
                    for i in 0..256 {
                        let state = palette_state(bottom, i, 4);
                        let name = block_name(state);
                        has_bedrock |= name == "minecraft:bedrock";
                        if state.is_some() && name == "minecraft:air" {
                            missing[i / 64] |= 1i64 << (i % 64);
                        }
                    }
                    // Java allocates BitSet(256), so size() is 256 even if no
                    // bits are set; toLongArray() still trims trailing words.
                    let used = missing
                        .iter()
                        .rposition(|v| *v != 0)
                        .map_or(0, |i| (i + 1) * 64);
                    let cardinality = missing
                        .iter()
                        .map(|v| v.count_ones() as usize)
                        .sum::<usize>();
                    if has_bedrock && cardinality != 256 {
                        let mut retro = NbtMap::new();
                        retro.set_string(
                            "target_status",
                            if status == "full" {
                                "heightmaps".into()
                            } else {
                                status.clone()
                            },
                        );
                        retro.set_generic(
                            "missing_bedrock",
                            NbtValue::LongArray(missing[..used / 64].to_vec()),
                        );
                        level.set_map("below_zero_retrogen", retro);
                        level.set_string("Status", "empty");
                    }
                    level.set_bool("isLightOn", false);
                }
            }
        }
    }
    level.set_list("Sections", sections);
}
fn reverse_height(root: &mut NbtMap) {
    let overworld = root
        .get_map("__context")
        .and_then(|c| c.get_java_string("dimension").and_then(nbt::JavaString::as_str))
        == Some("minecraft:overworld");
    let Some(level) = root.get_map_mut("Level") else {
        return;
    };
    let mut biomes = vec![1i32; 1024];
    let mut unknown_biomes = HashSet::new();
    let mut outside = false;
    if let Some(sections) = level.get_list_unchecked_mut("Sections") {
        sections.retain_mut(|value| {
            let Some(section) = value.as_compound_mut() else { return true; };
            let y = section.get_int("Y").unwrap_or(0);
            if !(0..16).contains(&y) {
                outside |= section.get_map("block_states").and_then(|p| p.get_list_unchecked("palette")).is_some_and(|p| p.iter().filter_map(ValueExt::as_compound_ref).any(|s| block_name(Some(s)) != "minecraft:air"));
                return false;
            }
            if let Some(NbtValue::Compound(container)) = section.take("biomes") {
                if let Some(palette) = container.get_list_unchecked("palette") {
                    let values = if palette.len() <= 1 { vec![0; 64] } else { unpack_padded(longs(&container, "data").unwrap_or(&[]), 64, packed_bits(palette.len(), 0)) };
                    for (i, value) in values.into_iter().enumerate() {
                        let id = match palette.get(value as usize).and_then(ValueExt::as_java_string) {
                            None => 1,
                            Some(name) => name.as_str().and_then(biome_id).unwrap_or_else(|| { unknown_biomes.insert(name.diagnostic()); 1 }),
                        };
                        biomes[y as usize * 64 + i] = id;
                    }
                }
            }
            if let Some(NbtValue::Compound(mut container)) = section.take("block_states") {
                let palette = container.take("palette");
                let singleton = palette.as_ref().and_then(ValueExt::as_list_ref).is_some_and(|p| p.len() == 1);
                if let Some(palette) = palette { section.set_generic("Palette", palette); }
                let stored_data = container.take("data");
                let data = if singleton { NbtValue::LongArray(vec![0; 256]) } else { stored_data.unwrap_or(NbtValue::LongArray(vec![0; 256])) };
                section.set_generic("BlockStates", data);
                if !container.is_empty() { unsupported(2832, "section block-state container contains fields not supported by the legacy palette layout"); }
            }
            true
        });
    }
    if outside {
        unsupported(
            2832,
            "blocks outside Y=0..255 cannot be exported before the 1.18 height expansion",
        );
    }
    for biome in unknown_biomes {
        unsupported(
            2832,
            format!("biome {biome} has no pre-1.18 numeric ID; using plains"),
        );
    }
    level.set_generic("Biomes", NbtValue::IntArray(biomes));
    if overworld {
        shift_heightmaps(level, -64);
        shift_upgrade(level, -4);
        for key in [
            "Lights",
            "LiquidsToBeTicked",
            "PostProcessing",
            "ToBeTicked",
        ] {
            if let Some(list) = level.get_list_unchecked_mut(key) {
                if list.len() == 24 {
                    if list[..4]
                        .iter()
                        .chain(list[20..].iter())
                        .any(|v| v.as_list_ref().is_some_and(|l| !l.is_empty()))
                    {
                        unsupported(
                            2832,
                            format!("{key} outside the old world height was removed"),
                        );
                    }
                    list.truncate(20);
                    list.drain(..4);
                }
            }
        }
    }
    if let Some(masks) = level.get_map_mut("CarvingMasks") {
        for (_, value) in masks.iter_mut() {
            if let NbtValue::LongArray(words) = value {
                let offset = if overworld { 256 } else { 0 };
                let mut bytes: Vec<i8> = words
                    .iter()
                    .skip(offset)
                    .take(1024)
                    .flat_map(|v| v.to_le_bytes().map(|b| b as i8))
                    .collect();
                while bytes.last() == Some(&0) {
                    bytes.pop();
                }
                *value = NbtValue::ByteArray(bytes);
            }
        }
    }
    if let Some(NbtValue::Compound(retro)) = level.take("below_zero_retrogen") {
        if level.get_java_string("Status").and_then(nbt::JavaString::as_str) == Some("empty") {
            if let Some(status) = retro.get_java_string("target_status") {
                level.set_string("Status", status);
            }
        }
    }
    level.take("blending_data");
}
fn migrate_ticks(root: &mut NbtMap) {
    let Some(level) = root.get_map_mut("Level") else {
        return;
    };
    if level.has_key("LiquidTicks") {
        level.rename_key("LiquidTicks", "fluid_ticks");
    }
    // `V2841`: `getList("Sections", MAP)` feeds both the minimum section and the palettes.
    let min_section = level
        .get_list_of("Sections", ObjectType::Map)
        .unwrap_or(&[])
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .filter(|s| s.has_key("biomes"))
        .filter_map(|s| s.get_int("Y"))
        .fold(0, i32::min);
    level.set_byte("yPos", min_section as i8);
    if level.has_key("fluid_ticks") || level.has_key("TileTicks") {
        return;
    }
    let sections = match level.take("Sections") {
        Some(NbtValue::List(v)) => v,
        _ => Vec::new().into(),
    };
    let section_blocks: HashMap<_, _> = sections
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .filter_map(|s| Some((s.get_int("Y")?, s.get_map("block_states")?)))
        .collect();
    let x = level.get_int("xPos").unwrap_or(0);
    let z = level.get_int("zPos").unwrap_or(0);
    for (old, new, blocks) in [
        ("LiquidsToBeTicked", "fluid_ticks", false),
        ("ToBeTicked", "TileTicks", true),
    ] {
        // `getList(old, LIST)`; each tick is `getShort(i) & 0xFFFF`.
        let ticks = level.take(old);
        let mut out = Vec::new();
        if let Some(ticks) = ticks.as_ref().and_then(|ticks| ticks.as_list_of(ObjectType::List)) {
            for (section_index, entry) in ticks.iter().enumerate() {
                let y = section_index as i32 + min_section;
                if let Some(entries) = entry.as_list_ref() {
                    for entry in entries {
                        let Some(index) = entry.as_short().map(|v| (v as u16) as usize) else {
                            continue;
                        };
                        // Proto tick lists pack X,Y,Z; section palettes pack X,Z,Y.
                        // Reading the packed tick directly as a palette index both
                        // relocates the tick and picks a different block's identity.
                        let local_x = index & 15;
                        let local_y = (index >> 4) & 15;
                        let local_z = (index >> 8) & 15;
                        let block_index = local_x | (local_z << 4) | (local_y << 8);
                        let state = section_blocks
                            .get(&y)
                            .and_then(|p| palette_state(p, block_index, 4));
                        let mut tick = NbtMap::new();
                        tick.set_string(
                            "i",
                            if blocks {
                                block_name(state)
                            } else {
                                liquid_name(state).into()
                            },
                        );
                        tick.set_i32("x", x.wrapping_mul(16).wrapping_add(local_x as i32));
                        tick.set_i32("y", y.wrapping_mul(16).wrapping_add(local_y as i32));
                        tick.set_i32("z", z.wrapping_mul(16).wrapping_add(local_z as i32));
                        tick.set_i32("t", 0);
                        tick.set_i32("p", 0);
                        out.push(NbtValue::Compound(tick));
                    }
                }
            }
        }
        level.set_list(new, out);
    }
    level.set_generic("Sections", NbtValue::List(sections));
}
fn rename_root(root: &mut NbtMap, reverse: bool) {
    let renames = [
        ("TileEntities", "block_entities"),
        ("TileTicks", "block_ticks"),
        ("Entities", "entities"),
        ("Sections", "sections"),
        ("Structures", "structures"),
    ];
    if reverse {
        for (old, new) in renames {
            root.rename_key(new, old);
        }
        if let Some(structures) = root.get_map_mut("Structures") {
            structures.rename_key("starts", "Starts");
        }
        let mut level = std::mem::take(root);
        for key in ["DataVersion", "__context"] {
            if let Some(value) = level.take(key) {
                root.set_generic(key, value);
            }
        }
        root.set_map("Level", level);
    } else {
        let Some(NbtValue::Compound(mut level)) = root.take("Level") else {
            return;
        };
        for (key, value) in std::mem::take(root) {
            if !level.has_key(&key) {
                level.set_generic(key, value);
            }
        }
        for (old, new) in renames {
            level.rename_key(old, new);
        }
        if let Some(structures) = level.get_map_mut("structures") {
            structures.rename_key("Starts", "starts");
        }
        *root = level;
    }
}
/// The CHUNK structure walkers: `V2832` walks under `Level` with legacy keys, `V2842` at the root with
/// modern keys, and `V2843` adds `UpgradeData.neighbor_block_ticks`. V2832 and V2842 read their tick and
/// section lists with `getList(.., MAP)`; V2843 uses `WalkerUtils.convertListPath` and `getListUnchecked`.
/// 26.4's schemas walk as V2843 does: `V5116` adds each section's `noise_biomes` palette, and `V5123` the
/// FLUID_NAME of `fluid_ticks` and `UpgradeData.neighbor_fluid_ticks`. (The game's V5116 schema leaves
/// `UpgradeData` untyped until V5123 retypes it; no block is renamed between, so the port keeps walking it.)
#[derive(Clone, Copy, PartialEq)]
enum ChunkWalker {
    V2832,
    V2842,
    V2843,
    V5116,
    V5123,
}
impl ChunkWalker {
    /// V2843 and the schemas after it.
    fn since_2843(self) -> bool {
        matches!(self, Self::V2843 | Self::V5116 | Self::V5123)
    }
}

/// A tick or section list as the walker `of` reads it: typed MAP admission, or unchecked.
fn walked_list<'a>(of: ChunkWalker, data: &'a mut NbtMap, key: &str) -> Option<&'a mut Vec<NbtValue>> {
    if of.since_2843() {
        data.get_list_unchecked_mut(key)
    } else {
        data.get_list_of_mut(key, ObjectType::Map)
    }
}

/// `V2832`/`V2842`/`V2843`/`V5116`/`V5123` CHUNK structure walkers.
fn walk_chunk(reg: &Registry, root: &mut NbtMap, from: EncodedVersion, to: EncodedVersion, of: ChunkWalker) {
    let legacy = of == ChunkWalker::V2832;
    let data = if legacy {
        match root.get_map_mut("Level") {
            Some(level) => level,
            None => return,
        }
    } else {
        root
    };
    convert_list(
        reg,
        &reg.entity,
        data,
        if legacy { "Entities" } else { "entities" },
        from,
        to,
    );
    convert_list(
        reg,
        &reg.tile_entity,
        data,
        if legacy {
            "TileEntities"
        } else {
            "block_entities"
        },
        from,
        to,
    );
    if let Some(ticks) = walked_list(of, data, if legacy { "TileTicks" } else { "block_ticks" }) {
        for tick in ticks.iter_mut().filter_map(ValueExt::as_compound_mut) {
            convert_value(&reg.block_name, tick, "i", from, to);
        }
    }
    if of.since_2843() {
        if let Some(ticks) = data
            .get_map_mut("UpgradeData")
            .and_then(|u| u.get_list_unchecked_mut("neighbor_block_ticks"))
        {
            for tick in ticks.iter_mut().filter_map(ValueExt::as_compound_mut) {
                convert_value(&reg.block_name, tick, "i", from, to);
            }
        }
    }
    if of == ChunkWalker::V5123 {
        if let Some(ticks) = data.get_list_unchecked_mut("fluid_ticks") {
            for tick in ticks.iter_mut().filter_map(ValueExt::as_compound_mut) {
                convert_value(&reg.fluid_name, tick, "i", from, to);
            }
        }
        if let Some(ticks) = data
            .get_map_mut("UpgradeData")
            .and_then(|u| u.get_list_unchecked_mut("neighbor_fluid_ticks"))
        {
            for tick in ticks.iter_mut().filter_map(ValueExt::as_compound_mut) {
                convert_value(&reg.fluid_name, tick, "i", from, to);
            }
        }
    }
    if let Some(sections) = walked_list(of, data, if legacy { "Sections" } else { "sections" }) {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            if let Some(biomes) = section.get_map_mut("biomes") {
                convert_value_list(&reg.biome, biomes, "palette", from, to);
            }
            if matches!(of, ChunkWalker::V5116 | ChunkWalker::V5123) {
                if let Some(biomes) = section.get_map_mut("noise_biomes") {
                    convert_value_list(&reg.biome, biomes, "palette", from, to);
                }
            }
            if let Some(blocks) = section.get_map_mut("block_states") {
                convert_list(reg, &reg.block_state, blocks, "palette", from, to);
            }
        }
    }
    if let Some(starts) = data
        .get_map_mut(if legacy { "Structures" } else { "structures" })
        .and_then(|s| s.get_map_mut(if legacy { "Starts" } else { "starts" }))
    {
        for (_, value) in starts.iter_mut() {
            if let Some(start) = value.as_compound_mut() {
                reg.structure_feature.convert(reg, start, from, to);
            }
        }
    }
}
fn neighbor_ticks(root: &mut NbtMap) {
    let x = root.get_int("xPos").unwrap_or(0);
    let z = root.get_int("zPos").unwrap_or(0);
    for (path, dest) in [
        ("block_ticks", "neighbor_block_ticks"),
        ("fluid_ticks", "neighbor_fluid_ticks"),
    ] {
        // `V2843.moveOutOfBoundTicks` reads `getList(.., MAP)`: a list holding anything but compounds moves nothing.
        let ticks: Vec<_> = root
            .get_list_of(path, ObjectType::Map)
            .unwrap_or(&[])
            .iter()
            .filter(|v| {
                v.as_compound_ref().is_some_and(|tick| {
                    let dx = (x as i64 - (tick.get_int("x").unwrap_or(0) >> 4) as i64).abs();
                    let dz = (z as i64 - (tick.get_int("z").unwrap_or(0) >> 4) as i64).abs();
                    dx.max(dz) == 1
                })
            })
            .cloned()
            .collect();
        if !ticks.is_empty() {
            if root.get_map("UpgradeData").is_none() {
                root.set_map("UpgradeData", NbtMap::new());
            }
            root.get_map_mut("UpgradeData")
                .unwrap()
                .set_list(dest, ticks);
        }
    }
}
/// `V2970.countBiomes`'s `Object2IntOpenHashMap<String>`: the keys in the table's slot order and their counts.
struct BiomeTally {
    keys: OpenHashKeys,
    counts: HashMap<JavaString, i32>,
}

impl BiomeTally {
    fn new() -> BiomeTally {
        BiomeTally { keys: OpenHashKeys::with_defaults(), counts: HashMap::new() }
    }

    /// `addTo(key, n)`.
    fn add_to(&mut self, key: &JavaString, n: i32) {
        self.keys.add(key);
        let count = self.counts.entry(key.clone()).or_insert(0);
        *count = count.wrapping_add(n);
    }

    /// `object2IntEntrySet().fastIterator()`: the entries in the table's iteration order.
    fn entries(&self) -> impl Iterator<Item = (JavaString, i32)> + '_ {
        self.keys.iteration_order().into_iter().map(|key| {
            let count = self.counts[&key];
            (key, count)
        })
    }
}

/// `V2970.countBiomes`: every biome name of every `getList("sections", MAP)` section's `biomes.palette`
/// (`getList(.., STRING)`), or `None` when the chunk has no compound section list.
fn count_biomes(root: &NbtMap) -> Option<BiomeTally> {
    let sections = root.get_list_of("sections", ObjectType::Map)?;
    let mut tally = BiomeTally::new();
    for section in sections.iter().filter_map(ValueExt::as_compound_ref) {
        let Some(palette) = section.get_map("biomes").and_then(|b| b.get_list_of("palette", ObjectType::String)) else {
            continue;
        };
        for name in palette.iter().filter_map(ValueExt::as_java_string) {
            tally.add_to(name, 1);
        }
    }
    Some(tally)
}

/// `V2970.getStructureConverted`: `id.toLowerCase(Locale.ROOT)` picks the remap. With biome rules and a tally, the
/// biomes' counts are summed per structure in a second `Object2IntOpenHashMap` filled in the tally's iteration
/// order, and the first structure in that map's iteration order with the strictly greatest count wins, else the
/// default. Both tables' slot orders decide a tie, as in the game.
fn structure_converted(id: &JavaString, tally: Option<&BiomeTally>) -> Option<&'static str> {
    let lower = java_to_lower_case_root(id);
    let (_, default, rules) = tables::STRUCTURES.iter().find(|(key, _, _)| lower == *key)?;
    let Some(tally) = tally.filter(|_| !rules.is_empty()) else {
        return Some(*default);
    };
    let mut remap = BiomeTally::new();
    let mut names: HashMap<JavaString, &'static str> = HashMap::new();
    for (biome, count) in tally.entries() {
        let Some((structure, _)) = rules.iter().find(|(_, biomes)| biomes.iter().any(|b| biome == *b)) else {
            continue;
        };
        let key = JavaString::from(*structure);
        names.insert(key.clone(), *structure);
        remap.add_to(&key, count);
    }
    let mut converted = *default;
    let mut max = 0;
    for (structure, count) in remap.entries() {
        if count > max {
            max = count;
            converted = names[&structure];
        }
    }
    Some(converted)
}

/// `V2970`'s CHUNK converter: `structures.starts` and `structures.References` renamed to the 1.18.2 structure ids.
/// A start that is not a compound, or a reference that is not a long array, throws in the reference
/// (`getMap(key).getString`, `getLongs(key).length`), so the chunk is refused.
fn structure_forward(root: &mut NbtMap) {
    if root.get_map("structures").is_none_or(|structures| structures.is_empty()) {
        return;
    }
    let tally = count_biomes(root);
    let Some(structures) = root.get_map_mut("structures") else {
        return;
    };
    for path in ["starts", "References"] {
        // `getMap(path)`: anything but a compound is left where it is.
        if structures.get_map(path).is_none() {
            continue;
        }
        let Some(NbtValue::Compound(entries)) = structures.take(path) else {
            continue;
        };
        let mut new_entries = NbtMap::new();
        for (key, mut value) in entries {
            if path == "starts" {
                let Some(start) = value.as_compound_mut() else {
                    return report_java_throw(2970, JavaException::NullPointer, format!("structure start {} is not a compound", key.diagnostic()));
                };
                // `"INVALID".equals(getString("id", "INVALID"))`: present text other than INVALID is kept.
                if start.get_java_string("id").is_none_or(|id| id == "INVALID") {
                    continue;
                }
                let Some(id) = structure_converted(&key, tally.as_ref()) else {
                    continue;
                };
                start.set_string("id", id);
                new_entries.set_generic(id, value);
            } else {
                let NbtValue::LongArray(references) = &value else {
                    return report_java_throw(2970, JavaException::NullPointer, format!("structure reference {} is not a long array", key.diagnostic()));
                };
                if references.is_empty() {
                    continue;
                }
                let Some(id) = structure_converted(&key, tally.as_ref()) else {
                    continue;
                };
                new_entries.set_generic(id, value);
            }
        }
        structures.set_map(path, new_entries);
    }
}
fn legacy_structure_id(lower: &str) -> &str {
    match lower {
        "mineshaft" => "Mineshaft",
        "village" => "Village",
        "endcity" => "EndCity",
        "mansion" => "Mansion",
        "igloo" => "Igloo",
        "ocean_ruin" => "Ocean_Ruin",
        "shipwreck" => "Shipwreck",
        "fortress" => "Fortress",
        "stronghold" => "Stronghold",
        "monument" => "Monument",
        "pillager_outpost" => "Pillager_Outpost",
        "desert_pyramid" => "Desert_Pyramid",
        "jungle_pyramid" => "Jungle_Pyramid",
        "swamp_hut" => "Swamp_Hut",
        "buried_treasure" => "Buried_Treasure",
        "ruined_portal" => "Ruined_Portal",
        "nether_fossil" => "Nether_Fossil",
        "bastion_remnant" => "Bastion_Remnant",
        _ => lower,
    }
}
fn structure_reverse(root: &mut NbtMap) {
    let Some(structures) = root.get_map_mut("structures") else {
        return;
    };
    for path in ["starts", "References"] {
        let Some(NbtValue::Compound(entries)) = structures.take(path) else {
            continue;
        };
        let mut old_entries = NbtMap::new();
        for (key, mut value) in entries {
            let target = key.as_str().and_then(|name| {
                tables::STRUCTURES.iter().find(|(_, default, rules)| {
                    *default == name || rules.iter().any(|(v, _)| *v == name)
                })
            });
            let Some((old, _, _)) = target else {
                unsupported(
                    2970,
                    format!("structure {key:?} has no pre-1.19 feature identity"),
                );
                continue;
            };
            // V1920 explicitly namespaced the village identity. The other
            // legacy feature IDs remain the schema's canonical CamelCase
            // strings (V1492, for example, matches EndCity/Mansion exactly).
            let identity = if *old == "village" {
                "minecraft:village"
            } else {
                legacy_structure_id(old)
            };
            let old = legacy_structure_id(old);
            if path == "starts" {
                if let Some(start) = value.as_compound_mut() {
                    start.set_string("id", identity);
                }
            }
            if path == "References" {
                if let (Some(NbtValue::LongArray(existing)), NbtValue::LongArray(additions)) =
                    (old_entries.get_mut(old), &mut value)
                {
                    let mut seen: HashSet<_> = existing.iter().copied().collect();
                    existing.extend(
                        std::mem::take(additions)
                            .into_iter()
                            .filter(|position| seen.insert(*position)),
                    );
                    continue;
                }
            }
            if old_entries.has_key(old) {
                unsupported(
                    2970,
                    format!("multiple structure variants collapse to legacy {old}"),
                );
            }
            old_entries.set_generic(old, value);
        }
        structures.set_map(path, old_entries);
    }
}
/// `V3451.removeLight` (`flag`) and V3077's unlit-chunk branch: each `getList("sections", MAP)` section loses its
/// light arrays.
fn remove_light(root: &mut NbtMap, flag: bool) {
    if flag {
        root.take("isLightOn");
    }
    if let Some(sections) = root.get_list_of_mut("sections", ObjectType::Map) {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            section.take("BlockLight");
            section.take("SkyLight");
        }
    }
}
/// `ConverterAddBlendingData.STATUSES_TO_SKIP_BLENDING` over `NamespaceUtil.correctNamespace(status)`.
fn early_status(status: &JavaString) -> bool {
    status.as_str().is_some_and(|status| {
        matches!(
            correct_namespace(status).as_str(),
            "minecraft:empty"
                | "minecraft:structure_starts"
                | "minecraft:structure_references"
                | "minecraft:biomes"
        )
    })
}
fn blending(root: &mut NbtMap) {
    root.take("blending_data");
    if root
        .get_map("__context")
        .and_then(|c| c.get_java_string("dimension").and_then(nbt::JavaString::as_str))
        != Some("minecraft:overworld")
    {
        return;
    }
    // `get("Status").result()` is any present tag; one that is not a string reads as `empty` (`asString("empty")`).
    let Some(present) = root.get("Status") else {
        return;
    };
    let empty = JavaString::from("empty");
    let status = present.as_java_string().unwrap_or(&empty);
    let (min, max) = if !early_status(status) {
        (-4, 20)
    } else if root
        .get_map("below_zero_retrogen")
        .is_some_and(|r| r.get_java_string("target_status").is_some_and(|t| !early_status(t)))
    {
        (0, 16)
    } else {
        return;
    };
    let mut data = NbtMap::new();
    data.set_i32("min_section", min);
    data.set_i32("max_section", max);
    root.set_map("blending_data", data);
}
fn rename_status(root: &mut NbtMap, reverse: bool) {
    /// `ConverterRenameStatus`: `NamespaceUtil.enforceForPath`, then the rename table. Text that is not a
    /// valid identifier (including non-scalar text) is neither namespaced nor renamed.
    fn rename(map: &mut NbtMap, key: &str, reverse: bool) {
        let Some(status) = map.get_java_string(key).and_then(JavaString::as_str) else {
            return;
        };
        let namespaced = correct_namespace(status);
        let new = match (namespaced.as_str(), reverse) {
            ("minecraft:liquid_carvers", false) => "minecraft:carvers",
            ("minecraft:heightmaps", false) => "minecraft:spawn",
            ("minecraft:carvers", true) => "minecraft:carvers",
            ("minecraft:spawn", true) => "minecraft:spawn",
            _ => &namespaced,
        };
        // Old carvers/spawn remain valid; no speculative remapping to one of
        // the two merged stages is necessary to load a downgraded full chunk.
        map.set_string(key, new);
    }
    rename(root, "Status", reverse);
    if let Some(retro) = root.get_map_mut("below_zero_retrogen") {
        rename(retro, "target_status", reverse);
    }
}

/// `BlendingDataNoValueHeightFix` (V5009): every `blending_data.heights` entry becomes a float; the old "no value"
/// sentinel `Double.MAX_VALUE` (and any entry that is not a number, read as it) becomes `Float.MAX_VALUE`. A
/// `heights` the list codec cannot stream becomes an empty list. The inverse widens each float back to the
/// double the older schema stores, the float sentinel back to the double one; that loses nothing.
fn blending_heights(root: &mut NbtMap, reverse: bool) {
    let Some(heights) = root.get_map_mut("blending_data").and_then(|data| data.get_mut("heights")) else {
        return;
    };
    let numbers: Vec<Option<f64>> = match heights {
        NbtValue::List(items) => items.iter().map(crate::codec::double).collect(),
        NbtValue::ByteArray(items) => items.iter().map(|&v| Some(f64::from(v))).collect(),
        NbtValue::IntArray(items) => items.iter().map(|&v| Some(f64::from(v))).collect(),
        NbtValue::LongArray(items) => items.iter().map(|&v| Some(v as f64)).collect(),
        _ => Vec::new(),
    };
    let fixed: Vec<NbtValue> = numbers
        .into_iter()
        .map(|height| {
            if reverse {
                // Only the older double sentinel means "no value"; a float that is not the float sentinel widens exactly.
                let height = height.unwrap_or(f64::from(f32::MAX));
                NbtValue::Double(if height == f64::from(f32::MAX) { f64::MAX } else { height })
            } else {
                let height = height.unwrap_or(f64::MAX);
                NbtValue::Float(if height == f64::MAX { f32::MAX } else { height as f32 })
            }
        })
        .collect();
    *heights = NbtValue::list(fixed);
}

/// The statuses `MergeTerrainChunkStatusFix` (V5013) retires: `noise` and `surface` were intermediate terrain
/// stages, whose partial terrain the merged stage cannot resume.
fn intermediate_terrain_status(status: &str) -> bool {
    matches!(status, "minecraft:noise" | "minecraft:surface")
}

/// V5013 `fixStatus`: the old final terrain stage `carvers` is `terrain`; an intermediate stage falls back to the
/// stage before terrain, `biomes`; every other status is kept (namespaced).
fn merged_terrain_status(status: &str) -> &str {
    match status {
        "minecraft:carvers" => "minecraft:terrain",
        status if intermediate_terrain_status(status) => "minecraft:biomes",
        status => status,
    }
}

/// `MergeTerrainChunkStatusFix` (V5013): `Status` (absent or not a string: `minecraft:empty`) and
/// `below_zero_retrogen.target_status` are namespaced and merged ([`merged_terrain_status`]). A chunk whose status
/// or retrogen target was intermediate loses its partial terrain: its `Heightmaps` and `blending_data`, and every
/// section's `block_states` — only the sections below zero (`Y < 0`) when just the chunk's own status was
/// intermediate and its retrogen target was not.
fn merge_terrain_status(root: &mut NbtMap) {
    let unwrap = |value: Option<&NbtValue>| {
        correct_namespace(value.and_then(ValueExt::as_java_string).and_then(JavaString::as_str).unwrap_or("minecraft:empty"))
    };
    let old_status = unwrap(root.get("Status"));
    root.set_string("Status", merged_terrain_status(&old_status));
    let old_target = match root.get_mut("below_zero_retrogen") {
        None => None,
        Some(retrogen) => {
            let old = unwrap(retrogen.as_compound_ref().and_then(|r| r.get("target_status")));
            if let Some(retrogen) = retrogen.as_compound_mut() {
                retrogen.set_string("target_status", merged_terrain_status(&old));
            }
            Some(old)
        }
    };
    let target_intermediate = old_target.as_deref().is_some_and(intermediate_terrain_status);
    if !intermediate_terrain_status(&old_status) && !target_intermediate {
        return;
    }
    let only_below_zero = old_target.is_some() && !target_intermediate;
    root.take("Heightmaps");
    root.take("blending_data");
    if let Some(sections) = root.get_list_unchecked_mut("sections") {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            // `get("Y").asByte(0)`: any number's `byteValue()`.
            let y = section.get("Y").and_then(crate::codec::number).map_or(0, |n| n.byte_value());
            if !(y >= 0 && only_below_zero) {
                section.take("block_states");
            }
        }
    }
}

/// The inverse of V5013's status merge: the merged `terrain` stage is the old final `carvers` stage. The removed
/// partial terrain of an intermediate chunk was already gone, and `biomes` is a status of both schemas.
fn split_terrain_status(root: &mut NbtMap) {
    fn split(map: &mut NbtMap, key: &str) {
        let Some(status) = map.get_java_string(key).and_then(JavaString::as_str) else {
            return;
        };
        if correct_namespace(status) == "minecraft:terrain" {
            map.set_string(key, "minecraft:carvers");
        }
    }
    split(root, "Status");
    if let Some(retrogen) = root.get_map_mut("below_zero_retrogen") {
        split(retrogen, "target_status");
    }
}

/// 26.4's chunk statuses in order (`MoveNoiseBiomesFix.ALL_STATUSES`): 26.3's `biomes` stage is `noise_biomes`, and
/// the new `biomes` stage fills the per-block biomes.
const STATUSES_26_4: [&str; 11] = [
    "minecraft:empty",
    "minecraft:structure_starts",
    "minecraft:structure_references",
    "minecraft:noise_biomes",
    "minecraft:biomes",
    "minecraft:terrain",
    "minecraft:features",
    "minecraft:initialize_light",
    "minecraft:light",
    "minecraft:spawn",
    "minecraft:full",
];

/// A status as 26.4's fixes read one (`ensureNamespaced(asString(default))`): a value that is not a string reads as
/// the default; a Java string with unpaired surrogates is present text no status table names.
fn status_26_4(value: Option<&NbtValue>, default: &str) -> String {
    match value.and_then(ValueExt::as_java_string) {
        Some(text) => text.as_str().map_or_else(|| "\u{fffd}".to_owned(), ensure_namespaced),
        None => ensure_namespaced(default),
    }
}

/// `MoveNoiseBiomesFix.STATUSES_WITHOUT_BIOMES`.
fn status_without_biomes(status: &str) -> bool {
    matches!(
        status,
        "minecraft:empty" | "minecraft:structure_starts" | "minecraft:structure_references" | "minecraft:noise_biomes"
    )
}

/// `MoveNoiseBiomesFix.collectStatusesToRerun`: the statuses after `status` through `target`, with the per-block
/// `biomes` stage among them when the chunk's biomes must be filled.
fn statuses_to_rerun(status: &str, target: &str, with_biomes: bool) -> Vec<NbtValue> {
    let mut rerun = Vec::new();
    let mut collect = false;
    for step in STATUSES_26_4 {
        if collect || (with_biomes && step == "minecraft:biomes") {
            rerun.push(NbtValue::String(step.into()));
        }
        if step == target {
            break;
        }
        if step == status {
            collect = true;
        }
    }
    rerun
}

/// `MoveNoiseBiomesFix` (V5116): each section's 4×4×4 `biomes` move to `noise_biomes` (the per-block `biomes` are
/// generated later); `Status` becomes `status` (its `biomes` stage now `noise_biomes`) and `below_zero_retrogen`
/// becomes `retrogen`. A chunk past the noise biomes goes back to `noise_biomes` with a retrogen that reruns the
/// per-block `biomes` up to its old status; an existing below-zero retrogen gains the statuses it reruns.
fn move_noise_biomes(root: &mut NbtMap) {
    if let Some(sections) = root.get_list_unchecked_mut("sections") {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            if let Some(biomes) = section.take("biomes") {
                section.set_generic("noise_biomes", biomes);
            }
        }
    }
    if let Some(status) = root.take("Status") {
        // `renameAndFixField` with `namespacedIdMatches(status, "minecraft:biomes")`; any other value is kept as stored.
        let noise = status
            .as_java_string()
            .and_then(JavaString::as_str)
            .is_some_and(|text| ensure_namespaced(text) == "minecraft:biomes");
        root.set_generic("status", if noise { NbtValue::String("minecraft:noise_biomes".into()) } else { status });
    }
    root.rename_key("below_zero_retrogen", "retrogen");
    let status = status_26_4(root.get("status"), "minecraft:empty");
    let fill_biomes = !status_without_biomes(&status);
    let target = root
        .get("retrogen")
        .map(|retrogen| status_26_4(retrogen.as_compound_ref().and_then(|r| r.get("target_status")), "minecraft:empty"));
    if let Some(target) = target {
        let rerun = statuses_to_rerun(&status, &target, fill_biomes);
        if fill_biomes {
            root.set_string("status", "minecraft:noise_biomes");
        }
        if let Some(retrogen) = root.get_map_mut("retrogen") {
            retrogen.set_list("statuses_to_rerun", rerun);
            retrogen.set_bool("has_below_zero_retrogen", true);
        }
    } else if fill_biomes {
        root.set_string("status", "minecraft:noise_biomes");
        let mut retrogen = NbtMap::new();
        retrogen.set_list("statuses_to_rerun", vec![NbtValue::String("minecraft:biomes".into())]);
        retrogen.set_string("target_status", status);
        root.set_map("retrogen", retrogen);
    }
}

/// A 26.4 status as 26.3 names it: 26.4's noise biomes are 26.3's `biomes` stage, and the per-block `biomes` stage
/// has no 26.3 counterpart (a 26.3 chunk derives block biomes from its noise biomes), so it is 26.3's `biomes` too.
fn status_26_3(status: &str) -> &str {
    match status {
        "minecraft:noise_biomes" | "minecraft:biomes" => "minecraft:biomes",
        other => other,
    }
}

/// The 4×4×4 biome cells of a 26.4 per-block biome container (`Strategy.createForBiomes`: 4096 entries, palette
/// indices of `ceil(log2(palette size))` bits in padded words) as a 26.3 section container. Each cell takes its most
/// common biome, the first to reach the count winning a tie; the flag tells whether every cell was uniform. `None`
/// for a container the game cannot read either.
fn quart_biomes(container: &NbtMap) -> Option<(NbtMap, bool)> {
    let palette = container.get_list_unchecked("palette")?;
    if palette.is_empty() {
        return None;
    }
    if palette.len() == 1 {
        return Some((wrapped(palette.to_vec(), None), true));
    }
    let bits = packed_bits(palette.len(), 0);
    let words = longs(container, "data")?;
    if words.len() != 4096usize.div_ceil(64 / bits) {
        return None;
    }
    let entries = unpack_padded(words, 4096, bits);
    if entries.iter().any(|&entry| entry as usize >= palette.len()) {
        return None;
    }
    let mut uniform = true;
    let mut cells = Vec::with_capacity(64);
    for qy in 0..4usize {
        for qz in 0..4usize {
            for qx in 0..4usize {
                let mut counts: Vec<(u32, usize)> = Vec::new();
                for dy in 0..4 {
                    for dz in 0..4 {
                        for dx in 0..4 {
                            let entry = entries[((qy * 4 + dy) << 8) | ((qz * 4 + dz) << 4) | (qx * 4 + dx)];
                            match counts.iter_mut().find(|(seen, _)| *seen == entry) {
                                Some((_, count)) => *count += 1,
                                None => counts.push((entry, 1)),
                            }
                        }
                    }
                }
                uniform &= counts.len() == 1;
                let mut best = counts[0];
                for &candidate in &counts[1..] {
                    if candidate.1 > best.1 {
                        best = candidate;
                    }
                }
                cells.push(best.0);
            }
        }
    }
    let mut used: Vec<u32> = Vec::new();
    let packed: Vec<u32> = cells
        .iter()
        .map(|&entry| match used.iter().position(|&seen| seen == entry) {
            Some(index) => index as u32,
            None => {
                used.push(entry);
                (used.len() - 1) as u32
            }
        })
        .collect();
    let bits = packed_bits(used.len(), 0);
    let names = used.iter().map(|&entry| palette[entry as usize].clone()).collect();
    Some((wrapped(names, (bits != 0).then(|| pack_padded(&packed, bits))), uniform))
}

/// The inverse of `MoveNoiseBiomesFix`. A section's `noise_biomes` are its 26.3 `biomes` (its per-block biomes,
/// derived from them, are dropped); a finished 26.4 chunk keeps only per-block biomes, which are sampled back to
/// 4×4×4 cells ([`quart_biomes`]). `status` and `retrogen` go back to 26.3's fields: a chunk the forward set back to
/// `noise_biomes` returns to the status it had (just before the first later status its retrogen reruns, or the
/// target when only the per-block biomes rerun), and a below-zero retrogen keeps its target and bedrock mask.
fn restore_noise_biomes(root: &mut NbtMap) {
    let mut mixed = false;
    let mut unreadable = false;
    if let Some(sections) = root.get_list_unchecked_mut("sections") {
        for section in sections.iter_mut().filter_map(ValueExt::as_compound_mut) {
            let per_block = section.take("biomes");
            if let Some(noise) = section.take("noise_biomes") {
                section.set_generic("biomes", noise);
                continue;
            }
            let Some(per_block) = per_block else {
                continue;
            };
            match per_block.as_compound_ref().and_then(quart_biomes) {
                Some((container, uniform)) => {
                    mixed |= !uniform;
                    section.set_map("biomes", container);
                }
                None => unreadable = true,
            }
        }
    }
    if mixed {
        report_loss(
            CHUNK_NOISE_BIOMES_VERSION,
            LossKind::FingerprintCollapse,
            Severity::Approximated,
            "biomes are stored per 4×4×4 cell before 26.4; each cell takes its most common per-block biome",
        );
    }
    if unreadable {
        unsupported(CHUNK_NOISE_BIOMES_VERSION, "a section's per-block biomes could not be read; the older game fills them with plains");
    }

    let status = root.take("status");
    let status_text = status_26_4(status.as_ref(), "minecraft:empty");
    let mut legacy = status.map(|value| {
        let merged = value
            .as_java_string()
            .and_then(JavaString::as_str)
            .is_some_and(|text| matches!(ensure_namespaced(text).as_str(), "minecraft:noise_biomes" | "minecraft:biomes"));
        if merged { NbtValue::String("minecraft:biomes".into()) } else { value }
    });
    match root.take("retrogen") {
        Some(NbtValue::Compound(mut retrogen)) => {
            let below_zero = retrogen.get_boolean("has_below_zero_retrogen").unwrap_or(false);
            retrogen.take("has_below_zero_retrogen");
            let rerun: Vec<String> = match retrogen.take("statuses_to_rerun") {
                Some(NbtValue::List(list)) => list
                    .iter()
                    .filter_map(|step| step.as_java_string().and_then(JavaString::as_str))
                    .map(ensure_namespaced)
                    .collect(),
                _ => Vec::new(),
            };
            let target = retrogen
                .get_java_string("target_status")
                .and_then(JavaString::as_str)
                .map(ensure_namespaced);
            let reran_biomes = rerun.iter().any(|step| step == "minecraft:biomes");
            let later = rerun.iter().find(|step| *step != "minecraft:biomes");
            if status_text == "minecraft:noise_biomes" && reran_biomes {
                let recovered = match later {
                    Some(next) => STATUSES_26_4
                        .iter()
                        .position(|step| *step == next.as_str())
                        .filter(|&index| index > 0)
                        .map(|index| STATUSES_26_4[index - 1].to_owned()),
                    None => target.clone(),
                };
                if let Some(recovered) = recovered {
                    legacy = Some(NbtValue::String(status_26_3(&recovered).into()));
                }
            }
            if below_zero {
                root.set_map("below_zero_retrogen", retrogen);
            } else if later.is_some() {
                report_loss(
                    CHUNK_NOISE_BIOMES_VERSION,
                    LossKind::UnsupportedInTarget,
                    Severity::Approximated,
                    "a 26.4 retrogeneration of later statuses has no older form; the chunk keeps its status",
                );
            }
        }
        // The forward renamed whatever `below_zero_retrogen` held.
        Some(other) => root.set_generic("below_zero_retrogen", other),
        None => {}
    }
    if let Some(status) = legacy {
        root.set_generic("Status", status);
    }
}

/// `BlendingDataFix` as 26.4 registers it (V5122, `DataFixers.BLENDING_VERSION`), after `MoveNoiseBiomesFix`: it reads
/// `status` and `retrogen`, also skips `noise_biomes`, and blends the old 0..256 height only for a below-zero
/// retrogen (`has_below_zero_retrogen`); any other finished retrogen target blends the full height.
fn blending_after_noise_biomes(root: &mut NbtMap) {
    root.take("blending_data");
    if root
        .get_map("__context")
        .and_then(|c| c.get_java_string("dimension").and_then(nbt::JavaString::as_str))
        != Some("minecraft:overworld")
    {
        return;
    }
    let Some(present) = root.get("status") else {
        return;
    };
    let skip = |status: &str| {
        matches!(
            status,
            "minecraft:empty"
                | "minecraft:structure_starts"
                | "minecraft:structure_references"
                | "minecraft:noise_biomes"
                | "minecraft:biomes"
        )
    };
    let (min, max) = if !skip(&status_26_4(Some(present), "empty")) {
        (-4, 20)
    } else {
        let Some(retrogen) = root.get("retrogen") else {
            return;
        };
        let retrogen = retrogen.as_compound_ref();
        if skip(&status_26_4(retrogen.and_then(|r| r.get("target_status")), "empty")) {
            return;
        }
        if retrogen.and_then(|r| r.get_boolean("has_below_zero_retrogen")).unwrap_or(false) {
            (0, 16)
        } else {
            (-4, 20)
        }
    };
    let mut data = NbtMap::new();
    data.set_i32("min_section", min);
    data.set_i32("max_section", max);
    root.set_map("blending_data", data);
}

/// The block state a modern chunk's sections hold at a block position: its `block_states` palette entry, in either
/// state schema's spelling.
fn section_state(root: &NbtMap, x: i32, y: i32, z: i32) -> Option<&NbtMap> {
    let section = root
        .get_list_unchecked("sections")?
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .find(|section| section.get_int("Y") == Some(y.div_euclid(16)))?;
    let index = (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize;
    palette_state(section.get_map("block_states")?, index, 4)
}

/// The inverse of V5123's flowing-fluid merge for the chunk's own fluid ticks. A `water` or `lava` tick is the older
/// still or flowing fluid of the block it ticks (`V2841.getLiquidId`, [`liquid_id`]), so the older game, which runs a
/// fluid tick only on its own fluid, still runs it. A tick scheduled into a neighbouring chunk cannot see its block
/// and keeps the still fluid.
fn split_flowing_fluid_ticks(root: &mut NbtMap) {
    let resolved: Vec<(usize, &'static str)> = root
        .get_list_unchecked("fluid_ticks")
        .map(|ticks| {
            ticks
                .iter()
                .enumerate()
                .filter_map(|(index, tick)| {
                    let tick = tick.as_compound_ref()?;
                    let flowing = match tick.get_java_string("i").and_then(JavaString::as_str)? {
                        "minecraft:water" => "minecraft:flowing_water",
                        "minecraft:lava" => "minecraft:flowing_lava",
                        _ => return None,
                    };
                    let state = section_state(root, tick.get_int("x")?, tick.get_int("y")?, tick.get_int("z")?)?;
                    let properties = state.get_map("properties").or_else(|| state.get_map("Properties"));
                    let property = |key: &str| properties.and_then(|p| p.get_java_string(key).and_then(JavaString::as_str));
                    let name = state
                        .get_java_string("id")
                        .or_else(|| state.get_java_string("Name"))
                        .and_then(JavaString::as_str);
                    (liquid_id(name, property("level"), property("waterlogged")) == flowing).then_some((index, flowing))
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(ticks) = root.get_list_unchecked_mut("fluid_ticks") {
        for (index, fluid) in resolved {
            if let Some(tick) = ticks.get_mut(index).and_then(ValueExt::as_compound_mut) {
                tick.set_string("i", fluid);
            }
        }
    }
    let stranded = root
        .get_map("UpgradeData")
        .and_then(|upgrade| upgrade.get_list_unchecked("neighbor_fluid_ticks"))
        .is_some_and(|ticks| {
            ticks.iter().filter_map(ValueExt::as_compound_ref).any(|tick| {
                matches!(tick.get_java_string("i").and_then(JavaString::as_str), Some("minecraft:water" | "minecraft:lava"))
            })
        });
    if stranded {
        report_loss(
            FLUID_NAME_VERSION,
            LossKind::FingerprintCollapse,
            Severity::Approximated,
            "fluid ticks scheduled into a neighbouring chunk keep the still fluid; on flowing fluid the older game drops them",
        );
    }
}

/// The heightmaps a finished chunk keeps (`ChunkStatus.FINAL_HEIGHTMAPS`), which 26.4.1's
/// `ClearLevelChunkHeightmapsFix` removes from every chunk saved before V5138. The world-generation maps
/// (`OCEAN_FLOOR_WG`, `WORLD_SURFACE_WG`) stay.
pub(crate) const FINAL_HEIGHTMAPS: [&str; 4] = ["WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES"];

/// `ClearLevelChunkHeightmapsFix` (26.4.1, V5138): drop the final heightmaps of any chunk, whatever its status, so
/// the game primes them again from the blocks on load (`SerializableChunkData.read` primes each map its status needs
/// and the save lacks). Its inverse is the identity: 26.4 primes a missing map the same way.
fn clear_final_heightmaps(root: &mut NbtMap) {
    if let Some(heightmaps) = root.get_map_mut("Heightmaps") {
        for key in FINAL_HEIGHTMAPS {
            heightmaps.take(key);
        }
    }
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    reg.chunk
        .add_structure_converter(2832, 0, Box::new(|data, _, _| forward_height(data)));
    reg.chunk
        .add_reverse_converter(2832, 0, Box::new(|data, _, _| reverse_height(data)));
    reg.chunk.add_structure_walker(
        2832,
        0,
        Arc::new(|reg, data, from, to| walk_chunk(reg, data, from, to, ChunkWalker::V2832)),
    );
    reg.chunk.add_structure_converter(
        CHUNK_FLUID_TICKS_VERSION,
        0,
        Box::new(|data, _, _| migrate_ticks(data)),
    );
    reg.chunk.add_reverse_converter(
        CHUNK_FLUID_TICKS_VERSION,
        0,
        Box::new(|data, _, _| {
            if let Some(level) = data.get_map_mut("Level") {
                level.rename_key("fluid_ticks", "LiquidTicks");
                level.take("yPos");
            }
        }),
    );
    reg.chunk
        .add_structure_converter(2842, 0, Box::new(|data, _, _| rename_root(data, false)));
    reg.chunk
        .add_reverse_converter(2842, 0, Box::new(|data, _, _| rename_root(data, true)));
    reg.chunk.add_structure_walker(
        2842,
        0,
        Arc::new(|reg, data, from, to| walk_chunk(reg, data, from, to, ChunkWalker::V2842)),
    );
    reg.chunk
        .add_structure_converter(2843, 0, Box::new(|data, _, _| neighbor_ticks(data)));
    reg.chunk.add_reverse_converter(
        2843,
        0,
        Box::new(|data, _, _| {
            if let Some(upgrade) = data.get_map_mut("UpgradeData") {
                upgrade.take("neighbor_block_ticks");
                upgrade.take("neighbor_fluid_ticks");
            }
        }),
    );
    reg.chunk.add_structure_walker(
        2843,
        0,
        Arc::new(|reg, data, from, to| walk_chunk(reg, data, from, to, ChunkWalker::V2843)),
    );
    reg.chunk
        .add_structure_converter(2970, 0, Box::new(|data, _, _| structure_forward(data)));
    reg.chunk
        .add_reverse_converter(2970, 0, Box::new(|data, _, _| structure_reverse(data)));
    reg.chunk.add_structure_converter(
        3077,
        0,
        Box::new(|data, _, _| {
            if !data.get_boolean("isLightOn").unwrap_or(false) {
                remove_light(data, false);
            }
        }),
    );
    // `BlendingDataFix` at each version a release registered it (`DataFixers.BLENDING_VERSION`), through 26.3's 4997.
    // 26.4 moved its one registration to V5122 (below, after `MoveNoiseBiomesFix`). A conversion ending before 5122
    // keeps the 26.3 game's result; one through 5122 re-derives the bounds there from the chunk's status and retrogen
    // alone, so it ends where the 26.4 game's single run does, whatever ran before.
    for version in [3088, 3441, 4185, 4295, 4882, 4997] {
        reg.chunk
            .add_structure_converter(version, 0, Box::new(|data, _, _| blending(data)));
        // These later registrations re-evaluate derived bounds without a schema
        // change; inverse conversion must retain the bounds for those versions.
        if version == 3088 {
            reg.chunk.add_reverse_converter(
                version,
                0,
                Box::new(|data, _, _| {
                    if let Some(NbtValue::Compound(bounds)) = data.take("blending_data") {
                        let min = bounds.get_int("min_section").unwrap_or(-4);
                        let max = bounds.get_int("max_section").unwrap_or(20);
                        if (min, max) != (-4, 20) && (min, max) != (0, 16) {
                            unsupported(
                                3088,
                                "custom blending section bounds cannot be represented by old_noise",
                            );
                        }
                        if min == -4 && max == 20 {
                            report_loss(3088, LossKind::FingerprintCollapse, Severity::Approximated,
                                "blending section bounds do not retain the historical old_noise flag; using the native 1.18 terrain default");
                        }
                        let mut old = NbtMap::new();
                        old.set_bool("old_noise", min == 0 && max == 16);
                        data.set_map("blending_data", old);
                    }
                }),
            );
        }
    }
    reg.chunk.add_structure_converter(
        3108,
        0,
        Box::new(|data, _, _| {
            if data
                .get_map("__context")
                .and_then(|c| c.get_java_string("dimension").and_then(nbt::JavaString::as_str))
                != Some("minecraft:overworld")
            {
                data.take("blending_data");
            }
        }),
    );
    reg.chunk
        .add_structure_converter(3450, 0, Box::new(|data, _, _| rename_status(data, false)));
    reg.chunk
        .add_reverse_converter(3450, 0, Box::new(|data, _, _| rename_status(data, true)));
    for version in [3451, 4537] {
        reg.chunk.add_structure_converter(
            version,
            0,
            Box::new(|data, _, _| remove_light(data, true)),
        );
    }
    reg.chunk.add_structure_converter(
        4885,
        0,
        Box::new(|data, _, _| {
            // `ConverterAbstractTileEntityRemove` (V4885): `getList("block_entities", MAP)`.
            if let Some(entities) = data.get_list_of_mut("block_entities", ObjectType::Map) {
                entities.retain(|value| {
                    value
                        .as_compound_ref()
                        .and_then(|entity| entity.get_java_string("id").and_then(nbt::JavaString::as_str))
                        != Some("minecraft:bed")
                });
            }
        }),
    );
    reg.chunk.add_structure_converter(5009, 0, Box::new(|data, _, _| blending_heights(data, false)));
    reg.chunk.add_reverse_converter(5009, 0, Box::new(|data, _, _| blending_heights(data, true)));
    reg.chunk.add_structure_converter(5013, 0, Box::new(|data, _, _| merge_terrain_status(data)));
    reg.chunk.add_reverse_converter(5013, 0, Box::new(|data, _, _| split_terrain_status(data)));
    // 26.4: DataFixers 5116 (`MoveNoiseBiomesFix`, schema V5116), 5122 (`BlendingDataFix`), 5123 (`WriteAndReadFix`
    // into schema V5123, which types fluid ticks; the `FluidRenameFix` itself is the FLUID_NAME rename in v5136).
    reg.chunk.add_structure_converter(CHUNK_NOISE_BIOMES_VERSION, 0, Box::new(|data, _, _| move_noise_biomes(data)));
    reg.chunk.add_reverse_converter(CHUNK_NOISE_BIOMES_VERSION, 0, Box::new(|data, _, _| restore_noise_biomes(data)));
    reg.chunk.add_structure_walker(
        CHUNK_NOISE_BIOMES_VERSION,
        0,
        Arc::new(|reg, data, from, to| walk_chunk(reg, data, from, to, ChunkWalker::V5116)),
    );
    reg.chunk.add_structure_converter(5122, 0, Box::new(|data, _, _| blending_after_noise_biomes(data)));
    reg.chunk.add_structure_walker(
        FLUID_NAME_VERSION,
        0,
        Arc::new(|reg, data, from, to| walk_chunk(reg, data, from, to, ChunkWalker::V5123)),
    );
    reg.chunk.add_reverse_converter(FLUID_NAME_VERSION, 0, Box::new(|data, _, _| split_flowing_fluid_ticks(data)));
    // 26.4.1: DataFixers 5138 (`ClearLevelChunkHeightmapsFix`). A repair of derived data: no reverse converter.
    reg.chunk.add_structure_converter(CLEARED_HEIGHTMAPS_VERSION, 0, Box::new(|data, _, _| clear_final_heightmaps(data)));
    reg.chunk.add_structure_converter(
        4057,
        0,
        Box::new(|data, _, _| {
            if let Some(NbtValue::Compound(mut masks)) = data.take("CarvingMasks") {
                if let Some(NbtValue::LongArray(air)) = masks.take("AIR") {
                    data.set_generic("carving_mask", NbtValue::LongArray(air));
                }
            }
        }),
    );
    reg.chunk.add_reverse_converter(
        4057,
        0,
        Box::new(|data, _, _| {
            if let Some(mask) = data.take("carving_mask") {
                let mut masks = NbtMap::new();
                masks.set_generic("AIR", mask);
                data.set_map("CarvingMasks", masks);
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::{convert_chunk, convert_chunk_reverse};

    /// `V2832.shiftUpgradeData` parses every `Indices` key with `Integer.parseInt`; a key that is not a decimal int
    /// throws, so the chunk is refused.
    #[test]
    fn v2832_a_non_numeric_upgrade_index_refuses_the_chunk() {
        use super::super::loss::{run_checked, ConversionError};
        let mut indices = NbtMap::new();
        indices.set_generic("3", NbtValue::IntArray(vec![1]));
        indices.set_generic("top", NbtValue::IntArray(vec![2]));
        let mut upgrade = NbtMap::new();
        upgrade.set_map("Indices", indices);
        let mut level = NbtMap::new();
        level.set_map("UpgradeData", upgrade);
        let refused = run_checked(|| shift_upgrade(&mut level, 4));
        assert!(matches!(
            refused,
            Err(ConversionError::JavaThrows { version: 2832, exception: JavaException::NumberFormat, .. })
        ));
    }

    fn old_chunk(dimension: &str, noise: bool) -> NbtMap {
        let mut root = NbtMap::new();
        let mut context = NbtMap::new();
        context.set_string("dimension", dimension);
        context.set_string(
            "generator",
            if noise {
                "minecraft:noise"
            } else {
                "minecraft:flat"
            },
        );
        root.set_map("__context", context);
        let mut level = NbtMap::new();
        level.set_i32("xPos", -2);
        level.set_i32("zPos", 3);
        level.set_string("Status", "full");
        level.set_generic("Biomes", NbtValue::IntArray(vec![1; 1024]));
        root.set_map("Level", level);
        root
    }
    fn legacy_section(y: i8, names: &[&str]) -> NbtValue {
        let mut section = NbtMap::new();
        section.set_byte("Y", y);
        section.set_list(
            "Palette",
            names
                .iter()
                .map(|name| {
                    let mut state = NbtMap::new();
                    state.set_string("Name", *name);
                    NbtValue::Compound(state)
                })
                .collect::<Vec<_>>(),
        );
        section.set_generic(
            "BlockStates",
            NbtValue::LongArray(vec![
                0;
                4096usize.div_ceil(64 / packed_bits(names.len(), 4))
            ]),
        );
        NbtValue::Compound(section)
    }
    #[test]
    fn height_expands_only_overworld_and_clones_biome_sections() {
        for (dimension, count, min) in [
            ("minecraft:overworld", 24, -4),
            ("minecraft:the_nether", 16, 0),
        ] {
            let mut root = old_chunk(dimension, false);
            forward_height(&mut root);
            let level = root.get_map_mut("Level").unwrap();
            let sections = level.get_list_unchecked_mut("Sections").unwrap();
            assert_eq!(sections.len(), count);
            assert_eq!(
                sections[0].as_compound_ref().unwrap().get_int("Y"),
                Some(min)
            );
            let biomes = sections[0]
                .as_compound_mut()
                .unwrap()
                .get_map_mut("biomes")
                .unwrap();
            biomes.set_string("only_here", "changed");
            assert!(
                !sections[1]
                    .as_compound_ref()
                    .unwrap()
                    .get_map("biomes")
                    .unwrap()
                    .has_key("only_here")
            );
            assert!(!level.has_key("Biomes"));
        }
    }
    #[test]
    fn height_transition_preserves_vertical_biome_samples() {
        let mut root = old_chunk("minecraft:overworld", false);
        let mut values = vec![1; 1024];
        values[0] = 2;
        values[1008] = 4;
        root.get_map_mut("Level")
            .unwrap()
            .set_generic("Biomes", NbtValue::IntArray(values));
        forward_height(&mut root);
        let sections = root.get_map("Level").unwrap().get_list_unchecked("Sections").unwrap();
        for (index, expected) in [
            (0, "minecraft:desert"),
            (4, "minecraft:desert"),
            (20, "minecraft:forest"),
            (23, "minecraft:forest"),
        ] {
            let container = sections[index]
                .as_compound_ref()
                .unwrap()
                .get_map("biomes")
                .unwrap();
            assert_eq!(
                container.get_list_unchecked("palette").unwrap()[0].as_java_string().and_then(nbt::JavaString::as_str),
                Some(expected)
            );
        }
    }
    #[test]
    fn height_already_extended_does_not_shift_again() {
        let mut root = old_chunk("minecraft:overworld", false);
        let level = root.get_map_mut("Level").unwrap();
        level.set_generic("Biomes", NbtValue::IntArray(vec![1; 1536]));
        let mut heights = NbtMap::new();
        heights.set_generic("WORLD_SURFACE", NbtValue::LongArray(vec![70]));
        level.set_map("Heightmaps", heights);
        forward_height(&mut root);
        assert_eq!(
            longs(
                root.get_map("Level")
                    .unwrap()
                    .get_map("Heightmaps")
                    .unwrap(),
                "WORLD_SURFACE"
            )
            .unwrap(),
            &[70]
        );
    }
    #[test]
    fn lattice_repair_and_wrapping_preserve_nonstandard_lithium_bit_width() {
        let mut section = legacy_section(0, &["minecraft:air", "minecraft:stone"]);
        let section = section.as_compound_mut().unwrap();
        let mut values = vec![0; 4096];
        values[123] = 1;
        section.set_generic("BlockStates", NbtValue::LongArray(pack_padded(&values, 5)));
        repair_lithium(section);
        let restored = unpack_padded(longs(section, "BlockStates").unwrap(), 4096, 4);
        assert_eq!(restored, values);
    }
    #[test]
    fn bedrock_floor_generates_retrogen_even_when_missing_bitset_is_empty() {
        let mut root = old_chunk("minecraft:overworld", true);
        root.get_map_mut("Level")
            .unwrap()
            .set_list("Sections", vec![legacy_section(0, &["minecraft:bedrock"])]);
        forward_height(&mut root);
        let level = root.get_map("Level").unwrap();
        assert_eq!(level.get_java_string("Status").and_then(nbt::JavaString::as_str), Some("empty"));
        assert_eq!(
            level
                .get_map("below_zero_retrogen")
                .unwrap()
                .get_java_string("target_status").and_then(nbt::JavaString::as_str),
            Some("heightmaps")
        );
        assert_eq!(
            longs(
                level.get_map("below_zero_retrogen").unwrap(),
                "missing_bedrock"
            )
            .unwrap(),
            &[]
        );
    }
    #[test]
    fn legacy_tick_queues_use_section_container_and_string_fluid_properties() {
        let mut root = old_chunk("minecraft:overworld", false);
        let mut container = air();
        let mut water = NbtMap::new();
        water.set_string("Name", "minecraft:water");
        let mut props = NbtMap::new();
        props.set_string("level", "0");
        water.set_map("Properties", props);
        container.set_list("palette", vec![NbtValue::Compound(water)]);
        let mut section = NbtMap::new();
        section.set_byte("Y", -4);
        section.set_map("biomes", NbtMap::new());
        section.set_map("block_states", container);
        let level = root.get_map_mut("Level").unwrap();
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        level.set_list(
            "LiquidsToBeTicked",
            vec![NbtValue::List(vec![NbtValue::Short(0x321)].into())],
        );
        level.set_list(
            "ToBeTicked",
            vec![NbtValue::List(vec![NbtValue::Short(0x321)].into())],
        );
        migrate_ticks(&mut root);
        let level = root.get_map("Level").unwrap();
        let tick = level.get_list_unchecked("fluid_ticks").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(tick.get_java_string("i").and_then(nbt::JavaString::as_str), Some("minecraft:water"));
        assert_eq!(
            (tick.get_int("x"), tick.get_int("y"), tick.get_int("z")),
            (Some(-31), Some(-62), Some(51))
        );
        assert_eq!(
            level.get_list_unchecked("TileTicks").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("i").and_then(nbt::JavaString::as_str),
            Some("minecraft:water")
        );
    }
    #[test]
    fn proto_tick_coordinates_and_palette_indices_use_their_own_axis_order() {
        let mut root = old_chunk("minecraft:the_nether", false);
        let mut palette = vec![];
        for id in ["minecraft:air", "minecraft:water", "minecraft:lava"] {
            let mut state = NbtMap::new();
            state.set_string("Name", id);
            let mut props = NbtMap::new();
            props.set_string("level", "0");
            state.set_map("Properties", props);
            palette.push(NbtValue::Compound(state));
        }
        let mut entries = vec![0; 4096];
        entries[0x231] = 1; // block index for (x=1, y=2, z=3)
        entries[0x321] = 2; // the incorrect direct proto-position lookup
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_map("biomes", NbtMap::new());
        section.set_map(
            "block_states",
            wrapped(palette, Some(pack_padded(&entries, 4))),
        );
        let level = root.get_map_mut("Level").unwrap();
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        for key in ["ToBeTicked", "LiquidsToBeTicked"] {
            level.set_list(
                key,
                vec![NbtValue::List(vec![NbtValue::Short(0x321)].into())],
            );
        }
        convert_chunk(&mut root, 2840, 2841);
        let level = root.get_map("Level").unwrap();
        for key in ["TileTicks", "fluid_ticks"] {
            let tick = level.get_list_unchecked(key).unwrap()[0].as_compound_ref().unwrap();
            assert_eq!(tick.get_java_string("i").and_then(nbt::JavaString::as_str), Some("minecraft:water"));
            assert_eq!(
                (tick.get_int("x"), tick.get_int("y"), tick.get_int("z")),
                (Some(-31), Some(2), Some(51))
            );
        }
    }
    #[test]
    fn root_transition_round_trips_context_and_nested_children() {
        let mut root = old_chunk("minecraft:overworld", false);
        root.set_i32("DataVersion", 2841);
        let original = root.clone();
        rename_root(&mut root, false);
        assert!(!root.has_key("Level"));
        assert!(root.has_key("__context"));
        rename_root(&mut root, true);
        assert_eq!(root, original);
    }
    #[test]
    fn modern_walk_converts_embedded_items_and_neighbor_tick_names() {
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:pottery_shard_archer");
        item.set_byte("Count", 1);
        let mut chest = NbtMap::new();
        chest.set_string("id", "minecraft:chest");
        chest.set_list("Items", vec![NbtValue::Compound(item)]);
        let mut root = NbtMap::new();
        root.set_list("block_entities", vec![NbtValue::Compound(chest)]);
        convert_chunk(&mut root, 3437, 3438);
        let nested = root.get_list_unchecked("block_entities").unwrap()[0]
            .as_compound_ref()
            .unwrap()
            .get_list_unchecked("Items")
            .unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            nested.get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:archer_pottery_shard")
        );
    }
    #[test]
    fn downgrade_height_reports_only_genuine_outside_blocks() {
        let mut root = old_chunk("minecraft:overworld", false);
        forward_height(&mut root);
        rename_root(&mut root, false);
        let sections = root.get_list_unchecked_mut("sections").unwrap();
        let mut stone = NbtMap::new();
        stone.set_string("Name", "minecraft:stone");
        sections[0]
            .as_compound_mut()
            .unwrap()
            .get_map_mut("block_states")
            .unwrap()
            .set_list("palette", vec![NbtValue::Compound(stone)]);
        let report = convert_chunk_reverse(&mut root, 2842, 2831);
        assert!(report.summary().contains("outside Y=0..255"));
        assert_eq!(
            root.get_map("Level")
                .unwrap()
                .get_list_unchecked("Sections")
                .unwrap()
                .len(),
            16
        );
    }
    /// A chunk whose one section's biome palette is `biomes`, with a `Village` start and reference.
    fn village_chunk(biomes: &[&str]) -> NbtMap {
        let mut palette = NbtMap::new();
        palette.set_list("palette", biomes.iter().map(|b| NbtValue::String((*b).into())).collect::<Vec<_>>());
        let mut section = NbtMap::new();
        section.set_map("biomes", palette);
        let mut root = NbtMap::new();
        root.set_list("sections", vec![NbtValue::Compound(section)]);
        let mut start = NbtMap::new();
        start.set_string("id", "Village");
        let mut starts = NbtMap::new();
        starts.set_map("Village", start);
        let mut references = NbtMap::new();
        references.set_generic("Village", NbtValue::LongArray(vec![7]));
        let mut structures = NbtMap::new();
        structures.set_map("starts", starts);
        structures.set_map("References", references);
        root.set_map("structures", structures);
        root
    }

    fn converted_village(root: &NbtMap) -> (Vec<JavaString>, Vec<JavaString>) {
        let structures = root.get_map("structures").unwrap();
        (structures.get_map("starts").unwrap().keys(), structures.get_map("References").unwrap().keys())
    }

    /// V2970 breaks a tie between structures by the order of its `Object2IntOpenHashMap`s, not by the rule table:
    /// one desert and one taiga cell make `minecraft:village_taiga` (slot 24 of 32) win over
    /// `minecraft:village_desert` (slot 14), because the iterator walks the slots from the top down.
    #[test]
    fn a_biome_tie_is_broken_by_the_tally_tables_iteration_order() {
        let mut root = village_chunk(&["minecraft:desert", "minecraft:taiga"]);
        structure_forward(&mut root);
        let taiga = vec![JavaString::from("minecraft:village_taiga")];
        assert_eq!(converted_village(&root), (taiga.clone(), taiga));
        // Without a tie the larger count still wins, whatever its slot.
        let mut root = village_chunk(&["minecraft:desert", "minecraft:taiga", "minecraft:desert"]);
        structure_forward(&mut root);
        let desert = vec![JavaString::from("minecraft:village_desert")];
        assert_eq!(converted_village(&root), (desert.clone(), desert));
    }

    /// `starts.getMap(key).getString(..)` and `References.getLongs(key).length` throw for an entry of the wrong
    /// type, so the chunk is refused.
    #[test]
    fn a_structure_entry_of_the_wrong_type_refuses_the_chunk() {
        use super::super::loss::{run_checked, ConversionError};
        for path in ["starts", "References"] {
            let mut root = village_chunk(&["minecraft:plains"]);
            root.get_map_mut("structures").unwrap().get_map_mut(path).unwrap().set_i32("Village", 1);
            let refused = run_checked(|| structure_forward(&mut root));
            assert!(
                matches!(refused, Err(ConversionError::JavaThrows { version: 2970, exception: JavaException::NullPointer, .. })),
                "{path}: {refused:?}"
            );
        }
    }

    #[test]
    fn structures_choose_variant_using_palette_frequencies() {
        let mut root = NbtMap::new();
        let mut biomes = NbtMap::new();
        biomes.set_list("palette", vec![NbtValue::String("minecraft:desert".into())]);
        let mut section = NbtMap::new();
        section.set_map("biomes", biomes);
        root.set_list("sections", vec![NbtValue::Compound(section)]);
        let mut start = NbtMap::new();
        start.set_string("id", "Village");
        let mut starts = NbtMap::new();
        starts.set_map("Village", start);
        let mut structures = NbtMap::new();
        structures.set_map("starts", starts);
        root.set_map("structures", structures);
        structure_forward(&mut root);
        assert_eq!(
            root.get_map("structures")
                .unwrap()
                .get_map("starts")
                .unwrap()
                .get_map("minecraft:village_desert")
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:village_desert")
        );
        structure_reverse(&mut root);
        assert!(
            root.get_map("structures")
                .unwrap()
                .get_map("starts")
                .unwrap()
                .has_key("Village")
        );
    }
    #[test]
    fn blending_is_contextual_and_replaces_existing_bounds() {
        let mut root = NbtMap::new();
        root.set_string("Status", "full");
        let mut context = NbtMap::new();
        context.set_string("dimension", "minecraft:overworld");
        root.set_map("__context", context);
        blending(&mut root);
        assert_eq!(
            root.get_map("blending_data")
                .unwrap()
                .get_int("min_section"),
            Some(-4)
        );
        root.get_map_mut("__context")
            .unwrap()
            .set_string("dimension", "minecraft:the_end");
        blending(&mut root);
        assert!(!root.has_key("blending_data"));
    }
    /// Statuses are identifiers read through `NamespaceUtil.correctNamespace`: `:empty` is `minecraft:empty`,
    /// and present text that is not an identifier is a status like any other, never a missing one.
    #[test]
    fn statuses_use_the_shared_identifier_parser_and_keep_opaque_text() {
        let overworld = |status: JavaString| {
            let mut root = NbtMap::new();
            root.set_string("Status", status);
            let mut context = NbtMap::new();
            context.set_string("dimension", "minecraft:overworld");
            root.set_map("__context", context);
            root
        };
        let mut alias = overworld(":empty".into());
        blending(&mut alias);
        assert!(!alias.has_key("blending_data"));
        let opaque = JavaString::from_utf16(&[0xd800]);
        let mut root = overworld(opaque.clone());
        blending(&mut root);
        assert_eq!(
            root.get_map("blending_data").unwrap().get_int("min_section"),
            Some(-4)
        );
        rename_status(&mut root, false);
        assert_eq!(root.get_java_string("Status"), Some(&opaque));
        let mut alias = overworld(":liquid_carvers".into());
        rename_status(&mut alias, false);
        assert_eq!(
            alias.get_java_string("Status").and_then(JavaString::as_str),
            Some("minecraft:carvers")
        );
        let mut invalid = overworld("Noise".into());
        rename_status(&mut invalid, false);
        assert_eq!(
            invalid.get_java_string("Status").and_then(JavaString::as_str),
            Some("Noise")
        );
    }
    #[test]
    fn tick_neighbors_are_copied_not_removed() {
        let mut root = NbtMap::new();
        root.set_i32("xPos", 0);
        root.set_i32("zPos", 0);
        let mut tick = NbtMap::new();
        tick.set_i32("x", -1);
        tick.set_i32("z", 0);
        root.set_list("block_ticks", vec![NbtValue::Compound(tick)]);
        neighbor_ticks(&mut root);
        assert_eq!(root.get_list_unchecked("block_ticks").unwrap().len(), 1);
        assert_eq!(
            root.get_map("UpgradeData")
                .unwrap()
                .get_list_unchecked("neighbor_block_ticks")
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn bed_block_entity_removal_keeps_other_payloads() {
        let mut bed = NbtMap::new();
        bed.set_string("id", "minecraft:bed");
        let mut chest = NbtMap::new();
        chest.set_string("id", "minecraft:chest");
        let mut root = NbtMap::new();
        root.set_list(
            "block_entities",
            vec![
                NbtValue::Compound(bed.clone()),
                NbtValue::Compound(chest),
                NbtValue::Compound(bed),
            ],
        );
        convert_chunk(&mut root, 4884, 4885);
        let entities = root.get_list_unchecked("block_entities").unwrap();
        assert_eq!(entities.len(), 1);
        assert_eq!(
            entities[0].as_compound_ref().unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:chest")
        );
    }
    #[test]
    fn structure_inverse_reaches_old_camelcase_template_migrations() {
        let mut child = NbtMap::new();
        child.set_string("id", "ECP");
        child.set_string("Template", "second_floor_1");
        let mut start = NbtMap::new();
        start.set_string("id", "minecraft:end_city");
        start.set_list("Children", vec![NbtValue::Compound(child)]);
        let mut starts = NbtMap::new();
        starts.set_map("minecraft:end_city", start);
        let mut structures = NbtMap::new();
        structures.set_map("starts", starts);
        let mut root = NbtMap::new();
        root.set_map("structures", structures);
        convert_chunk_reverse(&mut root, 2970, 1491);
        let start = root
            .get_map("Level")
            .unwrap()
            .get_map("Structures")
            .unwrap()
            .get_map("Starts")
            .unwrap()
            .get_map("EndCity")
            .unwrap();
        assert_eq!(start.get_java_string("id").and_then(nbt::JavaString::as_str), Some("EndCity"));
        assert_eq!(
            start.get_list_unchecked("Children").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("Template").and_then(nbt::JavaString::as_str),
            Some("second_floor")
        );
    }
    #[test]
    fn structure_references_merge_variants_without_dropping_positions() {
        let mut refs = NbtMap::new();
        refs.set_generic("minecraft:village_plains", NbtValue::LongArray(vec![1, 2]));
        refs.set_generic("minecraft:village_desert", NbtValue::LongArray(vec![2, 3]));
        let mut structures = NbtMap::new();
        structures.set_map("References", refs);
        let mut root = NbtMap::new();
        root.set_map("structures", structures);
        structure_reverse(&mut root);
        assert_eq!(
            longs(
                root.get_map("structures")
                    .unwrap()
                    .get_map("References")
                    .unwrap(),
                "Village"
            )
            .unwrap(),
            &[1, 2, 3]
        );
    }
    #[test]
    fn repeated_blending_fix_downgrade_retains_bounds() {
        let mut root = NbtMap::new();
        root.set_string("Status", "full");
        let mut bounds = NbtMap::new();
        bounds.set_i32("min_section", -4);
        bounds.set_i32("max_section", 20);
        root.set_map("blending_data", bounds);
        convert_chunk_reverse(&mut root, 4882, 4881);
        assert_eq!(
            root.get_map("blending_data")
                .unwrap()
                .get_int("min_section"),
            Some(-4)
        );
        convert_chunk_reverse(&mut root, 4881, 3087);
        assert_eq!(
            root.get_map("blending_data").unwrap().get_boolean("old_noise"),
            Some(false)
        );
    }

    fn chunk_in(dimension: &str, status: &str) -> NbtMap {
        let mut root = NbtMap::new();
        root.set_string("Status", status);
        let mut context = NbtMap::new();
        context.set_string("dimension", dimension);
        root.set_map("__context", context);
        root
    }

    /// WC-010: 26.3 registers `BlendingDataFix` again at 4997, resetting stale bounds in the overworld and removing
    /// them elsewhere; a non-string status reads as `empty`, so only a finished retrogen target blends.
    #[test]
    fn blending_resets_again_at_4997() {
        let mut stale = NbtMap::new();
        stale.set_i32("min_section", 0);
        stale.set_i32("max_section", 16);
        let mut root = chunk_in("minecraft:overworld", "minecraft:full");
        root.set_map("blending_data", stale.clone());
        convert_chunk(&mut root, 4996, 4997);
        let bounds = root.get_map("blending_data").unwrap();
        assert_eq!((bounds.get_int("min_section"), bounds.get_int("max_section")), (Some(-4), Some(20)));
        let mut nether = chunk_in("minecraft:the_nether", "minecraft:full");
        nether.set_map("blending_data", stale);
        convert_chunk(&mut nether, 4996, 4997);
        assert!(!nether.has_key("blending_data"));
        let mut odd = chunk_in("minecraft:overworld", "unused");
        odd.set_generic("Status", NbtValue::Int(3));
        let mut retrogen = NbtMap::new();
        retrogen.set_string("target_status", "minecraft:full");
        odd.set_map("below_zero_retrogen", retrogen);
        blending(&mut odd);
        assert_eq!(odd.get_map("blending_data").unwrap().get_int("min_section"), Some(0));
    }

    /// WC-011: V5009 stores blending heights as floats, the double "no value" sentinel as the float one; the inverse
    /// restores the doubles.
    #[test]
    fn blending_heights_become_floats_at_5009() {
        let mut data = NbtMap::new();
        data.set_list("heights", vec![NbtValue::Double(f64::MAX), NbtValue::Double(65.25), NbtValue::Int(3)]);
        let mut root = chunk_in("minecraft:overworld", "minecraft:full");
        root.set_map("blending_data", data);
        convert_chunk(&mut root, 5008, 5009);
        let heights = root.get_map("blending_data").unwrap().get_list_unchecked("heights").unwrap().to_vec();
        assert_eq!(heights, vec![NbtValue::Float(f32::MAX), NbtValue::Float(65.25), NbtValue::Float(3.0)]);
        convert_chunk_reverse(&mut root, 5009, 5008);
        let heights = root.get_map("blending_data").unwrap().get_list_unchecked("heights").unwrap().to_vec();
        assert_eq!(heights, vec![NbtValue::Double(f64::MAX), NbtValue::Double(65.25), NbtValue::Double(3.0)]);
    }

    /// WC-012: V5013 merges the terrain stages and drops partially generated terrain: all of it for an intermediate
    /// status, only the sections below zero when just the chunk (not its retrogen target) was intermediate.
    #[test]
    fn terrain_statuses_merge_at_5013() {
        let section = |y: i8| {
            let mut section = NbtMap::new();
            section.set_byte("Y", y);
            section.set_map("block_states", NbtMap::new());
            section.set_map("biomes", NbtMap::new());
            NbtValue::Compound(section)
        };
        let partial = |status: &str, target: Option<&str>| {
            let mut root = chunk_in("minecraft:overworld", status);
            root.set_list("sections", vec![section(-1), section(0)]);
            root.set_map("Heightmaps", NbtMap::new());
            root.set_map("blending_data", NbtMap::new());
            if let Some(target) = target {
                let mut retrogen = NbtMap::new();
                retrogen.set_string("target_status", target);
                root.set_map("below_zero_retrogen", retrogen);
            }
            convert_chunk(&mut root, 5012, 5013);
            root
        };
        let states = |root: &NbtMap| -> Vec<bool> {
            root.get_list_unchecked("sections").unwrap().iter().map(|s| s.as_compound_ref().unwrap().has_key("block_states")).collect()
        };
        let status = |root: &NbtMap| root.get_java_string("Status").and_then(JavaString::as_str).map(str::to_owned);

        let carvers = partial("carvers", None);
        assert_eq!(status(&carvers).as_deref(), Some("minecraft:terrain"));
        assert_eq!(states(&carvers), vec![true, true], "a finished terrain stage keeps its terrain");
        assert!(carvers.has_key("Heightmaps"));

        let noise = partial("minecraft:noise", None);
        assert_eq!(status(&noise).as_deref(), Some("minecraft:biomes"));
        assert_eq!(states(&noise), vec![false, false]);
        assert!(!noise.has_key("Heightmaps") && !noise.has_key("blending_data"));
        assert!(noise.get_list_unchecked("sections").unwrap()[0].as_compound_ref().unwrap().has_key("biomes"));

        let retrofit = partial("minecraft:surface", Some("minecraft:carvers"));
        assert_eq!(states(&retrofit), vec![false, true], "only the sections below zero were partial");
        let target = retrofit.get_map("below_zero_retrogen").unwrap().get_java_string("target_status").and_then(JavaString::as_str);
        assert_eq!(target, Some("minecraft:terrain"));

        let target_partial = partial("minecraft:full", Some("minecraft:noise"));
        assert_eq!(status(&target_partial).as_deref(), Some("minecraft:full"));
        assert_eq!(states(&target_partial), vec![false, false], "an intermediate retrogen target drops all of it");

        let mut absent = NbtMap::new();
        convert_chunk(&mut absent, 5012, 5013);
        assert_eq!(status(&absent).as_deref(), Some("minecraft:empty"));

        let mut back = partial("carvers", Some("minecraft:carvers"));
        convert_chunk_reverse(&mut back, 5013, 5012);
        assert_eq!(status(&back).as_deref(), Some("minecraft:carvers"));
        let target = back.get_map("below_zero_retrogen").unwrap().get_java_string("target_status").and_then(JavaString::as_str);
        assert_eq!(target, Some("minecraft:carvers"));
    }

    fn text(map: &NbtMap, key: &str) -> Option<String> {
        map.get_java_string(key).and_then(JavaString::as_str).map(str::to_owned)
    }
    fn texts(map: &NbtMap, key: &str) -> Vec<String> {
        map.get_list_unchecked(key)
            .unwrap_or(&[])
            .iter()
            .filter_map(|value| value.as_java_string().and_then(JavaString::as_str).map(str::to_owned))
            .collect()
    }
    fn section_with(key: &str, container: NbtMap) -> NbtValue {
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_map(key, container);
        NbtValue::Compound(section)
    }

    /// 26.4 `MoveNoiseBiomesFix` (V5116): the 4×4×4 biomes become `noise_biomes`; a finished 26.3 chunk goes back to
    /// `noise_biomes` with a retrogen that reruns the per-block biomes up to its old status; a below-zero retrogen
    /// keeps its target and gains its rerun list. The inverse restores 26.3's fields exactly.
    #[test]
    fn noise_biomes_move_and_finished_chunks_rerun_biomes_at_5116() {
        let mut biomes = NbtMap::new();
        biomes.set_list("palette", vec![NbtValue::String("minecraft:desert".into())]);
        let mut full = chunk_in("minecraft:overworld", "minecraft:full");
        full.set_list("sections", vec![section_with("biomes", biomes.clone())]);
        let original = full.clone();
        convert_chunk(&mut full, 5023, 5116);
        assert!(!full.has_key("Status"));
        assert_eq!(text(&full, "status").as_deref(), Some("minecraft:noise_biomes"));
        let retrogen = full.get_map("retrogen").unwrap();
        assert_eq!(text(retrogen, "target_status").as_deref(), Some("minecraft:full"));
        assert_eq!(texts(retrogen, "statuses_to_rerun"), vec!["minecraft:biomes"]);
        assert!(!retrogen.has_key("has_below_zero_retrogen"));
        let section = full.get_list_unchecked("sections").unwrap()[0].as_compound_ref().unwrap();
        assert_eq!(section.get_map("noise_biomes"), Some(&biomes));
        assert!(!section.has_key("biomes"));
        let report = convert_chunk_reverse(&mut full, 5116, 5023);
        assert!(report.entries.is_empty(), "{report:?}");
        assert_eq!(full, original);

        let mut stage = chunk_in("minecraft:overworld", "biomes");
        convert_chunk(&mut stage, 5023, 5116);
        assert_eq!(text(&stage, "status").as_deref(), Some("minecraft:noise_biomes"));
        assert!(!stage.has_key("retrogen"));
        convert_chunk_reverse(&mut stage, 5116, 5023);
        assert_eq!(text(&stage, "Status").as_deref(), Some("minecraft:biomes"));

        let mut retrofit = chunk_in("minecraft:overworld", "empty");
        let mut below = NbtMap::new();
        below.set_string("target_status", "minecraft:full");
        below.set_generic("missing_bedrock", NbtValue::LongArray(vec![5]));
        retrofit.set_map("below_zero_retrogen", below.clone());
        convert_chunk(&mut retrofit, 5023, 5116);
        assert_eq!(text(&retrofit, "status").as_deref(), Some("empty"));
        let retrogen = retrofit.get_map("retrogen").unwrap();
        assert_eq!(retrogen.get_boolean("has_below_zero_retrogen"), Some(true));
        assert_eq!(texts(retrogen, "statuses_to_rerun").len(), 10, "every status after empty through full");
        assert_eq!(retrogen.get("missing_bedrock"), Some(&NbtValue::LongArray(vec![5])));
        convert_chunk_reverse(&mut retrofit, 5116, 5023);
        assert_eq!(retrofit.get_map("below_zero_retrogen"), Some(&below));
        assert_eq!(text(&retrofit, "Status").as_deref(), Some("empty"));
        assert!(!retrofit.has_key("retrogen") && !retrofit.has_key("status"));

        // A below-zero retrogen past the noise biomes also reruns the per-block biomes, and returns to its status.
        let mut partway = chunk_in("minecraft:overworld", "minecraft:features");
        partway.set_map("below_zero_retrogen", below.clone());
        convert_chunk(&mut partway, 5023, 5116);
        assert_eq!(text(&partway, "status").as_deref(), Some("minecraft:noise_biomes"));
        let rerun = texts(partway.get_map("retrogen").unwrap(), "statuses_to_rerun");
        assert_eq!(rerun.first().map(String::as_str), Some("minecraft:biomes"));
        assert_eq!(rerun.get(1).map(String::as_str), Some("minecraft:initialize_light"));
        convert_chunk_reverse(&mut partway, 5116, 5023);
        assert_eq!(text(&partway, "Status").as_deref(), Some("minecraft:features"));
        assert_eq!(partway.get_map("below_zero_retrogen"), Some(&below));
    }

    /// A finished 26.4 chunk stores only per-block biomes; the downgrade samples each 4×4×4 cell's most common one.
    #[test]
    fn per_block_biomes_collapse_to_quart_cells_on_downgrade() {
        let mut words = vec![0i64; 64];
        let mut desert = |x: usize, y: usize, z: usize| {
            let index = (y << 8) | (z << 4) | x;
            words[index / 64] |= 1i64 << (index % 64);
        };
        desert(0, 0, 0);
        for y in 12..16 {
            for z in 12..16 {
                for x in 12..16 {
                    desert(x, y, z);
                }
            }
        }
        let mut per_block = NbtMap::new();
        per_block.set_list(
            "palette",
            vec![NbtValue::String("minecraft:plains".into()), NbtValue::String("minecraft:desert".into())],
        );
        per_block.set_generic("data", NbtValue::LongArray(words));
        let mut root = chunk_in("minecraft:overworld", "unused");
        root.take("Status");
        root.set_string("status", "minecraft:full");
        root.set_list("sections", vec![section_with("biomes", per_block)]);
        let report = convert_chunk_reverse(&mut root, 5136, 5023);
        assert_eq!(report.entries.len(), 1, "{report:?}");
        assert_eq!(report.entries[0].kind, LossKind::FingerprintCollapse);
        assert_eq!(text(&root, "Status").as_deref(), Some("minecraft:full"));
        let section = root.get_list_unchecked("sections").unwrap()[0].as_compound_ref().unwrap();
        let biomes = section.get_map("biomes").unwrap();
        assert_eq!(texts(biomes, "palette"), vec!["minecraft:plains", "minecraft:desert"]);
        // One bit per cell: only the last cell, (3, 3, 3), is desert; the first keeps its majority.
        assert_eq!(biomes.get("data"), Some(&NbtValue::LongArray(vec![i64::MIN])));
    }

    /// 26.4 registers `BlendingDataFix` once, at V5122, after `MoveNoiseBiomesFix`: a 26.3 chunk's bounds are derived
    /// again from `status` and `retrogen`, the old height only for a below-zero retrogen.
    #[test]
    fn blending_reruns_at_5122_from_the_26_4_status_fields() {
        let bounds = |root: &NbtMap| {
            root.get_map("blending_data").map(|data| (data.get_int("min_section"), data.get_int("max_section")))
        };
        let mut stale = NbtMap::new();
        stale.set_i32("min_section", 0);
        stale.set_i32("max_section", 16);
        let mut full = chunk_in("minecraft:overworld", "minecraft:full");
        full.set_map("blending_data", stale.clone());
        convert_chunk(&mut full, 5023, 5136);
        assert_eq!(bounds(&full), Some((Some(-4), Some(20))), "a finished retrogen target blends the full height");

        let mut retrofit = chunk_in("minecraft:overworld", "empty");
        let mut below = NbtMap::new();
        below.set_string("target_status", "minecraft:full");
        retrofit.set_map("below_zero_retrogen", below);
        convert_chunk(&mut retrofit, 5023, 5136);
        assert_eq!(bounds(&retrofit), Some((Some(0), Some(16))), "a below-zero retrogen blends the old height");

        // A conversion that ends before 5122 keeps the 26.3 game's bounds; 5122 is where 26.4 re-derives them.
        let mut kept = chunk_in("minecraft:overworld", "minecraft:full");
        kept.set_map("blending_data", stale.clone());
        convert_chunk(&mut kept, 5023, 5121);
        assert_eq!(bounds(&kept), Some((Some(0), Some(16))));
        convert_chunk(&mut kept, 5121, 5122);
        assert_eq!(bounds(&kept), Some((Some(-4), Some(20))));

        let mut proto = chunk_in("minecraft:overworld", "unused");
        proto.take("Status");
        proto.set_string("status", "minecraft:biomes");
        proto.set_map("blending_data", stale.clone());
        blending_after_noise_biomes(&mut proto);
        assert_eq!(bounds(&proto), None, "the per-block biome stage does not blend");

        let mut nether = chunk_in("minecraft:the_nether", "minecraft:full");
        nether.set_map("blending_data", stale);
        convert_chunk(&mut nether, 5023, 5136);
        assert_eq!(bounds(&nether), None);
    }

    /// 26.4 merges the flowing fluids at V5123 (`FluidRenameFix` over the FLUID_NAME the V5123 schema types); the
    /// inverse resolves each of the chunk's own ticks from the block it ticks.
    #[test]
    fn fluid_ticks_merge_flowing_fluids_at_5123_and_split_by_their_block_on_downgrade() {
        let state = |level: &str| {
            let mut properties = NbtMap::new();
            properties.set_string("level", level);
            let mut state = NbtMap::new();
            state.set_string("id", "minecraft:water");
            state.set_map("properties", properties);
            NbtValue::Compound(state)
        };
        let mut words = vec![0i64; 256];
        words[0] = 1 << 4; // the block at (1, 0, 0) is the flowing water, palette entry 1
        let mut states = NbtMap::new();
        states.set_list("palette", vec![state("0"), state("3")]);
        states.set_generic("data", NbtValue::LongArray(words));
        let tick = |fluid: &str, x: i32| {
            let mut tick = NbtMap::new();
            tick.set_string("i", fluid);
            for (axis, value) in [("x", x), ("y", 0), ("z", 0), ("t", 5), ("p", 0)] {
                tick.set_i32(axis, value);
            }
            NbtValue::Compound(tick)
        };
        let mut root = chunk_in("minecraft:overworld", "minecraft:full");
        root.set_list("sections", vec![section_with("block_states", states)]);
        root.set_list("fluid_ticks", vec![tick("minecraft:flowing_water", 1), tick("water", 0)]);
        let mut upgrade = NbtMap::new();
        upgrade.set_list("neighbor_fluid_ticks", vec![tick("minecraft:flowing_lava", 16)]);
        root.set_map("UpgradeData", upgrade);
        let fluids = |root: &NbtMap| -> Vec<String> {
            root.get_list_unchecked("fluid_ticks")
                .unwrap()
                .iter()
                .filter_map(|tick| text(tick.as_compound_ref()?, "i"))
                .collect()
        };
        let neighbor = |root: &NbtMap| {
            let ticks = root.get_map("UpgradeData").unwrap().get_list_unchecked("neighbor_fluid_ticks").unwrap();
            text(ticks[0].as_compound_ref().unwrap(), "i")
        };

        convert_chunk(&mut root, 5023, 5136);
        assert_eq!(fluids(&root), vec!["minecraft:water", "minecraft:water"]);
        assert_eq!(neighbor(&root).as_deref(), Some("minecraft:lava"));

        let report = convert_chunk_reverse(&mut root, 5136, 5023);
        assert_eq!(fluids(&root), vec!["minecraft:flowing_water", "minecraft:water"]);
        assert_eq!(neighbor(&root).as_deref(), Some("minecraft:lava"));
        assert_eq!(report.entries.len(), 1, "{report:?}");
        assert_eq!(report.entries[0].version, FLUID_NAME_VERSION);
        assert_eq!(text(&root, "Status").as_deref(), Some("minecraft:full"));
    }

    /// 26.4.1's `ClearLevelChunkHeightmapsFix` (V5138) drops the four final heightmaps of every chunk, finished or
    /// not, and keeps the world-generation ones; a conversion ending before 5138 keeps them, and a downgrade from
    /// 26.4.1 changes nothing (the older game primes a missing map the same way).
    #[test]
    fn final_heightmaps_are_cleared_at_5138_and_left_alone_on_downgrade() {
        let with_heightmaps = |status: &str| {
            let mut heightmaps = NbtMap::new();
            for key in FINAL_HEIGHTMAPS.into_iter().chain(["OCEAN_FLOOR_WG", "WORLD_SURFACE_WG"]) {
                heightmaps.set_generic(key, NbtValue::LongArray(vec![7; 37]));
            }
            let mut root = chunk_in("minecraft:overworld", "unused");
            root.take("Status");
            root.set_string("status", status);
            root.set_map("Heightmaps", heightmaps);
            root
        };
        let keys = |root: &NbtMap| -> Vec<String> {
            let mut keys: Vec<String> = MapExt::keys(root.get_map("Heightmaps").unwrap())
                .iter()
                .filter_map(|key| key.as_str().map(str::to_owned))
                .collect();
            keys.sort_unstable();
            keys
        };
        for status in ["minecraft:full", "minecraft:features"] {
            let mut root = with_heightmaps(status);
            convert_chunk(&mut root, 5136, 5137);
            assert_eq!(keys(&root).len(), 6, "{status}: before 5138 the maps stay");
            convert_chunk(&mut root, 5137, 5141);
            assert_eq!(keys(&root), vec!["OCEAN_FLOOR_WG", "WORLD_SURFACE_WG"], "{status}");

            let mut current = with_heightmaps(status);
            let before = current.clone();
            let report = convert_chunk_reverse(&mut current, 5141, 5136);
            assert!(report.entries.is_empty(), "{report:?}");
            assert_eq!(current, before, "{status}: the downgrade keeps 26.4.1's maps");
        }
        let mut bare = chunk_in("minecraft:overworld", "minecraft:full");
        convert_chunk(&mut bare, 5136, 5141);
        assert!(bare.get_map("Heightmaps").is_none(), "a chunk without heightmaps gains none");
    }
}
