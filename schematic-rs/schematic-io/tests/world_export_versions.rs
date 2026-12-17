use schematic_io::{
    dataconverter::types::{MapExt, ValueExt},
    model::{BlockState, Entity},
    nbt::{NbtMap, NbtValue, binary},
    world::{
        chunk::Chunk,
        metadata::{self, ExportMetadata},
        selection::{self, Bounds, EntityLocation},
        write,
    },
};
fn read(bytes: &[u8]) -> NbtMap {
    let bytes = schematic_io::world::compression::decode(bytes, 1).unwrap();
    binary::read_compound(&bytes, binary::Endian::Big)
        .unwrap()
        .1
}
/// A written chunk record (`write::compress_nbt`: zlib, region compression id 2).
fn read_chunk_record(bytes: &[u8]) -> NbtMap {
    let bytes = schematic_io::world::compression::decode(bytes, 2).unwrap();
    binary::read_compound(&bytes, binary::Endian::Big).unwrap().1
}
#[test]
fn world_metadata_uses_the_target_schema_instead_of_renaming_current_metadata() {
    let empty = NbtMap::new();
    let mut rules = NbtMap::new();
    rules.set_bool("minecraft:block_drops", false);
    let mut weather = NbtMap::new();
    weather.set_bool("raining", true);
    weather.set_i32("rainTime", 123);
    for version in [
        1631, 2586, 2730, 2975, 4189, 4556, 4671, 4765, 4766, 4770, 4771, 4772, 4786, 4903, 5023, 5136, 5141,
    ] {
        let options = ExportMetadata {
            version,
            version_name: "test",
            name: "Converted",
            time: 12345,
            day: 1000,
            spawn: [16, 64, -32],
            difficulty: "hard",
            rules: &rules,
            weather: &weather,
            generation: &empty,
        };
        let root = read(&metadata::write("level", None, false, &options).unwrap());
        let data = root.get_map("Data").unwrap();
        assert_eq!(data.get_int("DataVersion"), Some(version));
        assert_eq!(
            data.get_map("Version").unwrap().get_int("Id"),
            Some(version)
        );
        assert_eq!(data.get_long("Time"), Some(12345));
        assert_eq!(
            data.has_key("spawn"),
            version >= metadata::SPAWN_RECORD_VERSION
        );
        assert_eq!(
            data.get_int("SpawnX"),
            if version < metadata::SPAWN_RECORD_VERSION {
                Some(16)
            } else {
                None
            }
        );
        assert_eq!(
            data.has_key("difficulty_settings"),
            version >= metadata::DIFFICULTY_RECORD_VERSION
        );
        if version < metadata::SPLIT_STORAGE_VERSION {
            if version >= 4766 {
                assert!(!data.has_key("DayTime"));
                assert_eq!(
                    data.get_map("world_clocks")
                        .unwrap()
                        .get_map("minecraft:overworld")
                        .unwrap()
                        .get_long("total_ticks"),
                    Some(1000)
                );
            } else {
                assert_eq!(data.get_long("DayTime"), Some(1000));
                assert!(!data.has_key("world_clocks"));
            }
            if version >= 4771 {
                assert_eq!(
                    data.get_map("weather_data").unwrap().get_int("rain_time"),
                    Some(123)
                );
                assert!(!data.has_key("raining"));
            } else {
                assert_eq!(data.get_boolean("raining"), Some(true));
                assert!(!data.has_key("weather_data"));
            }
            let key = if version < metadata::REGISTRY_RULES_VERSION {
                "GameRules"
            } else {
                "game_rules"
            };
            let normalized = schematic_io::world::rules::normalize(data.get_map(key).unwrap());
            assert_eq!(normalized.get_boolean("block_drops"), Some(false));
            assert_eq!(
                data.has_key("WorldGenSettings"),
                (metadata::DIMENSION_GENERATOR_VERSION..4771).contains(&version)
            );
            assert_eq!(data.has_key("world_gen_settings"), version >= 4771);
            assert_eq!(
                data.has_key("generatorOptions"),
                version < metadata::DIMENSION_GENERATOR_VERSION
            );
        } else {
            assert!(!data.has_key("WorldGenSettings"));
            assert!(!data.has_key("DayTime"));
            let clocks = read(&metadata::write("clocks", None, false, &options).unwrap());
            assert_eq!(clocks.get_int("DataVersion"), Some(version));
            assert_eq!(
                clocks
                    .get_map("data")
                    .unwrap()
                    .get_map("minecraft:overworld")
                    .unwrap()
                    .get_long("total_ticks"),
                Some(1000)
            );
        }
    }
}
#[test]
fn pre_117_entities_are_inline_and_survive_the_same_version_converter_as_blocks() {
    let mut scene = write::empty_scene();
    scene.palette.push(BlockState::new("minecraft:stone"));
    scene.cells.push(0, 64, 0, 0);
    let mut nbt = NbtMap::new();
    nbt.set_generic("UUID", NbtValue::IntArray(vec![1, 2, 3, 4]));
    scene.entities.push(Entity {
        id: "minecraft:item".into(),
        pos: [0.5, 65.0, 0.5],
        nbt,
        placement: None,
    });
    let (bytes, _) = write::terrain(
        None,
        0,
        0,
        scene,
        Bounds {
            min: [0, 0, 0],
            max: [15, 255, 15],
        },
        &[],
        123,
        2586,
        &Default::default(),
    )
    .unwrap();
    let chunk = Chunk::read(&bytes, 2, false).unwrap();
    assert_eq!(chunk.version, 2586);
    let entities = chunk.data().get_list_unchecked("Entities").unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(
        entities[0].as_compound_ref().unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
        Some("minecraft:item")
    );
}

