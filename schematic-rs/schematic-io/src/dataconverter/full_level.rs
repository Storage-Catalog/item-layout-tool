//! Whole-world metadata conversion. These types were excluded by the original schematic-only port.
//! LEVEL is the contents of level.dat's `Data`, not the file wrapper. Its nested player and
//! generation settings are walked here so callers do not need to reproduce Minecraft's load sequence.
use std::sync::Arc;

use super::{
    engine::DataType,
    flattening,
    loss::{self, LossKind, Severity},
    registry::RegistryBuilder,
    java_text::{java_parse_int, java_to_lower_case_root},
    types::{JavaNumber, MapExt, ObjectType, ValueExt},
    version::{SAVED_DATA_PREPARATION_VERSION, WEATHER_FIELDS, WORLD_CLOCK_VERSION},
    walker,
};
use crate::nbt::{NbtMap, NbtValue};
use nbt::{JavaString, JavaStringBuilder};

const GENERATION_KEYS: &[&str] = &[
    "RandomSeed",
    "generatorName",
    "generatorOptions",
    "generatorVersion",
    "legacy_custom_options",
    "MapFeatures",
    "BonusChest",
];

fn pair(
    ty: &mut DataType,
    version: i32,
    step: i32,
    forward: fn(&mut NbtMap),
    reverse: fn(&mut NbtMap),
) {
    ty.add_structure_converter(version, step, Box::new(move |data, _, _| forward(data)));
    ty.add_reverse_converter(version, step, Box::new(move |data, _, _| reverse(data)));
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    for (version, generation_key) in [
        (99, None),
        (2538, Some("WorldGenSettings")),
        (SAVED_DATA_PREPARATION_VERSION, Some("world_gen_settings")),
    ] {
        reg.level.add_structure_walker(
            version,
            0,
            Arc::new(move |reg, data, from, to| {
                walker::convert(reg, &reg.player, data, "Player", from, to);
                if let Some(key) = generation_key {
                    walker::convert(reg, &reg.world_gen_settings, data, key, from, to);
                }
                if let Some(events) = data.get_map_mut("CustomBossEvents") {
                    for (_, value) in events.iter_mut() {
                        if let Some(event) = value.as_compound_mut() {
                            walker::convert(reg, &reg.text_component, event, "Name", from, to);
                        }
                    }
                }
                reg.lightweight_level.convert(reg, data, from, to);
            }),
        );
    }
    pair(
        &mut reg.level,
        1451,
        5,
        flatten_generator_options,
        unflatten_generator_options,
    );
    pair(
        &mut reg.level,
        1506,
        0,
        parse_generator_options,
        serialize_generator_options,
    );
    pair(&mut reg.level, 2514, 0, level_uuids, restore_level_uuids);
    pair(
        &mut reg.level,
        2538,
        0,
        merge_generation,
        unmerge_generation,
    );
    pair(&mut reg.level, 3459, 0, dragon_fight, restore_dragon_fight);
    pair(&mut reg.level, 4544, 0, world_border, restore_world_border);
    pair(&mut reg.level, 4548, 0, spawn, restore_spawn);
    pair(&mut reg.level, 4658, 0, game_rules, restore_game_rules);
    // The game extends LEVEL beyond upstream's last maintained1.21.11 schema.
    // The4772 physical file split is a container operation, not an NBT transform.
    pair(
        &mut reg.level,
        WORLD_CLOCK_VERSION,
        0,
        world_clocks,
        restore_world_clocks,
    );
    pair(
        &mut reg.level,
        SAVED_DATA_PREPARATION_VERSION,
        0,
        prepare_saved_data,
        restore_prepared_saved_data,
    );
    pair(
        &mut reg.lightweight_level,
        SAVED_DATA_PREPARATION_VERSION,
        0,
        difficulty,
        restore_difficulty,
    );
    for (version, flag) in [
        (3440, "minecraft:update_1_20"),
        (3939, "minecraft:update_1_21"),
        (4067, "minecraft:bundle"),
        (4180, "minecraft:winter_drop"),
        (4424, "minecraft:locator_bar"),
    ] {
        reg.lightweight_level.add_structure_converter(
            version,
            0,
            Box::new(move |data, _, _| remove_flag(data, flag)),
        );
        reg.lightweight_level.add_reverse_converter(
            version,
            0,
            Box::new(move |data, _, _| restore_flag(data, flag)),
        );
    }
}

/// `V1451` LEVEL step 5 (`fixGeneratorSettings`): a flat world's numeric preset layers become flattened names.
fn flatten_generator_options(data: &mut NbtMap) {
    if !data
        .get_java_string("generatorName")
        .and_then(JavaString::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("flat"))
    {
        return;
    }
    let Some(source) = data.get_java_string("generatorOptions") else {
        return;
    };
    let out = flatten_flat_options(source);
    data.set_string("generatorOptions", out);
}

/// One `Splitter.on(..)` piece of admitted Java text. The separators are ASCII, so a piece of canonical WTF-8
/// is itself canonical.
fn text_piece(bytes: &[u8]) -> JavaString {
    JavaString::from_wtf8(bytes).expect("an ASCII split of canonical Java text")
}

/// `NumberUtils.toInt(piece, 0)`.
fn piece_int(bytes: &[u8]) -> i32 {
    java_parse_int(&text_piece(bytes)).unwrap_or(0)
}

/// `V1451.fixGeneratorSettings`: the preset's version and layer list are reinterpreted; the remaining sections
/// (biome, structures) are carried verbatim.
fn flatten_flat_options(source: &JavaString) -> JavaString {
    const DEFAULT: &str = "minecraft:bedrock,2*minecraft:dirt,minecraft:grass_block;1;village";
    let bytes = source.as_bytes();
    if bytes.is_empty() {
        return DEFAULT.into();
    }
    let mut parts = bytes.splitn(5, |b| *b == b';');
    let first = parts.next().unwrap_or_default();
    let (version, layers) = match parts.next() {
        Some(layers) => (piece_int(first), layers),
        None => (0, first),
    };
    if !(0..=3).contains(&version) {
        return DEFAULT.into();
    }
    let amount = if version < 3 { b'x' } else { b'*' };
    let mut out = JavaStringBuilder::new();
    for (index, layer) in layers.split(|b| *b == b',').enumerate() {
        if index > 0 {
            out.push(',');
        }
        let mut halves = layer.splitn(2, |b| *b == amount);
        let head = halves.next().unwrap_or_default();
        let (count, block) = match halves.next() {
            Some(block) => (piece_int(head), block),
            None => (1, head),
        };
        let fields: Vec<&[u8]> = block.splitn(3, |b| *b == b':').collect();
        let skip = usize::from(fields[0] == b"minecraft");
        let name = fields.get(skip).copied().unwrap_or_default();
        let id = if version == 3 {
            std::str::from_utf8(name)
                .map_or(0, |name| flattening::entity_block_id(&format!("minecraft:{name}")))
        } else {
            piece_int(name)
        };
        let meta = fields.get(skip + 1).map_or(0, |meta| piece_int(meta));
        let state = flattening::get_nbt_for_id(id.wrapping_shl(4) | meta);
        if count != 1 {
            out.push_str(&format!("{count}*"));
        }
        if let Some(name) = state.get_java_string("Name") {
            out.push_str(name);
        }
    }
    for part in parts {
        out.push(';');
        out.push_str(&text_piece(part));
    }
    out.finish()
}

