//! World generator schemas, including legacy settings, 1.18 height migration and
//! nested biome/block identities. The versioned walker is shared in both directions.
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;

use super::helpers::correct_namespace;
use super::loss::{self, LossKind, Severity};
use super::registry::{Registry, RegistryBuilder};
use super::java_text::java_parse_int;
use super::types::{MapExt, ObjectType, ValueExt};
use super::version::{EncodedVersion, SAVED_DATA_PREPARATION_VERSION};
use super::walker::{convert_value, convert_value_list};

const OVERWORLD: &str = "minecraft:overworld";
const NETHER: &str = "minecraft:the_nether";
const END: &str = "minecraft:the_end";
const NOISE: &str = "minecraft:noise";
const FLAT: &str = "minecraft:flat";
const MULTI_NOISE: &str = "minecraft:multi_noise";
const LAYERED: &str = "minecraft:vanilla_layered";
const HEIGHT_FLAG: &str = "has_increased_height_already";
const STRUCTURE_DEFAULTS: &[(&str, i32, i32, i32)] = &[
    ("minecraft:village", 32, 8, 10_387_312),
    ("minecraft:desert_pyramid", 32, 8, 14_357_617),
    ("minecraft:igloo", 32, 8, 14_357_618),
    ("minecraft:jungle_pyramid", 32, 8, 14_357_619),
    ("minecraft:swamp_hut", 32, 8, 14_357_620),
    ("minecraft:pillager_outpost", 32, 8, 165_745_296),
    ("minecraft:monument", 32, 5, 10_387_313),
    ("minecraft:endcity", 20, 11, 10_387_313),
    ("minecraft:mansion", 80, 20, 10_387_319),
];

pub(super) fn noise(seed: i64, settings: &str, biome_source: NbtMap) -> NbtMap {
    let mut map = NbtMap::new();
    map.set_string("type", NOISE);
    map.set_i64("seed", seed);
    map.set_string("settings", settings);
    map.set_map("biome_source", biome_source);
    map
}

fn layered(seed: i64, legacy: bool, large: bool) -> NbtMap {
    let mut map = NbtMap::new();
    map.set_string("type", LAYERED);
    map.set_i64("seed", seed);
    map.set_bool("large_biomes", large);
    if legacy {
        map.set_bool("legacy_biome_init_layer", true);
    }
    map
}

pub(super) fn default_overworld(seed: i64) -> NbtMap {
    noise(seed, OVERWORLD, layered(seed, false, false))
}

pub(super) fn vanilla_dimensions(seed: i64, generator: NbtMap, caves: bool) -> NbtMap {
    let mut dimensions = NbtMap::new();
    let mut overworld = NbtMap::new();
    overworld.set_string(
        "type",
        if caves {
            "minecraft:overworld_caves"
        } else {
            OVERWORLD
        },
    );
    overworld.set_map("generator", generator);
    dimensions.set_map(OVERWORLD, overworld);
    for (id, settings, biome_type, preset) in [
        (
            NETHER,
            "minecraft:nether",
            MULTI_NOISE,
            Some("minecraft:nether"),
        ),
        (END, "minecraft:end", "minecraft:the_end", None),
    ] {
        let mut dimension = NbtMap::new();
        dimension.set_string("type", id);
        let mut biome = NbtMap::new();
        biome.set_string("type", biome_type);
        biome.set_i64("seed", seed);
        if let Some(preset) = preset {
            biome.set_string("preset", preset);
        }
        dimension.set_map("generator", noise(seed, settings, biome));
        dimensions.set_map(id, dimension);
    }
    dimensions
}

fn default_layers() -> Vec<NbtValue> {
    [
        (1, "minecraft:bedrock"),
        (2, "minecraft:dirt"),
        (1, "minecraft:grass_block"),
    ]
    .into_iter()
    .map(|(height, block)| {
        let mut layer = NbtMap::new();
        layer.set_i32("height", height);
        layer.set_string("block", block);
        NbtValue::Compound(layer)
    })
    .collect()
}

/// `V2550.getInt(value, dfl, minVal)`: `Math.max(minVal, NumberUtils.toInt(value, dfl))`, where a missing
/// or non-string value (`getString` is null) and unparseable text both take the default.
fn parse_int(value: Option<&JavaString>, default: i32, minimum: i32) -> i32 {
    value
        .and_then(java_parse_int)
        .unwrap_or(default)
        .max(minimum)
}

fn structure_config(id: &str) -> (i32, i32, i32) {
    let (_, spacing, separation, salt) = STRUCTURE_DEFAULTS
        .iter()
        .find(|(name, ..)| *name == id)
        .unwrap();
    (*spacing, *separation, *salt)
}

/// `V2550.fixFlatStructures`. Any key under `stronghold` enables it; only the named keys of the named
/// structures change a placement.
fn flat_structures(options: Option<&NbtMap>) -> NbtMap {
    let mut stronghold = options.is_none();
    let mut distance = 32;
    let mut spread = 3;
    let mut count = 128;
    let mut structures = BTreeMap::new();
    if options.is_none() {
        structures.insert("minecraft:village", structure_config("minecraft:village"));
    }
    if let Some(old) = options.and_then(|o| o.get_map("structures")) {
        for (name, value) in old.iter() {
            let Some(values) = value.as_compound_ref() else {
                continue;
            };
            let Some(name) = name.as_str() else { continue };
            for (key, value) in values.iter() {
                let key = key.as_str();
                let value = value.as_java_string();
                if name == "stronghold" {
                    stronghold = true;
                    match key {
                        Some("distance") => distance = parse_int(value, distance, 1),
                        Some("spread") => spread = parse_int(value, spread, 1),
                        Some("count") => count = parse_int(value, count, 1),
                        _ => {}
                    }
                    continue;
                }
                let Some(key) = key else { continue };
                let ids: &[&str] = match (key, name) {
                    ("distance", "village") => &["minecraft:village"],
                    ("distance", "biome_1") => &[
                        "minecraft:desert_pyramid",
                        "minecraft:igloo",
                        "minecraft:jungle_pyramid",
                        "minecraft:swamp_hut",
                        "minecraft:pillager_outpost",
                    ],
                    ("distance", "endcity") => &["minecraft:endcity"],
                    ("distance", "mansion") => &["minecraft:mansion"],
                    ("spacing", "oceanmonument") => &["minecraft:monument"],
                    _ => &[],
                };
                for &id in ids {
                    let config = structures.entry(id).or_insert_with(|| structure_config(id));
                    config.0 = parse_int(
                        value,
                        config.0,
                        if matches!(name, "village" | "biome_1") {
                            9
                        } else {
                            1
                        },
                    );
                }
                // Preserve V2550's exact ocean-monument behavior: the legacy
                // separation parameter becomes spacing, retaining separation=5.
                if name == "oceanmonument" && matches!(key, "distance" | "separation") {
                    let config = structures
                        .entry("minecraft:monument")
                        .or_insert_with(|| structure_config("minecraft:monument"));
                    config.0 = parse_int(value, config.1, 1);
                }
            }
        }
    }
    let mut serialized = NbtMap::new();
    for (id, (spacing, separation, salt)) in structures {
        let mut config = NbtMap::new();
        config.set_i32("spacing", spacing);
        config.set_i32("separation", separation);
        config.set_i32("salt", salt);
        serialized.set_map(id, config);
    }
    let mut result = NbtMap::new();
    result.set_map("structures", serialized);
    if stronghold {
        let mut config = NbtMap::new();
        config.set_i32("distance", distance);
        config.set_i32("spread", spread);
        config.set_i32("count", count);
        result.set_map("stronghold", config);
    }
    result
}