#[test]
fn pre_extended_height_entities_keep_positions_outside_the_block_domain() {
    // WIE-002: an entity's saved position is not bounded by the old target's 0..256 terrain.
    for y in [300.0, -10.0, 200.0] {
        let mut scene = write::empty_scene();
        scene.palette.push(BlockState::new("minecraft:stone"));
        scene.cells.push(0, 64, 0, 0);
        let mut nbt = NbtMap::new();
        nbt.set_generic("UUID", NbtValue::IntArray(vec![1, 2, 3, 4]));
        scene.entities.push(Entity { id: "minecraft:pig".into(), pos: [0.5, y, 0.5], nbt, placement: None });
        let (bytes, _) = write::terrain(
            None,
            0,
            0,
            scene,
            Bounds { min: [0, 0, 0], max: [15, 255, 15] },
            &[],
            123,
            2586,
            &Default::default(),
        )
        .unwrap();
        let chunk = Chunk::read(&bytes, 2, false).unwrap();
        let entities = chunk.data().get_list_unchecked("Entities").unwrap();
        assert_eq!(entities.len(), 1, "y={y}");
        let pos = entities[0].as_compound_ref().unwrap().get_list_unchecked("Pos").unwrap();
        assert_eq!(pos[1].as_double(), Some(y), "y={y}");
    }
}