/// Inverse of [`flatten_flat_options`] (Rust-only): flattened layer names back to legacy numeric ids, with the
/// remaining sections carried verbatim.
fn unflatten_generator_options(data: &mut NbtMap) {
    if !data
        .get_java_string("generatorName")
        .and_then(JavaString::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("flat"))
    {
        return;
    }
    let Some(source) = data.get_java_string("generatorOptions").cloned() else {
        return;
    };
    let mut parts = source.as_bytes().split(|b| *b == b';');
    let layers = parts.next().unwrap_or_default();
    let mut out = JavaStringBuilder::new();
    out.push_str("2;");
    for (index, layer) in layers.split(|b| *b == b',').enumerate() {
        if index > 0 {
            out.push(',');
        }
        let mut halves = layer.splitn(2, |b| *b == b'*');
        let head = halves.next().unwrap_or_default();
        let (count, name) = match halves.next() {
            Some(name) => (Some(head), name),
            None => (None, head),
        };
        let numeric = std::str::from_utf8(name)
            .ok()
            .and_then(flattening::flat_name_to_numeric);
        let encoded = if let Some((numeric, ambiguous)) = numeric {
            if ambiguous {
                loss::report_loss(1451, LossKind::FlatteningAmbiguous, Severity::Approximated,
                    format!("Flat-world layer {} has multiple legacy block states; selected its canonical numeric state", text_piece(name).diagnostic()));
            }
            format!("{}:{}", numeric >> 4, numeric & 15)
        } else {
            loss::report_loss(
                1451,
                LossKind::FlatteningUnknownBlock,
                Severity::Loss,
                format!(
                    "Flat-world layer {} has no legacy numeric block ID",
                    text_piece(name).diagnostic()
                ),
            );
            "0:0".into()
        };
        if let Some(count) = count {
            out.push_str(&text_piece(count));
            out.push('x');
        }
        out.push_str(&encoded);
    }
    for part in parts {
        out.push(';');
        out.push_str(&text_piece(part));
    }
    data.set_string("generatorOptions", out.finish());
}

/// `V1506` LEVEL: a flat preset string becomes structured generator options; buffet options are parsed JSON.
fn parse_generator_options(data: &mut NbtMap) {
    let name = data
        .get_java_string("generatorName")
        .and_then(JavaString::as_str)
        .unwrap_or_default();
    if name.eq_ignore_ascii_case("flat") {
        let source = data.get_java_string("generatorOptions").cloned().unwrap_or_default();
        data.set_map("generatorOptions", parse_flat_options(&source));
    } else if name.eq_ignore_ascii_case("buffet") {
        if let Some(source) = data.get_java_string("generatorOptions") {
            match crate::json::parse_lenient(source) {
                Ok(value) => {
                    if let Some(value) = json_nbt(value) {
                        data.set_generic("generatorOptions", value);
                    } else {
                        loss::report_error("Buffet generatorOptions cannot be JSON null");
                    }
                }
                Err(error) => {
                    loss::report_error(format!("Invalid buffet generatorOptions JSON: {error}"))
                }
            }
        }
    }
}

fn json_nbt(json: crate::json::Json) -> Option<NbtValue> {
    use crate::json::Json;
    Some(match json {
        Json::Null => return None,
        Json::Bool(v) => NbtValue::Byte(i8::from(v)),
        Json::String(v) => NbtValue::String(v),
        Json::Number(v) => json_number(&v),
        Json::Array(values) => {
            let mut list = Vec::with_capacity(values.len());
            for value in values {
                if let Some(value) = json_nbt(value) {
                    list.push(value);
                } else {
                    loss::report_error(
                        "Buffet generatorOptions list contains JSON null, which has no NBT representation",
                    );
                }
            }
            NbtValue::List(list.into())
        }
        Json::Object(v) => {
            let mut map = NbtMap::new();
            // Java's JSON adapter omits null-valued object members.
            for (key, value) in v.0 {
                if let Some(value) = json_nbt(value) {
                    map.set_generic(key, value);
                }
            }
            NbtValue::Compound(map)
        }
    })
}

/// JsonTypeUtil.convertBDToGeneric selects the narrowest exact numeric NBT tag.
/// Parse decimal integers before floating conversion so a long above2^53 stays exact.
fn json_number(source: &str) -> NbtValue {
    if let Some(integer) = exact_json_integer(source) {
        return if let Ok(value) = i8::try_from(integer) {
            NbtValue::Byte(value)
        } else if let Ok(value) = i16::try_from(integer) {
            NbtValue::Short(value)
        } else if let Ok(value) = i32::try_from(integer) {
            NbtValue::Int(value)
        } else {
            NbtValue::Long(integer)
        };
    }
    let double = source.parse::<f64>().unwrap_or(0.0);
    let float = double as f32;
    if float as f64 == double {
        NbtValue::Float(float)
    } else {
        NbtValue::Double(double)
    }
}
fn exact_json_integer(source: &str) -> Option<i64> {
    if let Ok(integer) = source.parse() {
        return Some(integer);
    }
    let (source, negative) = source
        .strip_prefix('-')
        .map_or((source, false), |s| (s, true));
    let (mantissa, exponent) = source.split_once(['e', 'E']).map_or((source, 0), |(m, e)| {
        (
            m,
            e.parse::<i32>().unwrap_or(if e.starts_with('-') {
                i32::MIN
            } else {
                i32::MAX
            }),
        )
    });
    let fraction = mantissa.split_once('.').map_or(0, |(_, tail)| tail.len());
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some(0);
    }
    let significant = digits.trim_end_matches('0');
    let trailing = digits.len() - significant.len();
    let scale = i64::from(exponent) - fraction as i64 + trailing as i64;
    if scale < 0 || significant.len() as i64 + scale > 19 {
        return None;
    }
    let mut integer = significant.parse::<i128>().ok()?;
    for _ in 0..scale {
        integer = integer.checked_mul(10)?;
    }
    if negative {
        integer = -integer;
    }
    i64::try_from(integer).ok()
}

/// Java `String.split(regex)` over a one-byte ASCII separator: trailing empty pieces are dropped, except that
/// text without any separator is returned whole.
fn java_split(bytes: &[u8], separator: u8) -> Vec<&[u8]> {
    let mut pieces: Vec<&[u8]> = bytes.split(|b| *b == separator).collect();
    if pieces.len() > 1 {
        while pieces.last().is_some_and(|piece| piece.is_empty()) {
            pieces.pop();
        }
    }
    pieces
}

/// `V1506.getLayersInfoFromString`: `count*block` layers; an unparseable count (`Integer.parseInt`) voids them all.
fn flat_layers(layers: &[u8]) -> Vec<(i32, JavaString)> {
    let mut out = Vec::new();
    for layer in java_split(layers, b',') {
        let mut halves = layer.splitn(2, |b| *b == b'*');
        let head = halves.next().unwrap_or_default();
        let (height, block) = match halves.next() {
            Some(block) => match java_parse_int(&text_piece(head)) {
                Some(height) => (height, block),
                None => return Vec::new(),
            },
            None => (1, head),
        };
        out.push((height, text_piece(block)));
    }
    out
}

/// `V1506.convert(String, DynamicOps)`: the legacy preset string as `{layers, biome, structures}`.
fn parse_flat_options(source: &JavaString) -> NbtMap {
    let bytes = source.as_bytes();
    let mut parts = bytes.split(|b| *b == b';');
    let mut biome = "minecraft:plains";
    let mut structures = NbtMap::new();
    let layers = if bytes.is_empty() {
        structures.set_map("village", NbtMap::new());
        vec![
            (1, JavaString::from("minecraft:bedrock")),
            (2, JavaString::from("minecraft:dirt")),
            (1, JavaString::from("minecraft:grass_block")),
        ]
    } else {
        let layers = flat_layers(parts.next().unwrap_or_default());
        if !layers.is_empty() {
            if let Some(id) = parts.next() {
                biome = std::str::from_utf8(id).map_or("minecraft:plains", legacy_biome_name);
            }
            match parts.next() {
                Some(list) => {
                    let list = java_to_lower_case_root(&text_piece(list));
                    for entry in java_split(list.as_bytes(), b',') {
                        let mut halves = entry.splitn(2, |b| *b == b'(');
                        let name = halves.next().unwrap_or_default();
                        if name.is_empty() {
                            continue;
                        }
                        let mut arguments = NbtMap::new();
                        if let Some(inner) = halves.next().and_then(|rest| rest.strip_suffix(b")")) {
                            for argument in java_split(inner, b' ') {
                                let mut pair = argument.splitn(2, |b| *b == b'=');
                                if let (Some(key), Some(value)) = (pair.next(), pair.next()) {
                                    arguments.set_string(text_piece(key), text_piece(value));
                                }
                            }
                        }
                        structures.set_map(text_piece(name), arguments);
                    }
                }
                None => structures.set_map("village", NbtMap::new()),
            }
        }
        layers
    };
    let layers: Vec<NbtValue> = layers
        .into_iter()
        .map(|(height, block)| {
            let mut layer = NbtMap::new();
            layer.set_i32("height", height);
            layer.set_string("block", block);
            NbtValue::Compound(layer)
        })
        .collect();
    let mut out = NbtMap::new();
    out.set_list("layers", layers);
    out.set_string("biome", biome);
    out.set_map("structures", structures);
    out
}