fn legacy_to_dimensions(data: &mut NbtMap) {
    let seed = data.get_long("RandomSeed").unwrap_or(0);
    let name = data.get_java_string("generatorName").and_then(nbt::JavaString::as_str).map(str::to_lowercase);
    let legacy_options = data
        .get_java_string("legacy_custom_options")
        .cloned()
        .or_else(|| {
            (name.as_deref() == Some("customized"))
                .then(|| data.get_java_string("generatorOptions").cloned())
                .flatten()
        });
    let mut caves = false;
    let generator = match name.as_deref() {
        None | Some("customized") => default_overworld(seed),
        Some("flat") => {
            let options = data.take("generatorOptions");
            let options = options.as_ref().and_then(ValueExt::as_compound_ref);
            let mut settings = NbtMap::new();
            settings.set_map("structures", flat_structures(options));
            // `getList("layers", MAP)`: a list of anything but layer compounds takes the default layers.
            let layers = options
                .and_then(|o| o.get_list_of("layers", ObjectType::Map))
                .map_or_else(default_layers, <[NbtValue]>::to_vec);
            settings.set_list("layers", layers);
            settings.set_string(
                "biome",
                options
                    .and_then(|o| o.get_java_string("biome"))
                    .cloned()
                    .unwrap_or_else(|| "minecraft:plains".into()),
            );
            let mut generator = NbtMap::new();
            generator.set_string("type", FLAT);
            generator.set_map("settings", settings);
            generator
        }
        Some("debug_all_block_states") => {
            let mut generator = NbtMap::new();
            generator.set_string("type", "minecraft:debug");
            generator
        }
        Some("buffet") => {
            let options = data.get_map("generatorOptions");
            let settings = match options
                .and_then(|o| o.get_map("chunk_generator"))
                .and_then(|g| g.get_java_string("type").and_then(nbt::JavaString::as_str))
            {
                Some("minecraft:caves") => {
                    caves = true;
                    "minecraft:caves"
                }
                Some("minecraft:floating_islands") => "minecraft:floating_islands",
                _ => OVERWORLD,
            };
            let mut biome = options
                .and_then(|o| o.get_map("biome_source"))
                .cloned()
                .unwrap_or_else(|| {
                    let mut map = NbtMap::new();
                    map.set_string("type", "minecraft:fixed");
                    map
                });
            if biome.get_java_string("type").and_then(nbt::JavaString::as_str) == Some("minecraft:fixed") {
                let id = biome
                    .get_map("options")
                    .and_then(|o| o.get_list_of("biomes", ObjectType::String))
                    .and_then(|b| b.first())
                    .and_then(ValueExt::as_java_string)
                    .cloned()
                    .unwrap_or_else(|| "minecraft:ocean".into());
                biome.take("options");
                biome.set_string("biome", id);
            }
            noise(seed, settings, biome)
        }
        Some(name) => noise(
            seed,
            if name == "amplified" {
                "minecraft:amplified"
            } else {
                OVERWORLD
            },
            layered(
                seed,
                name == "default_1_1"
                    || name == "default" && data.get_int("generatorVersion").unwrap_or(0) == 0,
                name == "largebiomes",
            ),
        ),
    };
    let mut result = NbtMap::new();
    result.set_i64("seed", seed);
    result.set_bool(
        "generate_features",
        data.get_boolean("MapFeatures").unwrap_or(true),
    );
    result.set_bool("bonus_chest", data.get_boolean("BonusChest").unwrap_or(false));
    result.set_map("dimensions", vanilla_dimensions(seed, generator, caves));
    if let Some(options) = legacy_options {
        result.set_string("legacy_custom_options", options);
    }
    *data = result;
}

fn overworld_generator(data: &mut NbtMap) -> Option<&mut NbtMap> {
    data.get_map_mut("dimensions")?
        .get_map_mut(OVERWORLD)?
        .get_map_mut("generator")
}

fn increase_height(data: &mut NbtMap) {
    let no_flag = !data.has_key(HEIGHT_FLAG);
    let increased = data.get_boolean(HEIGHT_FLAG).unwrap_or(true);
    data.take(HEIGHT_FLAG);
    let Some(generator) = overworld_generator(data) else {
        return;
    };
    match generator.get_java_string("type").and_then(nbt::JavaString::as_str) {
        Some(NOISE) => {
            let Some(biome) = generator.get_map_mut("biome_source") else {
                return;
            };
            let source_type = biome.get_java_string("type").and_then(nbt::JavaString::as_str);
            let large =
                if source_type == Some(LAYERED) || no_flag && source_type == Some(MULTI_NOISE) {
                    let large = biome.get_boolean("large_biomes").unwrap_or(false);
                    let mut updated = NbtMap::new();
                    updated.set_string("preset", OVERWORLD);
                    updated.set_string("type", MULTI_NOISE);
                    *biome = updated;
                    large
                } else {
                    false
                };
            if large && generator.get_java_string("settings").and_then(nbt::JavaString::as_str) == Some(OVERWORLD) {
                generator.set_string("settings", "minecraft:large_biomes");
            }
        }
        Some(FLAT) if !increased => {
            // `updateLayers(settings.getList("layers", MAP))`.
            if let Some(layers) = generator
                .get_map_mut("settings")
                .and_then(|s| s.get_list_of_mut("layers", ObjectType::Map))
            {
                let mut air = NbtMap::new();
                air.set_i32("height", 64);
                air.set_string("block", "minecraft:air");
                layers.insert(0, NbtValue::Compound(air));
            }
        }
        _ => {}
    }
}