#[test]
fn world_copy_metadata_keeps_unmodeled_clock_fields_and_source_schema() {
    let mut clocks = NbtMap::new();
    clocks.set_bool("paused", true);
    clocks.set_string("unmodeled", "keep");
    clocks.set_i64("total_ticks", 5);
    let mut data = NbtMap::new();
    data.set_map("minecraft:overworld", clocks);
    let mut root = NbtMap::new();
    root.set_i32("DataVersion", 5023);
    root.set_map("data", data);
    let empty = NbtMap::new();
    let options = ExportMetadata {
        version: 5023,
        version_name: "26.3",
        name: "Copy",
        time: 100,
        day: 200,
        spawn: [0, 64, 0],
        difficulty: "normal",
        rules: &empty,
        weather: &empty,
        generation: &empty,
    };
    let root = read(&metadata::write("clocks", Some(root), true, &options).unwrap());
    let clock = root
        .get_map("data")
        .unwrap()
        .get_map("minecraft:overworld")
        .unwrap();
    assert_eq!(clock.get_boolean("paused"), Some(true));
    assert_eq!(clock.get_java_string("unmodeled").and_then(nbt::JavaString::as_str), Some("keep"));
    assert_eq!(clock.get_long("total_ticks"), Some(200));
}
#[test]
fn world_generation_uses_versioned_height_and_empty_flat_settings() {
    let mut settings = NbtMap::new();
    settings.set_list("layers", vec![NbtValue::String("old".into())]);
    let mut generator = NbtMap::new();
    generator.set_map("settings", settings);
    let mut overworld = NbtMap::new();
    overworld.set_map("generator", generator);
    let mut dimensions = NbtMap::new();
    dimensions.set_map("minecraft:overworld", overworld);
    let mut preset = NbtMap::new();
    preset.set_map("dimensions", dimensions);
    for version in [2586, 2975, 4189, 4770, 4771, 4772, 5023] {
        let generated = metadata::generation(version, &preset, &NbtMap::new()).unwrap();
        let world = generated
            .get_map("dimensions")
            .unwrap()
            .get_map("minecraft:overworld")
            .unwrap();
        let ty = world.get_map("type").unwrap();
        assert_eq!(ty.get_int("min_y"), Some(0));
        assert_eq!(
            ty.get_int("height"),
            Some(if version < metadata::EXTENDED_HEIGHT_VERSION {
                256
            } else {
                384
            })
        );
        assert!(
            world
                .get_map("generator")
                .unwrap()
                .get_map("settings")
                .unwrap()
                .get_list_unchecked("layers")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            generated.get_boolean(if version < 4771 {
                "generate_features"
            } else {
                "generate_structures"
            }),
            Some(false)
        );
    }
}

#[test]
fn numeric_world_metadata_uses_legacy_flat_generator_strings() {
    let empty = NbtMap::new();
    for version in [99, 1343, 1451, 1506] {
        let options = ExportMetadata {
            version,
            version_name: "test",
            name: "Legacy",
            time: 0,
            day: 0,
            spawn: [0, 64, 0],
            difficulty: "normal",
            rules: &empty,
            weather: &empty,
            generation: &empty,
        };
        let root = read(&metadata::write("level", None, false, &options).unwrap());
        let data = root.get_map("Data").unwrap();
        if version < 1451 {
            assert_eq!(
                data.get_java_string("generatorOptions").and_then(nbt::JavaString::as_str),
                Some("3;minecraft:air;1;")
            );
        } else if version < 1506 {
            assert_eq!(
                data.get_java_string("generatorOptions").and_then(nbt::JavaString::as_str),
                Some("minecraft:air;1;")
            );
        } else {
            assert!(data.get_map("generatorOptions").is_some());
        }
        let mut projected = root;
        assert_eq!(
            metadata::upgrade_level_projection(&mut projected).unwrap(),
            version
        );
        assert!(
            projected
                .get_map("Data")
                .unwrap()
                .get_map("world_gen_settings")
                .is_some()
        );
    }
}

#[test]
fn copying_inline_prepared_metadata_updates_live_state_without_losing_source_fields() {
    let mut clock = NbtMap::new();
    clock.set_i64("total_ticks", 10);
    clock.set_bool("paused", true);
    clock.set_string("opaque", "keep");
    let mut clocks = NbtMap::new();
    clocks.set_map("minecraft:overworld", clock);
    clocks.set_map("mod:moon", NbtMap::new());
    let mut weather = NbtMap::new();
    weather.set_i32("rain_time", 30);
    weather.set_string("opaque", "keep");
    let mut data = NbtMap::new();
    data.set_i32("DataVersion", 4771);
    data.set_map("world_clocks", clocks);
    data.set_map("weather_data", weather);
    data.set_map("world_gen_settings", NbtMap::new());
    let mut root = NbtMap::new();
    root.set_map("Data", data);
    let empty = NbtMap::new();
    let mut weather = NbtMap::new();
    weather.set_i32("rainTime", 900);
    let options = ExportMetadata {
        version: 4771,
        version_name: "test",
        name: "Copy",
        time: 100,
        day: 200,
        spawn: [0, 64, 0],
        difficulty: "normal",
        rules: &empty,
        weather: &weather,
        generation: &empty,
    };
    let root = read(&metadata::write("level", Some(root), true, &options).unwrap());
    let data = root.get_map("Data").unwrap();
    let clocks = data.get_map("world_clocks").unwrap();
    let clock = clocks.get_map("minecraft:overworld").unwrap();
    assert_eq!(clock.get_long("total_ticks"), Some(200));
    assert_eq!(clock.get_boolean("paused"), Some(true));
    assert_eq!(clock.get_java_string("opaque").and_then(nbt::JavaString::as_str), Some("keep"));
    assert!(clocks.has_key("mod:moon"));
    assert_eq!(
        data.get_map("weather_data").unwrap().get_int("rain_time"),
        Some(900)
    );
    assert_eq!(
        data.get_map("weather_data").unwrap().get_java_string("opaque").and_then(nbt::JavaString::as_str),
        Some("keep")
    );
    assert!(!data.has_key("DayTime"));
    assert!(!data.has_key("rainTime"));
    assert!(data.has_key("world_gen_settings"));
}