/// Inverse of [`parse_generator_options`] (Rust-only): structured flat options back to the preset string,
/// carrying authored block, structure and argument text exactly.
fn serialize_generator_options(data: &mut NbtMap) {
    if data
        .get_java_string("generatorName")
        .and_then(JavaString::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("buffet"))
    {
        if let Some(settings) = data.get("generatorOptions") {
            let mut text = String::new();
            crate::json::write(&nbt_json(settings), &mut text);
            data.set_string("generatorOptions", text);
        }
        return;
    }
    let Some(settings) = data.get_map("generatorOptions") else {
        return;
    };
    if data
        .get_java_string("generatorName")
        .and_then(JavaString::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("flat"))
    {
        if settings
            .iter()
            .any(|(key, _)| !matches!(key.as_str(), Some("layers" | "biome" | "structures")))
        {
            loss::report_loss(
                1506,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "Legacy flat-generator strings cannot preserve additional generator-option fields",
            );
        }
        let mut out = JavaStringBuilder::new();
        if let Some(values) = settings.get_list_unchecked("layers") {
            for (index, layer) in values.iter().filter_map(ValueExt::as_compound_ref).enumerate() {
                if layer
                    .iter()
                    .any(|(key, _)| !matches!(key.as_str(), Some("height" | "block")))
                {
                    loss::report_loss(
                        1506,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "Legacy flat-generator strings cannot preserve additional layer fields",
                    );
                }
                if index > 0 {
                    out.push(',');
                }
                let height = layer.get_int("height").unwrap_or(1);
                if height != 1 {
                    out.push_str(&format!("{height}*"));
                }
                match layer.get_java_string("block") {
                    Some(block) => out.push_str(block),
                    None => out.push_str("minecraft:air"),
                }
            }
        }
        let biome = settings
            .get_java_string("biome")
            .cloned()
            .unwrap_or_else(|| "minecraft:plains".into());
        let id = biome
            .as_str()
            .and_then(|biome| LEGACY_BIOMES.iter().find(|(_, name)| *name == biome))
            .map_or("1", |(id, _)| *id);
        if biome != legacy_biome_name(id) {
            loss::report_loss(
                1506,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                format!(
                    "Flat-world biome {} has no numeric ID in the target version",
                    biome.diagnostic()
                ),
            );
        }
        out.push(';');
        out.push_str(id);
        out.push(';');
        if let Some(structures) = settings.get_map("structures") {
            let structures = structures
                .iter()
                .filter_map(|(key, value)| Some((key, value.as_compound_ref()?)));
            for (index, (key, arguments)) in structures.enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(key);
                let arguments: Vec<(&JavaString, &JavaString)> = arguments
                    .iter()
                    .filter_map(|(key, value)| Some((key, value.as_java_string()?)))
                    .collect();
                if !arguments.is_empty() {
                    out.push('(');
                    for (index, (key, value)) in arguments.into_iter().enumerate() {
                        if index > 0 {
                            out.push(' ');
                        }
                        out.push_str(key);
                        out.push('=');
                        out.push_str(value);
                    }
                    out.push(')');
                }
            }
        }
        data.set_string("generatorOptions", out.finish());
    }
}

fn nbt_json(value: &NbtValue) -> crate::json::Json {
    use crate::json::{Json, JsonObject};
    match value {
        NbtValue::String(v) => Json::String(v.clone()),
        NbtValue::Compound(v) => Json::Object(JsonObject(
            v.iter().map(|(k, v)| (k.clone(), nbt_json(v))).collect(),
        )),
        NbtValue::List(v) => Json::Array(v.iter().map(nbt_json).collect()),
        NbtValue::Byte(v) => Json::Number(v.to_string()),
        NbtValue::Short(v) => Json::Number(v.to_string()),
        NbtValue::Int(v) => Json::Number(v.to_string()),
        NbtValue::Long(v) => Json::Number(v.to_string()),
        NbtValue::Float(v) => Json::Number(v.to_string()),
        NbtValue::Double(v) => Json::Number(v.to_string()),
        NbtValue::ByteArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
        NbtValue::IntArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
        NbtValue::LongArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
    }
}

fn merge_generation(data: &mut NbtMap) {
    let mut settings = match data.take("WorldGenSettings") {
        Some(NbtValue::Compound(m)) => m,
        _ => NbtMap::new(),
    };
    for key in GENERATION_KEYS {
        if let Some(value) = data.take(key) {
            settings.set_generic(*key, value);
        }
    }
    data.set_map("WorldGenSettings", settings);
}
fn unmerge_generation(data: &mut NbtMap) {
    let Some(NbtValue::Compound(mut settings)) = data.take("WorldGenSettings") else {
        return;
    };
    for key in GENERATION_KEYS {
        if let Some(value) = settings.take(key) {
            data.set_generic(*key, value);
        }
    }
    if !settings.is_empty() {
        loss::report_loss(
            2538,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "World-generation settings contain fields that the legacy level format cannot represent",
        );
    }
}

/// `ConverterRemoveFeatureFlag`: move `flag` from `enabled_features` (`getList(.., STRING)`) to
/// `removed_features` (`getOrCreateList(.., STRING)`, which replaces a wrong-typed list).
fn remove_flag(data: &mut NbtMap, flag: &str) {
    let Some(features) = data.get_list_of_mut("enabled_features", ObjectType::String) else {
        return;
    };
    let mut removed = Vec::new();
    features.retain(|value| {
        if value.as_java_string().is_some_and(|text| text == flag) {
            removed.push(value.clone());
            false
        } else {
            true
        }
    });
    if removed.is_empty() {
        return;
    }
    match data.get_list_of_mut("removed_features", ObjectType::String) {
        Some(list) => list.extend(removed),
        None => data.set_list("removed_features", removed),
    }
}
fn restore_flag(data: &mut NbtMap, flag: &str) {
    let Some(features) = data.get_list_unchecked_mut("removed_features") else {
        return;
    };
    let mut restored = Vec::new();
    features.retain(|value| {
        if value.as_java_string().is_some_and(|text| text == flag) {
            restored.push(value.clone());
            false
        } else {
            true
        }
    });
    if restored.is_empty() {
        return;
    }
    match data.get_list_unchecked_mut("enabled_features") {
        Some(list) => list.extend(restored),
        None => data.set_list("enabled_features", restored),
    }
}

fn dragon_fight(data: &mut NbtMap) {
    if data.has_key("DragonFight") {
        return;
    }
    let Some(end) = data.get_map("DimensionData").and_then(|m| m.get_map("1")) else {
        return;
    };
    let mut fight = end.get_map("DragonFight").cloned().unwrap_or_default();
    if let Some(pos) = fight.get_map("ExitPortalLocation") {
        let xyz = [
            pos.get_int("X").unwrap_or(0),
            pos.get_int("Y").unwrap_or(0),
            pos.get_int("Z").unwrap_or(0),
        ];
        fight.set_generic("ExitPortalLocation", NbtValue::IntArray(xyz.to_vec()));
    }
    data.set_map("DragonFight", fight);
}
fn restore_dragon_fight(data: &mut NbtMap) {
    let Some(NbtValue::Compound(mut fight)) = data.take("DragonFight") else {
        return;
    };
    if let Some(NbtValue::IntArray(pos)) = fight.get("ExitPortalLocation") {
        if pos.len() == 3 {
            let mut xyz = NbtMap::new();
            for (k, v) in ["X", "Y", "Z"].into_iter().zip(pos) {
                xyz.set_i32(k, *v);
            }
            fight.set_map("ExitPortalLocation", xyz);
        }
    }
    if data.get_map("DimensionData").is_none() {
        data.set_map("DimensionData", NbtMap::new());
    }
    let dimensions = data.get_map_mut("DimensionData").unwrap();
    if dimensions.get_map("1").is_none() {
        dimensions.set_map("1", NbtMap::new());
    }
    dimensions
        .get_map_mut("1")
        .unwrap()
        .set_map("DragonFight", fight);
}

