//! World metadata shares the target version with terrain and entities. Only file layout changes at 4772.
use super::rules;
use crate::{
    dataconverter::{
        types::{MapExt, ValueExt},
        version::{SAVED_DATA_PREPARATION_VERSION, WEATHER_FIELDS, WORLD_CLOCK_VERSION},
    },
    nbt::{NbtMap, NbtValue, binary},
};

pub const SPLIT_STORAGE_VERSION: i32 = 4772;
pub const REGISTRY_RULES_VERSION: i32 = 4658;
pub const SPAWN_RECORD_VERSION: i32 = 4548;
pub const DIFFICULTY_RECORD_VERSION: i32 = SAVED_DATA_PREPARATION_VERSION;
pub const SEPARATE_ENTITY_VERSION: i32 = 2681;
pub const EXTENDED_HEIGHT_VERSION: i32 = 2825;
pub const DIMENSION_GENERATOR_VERSION: i32 = 2550;
pub const FLATTENED_GENERATOR_OPTIONS_VERSION: i32 = 1451;
pub const COMPOUND_GENERATOR_OPTIONS_VERSION: i32 = 1506;
pub const ENVIRONMENT_DIMENSION_VERSION: i32 = 4786;
pub const FEATURE_FLAGS_VERSION: i32 = 3218;

pub struct ExportMetadata<'a> {
    pub version: i32,
    pub version_name: &'a str,
    pub name: &'a str,
    pub time: i64,
    pub day: i64,
    pub spawn: [i32; 3],
    pub difficulty: &'a str,
    pub rules: &'a NbtMap,
    pub weather: &'a NbtMap,
    pub generation: &'a NbtMap,
}
fn weather_fields(data: &mut NbtMap, weather: &NbtMap, prepared: bool) {
    for (old, new, _) in WEATHER_FIELDS {
        if let Some(value) = weather.get(old) {
            data.set_generic(if prepared { *new } else { *old }, value.clone());
        }
    }
}

/// Only the live clock is updated; copied paused flags, other clocks and opaque fields survive.
fn clock_fields(data: &mut NbtMap, options: &ExportMetadata<'_>, copy: bool) {
    let mut overworld = data
        .take("minecraft:overworld")
        .and_then(|v| {
            if let NbtValue::Compound(map) = v {
                Some(map)
            } else {
                None
            }
        })
        .unwrap_or_default();
    overworld.set_i64("total_ticks", options.day);
    if !copy {
        overworld.set_bool("paused", false);
    }
    data.set_map("minecraft:overworld", overworld);
}
/// The generated overworld is deliberately empty. Version-specific dimension types keep the simulation's
/// 0-based height; old games have a fixed 256-block height and are checked before terrain is projected.
pub fn generation(version: i32, preset: &NbtMap, dimension: &NbtMap) -> Result<NbtMap, String> {
    let mut data = preset.clone();
    data.set_i64("seed", 0);
    data.set_bool(
        if version >= SAVED_DATA_PREPARATION_VERSION {
            "generate_structures"
        } else {
            "generate_features"
        },
        false,
    );
    data.set_bool("bonus_chest", false);
    let overworld = data
        .get_map_mut("dimensions")
        .and_then(|m| m.get_map_mut("minecraft:overworld"))
        .ok_or("vanilla preset lacks overworld")?;
    let mut ty = dimension.clone();
    ty.set_i32("min_y", 0);
    ty.set_i32(
        "height",
        if version < EXTENDED_HEIGHT_VERSION {
            256
        } else {
            384
        },
    );
    ty.set_i32(
        "logical_height",
        if version < EXTENDED_HEIGHT_VERSION {
            256
        } else {
            384
        },
    );
    if version < ENVIRONMENT_DIMENSION_VERSION {
        // These fields moved into environment attributes in 26.1. Older codecs require them.
        ty.set_bool("piglin_safe", false);
        ty.set_bool("natural", true);
        ty.set_bool("ultrawarm", false);
        ty.set_bool("bed_works", true);
        ty.set_bool("respawn_anchor_works", false);
        ty.set_bool("has_raids", true);
        ty.set_string("effects", "minecraft:overworld");
    }
    if version < EXTENDED_HEIGHT_VERSION {
        ty.set_string("infiniburn", "minecraft:infiniburn_overworld");
    }
    overworld.set_map("type", ty);
    if let Some(settings) = overworld
        .get_map_mut("generator")
        .and_then(|m| m.get_map_mut("settings"))
    {
        settings.set_list("layers", Vec::<NbtValue>::new());
        settings.set_list("structure_overrides", Vec::<NbtValue>::new());
        let mut structures = NbtMap::new();
        structures.set_map("structures", NbtMap::new());
        settings.set_map("structures", structures);
    }
    if version < EXTENDED_HEIGHT_VERSION {
        if let Some(dimensions) = data.get_map_mut("dimensions") {
            for (_, value) in dimensions.iter_mut() {
                if let Some(generator) = value
                    .as_compound_mut()
                    .and_then(|m| m.get_map_mut("generator"))
                {
                    generator.set_i64("seed", 0);
                    if let Some(source) = generator.get_map_mut("biome_source") {
                        source.set_i64("seed", 0);
                    }
                }
            }
        }
    }
    Ok(data)
}
fn saved(data: NbtMap, version: i32) -> NbtMap {
    let mut root = NbtMap::new();
    root.set_i32("DataVersion", version);
    root.set_map("data", data);
    root
}