fn walk_worldgen(
    reg: &Registry,
    data: &mut NbtMap,
    from: EncodedVersion,
    to: EncodedVersion,
    preset: bool,
) {
    let Some(dimensions) = data.get_map_mut("dimensions") else {
        return;
    };
    for (_, dimension) in dimensions.iter_mut() {
        let Some(generator) = dimension
            .as_compound_mut()
            .and_then(|d| d.get_map_mut("generator"))
        else {
            continue;
        };
        match generator.get_java_string("type").and_then(nbt::JavaString::as_str) {
            Some(FLAT) => {
                let Some(settings) = generator.get_map_mut("settings") else {
                    continue;
                };
                convert_value(&reg.biome, settings, "biome", from, to);
                if let Some(layers) = settings.get_list_unchecked_mut("layers") {
                    for layer in layers {
                        if let Some(layer) = layer.as_compound_mut() {
                            convert_value(&reg.block_name, layer, "block", from, to);
                        }
                    }
                }
            }
            Some(NOISE) => {
                if let Some(settings) = generator.get_map_mut("settings") {
                    for key in ["default_block", "default_fluid"] {
                        if let Some(state) = settings.get_map_mut(key) {
                            reg.block_state.convert(reg, state, from, to);
                        } else {
                            convert_value(&reg.block_name, settings, key, from, to);
                        }
                    }
                }
                let Some(biome) = generator.get_map_mut("biome_source") else {
                    continue;
                };
                match biome.get_java_string("type").and_then(nbt::JavaString::as_str) {
                    Some("minecraft:fixed") => convert_value(&reg.biome, biome, "biome", from, to),
                    Some(MULTI_NOISE) => {
                        if preset {
                            convert_value(
                                &reg.multi_noise_biome_source_parameter_list,
                                biome,
                                "preset",
                                from,
                                to,
                            );
                        }
                        if let Some(biomes) = biome.get_list_unchecked_mut("biomes") {
                            for entry in biomes {
                                if let Some(entry) = entry.as_compound_mut() {
                                    convert_value(&reg.biome, entry, "biome", from, to);
                                }
                            }
                        }
                    }
                    Some("minecraft:checkerboard") => {
                        convert_value_list(&reg.biome, biome, "biomes", from, to)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn validate_dimension_types(data: &NbtMap) {
    if let Some(dimensions) = data.get_map("dimensions") {
        for (key, dimension) in dimensions.iter() {
            if dimension
                .as_compound_ref()
                .is_none_or(|d| !d.has_key("type"))
            {
                loss::report_error(format!(
                    "World generation dimension {key:?} has no type; this old custom world cannot be converted"
                ));
            }
        }
    }
}

fn update_placements(data: &mut NbtMap, reverse: bool) {
    let Some(dimensions) = data.get_map_mut("dimensions") else {
        return;
    };
    for (_, dimension) in dimensions.iter_mut() {
        let Some(structures) = dimension
            .as_compound_mut()
            .and_then(|d| d.get_map_mut("generator"))
            .and_then(|g| g.get_map_mut("settings"))
            .and_then(|s| s.get_map_mut("structures"))
        else {
            continue;
        };
        let previous = std::mem::take(structures);
        if reverse {
            let mut placements = NbtMap::new();
            let mut stronghold = None;
            for (id, mut value) in previous {
                let is_stronghold = id.as_str() == Some("minecraft:stronghold");
                if let Some(config) = value.as_compound_mut() {
                    if let Some(kind) = config.take("type") {
                        let expected = if is_stronghold {
                            "minecraft:concentric_rings"
                        } else {
                            "minecraft:random_spread"
                        };
                        if kind
                            .as_java_string()
                            .and_then(JavaString::as_str)
                            .is_none_or(|kind| correct_namespace(kind) != expected)
                        {
                            loss::report_loss(
                                2967,
                                LossKind::UnsupportedInTarget,
                                Severity::Loss,
                                "Structure placement type has no equivalent in the legacy structure settings",
                            );
                        }
                    }
                }
                if is_stronghold {
                    stronghold = Some(value);
                } else {
                    placements.set_generic(id, value);
                }
            }
            structures.set_map("structures", placements);
            if let Some(stronghold) = stronghold {
                structures.set_generic("stronghold", stronghold);
            }
        } else {
            let mut previous = previous;
            let mut placements = match previous.take("structures") {
                Some(NbtValue::Compound(placements)) => placements,
                _ => NbtMap::new(),
            };
            for (_, value) in placements.iter_mut() {
                if let Some(config) = value.as_compound_mut() {
                    config.set_string("type", "minecraft:random_spread");
                }
            }
            if let Some(mut stronghold) = previous.take("stronghold") {
                if let Some(config) = stronghold.as_compound_mut() {
                    config.set_string("type", "minecraft:concentric_rings");
                }
                placements.set_generic("minecraft:stronghold", stronghold);
            }
            if !previous.is_empty() {
                loss::report_loss(
                    2967,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    "Additional legacy structure-settings wrapper fields have no flattened placement representation",
                );
            }
            *structures = placements;
        }
    }
}

fn decrease_height(data: &mut NbtMap) {
    data.set_bool(HEIGHT_FLAG, false);
    let seed = data.get_long("seed").unwrap_or(0);
    let Some(generator) = overworld_generator(data) else {
        return;
    };
    match generator.get_java_string("type").and_then(nbt::JavaString::as_str) {
        Some(NOISE) => {
            let large = generator.get_java_string("settings").and_then(nbt::JavaString::as_str) == Some("minecraft:large_biomes");
            let Some(biome) = generator.get_map_mut("biome_source") else {
                return;
            };
            if biome.get_java_string("type").and_then(nbt::JavaString::as_str) == Some(MULTI_NOISE)
                && biome.get_java_string("preset").and_then(nbt::JavaString::as_str) == Some(OVERWORLD)
            {
                if biome.len() != 2 {
                    loss::report_loss(
                        2832,
                        LossKind::Other,
                        Severity::Loss,
                        "Additional overworld biome source fields have no vanilla-layered representation",
                    );
                }
                *biome = layered(seed, false, large);
                if large {
                    generator.set_string("settings", OVERWORLD);
                }
                loss::report_loss(
                    2832,
                    LossKind::FingerprintCollapse,
                    Severity::Approximated,
                    "Restored overworld layered biome generator; its legacy initialization flag was not retained by 1.18",
                );
            }
        }
        Some(FLAT) => {
            if let Some(layers) = generator
                .get_map_mut("settings")
                .and_then(|s| s.get_list_unchecked_mut("layers"))
            {
                let inserted = layers
                    .first()
                    .and_then(ValueExt::as_compound_ref)
                    .is_some_and(|l| {
                        l.get_java_string("block").and_then(nbt::JavaString::as_str) == Some("minecraft:air")
                            && l.get_int("height") == Some(64)
                            && l.len() == 2
                    });
                if inserted {
                    layers.remove(0);
                    loss::report_loss(
                        2832,
                        LossKind::FingerprintCollapse,
                        Severity::Approximated,
                        "Removed the 64-block air base introduced during the 1.18 flat-world height migration",
                    );
                } else {
                    // A native 1.18 flat world lacks the generated air prefix.
                    // Mark it already extended so future forward conversion is stable.
                    data.set_bool(HEIGHT_FLAG, true);
                }
            }
        }
        _ => {}
    }
}

fn reverse_flat_structures(settings: &NbtMap) -> NbtMap {
    let mut result = NbtMap::new();
    let Some(wrapped) = settings.get_map("structures") else {
        return result;
    };
    if let Some(stronghold) = wrapped.get_map("stronghold") {
        let mut legacy = NbtMap::new();
        for key in ["distance", "spread", "count"] {
            if let Some(value) = stronghold.get_int(key) {
                legacy.set_string(key, value.to_string());
            }
        }
        result.set_map("stronghold", legacy);
    }
    if let Some(structures) = wrapped.get_map("structures") {
        for (id, config) in structures.iter() {
            let Some(config) = config.as_compound_ref() else {
                continue;
            };
            let name = match id.as_str() {
                Some("minecraft:village") => "village",
                Some(
                    "minecraft:desert_pyramid"
                    | "minecraft:igloo"
                    | "minecraft:jungle_pyramid"
                    | "minecraft:swamp_hut"
                    | "minecraft:pillager_outpost",
                ) => "biome_1",
                Some("minecraft:monument") => "oceanmonument",
                Some("minecraft:endcity") => "endcity",
                Some("minecraft:mansion") => "mansion",
                _ => {
                    loss::report_loss(
                        2550,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        format!("Flat structure {id:?} has no legacy generator option"),
                    );
                    continue;
                }
            };
            let mut legacy = NbtMap::new();
            legacy.set_string(
                if name == "oceanmonument" {
                    "spacing"
                } else {
                    "distance"
                },
                config.get_int("spacing").unwrap_or(32).to_string(),
            );
            if let Some(previous) = result.get_map(name) {
                if previous != &legacy {
                    loss::report_loss(
                        2550,
                        LossKind::FingerprintCollapse,
                        Severity::Loss,
                        "Different biome_1 structure spacings collapse to one legacy setting",
                    );
                }
            }
            result.set_map(name, legacy);
            if let Some((_, _, expected_sep, expected_salt)) = id
                .as_str()
                .and_then(|id| STRUCTURE_DEFAULTS.iter().find(|(name, ..)| *name == id))
            {
                if config.get_int("separation") != Some(*expected_sep)
                    || config.get_int("salt") != Some(*expected_salt)
                {
                    loss::report_loss(
                        2550,
                        LossKind::FingerprintCollapse,
                        Severity::Loss,
                        format!(
                            "Flat structure {id:?} uses custom separation or salt unavailable in legacy options"
                        ),
                    );
                }
            }
        }
    }
    result
}

fn dimensions_to_legacy(data: &mut NbtMap) {
    let seed = data.get_long("seed").unwrap_or(0);
    let mut result = NbtMap::new();
    result.set_i64("RandomSeed", seed);
    result.set_bool(
        "MapFeatures",
        data.get_boolean("generate_features").unwrap_or(true),
    );
    result.set_bool("BonusChest", data.get_boolean("bonus_chest").unwrap_or(false));
    let Some(dimensions) = data.get_map("dimensions") else {
        result.set_string("generatorName", "default");
        result.set_i32("generatorVersion", 1);
        *data = result;
        return;
    };
    let generator = dimensions
        .get_map(OVERWORLD)
        .and_then(|d| d.get_map("generator"));
    let mut name = "default";
    let mut version = 1;
    let mut options = None;
    if let Some(generator) = generator {
        match generator.get_java_string("type").and_then(nbt::JavaString::as_str) {
            Some(FLAT) => {
                name = "flat";
                if let Some(settings) = generator.get_map("settings") {
                    let mut old = NbtMap::new();
                    if let Some(layers) = settings.get_list_unchecked("layers") {
                        old.set_list("layers", layers.to_vec());
                    }
                    if let Some(biome) = settings.get_java_string("biome") {
                        old.set_string("biome", biome);
                    }
                    old.set_map("structures", reverse_flat_structures(settings));
                    options = Some(old);
                    if settings
                        .keys()
                        .iter()
                        .any(|key| !matches!(key.as_str(), Some("layers" | "biome" | "structures")))
                    {
                        loss::report_loss(
                            2550,
                            LossKind::UnsupportedInTarget,
                            Severity::Loss,
                            "Additional flat generator settings are unavailable in legacy generator options",
                        );
                    }
                }
            }
            Some("minecraft:debug") => name = "debug_all_block_states",
            Some(NOISE) => {
                let settings = generator.get_java_string("settings").and_then(nbt::JavaString::as_str);
                let biome = generator.get_map("biome_source");
                if biome.and_then(|b| b.get_java_string("type").and_then(nbt::JavaString::as_str)) == Some(LAYERED) {
                    if settings == Some("minecraft:amplified") {
                        name = "amplified";
                    } else if biome.is_some_and(|b| b.get_boolean("large_biomes").unwrap_or(false)) {
                        name = "largebiomes";
                    } else if biome
                        .is_some_and(|b| b.get_boolean("legacy_biome_init_layer").unwrap_or(false))
                    {
                        name = "default_1_1";
                        version = 0;
                    }
                    if !matches!(settings, Some(OVERWORLD | "minecraft:amplified")) {
                        loss::report_loss(
                            2550,
                            LossKind::FingerprintCollapse,
                            Severity::Loss,
                            "Non-vanilla noise settings cannot be represented by a legacy layered generator",
                        );
                    }
                } else {
                    name = "buffet";
                    let mut old = NbtMap::new();
                    let mut source = biome.cloned().unwrap_or_default();
                    if source.get_java_string("type").and_then(nbt::JavaString::as_str) == Some("minecraft:fixed") {
                        let mut source_options = NbtMap::new();
                        let id = source
                            .take("biome")
                            .unwrap_or_else(|| NbtValue::String("minecraft:ocean".into()));
                        source_options.set_list("biomes", vec![id]);
                        source.set_map("options", source_options);
                    }
                    old.set_map("biome_source", source);
                    let mut chunk = NbtMap::new();
                    chunk.set_string(
                        "type",
                        match settings {
                            Some("minecraft:caves") => "minecraft:caves",
                            Some("minecraft:floating_islands") => "minecraft:floating_islands",
                            _ => OVERWORLD,
                        },
                    );
                    old.set_map("chunk_generator", chunk);
                    options = Some(old);
                    if !matches!(
                        settings,
                        Some(OVERWORLD | "minecraft:caves" | "minecraft:floating_islands")
                    ) {
                        loss::report_loss(
                            2550,
                            LossKind::FingerprintCollapse,
                            Severity::Loss,
                            "Custom noise settings collapsed to the legacy buffet overworld generator",
                        );
                    }
                }
            }
            _ => loss::report_loss(
                2550,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "Custom generator type has no pre-1.16 world settings representation",
            ),
        }
    }
    if let Some(dimension) = dimensions.get_map(OVERWORLD) {
        let expected_type = if name == "buffet"
            && generator.and_then(|g| g.get_java_string("settings").and_then(nbt::JavaString::as_str)) == Some("minecraft:caves")
        {
            "minecraft:overworld_caves"
        } else {
            OVERWORLD
        };
        if dimension.get_java_string("type").and_then(nbt::JavaString::as_str) != Some(expected_type)
            || dimension
                .iter()
                .any(|(key, _)| !matches!(key.as_str(), Some("type" | "generator")))
        {
            loss::report_loss(
                2550,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "Custom overworld dimension type or metadata cannot be represented before 1.16",
            );
        }
    }
    if let Some(generator) = generator {
        if generator.get_long("seed").is_some_and(|value| value != seed) {
            loss::report_loss(
                2550,
                LossKind::FingerprintCollapse,
                Severity::Loss,
                "Independent overworld generator seed collapsed to the legacy world seed",
            );
        }
        if generator.iter().any(|(key, _)| {
            !matches!(
                key.as_str(),
                Some("type" | "settings" | "seed" | "biome_source")
            )
        }) {
            loss::report_loss(
                2550,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "Additional generator metadata cannot be represented before 1.16",
            );
        }
        if let Some(biome) = generator.get_map("biome_source") {
            if biome.get_java_string("type").and_then(nbt::JavaString::as_str) == Some(LAYERED)
                && (biome.get_long("seed").is_some_and(|value| value != seed)
                    || biome.iter().any(|(key, _)| {
                        !matches!(
                            key.as_str(),
                            Some("type" | "seed" | "large_biomes" | "legacy_biome_init_layer")
                        )
                    }))
            {
                loss::report_loss(
                    2550,
                    LossKind::FingerprintCollapse,
                    Severity::Loss,
                    "Custom layered biome metadata collapsed to legacy generator options",
                );
            }
            if name == "amplified" && biome.get_boolean("large_biomes").unwrap_or(false) {
                loss::report_loss(
                    2550,
                    LossKind::FingerprintCollapse,
                    Severity::Loss,
                    "Legacy generators cannot combine amplified terrain with large biomes",
                );
            }
        }
    }
    result.set_string("generatorName", name);
    result.set_i32("generatorVersion", version);
    if let Some(options) = options {
        result.set_map("generatorOptions", options);
    }
    if let Some(custom) = data.get_java_string("legacy_custom_options") {
        result.set_string("legacy_custom_options", custom);
    }
    let expected = vanilla_dimensions(seed, default_overworld(seed), false);
    for (id, value) in dimensions.iter() {
        if id.as_str() == Some(OVERWORLD) {
            continue;
        }
        if expected.get(&id) != Some(value) {
            loss::report_loss(
                2550,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                format!(
                    "Dimension {id:?} differs from the legacy vanilla dimensions and cannot be represented before 1.16"
                ),
            );
        }
    }
    for (key, _) in data.iter() {
        if !matches!(
            key.as_str(),
            Some(
                "seed"
                    | "generate_features"
                    | "bonus_chest"
                    | "dimensions"
                    | "legacy_custom_options"
                    | HEIGHT_FLAG
            )
        ) {
            loss::report_loss(
                2550,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                format!("World generator field {key:?} cannot be represented before 1.16"),
            );
        }
    }
    *data = result;
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    reg.world_gen_settings.add_structure_converter(
        2550,
        0,
        Box::new(|data, _, _| legacy_to_dimensions(data)),
    );
    reg.world_gen_settings.add_reverse_converter(
        2550,
        0,
        Box::new(|data, _, _| dimensions_to_legacy(data)),
    );
    reg.world_gen_settings.add_structure_walker(
        2551,
        0,
        Arc::new(|reg, data, from, to| walk_worldgen(reg, data, from, to, false)),
    );
    reg.world_gen_settings.add_structure_converter(
        2558,
        0,
        Box::new(|data, _, _| {
            if data.get_map("dimensions").is_none_or(MapExt::is_empty) {
                let seed = data.get_long("seed").unwrap_or(0);
                data.set_map(
                    "dimensions",
                    vanilla_dimensions(seed, default_overworld(seed), false),
                );
            }
        }),
    );
    for (version, increased) in [(2693, false), (2707, true), (2825, false)] {
        reg.world_gen_settings.add_structure_converter(
            version,
            0,
            Box::new(move |data, _, _| {
                if !data.has_key(HEIGHT_FLAG) {
                    data.set_bool(HEIGHT_FLAG, increased);
                }
            }),
        );
        reg.world_gen_settings.add_reverse_converter(
            version,
            0,
            Box::new(|data, _, _| {
                data.take(HEIGHT_FLAG);
            }),
        );
    }
    reg.world_gen_settings.add_structure_converter(
        2832,
        0,
        Box::new(|data, _, _| increase_height(data)),
    );
    reg.world_gen_settings.add_reverse_converter(
        2832,
        0,
        Box::new(|data, _, _| decrease_height(data)),
    );
    reg.world_gen_settings.add_structure_walker(
        2832,
        0,
        Arc::new(|reg, data, from, to| walk_worldgen(reg, data, from, to, true)),
    );
    for version in [2833, 2852] {
        reg.world_gen_settings.add_structure_converter(
            version,
            0,
            Box::new(|data, _, _| validate_dimension_types(data)),
        );
    }
    reg.world_gen_settings.add_structure_converter(
        2967,
        0,
        Box::new(|data, _, _| update_placements(data, false)),
    );
    reg.world_gen_settings.add_reverse_converter(
        2967,
        0,
        Box::new(|data, _, _| update_placements(data, true)),
    );
    // Minecraft 26.1 moves this record out of level.dat; the record itself
    // owns its field spelling so standalone conversion and LEVEL traversal agree.
    reg.world_gen_settings.add_structure_converter(
        SAVED_DATA_PREPARATION_VERSION,
        0,
        Box::new(|data, _, _| {
            data.rename_key("generate_features", "generate_structures");
        }),
    );
    reg.world_gen_settings.add_reverse_converter(
        SAVED_DATA_PREPARATION_VERSION,
        0,
        Box::new(|data, _, _| {
            data.rename_key("generate_structures", "generate_features");
        }),
    );
    reg.multi_noise_biome_source_parameter_list.add_converter(
        3440,
        0,
        Box::new(|value, _, _| {
            if value
                .as_java_string()
                .and_then(JavaString::as_str)
                .is_some_and(|id| correct_namespace(id) == "minecraft:overworld_update_1_20")
            {
                *value = NbtValue::String(OVERWORLD.into());
            }
        }),
    );
    reg.multi_noise_biome_source_parameter_list.add_reverse_converter(3440, 0, Box::new(|value, _, _| {
        if value.as_java_string().is_some_and(|id| id == OVERWORLD) {
            // Both the stable and experimental presets existed before this
            // rename. Retain the stable spelling instead of enabling an experiment.
            loss::report_loss(3440, LossKind::RenameAmbiguous, Severity::Approximated, "The overworld biome preset may have been the experimental update_1_20 preset; retained stable overworld");
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::super::registry::{
        convert_world_gen_settings, convert_world_gen_settings_reverse, registry,
    };
    use super::super::version::{MAX_STEP, encode_versions};
    use super::*;

    fn legacy(name: &str) -> NbtMap {
        let mut map = NbtMap::new();
        map.set_i64("RandomSeed", i64::MIN + 17);
        map.set_string("generatorName", name);
        map.set_i32("generatorVersion", 1);
        map
    }

    fn overworld(data: &NbtMap) -> &NbtMap {
        data.get_map("dimensions")
            .unwrap()
            .get_map(OVERWORLD)
            .unwrap()
            .get_map("generator")
            .unwrap()
    }

    fn modern(generator: NbtMap) -> NbtMap {
        let mut data = NbtMap::new();
        data.set_i64("seed", 42);
        data.set_map("dimensions", vanilla_dimensions(42, generator, false));
        data
    }

    #[test]
    fn legacy_default_seed_and_generation_flags_become_explicit_dimensions() {
        let mut data = legacy("DEFAULT");
        data.set_bool("MapFeatures", false);
        data.set_bool("BonusChest", true);
        convert_world_gen_settings(&mut data, 2549, 2550);
        assert_eq!(data.get_long("seed"), Some(i64::MIN + 17));
        assert_eq!(data.get_boolean("generate_features"), Some(false));
        assert_eq!(data.get_boolean("bonus_chest"), Some(true));
        assert_eq!(data.get_map("dimensions").unwrap().len(), 3);
        assert_eq!(overworld(&data).get_java_string("type").and_then(nbt::JavaString::as_str), Some(NOISE));
        assert_eq!(overworld(&data).get_java_string("settings").and_then(nbt::JavaString::as_str), Some(OVERWORLD));
        assert!(!data.has_key("RandomSeed"));
    }

    #[test]
    fn layered_legacy_modes_and_debug_roundtrip_without_ambiguity() {
        for name in [
            "default",
            "default_1_1",
            "amplified",
            "largebiomes",
            "debug_all_block_states",
        ] {
            let mut data = legacy(name);
            convert_world_gen_settings(&mut data, 2549, 2550);
            let report = convert_world_gen_settings_reverse(&mut data, 2550, 2549);
            assert!(report.is_empty(), "{name}: {}", report.summary());
            assert_eq!(data.get_java_string("generatorName").and_then(nbt::JavaString::as_str), Some(name));
            assert_eq!(data.get_long("RandomSeed"), Some(i64::MIN + 17));
        }
    }

    #[test]
    fn legacy_default_version_zero_selects_legacy_biome_initialization() {
        let mut data = legacy("default");
        data.set_i32("generatorVersion", 0);
        convert_world_gen_settings(&mut data, 2549, 2550);
        assert_eq!(
            overworld(&data)
                .get_map("biome_source")
                .unwrap()
                .get_boolean("legacy_biome_init_layer"),
            Some(true)
        );
    }

    #[test]
    fn custom_generator_options_remain_available_as_authored_java_text() {
        let mut data = legacy("customized");
        let text = nbt::JavaString::from_utf16(&[123, 0xd800, 125]);
        data.set_string("generatorOptions", &text);
        convert_world_gen_settings(&mut data, 2549, 2550);
        assert_eq!(data.get_java_string("legacy_custom_options"), Some(&text));
    }

    #[test]
    fn flat_defaults_include_layers_village_and_stronghold_only_when_options_absent() {
        let mut data = legacy("flat");
        convert_world_gen_settings(&mut data, 2549, 2550);
        let settings = overworld(&data).get_map("settings").unwrap();
        assert_eq!(settings.get_list_unchecked("layers").unwrap().len(), 3);
        let structures = settings.get_map("structures").unwrap();
        assert!(structures.get_map("stronghold").is_some());
        assert!(
            structures
                .get_map("structures")
                .unwrap()
                .get_map("minecraft:village")
                .is_some()
        );

        let mut empty = legacy("flat");
        empty.set_map("generatorOptions", NbtMap::new());
        convert_world_gen_settings(&mut empty, 2549, 2550);
        let structures = overworld(&empty)
            .get_map("settings")
            .unwrap()
            .get_map("structures")
            .unwrap();
        assert!(structures.get_map("structures").unwrap().is_empty());
        assert!(!structures.has_key("stronghold"));
    }

    #[test]
    fn flat_structure_distances_use_reference_minimums_and_default_salts() {
        let mut old = NbtMap::new();
        for (id, key, distance) in [
            ("village", "distance", "2"),
            ("biome_1", "distance", "broken"),
            ("mansion", "distance", "-4"),
            ("oceanmonument", "separation", "12"),
        ] {
            let mut config = NbtMap::new();
            config.set_string(key, distance);
            old.set_map(id, config);
        }
        let mut options = NbtMap::new();
        options.set_map("structures", old);
        let converted = flat_structures(Some(&options));
        let structures = converted.get_map("structures").unwrap();
        assert_eq!(
            structures
                .get_map("minecraft:village")
                .unwrap()
                .get_int("spacing"),
            Some(9)
        );
        assert_eq!(
            structures
                .get_map("minecraft:desert_pyramid")
                .unwrap()
                .get_int("spacing"),
            Some(32)
        );
        assert_eq!(
            structures
                .get_map("minecraft:pillager_outpost")
                .unwrap()
                .get_int("salt"),
            Some(165_745_296)
        );
        assert_eq!(
            structures
                .get_map("minecraft:mansion")
                .unwrap()
                .get_int("spacing"),
            Some(1)
        );
        assert_eq!(
            structures
                .get_map("minecraft:monument")
                .unwrap()
                .get_int("spacing"),
            Some(12)
        );
        assert_eq!(
            structures
                .get_map("minecraft:monument")
                .unwrap()
                .get_int("separation"),
            Some(5)
        );
    }

    /// WC-015: `NumberUtils.toInt` is Java's integer grammar, so BMP decimal digits are digits; a
    /// supplementary digit (a surrogate pair) is not. Any key under `stronghold` enables the stronghold.
    #[test]
    fn flat_structure_numbers_parse_java_decimal_digits() {
        let mut old = NbtMap::new();
        for (id, key, value) in [
            ("village", "distance", JavaString::from("\u{0661}\u{0662}")),
            ("mansion", "distance", JavaString::from("\u{1d7d7}")),
            ("stronghold", "count", JavaString::from("\u{ff17}")),
        ] {
            let mut config = NbtMap::new();
            config.set_string(key, value);
            old.set_map(id, config);
        }
        let mut options = NbtMap::new();
        options.set_map("structures", old);
        let converted = flat_structures(Some(&options));
        let structures = converted.get_map("structures").unwrap();
        let spacing = |id: &str| structures.get_map(id).unwrap().get_int("spacing");
        assert_eq!(spacing("minecraft:village"), Some(12));
        assert_eq!(spacing("minecraft:mansion"), Some(80));
        assert_eq!(
            converted.get_map("stronghold").unwrap().get_int("count"),
            Some(7)
        );

        let mut opaque = NbtMap::new();
        opaque.set_string(JavaString::from_utf16(&[0xd800]), "1");
        let mut old = NbtMap::new();
        old.set_map("stronghold", opaque);
        let mut options = NbtMap::new();
        options.set_map("structures", old);
        assert!(flat_structures(Some(&options)).has_key("stronghold"));
    }

    /// WC-012: V2550 reads `generatorOptions.layers` with `getList(.., MAP)`, so a wrong-typed list takes
    /// the default bedrock/dirt/grass layers rather than being transported.
    #[test]
    fn flat_layers_admit_only_compound_lists() {
        let layer_blocks = |layers: Vec<NbtValue>| {
            let mut options = NbtMap::new();
            options.set_list("layers", layers);
            let mut data = legacy("flat");
            data.set_map("generatorOptions", options);
            convert_world_gen_settings(&mut data, 2549, 2550);
            overworld(&data)
                .get_map("settings")
                .unwrap()
                .get_list_unchecked("layers")
                .unwrap()
                .iter()
                .map(|layer| {
                    layer
                        .as_compound_ref()
                        .and_then(|layer| layer.get_java_string("block"))
                        .and_then(JavaString::as_str)
                        .map(str::to_owned)
                })
                .collect::<Vec<_>>()
        };
        let defaults = ["minecraft:bedrock", "minecraft:dirt", "minecraft:grass_block"]
            .map(|block| Some(block.to_owned()))
            .to_vec();
        assert_eq!(layer_blocks(vec![NbtValue::Int(1), NbtValue::Int(2)]), defaults);
        let mut stone = NbtMap::new();
        stone.set_i32("height", 2);
        stone.set_string("block", "minecraft:stone");
        assert_eq!(
            layer_blocks(vec![NbtValue::Compound(stone)]),
            vec![Some("minecraft:stone".to_owned())]
        );
        assert!(layer_blocks(Vec::new()).is_empty());
    }

    #[test]
    fn buffet_fixed_biome_and_caves_dimension_are_migrated() {
        let mut data = legacy("buffet");
        let mut options = NbtMap::new();
        let mut generator = NbtMap::new();
        generator.set_string("type", "minecraft:caves");
        options.set_map("chunk_generator", generator);
        let mut source = NbtMap::new();
        source.set_string("type", "minecraft:fixed");
        let mut biomes = NbtMap::new();
        biomes.set_list("biomes", vec![NbtValue::String("minecraft:desert".into())]);
        source.set_map("options", biomes);
        options.set_map("biome_source", source);
        data.set_map("generatorOptions", options);
        convert_world_gen_settings(&mut data, 2549, 2550);
        assert_eq!(
            data.get_map("dimensions")
                .unwrap()
                .get_map(OVERWORLD)
                .unwrap()
                .get_java_string("type").and_then(nbt::JavaString::as_str),
            Some("minecraft:overworld_caves")
        );
        let biome = overworld(&data).get_map("biome_source").unwrap();
        assert_eq!(biome.get_java_string("biome").and_then(nbt::JavaString::as_str), Some("minecraft:desert"));
        assert!(!biome.has_key("options"));
        let report = convert_world_gen_settings_reverse(&mut data, 2550, 2549);
        assert!(report.is_empty(), "{}", report.summary());
        assert_eq!(data.get_java_string("generatorName").and_then(nbt::JavaString::as_str), Some("buffet"));
        assert_eq!(
            data.get_map("generatorOptions")
                .unwrap()
                .get_map("biome_source")
                .unwrap()
                .get_map("options")
                .unwrap()
                .get_list_unchecked("biomes")
                .unwrap()[0]
                .as_java_string().and_then(nbt::JavaString::as_str),
            Some("minecraft:desert")
        );
    }

    #[test]
    fn missing_buffet_options_use_ocean_biome() {
        let mut data = legacy("buffet");
        convert_world_gen_settings(&mut data, 2549, 2550);
        assert_eq!(
            overworld(&data)
                .get_map("biome_source")
                .unwrap()
                .get_java_string("biome").and_then(nbt::JavaString::as_str),
            Some("minecraft:ocean")
        );
    }

    #[test]
    fn missing_dimensions_are_recreated_but_custom_dimensions_preserved() {
        let mut data = NbtMap::new();
        data.set_i64("seed", -123);
        convert_world_gen_settings(&mut data, 2557, 2558);
        assert_eq!(overworld(&data).get_long("seed"), Some(-123));
        let mut dimension = NbtMap::new();
        dimension.set_string("type", "custom:dimension");
        data.get_map_mut("dimensions")
            .unwrap()
            .set_map("custom:dimension", dimension);
        let original = data.clone();
        convert_world_gen_settings(&mut data, 2557, 2558);
        assert_eq!(data, original);
    }

    #[test]
    fn height_history_flags_are_inserted_only_when_absent() {
        for (from, to, expected) in [(2692, 2693, false), (2706, 2707, true), (2824, 2825, false)] {
            let mut data = NbtMap::new();
            convert_world_gen_settings(&mut data, from, to);
            assert_eq!(data.get_boolean(HEIGHT_FLAG), Some(expected));
            data.set_bool(HEIGHT_FLAG, !expected);
            convert_world_gen_settings(&mut data, from, to);
            assert_eq!(data.get_boolean(HEIGHT_FLAG), Some(!expected));
        }
    }

    #[test]
    fn height_migration_preserves_large_biome_mode_and_removes_old_flag() {
        let mut data = modern(noise(42, OVERWORLD, layered(42, true, true)));
        data.set_bool(HEIGHT_FLAG, false);
        convert_world_gen_settings(&mut data, 2831, 2832);
        assert!(!data.has_key(HEIGHT_FLAG));
        assert_eq!(
            overworld(&data).get_java_string("settings").and_then(nbt::JavaString::as_str),
            Some("minecraft:large_biomes")
        );
        assert_eq!(
            overworld(&data)
                .get_map("biome_source")
                .unwrap()
                .get_java_string("preset").and_then(nbt::JavaString::as_str),
            Some(OVERWORLD)
        );
        let report = convert_world_gen_settings_reverse(&mut data, 2832, 2831);
        assert_eq!(report.loss_count(), 0);
        assert_eq!(report.len(), 1);
        assert_eq!(
            overworld(&data)
                .get_map("biome_source")
                .unwrap()
                .get_boolean("large_biomes"),
            Some(true)
        );
    }

    #[test]
    fn height_migration_does_not_replace_explicit_custom_multi_noise_biomes() {
        let mut source = NbtMap::new();
        source.set_string("type", MULTI_NOISE);
        source.set_list("biomes", Vec::<NbtValue>::new());
        let mut data = modern(noise(42, OVERWORLD, source.clone()));
        data.set_bool(HEIGHT_FLAG, false);
        convert_world_gen_settings(&mut data, 2831, 2832);
        assert_eq!(overworld(&data).get_map("biome_source"), Some(&source));
    }

    #[test]
    fn flat_height_migration_prepends_air_and_inverse_removes_only_exact_prefix() {
        let mut generator = NbtMap::new();
        generator.set_string("type", FLAT);
        let mut settings = NbtMap::new();
        settings.set_list("layers", default_layers());
        generator.set_map("settings", settings);
        let mut data = modern(generator);
        data.set_bool(HEIGHT_FLAG, false);
        convert_world_gen_settings(&mut data, 2831, 2832);
        let layers = overworld(&data)
            .get_map("settings")
            .unwrap()
            .get_list_unchecked("layers")
            .unwrap();
        assert_eq!(layers.len(), 4);
        assert_eq!(
            layers[0].as_compound_ref().unwrap().get_int("height"),
            Some(64)
        );
        let report = convert_world_gen_settings_reverse(&mut data, 2832, 2831);
        assert_eq!(report.loss_count(), 0);
        assert_eq!(
            overworld(&data)
                .get_map("settings")
                .unwrap()
                .get_list_unchecked("layers")
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn unsupported_custom_dimensions_produce_conversion_errors() {
        for version in [2833, 2852] {
            let mut data = NbtMap::new();
            let mut dims = NbtMap::new();
            dims.set_map("custom:missing", NbtMap::new());
            data.set_map("dimensions", dims);
            let result =
                loss::run_checked(|| convert_world_gen_settings(&mut data, version - 1, version));
            assert!(result.unwrap_err().to_string().contains("has no type"));
        }
    }

    #[test]
    fn structure_placement_types_roundtrip_without_losing_stronghold_settings() {
        let mut structure = NbtMap::new();
        structure.set_i32("distance", 32);
        structure.set_i32("spread", 3);
        structure.set_i32("count", 128);
        let mut placements = NbtMap::new();
        placements.set_map("stronghold", structure);
        let mut village = NbtMap::new();
        village.set_i32("spacing", 32);
        village.set_i32("separation", 8);
        village.set_i32("salt", 10_387_312);
        let mut spread = NbtMap::new();
        spread.set_map("minecraft:village", village);
        placements.set_map("structures", spread);
        let mut settings = NbtMap::new();
        settings.set_map("structures", placements);
        let mut generator = NbtMap::new();
        generator.set_string("type", FLAT);
        generator.set_map("settings", settings);
        let mut data = modern(generator);
        let original = data.clone();
        convert_world_gen_settings(&mut data, 2966, 2967);
        let structures = overworld(&data)
            .get_map("settings")
            .unwrap()
            .get_map("structures")
            .unwrap();
        assert_eq!(
            structures
                .get_map("minecraft:stronghold")
                .unwrap()
                .get_java_string("type").and_then(nbt::JavaString::as_str),
            Some("minecraft:concentric_rings")
        );
        assert_eq!(
            structures
                .get_map("minecraft:village")
                .unwrap()
                .get_java_string("type").and_then(nbt::JavaString::as_str),
            Some("minecraft:random_spread"),
        );
        assert!(!structures.has_key("structures"));
        assert!(!structures.has_key("stronghold"));
        let report = convert_world_gen_settings_reverse(&mut data, 2967, 2966);
        assert!(report.is_empty(), "{}", report.summary());
        assert_eq!(data, original);
    }

    #[test]
    fn empty_structure_wrapper_flattens_to_empty_placement_map() {
        let mut placements = NbtMap::new();
        placements.set_map("structures", NbtMap::new());
        let mut settings = NbtMap::new();
        settings.set_map("structures", placements);
        let mut generator = NbtMap::new();
        generator.set_string("type", FLAT);
        generator.set_map("settings", settings);
        let mut data = modern(generator);
        let original = data.clone();
        convert_world_gen_settings(&mut data, 2966, 2967);
        assert!(
            overworld(&data)
                .get_map("settings")
                .unwrap()
                .get_map("structures")
                .unwrap()
                .is_empty()
        );
        assert!(convert_world_gen_settings_reverse(&mut data, 2967, 2966).is_empty());
        assert_eq!(data, original);
    }

    #[test]
    fn fixed_and_checkerboard_biomes_share_existing_rename_tables() {
        for source_type in ["minecraft:fixed", "minecraft:checkerboard", MULTI_NOISE] {
            let mut source = NbtMap::new();
            source.set_string("type", source_type);
            match source_type {
                "minecraft:fixed" => source.set_string("biome", "minecraft:extreme_hills"),
                "minecraft:checkerboard" => source.set_list(
                    "biomes",
                    vec![NbtValue::String("minecraft:extreme_hills".into())],
                ),
                _ => {
                    let mut entry = NbtMap::new();
                    entry.set_string("biome", "minecraft:extreme_hills");
                    source.set_list("biomes", vec![NbtValue::Compound(entry)]);
                }
            }
            let mut data = modern(noise(42, OVERWORLD, source));
            convert_world_gen_settings(&mut data, 2550, 2553);
            let source = overworld(&data).get_map("biome_source").unwrap();
            let converted = match source_type {
                "minecraft:fixed" => source.get_java_string("biome").and_then(nbt::JavaString::as_str),
                "minecraft:checkerboard" => source.get_list_unchecked("biomes").unwrap()[0].as_java_string().and_then(nbt::JavaString::as_str),
                _ => source.get_list_unchecked("biomes").unwrap()[0]
                    .as_compound_ref()
                    .unwrap()
                    .get_java_string("biome").and_then(nbt::JavaString::as_str),
            };
            assert_eq!(converted, Some("minecraft:mountains"));
        }
    }

    #[test]
    fn nested_multi_noise_preset_rename_is_walked() {
        let mut source = NbtMap::new();
        source.set_string("type", MULTI_NOISE);
        source.set_string("preset", "overworld_update_1_20");
        let mut data = modern(noise(42, OVERWORLD, source));
        convert_world_gen_settings(&mut data, 3439, 3440);
        assert_eq!(
            overworld(&data)
                .get_map("biome_source")
                .unwrap()
                .get_java_string("preset").and_then(nbt::JavaString::as_str),
            Some(OVERWORLD)
        );
        let report = convert_world_gen_settings_reverse(&mut data, 3440, 3439);
        assert_eq!(report.loss_count(), 0);
        assert_eq!(report.len(), 1);
    }

    #[test]
    fn biome_and_block_walks_reach_flat_layers_and_embedded_noise_default_states() {
        let mut generator = NbtMap::new();
        generator.set_string("type", FLAT);
        let mut settings = NbtMap::new();
        let mut layer = NbtMap::new();
        layer.set_string("block", "minecraft:cave_vines_head");
        layer.set_i32("height", 1);
        settings.set_list("layers", vec![NbtValue::Compound(layer)]);
        generator.set_map("settings", settings);
        let mut data = modern(generator);
        convert_world_gen_settings(&mut data, 2699, 2700);
        assert_eq!(
            overworld(&data)
                .get_map("settings")
                .unwrap()
                .get_list_unchecked("layers")
                .unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("block").and_then(nbt::JavaString::as_str),
            Some("minecraft:cave_vines")
        );
        let mut state = NbtMap::new();
        state.set_string("Name", "minecraft:cave_vines_head");
        let mut settings = NbtMap::new();
        settings.set_map("default_block", state);
        let mut generator = noise(42, OVERWORLD, layered(42, false, false));
        generator.set_map("settings", settings);
        let mut data = modern(generator);
        convert_world_gen_settings(&mut data, 2699, 2700);
        assert_eq!(
            overworld(&data)
                .get_map("settings")
                .unwrap()
                .get_map("default_block")
                .unwrap()
                .get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:cave_vines")
        );
    }

    #[test]
    fn downgrade_reports_custom_dimension_and_placement_losses() {
        let mut data = modern(default_overworld(42));
        let mut custom = NbtMap::new();
        custom.set_string("type", "custom:moon");
        data.get_map_mut("dimensions")
            .unwrap()
            .set_map("custom:moon", custom);
        let report = convert_world_gen_settings_reverse(&mut data, 2550, 2549);
        assert_eq!(report.loss_count(), 1);
        assert!(report.summary().contains("custom:moon"));
    }

    #[test]
    fn saved_worldgen_structure_flag_uses_target_version_spelling() {
        let mut data = modern(default_overworld(42));
        data.set_bool("generate_features", false);
        convert_world_gen_settings(&mut data, 4770, 4771);
        assert_eq!(data.get_boolean("generate_structures"), Some(false));
        assert!(!data.has_key("generate_features"));
        let report = convert_world_gen_settings_reverse(&mut data, 4771, 4770);
        assert!(report.is_empty());
        assert_eq!(data.get_boolean("generate_features"), Some(false));
        assert!(!data.has_key("generate_structures"));
    }

    #[test]
    fn direct_leaf_preset_conversion_accepts_namespace_less_identity() {
        let reg = registry();
        let mut value = NbtValue::String("overworld_update_1_20".into());
        reg.multi_noise_biome_source_parameter_list.convert(
            &mut value,
            encode_versions(3439, MAX_STEP),
            encode_versions(3440, MAX_STEP),
        );
        assert_eq!(value.as_java_string().and_then(nbt::JavaString::as_str), Some(OVERWORLD));
    }
}