/// WC-003 / R4: a copied world keeps an owned vehicle's whole subtree. The simulation emits the minecart (moved, its
/// supported pig dismounted to a root of its own) with the unsimulated mod rider it kept, that rider's own pig inside;
/// the merge writes exactly that, without restoring the dismounted pig. A later record saved with the owned UUID was
/// refused at load and is left as it was.
#[test]
fn a_world_copy_keeps_an_owned_vehicles_unsimulated_riders() {
    let parse = |snbt: &str| nbt::snbt::parse_compound(snbt).expect("fixture SNBT");
    let version = schematic_io::dataconverter::CANONICAL_DATA_VERSION;
    let original = parse(&format!(
        "{{DataVersion:{version},Position:[I;0,0],Entities:[\
         {{id:\"minecraft:minecart\",UUID:[I;1,1,1,1],Pos:[0.5d,64d,0.5d],Passengers:[\
           {{id:\"examplemod:gremlin\",UUID:[I;2,2,2,2],Pos:[0.5d,64.5d,0.5d],Mood:7,Passengers:[{{id:\"minecraft:pig\",UUID:[I;4,4,4,4],Pos:[0.5d,65d,0.5d]}}]}},\
           {{id:\"minecraft:pig\",UUID:[I;3,3,3,3],Pos:[0.5d,64.5d,0.5d]}}]}},\
         {{id:\"minecraft:minecart\",UUID:[I;1,1,1,1],Pos:[5.5d,64d,5.5d],Tags:[\"refused\"]}}]}}"
    ));
    let mut scene = write::empty_scene();
    for snbt in [
        "{id:\"minecraft:minecart\",UUID:[I;1,1,1,1],Pos:[2.5d,64d,0.5d],Passengers:[\
         {id:\"examplemod:gremlin\",UUID:[I;2,2,2,2],Pos:[2.5d,64.5d,0.5d],Mood:7,Passengers:[{id:\"minecraft:pig\",UUID:[I;4,4,4,4],Pos:[2.5d,65d,0.5d]}]}]}",
        "{id:\"minecraft:pig\",UUID:[I;3,3,3,3],Pos:[3.5d,64d,0.5d]}",
    ] {
        scene.entities.push(schematic_io::formats::entity_from_nbt(&parse(snbt)).expect("an entity record"));
    }
    // The receipt: the first cart record, the one the import admitted.
    let owned = write::Ownership {
        records: [EntityLocation { chunk: [0, 0], separate: true, index: 0 }].into_iter().collect(),
        uuids: [write::uuid_key(&parse("{UUID:[I;1,1,1,1]}"))].into_iter().collect(),
    };
    let (bytes, _) = write::entities(Some(original), 0, 0, scene, Bounds { min: [0, 0, 0], max: [15, 255, 15] }, &owned, version).unwrap();
    let root = read_chunk_record(&bytes);
    let entities: Vec<&NbtMap> = root.get_list_unchecked("Entities").unwrap().iter().filter_map(ValueExt::as_compound_ref).collect();
    assert_eq!(entities.len(), 3, "the refused duplicate, the copied cart, the dismounted pig");
    let one = write::uuid_key(&parse("{UUID:[I;1,1,1,1]}"));
    let refused: Vec<_> = entities.iter().filter(|m| write::uuid_key(m) == one && m.get("Tags").is_some()).collect();
    assert_eq!(refused.len(), 1, "the refused duplicate is kept as it was");
    let cart = entities.iter().find(|m| write::uuid_key(m) == one && m.get("Tags").is_none()).expect("the copied cart");
    let riders: Vec<&NbtMap> = cart.get_list_unchecked("Passengers").expect("the cart keeps its rider").iter().filter_map(ValueExt::as_compound_ref).collect();
    assert_eq!(riders.len(), 1, "only the unsimulated rider: the dismounted pig is not restored");
    assert_eq!(riders[0].get_java_string("id").and_then(nbt::JavaString::as_str), Some("examplemod:gremlin"));
    assert_eq!(riders[0].get_int("Mood"), Some(7), "its opaque fields survive");
    assert_eq!(riders[0].get_list_unchecked("Passengers").map(<[NbtValue]>::len), Some(1), "with its own rider");
    let pig = write::uuid_key(&parse("{UUID:[I;3,3,3,3]}"));
    assert!(entities.iter().any(|m| write::uuid_key(m) == pig && m.get("Passengers").is_none()), "the dismounted pig is its own root");
}