/// The difficulty, live state the cut captured (`PrimaryLevelData.setDifficulty`): written on a copy too, as the
/// one member of the current `difficulty_settings` record (its `hardcore`, `locked` and any extension kept) or the
/// older `Difficulty` byte.
fn difficulty_field(data: &mut NbtMap, options: &ExportMetadata<'_>) {
    if options.version >= DIFFICULTY_RECORD_VERSION {
        let mut record = data.get_map("difficulty_settings").cloned().unwrap_or_default();
        record.set_string("difficulty", options.difficulty);
        data.set_map("difficulty_settings", record);
    } else {
        data.set_byte(
            "Difficulty",
            match options.difficulty {
                "peaceful" => 0,
                "easy" => 1,
                "hard" => 3,
                _ => 2,
            },
        );
    }
}

pub fn write(
    kind: &str,
    original: Option<NbtMap>,
    copy: bool,
    options: &ExportMetadata<'_>,
) -> Result<Vec<u8>, String> {
    // A copy materializes a saved-data file its source did not have (the game loaded its defaults); that new
    // record is stamped with its version like any written file, while an existing record keeps its own.
    let materialized = original.is_none();
    let mut root = original.unwrap_or_default();
    let mut data = root
        .get_map(if kind == "level" { "Data" } else { "data" })
        .cloned()
        .unwrap_or_default();
    match kind {
        "level" => {
            data.set_i64("Time", options.time);
            if !copy {
                data.set_string("LevelName", options.name);
                data.set_i32("DataVersion", options.version);
                data.set_i32("version", 19133);
                data.set_i32("GameType", 1);
                data.set_bool("allowCommands", true);
                data.set_bool("initialized", true);
                let mut version = NbtMap::new();
                version.set_string("Name", options.version_name);
                version.set_i32("Id", options.version);
                version.set_string("Series", "main");
                version.set_bool("Snapshot", false);
                data.set_map("Version", version);
                let mut packs = NbtMap::new();
                packs.set_list("Enabled", vec![NbtValue::String("vanilla".into())]);
                packs.set_list("Disabled", Vec::<NbtValue>::new());
                data.set_map("DataPacks", packs);
                if options.version >= FEATURE_FLAGS_VERSION {
                    data.set_list(
                        "enabled_features",
                        vec![NbtValue::String("minecraft:vanilla".into())],
                    );
                }
                // Creation-only settings beside the difficulty; the difficulty itself is live state, below.
                if options.version >= DIFFICULTY_RECORD_VERSION {
                    let mut difficulty = NbtMap::new();
                    difficulty.set_bool("hardcore", false);
                    difficulty.set_bool("locked", false);
                    data.set_map("difficulty_settings", difficulty);
                } else {
                    data.set_bool("hardcore", false);
                    data.set_bool("DifficultyLocked", false);
                }
                if options.version >= SPAWN_RECORD_VERSION {
                    let mut spawn = NbtMap::new();
                    spawn.set_string("dimension", "minecraft:overworld");
                    spawn.set_generic("pos", NbtValue::IntArray(options.spawn.to_vec()));
                    spawn.set_f32("yaw", 0.0);
                    spawn.set_f32("pitch", 0.0);
                    data.set_map("spawn", spawn);
                } else {
                    for (key, value) in ["SpawnX", "SpawnY", "SpawnZ"]
                        .into_iter()
                        .zip(options.spawn)
                    {
                        data.set_i32(key, value);
                    }
                    data.set_f32("SpawnAngle", 0.0);
                }
                if options.version < SPLIT_STORAGE_VERSION {
                    if options.version >= DIMENSION_GENERATOR_VERSION {
                        data.set_map(
                            if options.version >= SAVED_DATA_PREPARATION_VERSION {
                                "world_gen_settings"
                            } else {
                                "WorldGenSettings"
                            },
                            options.generation.clone(),
                        );
                    } else {
                        data.set_i64("RandomSeed", 0);
                        data.set_string("generatorName", "flat");
                        data.set_i32("generatorVersion", 0);
                        data.set_bool("MapFeatures", false);
                        if options.version < FLATTENED_GENERATOR_OPTIONS_VERSION {
                            data.set_string("generatorOptions", "3;minecraft:air;1;");
                        } else if options.version < COMPOUND_GENERATOR_OPTIONS_VERSION {
                            data.set_string("generatorOptions", "minecraft:air;1;");
                        } else {
                            let mut settings = NbtMap::new();
                            settings.set_string("biome", "minecraft:plains");
                            settings.set_list("layers", Vec::<NbtValue>::new());
                            settings.set_map("structures", NbtMap::new());
                            data.set_map("generatorOptions", settings);
                        }
                    }
                }
            }
            difficulty_field(&mut data, options);
            if options.version < SPLIT_STORAGE_VERSION {
                if options.version >= WORLD_CLOCK_VERSION {
                    let mut clocks = data
                        .take("world_clocks")
                        .and_then(|v| {
                            if let NbtValue::Compound(map) = v {
                                Some(map)
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    clock_fields(&mut clocks, options, copy);
                    data.set_map("world_clocks", clocks);
                } else {
                    data.set_i64("DayTime", options.day);
                }
                let legacy = options.version < REGISTRY_RULES_VERSION;
                let key = if legacy { "GameRules" } else { "game_rules" };
                let mut stored = data.get_map(key).cloned().unwrap_or_default();
                rules::update(&mut stored, &rules::normalize(options.rules), legacy);
                data.set_map(key, stored);
                if options.version >= SAVED_DATA_PREPARATION_VERSION {
                    let mut weather = data
                        .take("weather_data")
                        .and_then(|v| {
                            if let NbtValue::Compound(map) = v {
                                Some(map)
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();
                    weather_fields(&mut weather, options.weather, true);
                    data.set_map("weather_data", weather);
                } else {
                    weather_fields(&mut data, options.weather, false);
                }
            }
            root.set_map("Data", data);
        }
        "generation" => root = saved(options.generation.clone(), options.version),
        "clocks" => {
            clock_fields(&mut data, options, copy);
            root.set_map("data", data);
            if !copy || materialized {
                root.set_i32("DataVersion", options.version);
            }
        }
        "rules" => {
            for (key, value) in options.rules.iter() {
                data.set_generic(key.clone(), value.clone());
            }
            root.set_map("data", data);
            if !copy || materialized {
                root.set_i32("DataVersion", options.version);
            }
        }
        "weather" => {
            weather_fields(&mut data, options.weather, true);
            root.set_map("data", data);
            if !copy || materialized {
                root.set_i32("DataVersion", options.version);
            }
        }
        _ => return Err("unknown world metadata kind".into()),
    }
    let bytes =
        binary::write_compound("", &root, binary::Endian::Big).map_err(|e| e.to_string())?;
    Ok(crate::compress::gzip(&bytes, 3))
}

/// Convert the bounded metadata projection used by the browser. The original world is never
/// modified and its version remains separate: map height/layout and source fingerprints use it.
pub fn upgrade_level_projection(root: &mut NbtMap) -> Result<i32, String> {
    use crate::dataconverter::{
        CANONICAL_DATA_VERSION,
        registry::{ConversionType, convert_data},
    };
    let versioned = match root.get_map("Data") {
        Some(data) if data.has_key("DataVersion") => data,
        _ => &*root,
    };
    let version = super::source_version(versioned, super::UNVERSIONED_DATA_VERSION, "world metadata")?;
    let data = if root.get_map("Data").is_some() {
        root.get_map_mut("Data").unwrap()
    } else {
        root
    };
    convert_data(ConversionType::Level, data, version, CANONICAL_DATA_VERSION)?;
    Ok(version)
}

/// Player markers share the actual player converters (UUIDs, dimension names, and position
/// schema), but project inventory/recipes out before allocation in the browser codec.
pub fn upgrade_player_projection(data: &mut NbtMap) -> Result<(), String> {
    use crate::dataconverter::{
        CANONICAL_DATA_VERSION,
        registry::{ConversionType, convert_data},
    };
    let version = super::source_version(data, super::UNVERSIONED_DATA_VERSION, "player data")?;
    convert_data(
        ConversionType::Player,
        data,
        version,
        CANONICAL_DATA_VERSION,
    )?;
    Ok(())
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn browser_metadata_keeps_source_version_while_using_canonical_fields() {
        let mut level = NbtMap::new();
        level.set_i32("DataVersion", 1343);
        level.set_i64("Time", 9_007_199_254_740_991);
        level.set_i64("DayTime", 123456);
        level.set_i32("SpawnX", -32);
        level.set_i32("SpawnY", 70);
        level.set_i32("SpawnZ", 16);
        level.set_byte("Difficulty", 3);
        level.set_bool("raining", true);
        level.set_i32("rainTime", 900);
        level.set_string("generatorName", "flat");
        level.set_string(
            "generatorOptions",
            "3;minecraft:bedrock,2*minecraft:dirt,minecraft:grass;1;village",
        );
        let mut root = NbtMap::new();
        root.set_map("Data", level);
        assert_eq!(upgrade_level_projection(&mut root).unwrap(), 1343);
        let level = root.get_map("Data").unwrap();
        assert_eq!(level.get_int("DataVersion"), Some(1343));
        assert_eq!(level.get_long("Time"), Some(9_007_199_254_740_991));
        assert_eq!(
            level.get_map("spawn").unwrap().get("pos"),
            Some(&NbtValue::IntArray(vec![-32, 70, 16]))
        );
        assert_eq!(
            level.get_map("weather_data").unwrap().get_int("rain_time"),
            Some(900)
        );
        assert_eq!(
            level
                .get_map("world_clocks")
                .unwrap()
                .get_map("minecraft:overworld")
                .unwrap()
                .get_long("total_ticks"),
            Some(123456)
        );
        assert_eq!(
            level
                .get_map("difficulty_settings")
                .unwrap()
                .get_java_string("difficulty").and_then(nbt::JavaString::as_str),
            Some("hard")
        );
        assert!(
            level
                .get_map("world_gen_settings")
                .unwrap()
                .get_map("dimensions")
                .is_some()
        );
    }

    #[test]
    fn projected_player_uses_shared_uuid_and_dimension_converters() {
        let mut player = NbtMap::new();
        player.set_i32("DataVersion", 1343);
        player.set_i64("UUIDMost", 0x1234_5678_1234_5678);
        player.set_i64("UUIDLeast", 0x2345_6789_2345_6789);
        player.set_i32("Dimension", -1);
        player.set_string("LastKnownName", "Local name");
        upgrade_player_projection(&mut player).unwrap();
        assert_eq!(player.get_java_string("Dimension").and_then(nbt::JavaString::as_str), Some("minecraft:the_nether"));
        assert_eq!(player.get_java_string("LastKnownName").and_then(nbt::JavaString::as_str), Some("Local name"));
        assert_eq!(
            player.get("UUID"),
            Some(&NbtValue::IntArray(vec![
                0x1234_5678,
                0x1234_5678,
                0x2345_6789,
                0x2345_6789
            ]))
        );
    }

    fn written(kind: &str, original: Option<NbtMap>, copy: bool, version: i32) -> NbtMap {
        let empty = NbtMap::new();
        let options = ExportMetadata {
            version,
            version_name: "test",
            name: "copy",
            time: 100,
            day: 0,
            spawn: [0, 64, 0],
            difficulty: "hard",
            rules: &empty,
            weather: &empty,
            generation: &empty,
        };
        let bytes = write(kind, original, copy, &options).unwrap();
        binary::read_compound(&crate::compress::gunzip(&bytes).unwrap(), binary::Endian::Big).unwrap().1
    }

    /// WM-010: the cut's difficulty is live state, written on a copy too; only its member changes.
    #[test]
    fn a_copy_writes_the_cuts_difficulty_and_keeps_the_rest_of_the_record() {
        let mut settings = NbtMap::new();
        settings.set_string("difficulty", "normal");
        settings.set_bool("hardcore", true);
        let mut data = NbtMap::new();
        data.set_map("difficulty_settings", settings);
        let mut modern = NbtMap::new();
        modern.set_map("Data", data);
        let out = written("level", Some(modern), true, 5023);
        let record = out.get_map("Data").unwrap().get_map("difficulty_settings").unwrap();
        assert_eq!(record.get_java_string("difficulty").and_then(nbt::JavaString::as_str), Some("hard"));
        assert_eq!(record.get_boolean("hardcore"), Some(true), "the source's hardcore flag is kept");
        assert_eq!(out.get_map("Data").unwrap().get_long("Time"), Some(100));
        let mut data = NbtMap::new();
        data.set_byte("Difficulty", 2);
        let mut legacy = NbtMap::new();
        legacy.set_map("Data", data);
        let out = written("level", Some(legacy), true, 2586);
        assert_eq!(out.get_map("Data").unwrap().get_byte("Difficulty"), Some(3));
    }

    /// WM-009: a copy that materializes a saved-data file its source lacked stamps its version.
    #[test]
    fn a_materialized_saved_data_file_is_stamped_with_its_version() {
        for kind in ["clocks", "rules", "weather"] {
            assert_eq!(written(kind, None, true, 5023).get_int("DataVersion"), Some(5023), "{kind}");
            let mut original = NbtMap::new();
            original.set_i32("DataVersion", 4999);
            assert_eq!(written(kind, Some(original), true, 5023).get_int("DataVersion"), Some(4999), "{kind} keeps its own");
        }
    }
}