const BORDER_FIELDS: &[(&str, &str, f64)] = &[
    ("BorderCenterX", "center_x", 0.0),
    ("BorderCenterZ", "center_z", 0.0),
    ("BorderSize", "size", 59_999_968.0),
    ("BorderSizeLerpTarget", "lerp_target", 0.0),
    ("BorderSafeZone", "safe_zone", 5.0),
    ("BorderDamagePerBlock", "damage_per_block", 0.2),
];
fn world_border(data: &mut NbtMap) {
    let mut border = NbtMap::new();
    for (old, new, default) in BORDER_FIELDS {
        border.set_f64(*new, data.get_double(old).unwrap_or(*default));
        data.take(old);
    }
    border.set_i64("lerp_time", data.get_long("BorderSizeLerpTime").unwrap_or(0));
    data.take("BorderSizeLerpTime");
    for (old, new, default) in [
        ("BorderWarningBlocks", "warning_blocks", 5),
        ("BorderWarningTime", "warning_time", 15),
    ] {
        border.set_i32(new, data.get_int(old).unwrap_or(default));
        data.take(old);
    }
    data.set_map("world_border", border);
}
fn restore_world_border(data: &mut NbtMap) {
    let Some(NbtValue::Compound(border)) = data.take("world_border") else {
        return;
    };
    for (old, new, default) in BORDER_FIELDS {
        data.set_f64(*old, border.get_double(new).unwrap_or(*default));
    }
    data.set_i64(
        "BorderSizeLerpTime",
        border.get_long("lerp_time").unwrap_or(0),
    );
    data.set_i32(
        "BorderWarningBlocks",
        border.get_int("warning_blocks").unwrap_or(5),
    );
    data.set_i32(
        "BorderWarningTime",
        border.get_int("warning_time").unwrap_or(15),
    );
}
fn spawn(data: &mut NbtMap) {
    let mut spawn = NbtMap::new();
    let pos = ["SpawnX", "SpawnY", "SpawnZ"].map(|k| data.get_int(k).unwrap_or(0));
    let yaw = data.get_double("SpawnAngle").unwrap_or(0.0) as f32;
    for key in ["SpawnX", "SpawnY", "SpawnZ", "SpawnAngle"] {
        data.take(key);
    }
    spawn.set_string("dimension", "minecraft:overworld");
    spawn.set_generic("pos", NbtValue::IntArray(pos.to_vec()));
    spawn.set_f32("yaw", yaw);
    spawn.set_f32("pitch", 0.0);
    data.set_map("spawn", spawn);
}
fn restore_spawn(data: &mut NbtMap) {
    let Some(NbtValue::Compound(spawn)) = data.take("spawn") else {
        return;
    };
    if let Some(NbtValue::IntArray(pos)) = spawn.get("pos") {
        if pos.len() == 3 {
            for (key, value) in ["SpawnX", "SpawnY", "SpawnZ"].into_iter().zip(pos) {
                data.set_i32(key, *value);
            }
        }
    }
    data.set_f32("SpawnAngle", spawn.get_double("yaw").unwrap_or(0.0) as f32);
    if spawn
        .get_java_string("dimension")
        .is_some_and(|d| d != "minecraft:overworld")
        || spawn.get_double("pitch").unwrap_or(0.0) != 0.0
    {
        loss::report_loss(
            4548,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "Legacy world spawn cannot represent a dimension or pitch",
        );
    }
}

const LEGACY_BIOMES: &[(&str, &str)] = &[
    ("0", "minecraft:ocean"),
    ("1", "minecraft:plains"),
    ("2", "minecraft:desert"),
    ("3", "minecraft:mountains"),
    ("4", "minecraft:forest"),
    ("5", "minecraft:taiga"),
    ("6", "minecraft:swamp"),
    ("7", "minecraft:river"),
    ("8", "minecraft:nether"),
    ("9", "minecraft:the_end"),
    ("10", "minecraft:frozen_ocean"),
    ("11", "minecraft:frozen_river"),
    ("12", "minecraft:snowy_tundra"),
    ("13", "minecraft:snowy_mountains"),
    ("14", "minecraft:mushroom_fields"),
    ("15", "minecraft:mushroom_field_shore"),
    ("16", "minecraft:beach"),
    ("17", "minecraft:desert_hills"),
    ("18", "minecraft:wooded_hills"),
    ("19", "minecraft:taiga_hills"),
    ("20", "minecraft:mountain_edge"),
    ("21", "minecraft:jungle"),
    ("22", "minecraft:jungle_hills"),
    ("23", "minecraft:jungle_edge"),
    ("24", "minecraft:deep_ocean"),
    ("25", "minecraft:stone_shore"),
    ("26", "minecraft:snowy_beach"),
    ("27", "minecraft:birch_forest"),
    ("28", "minecraft:birch_forest_hills"),
    ("29", "minecraft:dark_forest"),
    ("30", "minecraft:snowy_taiga"),
    ("31", "minecraft:snowy_taiga_hills"),
    ("32", "minecraft:giant_tree_taiga"),
    ("33", "minecraft:giant_tree_taiga_hills"),
    ("34", "minecraft:wooded_mountains"),
    ("35", "minecraft:savanna"),
    ("36", "minecraft:savanna_plateau"),
    ("37", "minecraft:badlands"),
    ("38", "minecraft:wooded_badlands_plateau"),
    ("39", "minecraft:badlands_plateau"),
    ("40", "minecraft:small_end_islands"),
    ("41", "minecraft:end_midlands"),
    ("42", "minecraft:end_highlands"),
    ("43", "minecraft:end_barrens"),
    ("44", "minecraft:warm_ocean"),
    ("45", "minecraft:lukewarm_ocean"),
    ("46", "minecraft:cold_ocean"),
    ("47", "minecraft:deep_warm_ocean"),
    ("48", "minecraft:deep_lukewarm_ocean"),
    ("49", "minecraft:deep_cold_ocean"),
    ("50", "minecraft:deep_frozen_ocean"),
    ("127", "minecraft:the_void"),
    ("129", "minecraft:sunflower_plains"),
    ("130", "minecraft:desert_lakes"),
    ("131", "minecraft:gravelly_mountains"),
    ("132", "minecraft:flower_forest"),
    ("133", "minecraft:taiga_mountains"),
    ("134", "minecraft:swamp_hills"),
    ("140", "minecraft:ice_spikes"),
    ("149", "minecraft:modified_jungle"),
    ("151", "minecraft:modified_jungle_edge"),
    ("155", "minecraft:tall_birch_forest"),
    ("156", "minecraft:tall_birch_hills"),
    ("157", "minecraft:dark_forest_hills"),
    ("158", "minecraft:snowy_taiga_mountains"),
    ("160", "minecraft:giant_spruce_taiga"),
    ("161", "minecraft:giant_spruce_taiga_hills"),
    ("162", "minecraft:modified_gravelly_mountains"),
    ("163", "minecraft:shattered_savanna"),
    ("164", "minecraft:shattered_savanna_plateau"),
    ("165", "minecraft:eroded_badlands"),
    ("166", "minecraft:modified_wooded_badlands_plateau"),
    ("167", "minecraft:modified_badlands_plateau"),
];
pub(super) fn legacy_biome_name(id: &str) -> &'static str {
    LEGACY_BIOMES
        .iter()
        .find(|(n, _)| *n == id)
        .map(|(_, name)| *name)
        .unwrap_or("minecraft:plains")
}