/// WC-003 / R3: ownership names records by where they are saved, not by saved UUID. Two records saved with one UUID in
/// different chunks: the import admits the first (chunk 0) and refuses the second (chunk 1). The selection reports
/// each record's location; a copy rewrites only the admitted record, so chunk 1's duplicate is left as it was even
/// when the simulated pig walks into chunk 1 (a UUID-keyed ownership consumed the duplicate there instead).
#[test]
fn a_world_copy_owns_only_the_admitted_record_of_a_uuid_saved_in_two_chunks() {
    let parse = |snbt: &str| nbt::snbt::parse_compound(snbt).expect("fixture SNBT");
    let version = schematic_io::dataconverter::CANONICAL_DATA_VERSION;
    let bounds = Bounds { min: [0, 0, 0], max: [31, 255, 15] };
    let terrain = |x: i32| {
        let mut scene = write::empty_scene();
        scene.palette.push(BlockState::new("minecraft:stone"));
        scene.cells.push(x * 16, 63, 0, 0);
        let (bytes, _) = write::terrain(None, x, 0, scene, bounds, &[], 0, version, &Default::default()).unwrap();
        Chunk::read(&bytes, 2, false).unwrap()
    };
    let first = parse(&format!(
        "{{DataVersion:{version},Position:[I;0,0],Entities:[\
         {{id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[0.5d,64d,0.5d],Tags:[\"first\"]}}]}}"
    ));
    let second = parse(&format!(
        "{{DataVersion:{version},Position:[I;1,0],Entities:[\
         {{id:\"minecraft:cow\",UUID:[I;9,9,9,9],Pos:[16.5d,64d,0.5d]}},\
         {{id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[17.5d,64d,0.5d],Tags:[\"second\"]}}]}}"
    ));
    let selected = selection::import(
        "two chunks",
        bounds,
        schematic_io::world::chunk::ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" },
        [Ok((terrain(0), Some(first.clone()))), Ok((terrain(1), Some(second.clone())))],
    )
    .unwrap();
    let location = |x: i32, index: usize| EntityLocation { chunk: [x, 0], separate: true, index };
    assert_eq!(selected.entity_sources, [location(0, 0), location(1, 0), location(1, 1)]);
    assert_eq!(selected.image.entities.len(), selected.entity_sources.len());
    // The import's receipt admits the first pig and the cow, and refuses the second pig (a duplicate saved UUID).
    let pig = write::uuid_key(&parse("{UUID:[I;1,1,1,1]}"));
    let cow = write::uuid_key(&parse("{UUID:[I;9,9,9,9]}"));
    let owned = write::Ownership {
        records: [selected.entity_sources[0], selected.entity_sources[1]].into_iter().collect(),
        uuids: [pig.clone(), cow.clone()].into_iter().collect(),
    };
    assert_eq!(selected.entity_sources[1].path(), "entities/1/0");
    assert_eq!(EntityLocation::parse("entities/1/0", 1), Some(location(1, 1)));
    // The simulation moved the first pig into chunk 1 and kept the cow.
    let mut scene = write::empty_scene();
    for snbt in [
        "{id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[20.5d,64d,0.5d],Tags:[\"first\"]}",
        "{id:\"minecraft:cow\",UUID:[I;9,9,9,9],Pos:[16.5d,64d,0.5d]}",
    ] {
        scene.entities.push(schematic_io::formats::entity_from_nbt(&parse(snbt)).expect("an entity record"));
    }
    let tags = |m: &NbtMap| m.get_list_unchecked("Tags").and_then(|t| t.first()?.as_string().map(str::to_owned));
    let (bytes, _) = write::entities(Some(first), 0, 0, write::empty_scene(), bounds, &owned, version).unwrap();
    assert!(read_chunk_record(&bytes).get_list_unchecked("Entities").unwrap().is_empty(), "the admitted pig left chunk 0");
    let (bytes, _) = write::entities(Some(second), 1, 0, scene, bounds, &owned, version).unwrap();
    let root = read_chunk_record(&bytes);
    let entities: Vec<&NbtMap> = root.get_list_unchecked("Entities").unwrap().iter().filter_map(ValueExt::as_compound_ref).collect();
    assert_eq!(entities.len(), 3, "the refused duplicate, the moved pig, the cow");
    let pigs: Vec<_> = entities.iter().filter(|m| write::uuid_key(m) == pig).map(|m| tags(*m)).collect();
    assert_eq!(pigs, [Some("second".to_owned()), Some("first".to_owned())], "the refused duplicate is kept as it was");
    assert_eq!(entities.iter().filter(|m| write::uuid_key(m) == cow).count(), 1, "the owned cow is rewritten once");
}