const BOOLEAN_RULES: &[(&str, &str, bool)] = &[
    (
        "allowEnteringNetherUsingPortals",
        "minecraft:allow_entering_nether_using_portals",
        false,
    ),
    (
        "announceAdvancements",
        "minecraft:show_advancement_messages",
        false,
    ),
    (
        "blockExplosionDropDecay",
        "minecraft:block_explosion_drop_decay",
        false,
    ),
    (
        "commandBlockOutput",
        "minecraft:command_block_output",
        false,
    ),
    (
        "enableCommandBlocks",
        "minecraft:command_blocks_work",
        false,
    ),
    (
        "commandBlocksEnabled",
        "minecraft:command_blocks_work",
        false,
    ),
    (
        "disableElytraMovementCheck",
        "minecraft:elytra_movement_check",
        true,
    ),
    (
        "disablePlayerMovementCheck",
        "minecraft:player_movement_check",
        true,
    ),
    ("disableRaids", "minecraft:raids", true),
    ("doDaylightCycle", "minecraft:advance_time", false),
    ("doEntityDrops", "minecraft:entity_drops", false),
    ("doImmediateRespawn", "minecraft:immediate_respawn", false),
    ("doInsomnia", "minecraft:spawn_phantoms", false),
    ("doLimitedCrafting", "minecraft:limited_crafting", false),
    ("doMobLoot", "minecraft:mob_drops", false),
    ("doMobSpawning", "minecraft:spawn_mobs", false),
    ("doPatrolSpawning", "minecraft:spawn_patrols", false),
    ("doTileDrops", "minecraft:block_drops", false),
    (
        "doTraderSpawning",
        "minecraft:spawn_wandering_traders",
        false,
    ),
    ("doVinesSpread", "minecraft:spread_vines", false),
    ("doWardenSpawning", "minecraft:spawn_wardens", false),
    ("doWeatherCycle", "minecraft:advance_weather", false),
    ("drowningDamage", "minecraft:drowning_damage", false),
    (
        "enderPearlsVanishOnDeath",
        "minecraft:ender_pearls_vanish_on_death",
        false,
    ),
    ("fallDamage", "minecraft:fall_damage", false),
    ("fireDamage", "minecraft:fire_damage", false),
    (
        "forgiveDeadPlayers",
        "minecraft:forgive_dead_players",
        false,
    ),
    ("freezeDamage", "minecraft:freeze_damage", false),
    ("globalSoundEvents", "minecraft:global_sound_events", false),
    ("keepInventory", "minecraft:keep_inventory", false),
    (
        "lavaSourceConversion",
        "minecraft:lava_source_conversion",
        false,
    ),
    ("locatorBar", "minecraft:locator_bar", false),
    ("logAdminCommands", "minecraft:log_admin_commands", false),
    (
        "mobExplosionDropDecay",
        "minecraft:mob_explosion_drop_decay",
        false,
    ),
    ("mobGriefing", "minecraft:mob_griefing", false),
    (
        "naturalRegeneration",
        "minecraft:natural_health_regeneration",
        false,
    ),
    (
        "projectilesCanBreakBlocks",
        "minecraft:projectiles_can_break_blocks",
        false,
    ),
    ("pvp", "minecraft:pvp", false),
    ("reducedDebugInfo", "minecraft:reduced_debug_info", false),
    (
        "sendCommandFeedback",
        "minecraft:send_command_feedback",
        false,
    ),
    ("showDeathMessages", "minecraft:show_death_messages", false),
    ("spawnMonsters", "minecraft:spawn_monsters", false),
    (
        "spawnerBlocksEnabled",
        "minecraft:spawner_blocks_work",
        false,
    ),
    (
        "spectatorsGenerateChunks",
        "minecraft:spectators_generate_chunks",
        false,
    ),
    ("tntExplodes", "minecraft:tnt_explodes", false),
    (
        "tntExplosionDropDecay",
        "minecraft:tnt_explosion_drop_decay",
        false,
    ),
    ("universalAnger", "minecraft:universal_anger", false),
    (
        "waterSourceConversion",
        "minecraft:water_source_conversion",
        false,
    ),
];

const INTEGER_RULES: &[(&str, &str, i32, i32)] = &[
    (
        "commandModificationBlockLimit",
        "minecraft:max_block_modifications",
        1,
        i32::MAX,
    ),
    (
        "maxCommandChainLength",
        "minecraft:max_command_sequence_length",
        0,
        i32::MAX,
    ),
    (
        "maxCommandForkCount",
        "minecraft:max_command_forks",
        0,
        i32::MAX,
    ),
    (
        "maxEntityCramming",
        "minecraft:max_entity_cramming",
        0,
        i32::MAX,
    ),
    (
        "minecartMaxSpeed",
        "minecraft:max_minecart_speed",
        i32::MIN,
        i32::MAX,
    ),
    (
        "playersNetherPortalCreativeDelay",
        "minecraft:players_nether_portal_creative_delay",
        0,
        i32::MAX,
    ),
    (
        "playersNetherPortalDefaultDelay",
        "minecraft:players_nether_portal_default_delay",
        0,
        i32::MAX,
    ),
    (
        "playersSleepingPercentage",
        "minecraft:players_sleeping_percentage",
        0,
        i32::MAX,
    ),
    (
        "randomTickSpeed",
        "minecraft:random_tick_speed",
        0,
        i32::MAX,
    ),
    (
        "snowAccumulationHeight",
        "minecraft:max_snow_accumulation_height",
        0,
        8,
    ),
    (
        "spawnRadius",
        "minecraft:respawn_radius",
        i32::MIN,
        i32::MAX,
    ),
];

fn level_uuids(data: &mut NbtMap) {
    use super::full_uuid::*;
    replace_uuid_string(data, "WanderingTraderId", "WanderingTraderId");
    if let Some(dimensions) = data.get_map_mut("DimensionData") {
        for (_, value) in dimensions.iter_mut() {
            if let Some(fight) = value
                .as_compound_mut()
                .and_then(|d| d.get_map_mut("DragonFight"))
            {
                replace_uuid_least_most(fight, "DragonUUID", "Dragon");
            }
        }
    }
    if let Some(events) = data.get_map_mut("CustomBossEvents") {
        for (_, value) in events.iter_mut() {
            if let Some(players) = value
                .as_compound_mut()
                .and_then(|e| e.get_list_of_mut("Players", ObjectType::Map))
            {
                // V2514: `getList("Players", MAP)`; a list holding anything but compounds is left as it is.
                let result: Vec<_> = players
                    .iter()
                    .filter_map(ValueExt::as_compound_ref)
                    .filter_map(|p| create_uuid_from_longs(p, "M", "L"))
                    .map(NbtValue::IntArray)
                    .collect();
                *players = result;
            }
        }
    }
}
fn restore_level_uuids(data: &mut NbtMap) {
    use super::full_uuid::*;
    restore_uuid_string(data, "WanderingTraderId", "WanderingTraderId");
    if let Some(dimensions) = data.get_map_mut("DimensionData") {
        for (_, value) in dimensions.iter_mut() {
            if let Some(fight) = value
                .as_compound_mut()
                .and_then(|d| d.get_map_mut("DragonFight"))
            {
                restore_uuid_least_most(fight, "DragonUUID", "Dragon");
            }
        }
    }
    if let Some(events) = data.get_map_mut("CustomBossEvents") {
        for (_, value) in events.iter_mut() {
            if let Some(players) = value
                .as_compound_mut()
                .and_then(|e| e.get_list_unchecked_mut("Players"))
            {
                for player in players {
                    if let NbtValue::IntArray(uuid) = player {
                        if uuid.len() == 4 {
                            let most = ((uuid[0] as i64) << 32) | uuid[1] as u32 as i64;
                            let least = ((uuid[2] as i64) << 32) | uuid[3] as u32 as i64;
                            let mut map = NbtMap::new();
                            map.set_i64("M", most);
                            map.set_i64("L", least);
                            *player = NbtValue::Compound(map);
                        }
                    }
                }
            }
        }
    }
}

/// `V4658` LEVEL: game rules move from their legacy string spellings to typed, namespaced values.
/// `Boolean.parseBoolean` is `"true".equalsIgnoreCase(text)`; `getString(key, default)` yields the default
/// only for an absent or non-string value.
fn game_rules(data: &mut NbtMap) {
    data.rename_key("GameRules", "game_rules");
    let Some(rules) = data.get_map_mut("game_rules") else {
        return;
    };
    let parse_boolean = |text: &JavaString| text.as_str().is_some_and(|s| s.eq_ignore_ascii_case("true"));
    let fire = rules.get_java_string("doFireTick").is_none_or(parse_boolean);
    let away = rules
        .get_java_string("allowFireTicksAwayFromPlayer")
        .is_some_and(parse_boolean);
    for key in [
        "spawnChunkRadius",
        "entitiesWithPassengersCanUsePortals",
        "gameLoopFunction",
        "doFireTick",
        "allowFireTicksAwayFromPlayer",
    ] {
        rules.take(key);
    }
    if !fire {
        rules.set_i32("minecraft:fire_spread_radius_around_player", 0);
    } else if away {
        rules.set_i32("minecraft:fire_spread_radius_around_player", -1);
    }
    for (old, new, invert) in BOOLEAN_RULES {
        if !rules.has_key(old) {
            continue;
        }
        let value = rules.get_java_string(old).is_some_and(parse_boolean) ^ invert;
        rules.take(old);
        rules.set_bool(*new, value);
    }
    for (old, new, min, max) in INTEGER_RULES {
        if !rules.has_key(old) {
            continue;
        }
        let value = rules.get_java_string(old).cloned().unwrap_or_default();
        rules.take(old);
        // `Mth.clamp(Integer.parseInt(value), min, max)`, else the text is kept as a string.
        match java_parse_int(&value) {
            Some(number) => rules.set_i32(*new, number.clamp(*min, *max)),
            None => rules.set_string(*new, value),
        }
    }
}
fn restore_game_rules(data: &mut NbtMap) {
    let Some(rules) = data.get_map_mut("game_rules") else {
        return;
    };
    // Two historical aliases map to command_blocks_work; the later name is canonical.
    for (old, new, invert) in BOOLEAN_RULES.iter().rev() {
        if !rules.has_key(new) {
            continue;
        }
        let value = rules.get_boolean(new).unwrap_or(false) ^ invert;
        rules.take(new);
        rules.set_string(*old, value.to_string());
    }
    for (old, new, _, _) in INTEGER_RULES {
        if !rules.has_key(new) {
            continue;
        }
        let value = rules.take(new).unwrap();
        match value {
            NbtValue::String(text) => rules.set_string(*old, text),
            _ => rules.set_string(
                *old,
                value.as_number().map_or(0, JavaNumber::long_value).to_string(),
            ),
        }
    }
    if let Some(radius) = rules.get_int("minecraft:fire_spread_radius_around_player") {
        rules.take("minecraft:fire_spread_radius_around_player");
        rules.set_string("doFireTick", (radius != 0).to_string());
        rules.set_string("allowFireTicksAwayFromPlayer", (radius < 0).to_string());
        if !matches!(radius, -1 | 0 | 128) {
            loss::report_loss(
                4658,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                format!(
                    "Legacy fire ticking cannot represent spread radius {radius}; restored the equivalent on/off controls"
                ),
            );
        }
    }
    data.rename_key("game_rules", "GameRules");
}

#[cfg(test)]
mod tests {
    use super::super::registry::{convert_level, convert_level_reverse};
    use super::*;

    #[test]
    fn legacy_generator_layers_flatten_and_parse_through_both_boundaries() {
        let mut level = NbtMap::new();
        level.set_string("generatorName", "flat");
        level.set_string(
            "generatorOptions",
            "2;7,2x3,2;1;village(size=3 distance=12),stronghold",
        );
        convert_level(&mut level, 1450, 1506);
        let options = level.get_map("generatorOptions").unwrap();
        assert_eq!(options.get_java_string("biome").and_then(nbt::JavaString::as_str), Some("minecraft:plains"));
        assert_eq!(
            options.get_list_unchecked("layers").unwrap()[1]
                .as_compound_ref()
                .unwrap()
                .get_int("height"),
            Some(2)
        );
        assert_eq!(
            options
                .get_map("structures")
                .unwrap()
                .get_map("village")
                .unwrap()
                .get_java_string("distance").and_then(nbt::JavaString::as_str),
            Some("12")
        );
        let report = convert_level_reverse(&mut level, 1506, 1450);
        assert!(report.is_empty(), "{}", report.summary());
        assert!(
            level
                .get_java_string("generatorOptions").and_then(nbt::JavaString::as_str)
                .unwrap()
                .starts_with("2;7:0,2x3:0,2:0;1;")
        );
    }