/// WC-003 / R3: a chunk saved since separate entity storage that still carries an inline entity list (the game loads
/// it with the chunk). The import admits from both lists, each record named by its list (`separate`) and index; a
/// copy writes the simulated entities to the entity container and removes each admitted record from whichever list
/// it came from, so nothing is duplicated. The inline duplicate the import refused stays as it was.
#[test]
fn a_world_copy_takes_admitted_records_out_of_a_modern_chunks_inline_list() {
    let parse = |snbt: &str| nbt::snbt::parse_compound(snbt).expect("fixture SNBT");
    let version = schematic_io::dataconverter::CANONICAL_DATA_VERSION;
    let bounds = Bounds { min: [0, 0, 0], max: [15, 255, 15] };
    let scene = || {
        let mut scene = write::empty_scene();
        scene.palette.push(BlockState::new("minecraft:stone"));
        scene.cells.push(0, 63, 0, 0);
        scene
    };
    let (bytes, _) = write::terrain(None, 0, 0, scene(), bounds, &[], 0, version, &Default::default()).unwrap();
    let mut root = read_chunk_record(&bytes);
    let inline = parse(
        "{Entities:[\
         {id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[0.5d,64d,0.5d],Tags:[\"inline\"]},\
         {id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[1.5d,64d,0.5d],Tags:[\"refused\"]}]}",
    );
    root.set_list("Entities", inline.get_list_unchecked("Entities").unwrap().to_vec());
    let container = parse(&format!(
        "{{DataVersion:{version},Position:[I;0,0],Entities:[{{id:\"minecraft:cow\",UUID:[I;9,9,9,9],Pos:[2.5d,64d,0.5d]}}]}}"
    ));
    let selected = selection::import(
        "inline and separate",
        bounds,
        schematic_io::world::chunk::ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" },
        [Ok((Chunk::from_root(root.clone()).unwrap(), Some(container.clone())))],
    )
    .unwrap();
    let inline_at = |index: usize| EntityLocation { chunk: [0, 0], separate: false, index };
    let separate_at = |index: usize| EntityLocation { chunk: [0, 0], separate: true, index };
    assert_eq!(selected.entity_sources, [inline_at(0), inline_at(1), separate_at(0)]);
    // The import's receipt: the inline pig and the cow; the second inline pig is a refused duplicate.
    let pig = write::uuid_key(&parse("{UUID:[I;1,1,1,1]}"));
    let cow = write::uuid_key(&parse("{UUID:[I;9,9,9,9]}"));
    let owned = write::Ownership {
        records: [inline_at(0), separate_at(0)].into_iter().collect(),
        uuids: [pig.clone(), cow.clone()].into_iter().collect(),
    };
    // The region keeps only the refused inline record.
    let (bytes, _) = write::terrain(Some(Chunk::from_root(root).unwrap()), 0, 0, scene(), bounds, &[], 0, version, &owned).unwrap();
    let chunk = Chunk::read(&bytes, 2, false).unwrap();
    let inline: Vec<&NbtMap> = chunk.data().get_list_unchecked("Entities").unwrap().iter().filter_map(ValueExt::as_compound_ref).collect();
    assert_eq!(inline.len(), 1, "the admitted inline pig leaves the inline list");
    assert_eq!(inline[0].get_list_unchecked("Tags").and_then(|t| t.first()?.as_string()), Some("refused"));
    // The entity container holds each simulated entity once.
    let mut emitted = write::empty_scene();
    for snbt in [
        "{id:\"minecraft:pig\",UUID:[I;1,1,1,1],Pos:[0.5d,64d,3.5d],Tags:[\"inline\"]}",
        "{id:\"minecraft:cow\",UUID:[I;9,9,9,9],Pos:[2.5d,64d,0.5d]}",
    ] {
        emitted.entities.push(schematic_io::formats::entity_from_nbt(&parse(snbt)).expect("an entity record"));
    }
    let (bytes, _) = write::entities(Some(container), 0, 0, emitted, bounds, &owned, version).unwrap();
    let root = read_chunk_record(&bytes);
    let entities: Vec<&NbtMap> = root.get_list_unchecked("Entities").unwrap().iter().filter_map(ValueExt::as_compound_ref).collect();
    assert_eq!(entities.len(), 2, "the simulated pig and cow, once each");
    assert_eq!(entities.iter().filter(|m| write::uuid_key(m) == pig).count(), 1);
    assert_eq!(entities.iter().filter(|m| write::uuid_key(m) == cow).count(), 1);
}

/// 26.4 (V5116, V5123): a chunk written at 5136 spells its status `status`, stores per-block `biomes`, and names its
/// fluid ticks by the merged fluids, as the simulation does. It reads back as finished. Written for 26.3, the tick on
/// flowing water names the flowing fluid, and the import's upgrade merges it again.
#[test]
fn chunks_written_at_26_4_use_its_field_names_and_import_back() {
    use schematic_io::world::selection::SavedTick;
    let text = |map: &NbtMap, key: &str| map.get_java_string(key).and_then(nbt::JavaString::as_str).map(str::to_owned);
    let mut scene = write::empty_scene();
    let mut water = BlockState::new("minecraft:water");
    water.set_property("level", "3");
    scene.palette.push(water);
    scene.cells.push(1, 64, 0, 0);
    let ticks = [SavedTick { pos: [1, 64, 0], id: "minecraft:water".into(), delay: 5, priority: 0, fluid: true }];
    let bounds = Bounds { min: [0, 0, 0], max: [15, 255, 15] };
    let (older, _) = write::terrain(None, 0, 0, scene.clone(), bounds, &ticks, 0, 5023, &Default::default()).unwrap();
    let (bytes, _) = write::terrain(None, 0, 0, scene, bounds, &ticks, 0, 5136, &Default::default()).unwrap();
    let chunk = Chunk::read(&bytes, 2, false).unwrap();
    assert_eq!(chunk.version, 5136);
    let data = chunk.data();
    assert_eq!(text(data, "status").as_deref(), Some("minecraft:full"));
    assert!(!data.has_key("Status"));
    assert!(chunk.fully_generated());
    let section = data
        .get_list_unchecked("sections")
        .unwrap()
        .iter()
        .filter_map(ValueExt::as_compound_ref)
        .find(|section| section.get_int("Y") == Some(4))
        .unwrap();
    assert!(section.has_key("biomes") && !section.has_key("noise_biomes"));
    let fluid = data.get_list_unchecked("fluid_ticks").unwrap()[0].as_compound_ref().unwrap();
    assert_eq!(text(fluid, "i").as_deref(), Some("minecraft:water"));

    let selected = selection::import(
        "26.4",
        bounds,
        schematic_io::world::chunk::ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" },
        [Ok((chunk, None))],
    )
    .unwrap();
    assert_eq!(selected.ticks.len(), 1);
    assert_eq!(selected.ticks[0].id, "minecraft:water");
    assert!(selected.ticks[0].fluid);

    let older = Chunk::read(&older, 2, false).unwrap();
    let fluid = older.data().get_list_unchecked("fluid_ticks").unwrap()[0].as_compound_ref().unwrap();
    assert_eq!(text(fluid, "i").as_deref(), Some("minecraft:flowing_water"));
    let selected = selection::import(
        "26.3",
        bounds,
        schematic_io::world::chunk::ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" },
        [Ok((older, None))],
    )
    .unwrap();
    assert_eq!(selected.ticks.len(), 1);
    assert_eq!(selected.ticks[0].id, "minecraft:water");
}