    #[test]
    fn flat_layer_inverse_reports_discarded_variant_properties() {
        let mut level = NbtMap::new();
        level.set_string("generatorName", "flat");
        level.set_string("generatorOptions", "minecraft:oak_stairs;1;");
        let report = convert_level_reverse(&mut level, 1451, 1450);
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].kind, LossKind::FlatteningAmbiguous);
        assert_eq!(report.entries[0].severity, Severity::Approximated);
        assert_eq!(
            flattening::flat_name_to_numeric("minecraft:grass_block"),
            Some((32, false))
        );
    }

    #[test]
    fn feature_flags_keep_provenance_and_restore_only_the_matching_flag() {
        let mut level = NbtMap::new();
        level.set_list(
            "enabled_features",
            vec![
                NbtValue::String("minecraft:vanilla".into()),
                NbtValue::String("minecraft:bundle".into()),
            ],
        );
        level.set_list(
            "removed_features",
            vec![NbtValue::String("minecraft:update_1_20".into())],
        );
        convert_level(&mut level, 4066, 4067);
        assert_eq!(level.get_list_unchecked("enabled_features").unwrap().len(), 1);
        assert_eq!(level.get_list_unchecked("removed_features").unwrap().len(), 2);
        let report = convert_level_reverse(&mut level, 4067, 4066);
        assert!(report.is_empty());
        assert_eq!(level.get_list_unchecked("enabled_features").unwrap().len(), 2);
        assert_eq!(level.get_list_unchecked("removed_features").unwrap().len(), 1);
    }

    #[test]
    fn spawn_and_border_cross_modern_schema_boundaries() {
        let mut level = NbtMap::new();
        level.set_i32("SpawnX", 125);
        level.set_i32("SpawnY", 64);
        level.set_i32("SpawnZ", -45);
        level.set_f32("SpawnAngle", 90.0);
        level.set_f64("BorderCenterX", 1.25);
        level.set_f64("BorderSize", 4096.0);
        convert_level(&mut level, 4543, 4548);
        assert_eq!(
            level.get_map("spawn").unwrap().get("pos"),
            Some(&NbtValue::IntArray(vec![125, 64, -45]))
        );
        assert_eq!(
            level.get_map("world_border").unwrap().get_double("center_x"),
            Some(1.25)
        );
        let report = convert_level_reverse(&mut level, 4548, 4543);
        assert!(report.is_empty());
        assert_eq!(level.get_int("SpawnX"), Some(125));
        assert_eq!(level.get_double("BorderSize"), Some(4096.0));
    }

    #[test]
    fn gamerules_preserve_unknown_and_invalid_numeric_values() {
        let mut rules = NbtMap::new();
        rules.set_string("doFireTick", "false");
        rules.set_string("disableRaids", "TRUE");
        rules.set_string("randomTickSpeed", "-7");
        rules.set_string("snowAccumulationHeight", "30");
        rules.set_string("maxCommandChainLength", "bad");
        rules.set_string("mod:custom", "opaque");
        let mut level = NbtMap::new();
        level.set_map("GameRules", rules);
        convert_level(&mut level, 4657, 4658);
        let rules = level.get_map("game_rules").unwrap();
        assert_eq!(
            rules.get_int("minecraft:fire_spread_radius_around_player"),
            Some(0)
        );
        assert_eq!(rules.get_boolean("minecraft:raids"), Some(false));
        assert_eq!(rules.get_int("minecraft:random_tick_speed"), Some(0));
        assert_eq!(
            rules.get_int("minecraft:max_snow_accumulation_height"),
            Some(8)
        );
        assert_eq!(
            rules.get_java_string("minecraft:max_command_sequence_length").and_then(nbt::JavaString::as_str),
            Some("bad")
        );
        let report = convert_level_reverse(&mut level, 4658, 4657);
        assert!(report.is_empty());
        let rules = level.get_map("GameRules").unwrap();
        assert_eq!(rules.get_java_string("mod:custom").and_then(nbt::JavaString::as_str), Some("opaque"));
        assert_eq!(rules.get_java_string("maxCommandChainLength").and_then(nbt::JavaString::as_str), Some("bad"));
    }

    fn first_flat_layer(options: &str) -> (Option<i32>, Option<String>, usize) {
        let mut level = NbtMap::new();
        level.set_string("generatorName", "flat");
        level.set_string("generatorOptions", options);
        convert_level(&mut level, 1505, 1506);
        let layers = level
            .get_map("generatorOptions")
            .and_then(|options| options.get_list_unchecked("layers"))
            .unwrap();
        let first = layers.first().and_then(ValueExt::as_compound_ref);
        (
            first.and_then(|layer| layer.get_int("height")),
            first
                .and_then(|layer| layer.get_java_string("block"))
                .and_then(JavaString::as_str)
                .map(str::to_owned),
            layers.len(),
        )
    }

    /// WC-015: V1506 reads a layer height with `Integer.parseInt`, which accepts any BMP decimal digit.
    #[test]
    fn flat_layer_heights_parse_java_decimal_digits() {
        let stone = Some("minecraft:stone".to_owned());
        assert_eq!(first_flat_layer("\u{0662}*minecraft:stone;1;"), (Some(2), stone.clone(), 1));
        assert_eq!(first_flat_layer("2*minecraft:stone;1;"), (Some(2), stone.clone(), 1));
        assert_eq!(first_flat_layer("\u{ff13}\u{0661}*minecraft:stone"), (Some(31), stone, 1));
        // A truly invalid count still voids every layer, as `getLayersInfoFromString` does.
        assert_eq!(first_flat_layer("x*minecraft:stone,minecraft:dirt;1;").2, 0);
        // A supplementary digit is a surrogate pair, never a Java digit.
        assert_eq!(first_flat_layer("\u{1d7d0}*minecraft:stone;1;").2, 0);
    }

    /// WC-015: V1451 reads the preset version, layer counts and numeric ids with `NumberUtils.toInt`.
    #[test]
    fn flat_preset_numbers_parse_java_decimal_digits() {
        let mut level = NbtMap::new();
        level.set_string("generatorName", "flat");
        level.set_string("generatorOptions", "\u{0662};\u{0662}x1;1;village");
        convert_level(&mut level, 1450, 1451);
        assert_eq!(
            level.get_java_string("generatorOptions").and_then(JavaString::as_str),
            Some("2*minecraft:stone;1;village")
        );
    }

    /// WC-015: V4658 integer game rules use `Integer.parseInt`; `getString(key, default)` keeps a present
    /// non-scalar string, which `Boolean.parseBoolean` reads as false.
    #[test]
    fn integer_gamerules_parse_java_decimal_digits_and_keep_present_text() {
        let mut rules = NbtMap::new();
        rules.set_string("randomTickSpeed", "\u{0663}");
        rules.set_string("doFireTick", JavaString::from_utf16(&[0xd800]));
        let mut level = NbtMap::new();
        level.set_map("GameRules", rules);
        convert_level(&mut level, 4657, 4658);
        let rules = level.get_map("game_rules").unwrap();
        assert_eq!(rules.get("minecraft:random_tick_speed"), Some(&NbtValue::Int(3)));
        assert_eq!(rules.get_int("minecraft:fire_spread_radius_around_player"), Some(0));
    }

    /// Opaque text in the preset's carried sections survives the V1451/V1506 boundaries exactly.
    #[test]
    fn flat_preset_sections_carry_non_scalar_java_text() {
        let structure = JavaString::concat(&[&"village(size=", &JavaString::from_utf16(&[0xd800]), &")"]);
        let mut level = NbtMap::new();
        level.set_string("generatorName", "flat");
        level.set_string("generatorOptions", JavaString::concat(&[&"2;7;1;", &structure]));
        convert_level(&mut level, 1450, 1506);
        let size = level
            .get_map("generatorOptions")
            .and_then(|options| options.get_map("structures"))
            .and_then(|structures| structures.get_map("village"))
            .and_then(|village| village.get_java_string("size"));
        assert_eq!(size, Some(&JavaString::from_utf16(&[0xd800])));
    }

    #[test]
    fn level_nested_player_inventory_is_converted_once() {
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:pottery_shard_archer");
        item.set_byte("Count", 1);
        let mut player = NbtMap::new();
        player.set_list("Inventory", vec![NbtValue::Compound(item)]);
        let mut level = NbtMap::new();
        level.set_map("Player", player);
        convert_level(&mut level, 3437, 3438);
        assert_eq!(
            level
                .get_map("Player")
                .unwrap()
                .get_list_unchecked("Inventory")
                .unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:archer_pottery_shard")
        );
    }

    #[test]
    fn uuid_arrays_in_boss_events_are_bit_exact() {
        let mut uuid = NbtMap::new();
        uuid.set_i64("M", i64::MIN);
        uuid.set_i64("L", -1);
        let mut event = NbtMap::new();
        event.set_list("Players", vec![NbtValue::Compound(uuid.clone())]);
        let mut events = NbtMap::new();
        events.set_map("test", event);
        let mut level = NbtMap::new();
        level.set_map("CustomBossEvents", events);
        level.set_string("WanderingTraderId", "12345678-1234-5678-9abc-def012345678");
        convert_level(&mut level, 2513, 2514);
        assert_eq!(
            level
                .get_map("CustomBossEvents")
                .unwrap()
                .get_map("test")
                .unwrap()
                .get_list_unchecked("Players")
                .unwrap()[0],
            NbtValue::IntArray(vec![i32::MIN, 0, -1, -1])
        );
        let report = convert_level_reverse(&mut level, 2514, 2513);
        assert!(report.is_empty());
        assert_eq!(
            level
                .get_map("CustomBossEvents")
                .unwrap()
                .get_map("test")
                .unwrap()
                .get_list_unchecked("Players")
                .unwrap()[0],
            NbtValue::Compound(uuid)
        );
        assert_eq!(
            level.get_java_string("WanderingTraderId").and_then(nbt::JavaString::as_str),
            Some("12345678-1234-5678-9abc-def012345678")
        );
    }
    #[test]
    fn modern_level_prepares_split_saved_data_without_truncating_times() {
        let mut level = NbtMap::new();
        let ticks = 9_007_199_254_740_991_i64;
        level.set_i64("Time", ticks);
        level.set_i64("DayTime", ticks - 55);
        level.set_byte("Difficulty", 3);
        level.set_bool("hardcore", true);
        level.set_bool("DifficultyLocked", true);
        level.set_i32("clearWeatherTime", 300);
        level.set_i32("rainTime", 700);
        level.set_bool("raining", true);
        let mut event = NbtMap::new();
        event.set_string("Name", "test");
        event.set_i64("TriggerTime", ticks);
        let mut callback = NbtMap::new();
        callback.set_string("Type", "minecraft:function");
        callback.set_string("Name", "test:foo");
        event.set_map("Callback", callback);
        level.set_list("ScheduledEvents", vec![NbtValue::Compound(event)]);
        let mut generation = NbtMap::new();
        generation.set_bool("generate_features", false);
        level.set_map("WorldGenSettings", generation);
        convert_level(&mut level, 4765, 4771);
        assert_eq!(
            level
                .get_map("world_clocks")
                .unwrap()
                .get_map("minecraft:overworld")
                .unwrap()
                .get_long("total_ticks"),
            Some(ticks - 55)
        );
        assert_eq!(
            level
                .get_map("weather_data")
                .unwrap()
                .get_int("clear_weather_time"),
            Some(300)
        );
        assert_eq!(
            level
                .get_map("difficulty_settings")
                .unwrap()
                .get_java_string("difficulty").and_then(nbt::JavaString::as_str),
            Some("hard")
        );
        assert_eq!(
            level
                .get_map("world_gen_settings")
                .unwrap()
                .get_boolean("generate_structures"),
            Some(false)
        );
        let report = convert_level_reverse(&mut level, 4771, 4765);
        assert!(report.is_empty(), "{}", report.summary());
        assert_eq!(level.get_long("DayTime"), Some(ticks - 55));
        assert_eq!(level.get_boolean("raining"), Some(true));
        assert_eq!(level.get_int("Difficulty"), Some(3));
        assert_eq!(
            level.get_list_unchecked("ScheduledEvents").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_long("TriggerTime"),
            Some(ticks)
        );
        assert_eq!(
            level
                .get_map("WorldGenSettings")
                .unwrap()
                .get_boolean("generate_features"),
            Some(false)
        );
    }

    #[test]
    fn malformed_buffet_generator_is_a_checked_conversion_error() {
        use super::super::registry::{ConversionType, convert_data};
        let mut level = NbtMap::new();
        level.set_string("generatorName", "buffet");
        level.set_string("generatorOptions", "{broken");
        let error = convert_data(ConversionType::Level, &mut level, 1505, 1506).unwrap_err();
        assert!(error.to_string().contains("Invalid buffet"));
    }

    #[test]
    fn buffet_numbers_match_java_narrowing_without_float_rounding() {
        assert_eq!(json_number("1"), NbtValue::Byte(1));
        assert_eq!(json_number("128"), NbtValue::Short(128));
        assert_eq!(json_number("32768"), NbtValue::Int(32768));
        assert_eq!(
            json_number("9223372036854775807.0"),
            NbtValue::Long(i64::MAX)
        );
        assert_eq!(
            json_number("-9223372036854775808e0"),
            NbtValue::Long(i64::MIN)
        );
        assert_eq!(json_number("12300e-2"), NbtValue::Byte(123));
        assert_eq!(json_number("0.5"), NbtValue::Float(0.5));
        assert_eq!(json_number("0.1"), NbtValue::Double(0.1));
    }

    #[test]
    fn buffet_json_roundtrip_keeps_long_precision() {
        let mut level = NbtMap::new();
        level.set_string("generatorName", "buffet");
        level.set_string(
            "generatorOptions",
            r#"{"seed":9223372036854775807,"biome_source":{"type":"minecraft:fixed"}}"#,
        );
        convert_level(&mut level, 1505, 1506);
        assert_eq!(
            level.get_map("generatorOptions").unwrap().get_long("seed"),
            Some(i64::MAX)
        );
        let report = convert_level_reverse(&mut level, 1506, 1505);
        assert!(report.is_empty());
        assert!(
            level
                .get_java_string("generatorOptions").and_then(nbt::JavaString::as_str)
                .unwrap()
                .contains("9223372036854775807")
        );
    }
}