/// 26.4.1 (5141) is the simulator's own version: a chunk written for it is stamped 5141, keeps 26.4's field names,
/// and carries no heightmaps, which the game primes from the blocks on load (V5138 clears the final heightmaps of
/// every older chunk for the same reason). It reads back as finished, at the version the import needs no fix for.
#[test]
fn chunks_written_at_26_4_1_stamp_its_version_and_leave_heightmaps_to_the_game() {
    use schematic_io::dataconverter::{CANONICAL_DATA_VERSION, DATACONVERTER_FORWARD_MAX};
    assert_eq!((CANONICAL_DATA_VERSION, DATACONVERTER_FORWARD_MAX), (5141, 5141));
    let mut scene = write::empty_scene();
    scene.palette.push(BlockState::new("minecraft:stone"));
    scene.cells.push(1, 64, 0, 0);
    let bounds = Bounds { min: [0, 0, 0], max: [15, 255, 15] };
    let (bytes, _) = write::terrain(None, 0, 0, scene, bounds, &[], 0, 5141, &Default::default()).unwrap();
    let chunk = Chunk::read(&bytes, 2, false).unwrap();
    assert_eq!(chunk.version, 5141);
    let data = chunk.data();
    assert_eq!(data.get_java_string("status").and_then(nbt::JavaString::as_str), Some("minecraft:full"));
    assert!(data.get_map("Heightmaps").is_some_and(|heightmaps| MapExt::keys(heightmaps).is_empty()));
    assert!(chunk.fully_generated());
    let selected = selection::import(
        "26.4.1",
        bounds,
        schematic_io::world::chunk::ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" },
        [Ok((chunk, None))],
    )
    .unwrap();
    assert_eq!(selected.image.data_version, 5141);
    assert_eq!(selected.image.block_count, 1);
    assert!(selected.image.states.iter().any(|state| state.name == "minecraft:stone"));
}

/// A chunk 26.4 upgraded from 26.3 is back at `noise_biomes`, waiting only to fill its per-block biomes: its terrain
/// is finished, so it is selectable.
#[test]
fn an_upgraded_26_3_chunk_waiting_for_per_block_biomes_is_finished() {
    let mut retrogen = NbtMap::new();
    retrogen.set_string("target_status", "minecraft:full");
    retrogen.set_list("statuses_to_rerun", vec![NbtValue::String("minecraft:biomes".into())]);
    let mut root = NbtMap::new();
    root.set_i32("DataVersion", 5136);
    root.set_i32("xPos", 0);
    root.set_i32("zPos", 0);
    root.set_string("status", "minecraft:noise_biomes");
    root.set_map("retrogen", retrogen.clone());
    root.set_list("sections", Vec::<NbtValue>::new());
    assert!(Chunk::from_root(root.clone()).unwrap().fully_generated());
    retrogen.set_list(
        "statuses_to_rerun",
        vec![NbtValue::String("minecraft:biomes".into()), NbtValue::String("minecraft:features".into())],
    );
    root.set_map("retrogen", retrogen);
    assert!(!Chunk::from_root(root).unwrap().fully_generated());
}