fn world_clocks(data: &mut NbtMap) {
    let day = data
        .get_long("DayTime")
        .or_else(|| data.get_long("Time"))
        .unwrap_or(0);
    data.take("DayTime");
    let mut overworld = NbtMap::new();
    overworld.set_i64("total_ticks", day);
    overworld.set_bool("paused", false);
    let mut clocks = NbtMap::new();
    clocks.set_map("minecraft:overworld", overworld);
    data.set_map("world_clocks", clocks);
}
fn restore_world_clocks(data: &mut NbtMap) {
    let Some(NbtValue::Compound(clocks)) = data.take("world_clocks") else {
        return;
    };
    if let Some(overworld) = clocks.get_map("minecraft:overworld") {
        data.set_i64("DayTime", overworld.get_long("total_ticks").unwrap_or(0));
        if overworld.get_boolean("paused").unwrap_or(false) {
            loss::report_loss(
                4766,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "Legacy DayTime cannot preserve a paused world clock",
            );
        }
    }
    if clocks.iter().any(|(k, _)| k != "minecraft:overworld") {
        loss::report_loss(
            4766,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "Legacy worlds cannot preserve clocks outside the overworld",
        );
    }
}
fn difficulty(data: &mut NbtMap) {
    let name = match data.get_int("Difficulty").unwrap_or(2) {
        0 => "peaceful",
        1 => "easy",
        3 => "hard",
        _ => "normal",
    };
    let mut settings = NbtMap::new();
    settings.set_string("difficulty", name);
    settings.set_bool("hardcore", data.get_boolean("hardcore").unwrap_or(false));
    settings.set_bool("locked", data.get_boolean("DifficultyLocked").unwrap_or(false));
    for key in ["Difficulty", "hardcore", "DifficultyLocked"] {
        data.take(key);
    }
    data.set_map("difficulty_settings", settings);
}
fn restore_difficulty(data: &mut NbtMap) {
    let Some(NbtValue::Compound(settings)) = data.take("difficulty_settings") else {
        return;
    };
    let id = match settings.get_java_string("difficulty") {
        None => 2,
        Some(name) => match name.as_str() {
            Some("peaceful") => 0,
            Some("easy") => 1,
            Some("hard") => 3,
            Some("normal") => 2,
            _ => {
                loss::report_loss(
                    4771,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    format!("Unknown difficulty {} replaced by normal", name.diagnostic()),
                );
                2
            }
        },
    };
    data.set_byte("Difficulty", id);
    data.set_bool("hardcore", settings.get_boolean("hardcore").unwrap_or(false));
    data.set_bool(
        "DifficultyLocked",
        settings.get_boolean("locked").unwrap_or(false),
    );
}
const DRAGON_FIELDS: &[(&str, &str)] = &[
    ("NeedsStateScanning", "needs_state_scanning"),
    ("DragonKilled", "dragon_killed"),
    ("PreviouslyKilled", "previously_killed"),
    ("Dragon", "dragon_uuid"),
    ("ExitPortalLocation", "exit_portal_location"),
    ("Gateways", "gateways"),
];
fn prepare_saved_data(data: &mut NbtMap) {
    data.rename_key("DragonFight", "dragon_fight");
    if let Some(fight) = data.get_map_mut("dragon_fight") {
        for (old, new) in DRAGON_FIELDS {
            fight.rename_key(old, new);
        }
        if fight.get_boolean("IsRespawning").unwrap_or(false) {
            fight.set_string("respawn_stage", "start");
            fight.set_i32("respawn_time", 0);
        }
        fight.take("IsRespawning");
    }
    let mut trader = NbtMap::new();
    trader.set_i32(
        "spawn_delay",
        data.get_int("WanderingTraderSpawnDelay").unwrap_or(24_000),
    );
    trader.set_i32(
        "spawn_chance",
        data.get_int("WanderingTraderSpawnChance").unwrap_or(25),
    );
    for key in [
        "WanderingTraderSpawnDelay",
        "WanderingTraderSpawnChance",
        "WanderingTraderId",
    ] {
        data.take(key);
    }
    data.set_map("wandering_trader_migration_data", trader);
    let mut weather = NbtMap::new();
    for (old, new, boolean) in WEATHER_FIELDS {
        if *boolean {
            weather.set_bool(*new, data.get_boolean(old).unwrap_or(false));
        } else {
            weather.set_i32(*new, data.get_int(old).unwrap_or(0));
        }
        data.take(old);
    }
    data.set_map("weather_data", weather);
    let events = match data.take("ScheduledEvents") {
        Some(NbtValue::List(events)) => events,
        _ => Default::default(),
    };
    let mut events: Vec<_> = events.into();
    for event in &mut events {
        if let Some(event) = event.as_compound_mut() {
            event.rename_key("Name", "id");
            event.rename_key("TriggerTime", "trigger_time");
            event.rename_key("Callback", "callback");
            if let Some(callback) = event.get_map_mut("callback") {
                callback.rename_key("Type", "type");
                callback.rename_key("Name", "id");
            }
        }
    }
    let mut scheduled = NbtMap::new();
    scheduled.set_list("events", events);
    data.set_map("scheduled_events", scheduled);
    data.rename_key("WorldGenSettings", "world_gen_settings");
}
fn restore_prepared_saved_data(data: &mut NbtMap) {
    data.rename_key("dragon_fight", "DragonFight");
    if let Some(fight) = data.get_map_mut("DragonFight") {
        for (old, new) in DRAGON_FIELDS {
            fight.rename_key(new, old);
        }
        if fight.has_key("respawn_stage") {
            if fight.get_java_string("respawn_stage").and_then(nbt::JavaString::as_str) != Some("start")
                || fight.get_int("respawn_time").unwrap_or(0) != 0
            {
                loss::report_loss(
                    4771,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    "Legacy dragon respawn restarts in the initial respawn stage",
                );
            }
            fight.set_bool("IsRespawning", true);
            fight.take("respawn_stage");
            fight.take("respawn_time");
        }
    }
    if let Some(NbtValue::Compound(trader)) = data.take("wandering_trader_migration_data") {
        data.set_i32(
            "WanderingTraderSpawnDelay",
            trader.get_int("spawn_delay").unwrap_or(24_000),
        );
        data.set_i32(
            "WanderingTraderSpawnChance",
            trader.get_int("spawn_chance").unwrap_or(25),
        );
    }
    if let Some(NbtValue::Compound(weather)) = data.take("weather_data") {
        for (old, new, boolean) in WEATHER_FIELDS {
            if *boolean {
                data.set_bool(*old, weather.get_boolean(new).unwrap_or(false));
            } else {
                data.set_i32(*old, weather.get_int(new).unwrap_or(0));
            }
        }
    }
    if let Some(NbtValue::Compound(mut scheduled)) = data.take("scheduled_events") {
        if let Some(NbtValue::List(mut events)) = scheduled.take("events") {
            for event in events.iter_mut() {
                if let Some(event) = event.as_compound_mut() {
                    event.rename_key("id", "Name");
                    event.rename_key("trigger_time", "TriggerTime");
                    event.rename_key("callback", "Callback");
                    if let Some(callback) = event.get_map_mut("Callback") {
                        callback.rename_key("type", "Type");
                        callback.rename_key("id", "Name");
                    }
                }
            }
            data.set_list("ScheduledEvents", events);
        }
    }
    data.rename_key("world_gen_settings", "WorldGenSettings");
}
