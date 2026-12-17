//! Format adapters never interpret a versioned field: an entity record reaches versioned conversion as the file
//! wrote it, conversion takes the whole record, and a container's placement applies after it (WC-001, WC-002,
//! WC-004, WC-014).

use schematic_io::convert::{self, EntityRecord, ENTITY_RECORD_KEYS};
use schematic_io::dataconverter::types::{MapExt, ValueExt};
use schematic_io::dataconverter::{CANONICAL_DATA_VERSION, DATACONVERTER_FORWARD_MAX};
use schematic_io::formats::{classic, structure};
use schematic_io::model::{Entity, Schematic};
use schematic_io::nbt::{NbtMap, NbtValue};

fn ints(values: [i32; 3]) -> NbtValue {
    NbtValue::list(values.into_iter().map(NbtValue::Int).collect())
}

fn doubles(values: [f64; 3]) -> NbtValue {
    NbtValue::list(values.into_iter().map(NbtValue::Double).collect())
}

/// A one-block structure holding one entity record.
fn structure_root(data_version: Option<i32>, entity_nbt: NbtMap, pos: [f64; 3], block_pos: [i32; 3]) -> NbtMap {
    let mut state = NbtMap::new();
    state.set_string("Name", "minecraft:stone");
    let mut block = NbtMap::new();
    block.set_generic("pos", ints([0, 0, 0]));
    block.set_i32("state", 0);
    let mut entity = NbtMap::new();
    entity.set_generic("pos", doubles(pos));
    entity.set_generic("blockPos", ints(block_pos));
    entity.set_map("nbt", entity_nbt);
    let mut root = NbtMap::new();
    if let Some(version) = data_version {
        root.set_i32("DataVersion", version);
    }
    root.set_generic("size", ints([1, 2, 1]));
    root.set_list("palette", vec![NbtValue::Compound(state)]);
    root.set_list("blocks", vec![NbtValue::Compound(block)]);
    root.set_list("entities", vec![NbtValue::Compound(entity)]);
    root
}

fn assert_disjoint(entity: &Entity) {
    for key in ENTITY_RECORD_KEYS {
        assert!(!entity.nbt.contains_key(key), "{key} duplicated in the opaque NBT of {entity:?}");
    }
}

#[test]
fn a_legacy_structure_entity_id_reaches_its_namespace_conversion_raw() {
    for version in [Some(512), None] {
        let mut pig = NbtMap::new();
        pig.set_string("id", "Pig");
        pig.set_generic("Pos", doubles([0.5, 1.0, 0.5]));
        let mut schematic = structure::read(&structure_root(version, pig, [0.5, 1.0, 0.5], [0, 1, 0])).unwrap();
        assert_eq!(schematic.entities[0].id, "Pig", "the reader keeps the raw spelling");
        convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION).unwrap();
        assert_eq!(schematic.entities[0].id, "minecraft:pig", "V705 renames the raw Pig ({version:?})");
        assert_disjoint(&schematic.entities[0]);
    }
}

#[test]
fn a_custom_entity_namespace_survives_read_and_write() {
    let mut vehicle = NbtMap::new();
    vehicle.set_string("id", "example:vehicle");
    vehicle.set_generic("Pos", doubles([0.5, 1.0, 0.5]));
    let mut schematic =
        structure::read(&structure_root(Some(CANONICAL_DATA_VERSION), vehicle, [0.5, 1.0, 0.5], [0, 1, 0])).unwrap();
    convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION).unwrap();
    assert_eq!(schematic.entities[0].id, "example:vehicle");
    let EntityRecord(record) = EntityRecord::encode(&schematic.entities[0]);
    assert_eq!(
        record.get_java_string("id").and_then(schematic_io::nbt::JavaString::as_str),
        Some("example:vehicle")
    );
}

#[test]
fn a_v135_root_replacement_keeps_typed_and_opaque_positions_in_agreement() {
    let mut vehicle = NbtMap::new();
    vehicle.set_string("id", "Boat");
    vehicle.set_generic("Pos", doubles([10.0, 64.0, 10.0]));
    let mut rider = NbtMap::new();
    rider.set_map("Riding", vehicle);
    let mut schematic = Schematic::default();
    schematic.meta.data_version = Some(134);
    schematic.entities.push(Entity { id: "Pig".into(), pos: [10.0, 65.0, 10.0], nbt: rider, placement: None });
    convert::convert_to(&mut schematic, 135).unwrap();
    let root = &schematic.entities[0];
    assert_eq!(root.id, "Boat");
    assert_eq!(root.pos, [10.0, 64.0, 10.0], "the vehicle becomes the root");
    assert_disjoint(root);
    let passenger = root.nbt.get_list_unchecked("Passengers").unwrap()[0].as_compound_ref().unwrap();
    assert_eq!(passenger.get("Pos"), Some(&doubles([10.0, 65.0, 10.0])), "the rider keeps its position");
    assert_eq!(passenger.get_java_string("id").and_then(schematic_io::nbt::JavaString::as_str), Some("Pig"));

    // The reverse obeys the same ownership: back across V135 the rider is the root again.
    convert::convert_to(&mut schematic, 134).unwrap();
    for entity in &schematic.entities {
        assert_disjoint(entity);
    }
}

#[test]
fn a_structure_attachment_anchor_is_the_records_on_both_sides_of_v4314() {
    for modern in [false, true] {
        let mut frame = NbtMap::new();
        frame.set_string("id", "minecraft:item_frame");
        frame.set_generic("Pos", doubles([1000.5, 65.5, 1000.5]));
        frame.set_byte("Facing", 3);
        frame.set_generic("UUID", NbtValue::IntArray(vec![1, 2, 3, 4]));
        if modern {
            frame.set_generic("block_pos", NbtValue::IntArray(vec![1000, 65, 1000]));
        } else {
            frame.set_i32("TileX", 1000);
            frame.set_i32("TileY", 65);
            frame.set_i32("TileZ", 1000);
        }
        let root = structure_root(Some(if modern { 4314 } else { 4313 }), frame, [0.5, 1.5, 0.5], [0, 1, 0]);
        let mut schematic = structure::read(&root).unwrap();
        convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION).unwrap();
        let entity = &schematic.entities[0];
        assert_eq!(entity.pos, [0.5, 1.5, 0.5], "modern={modern}");
        assert_eq!(entity.nbt.get("block_pos"), Some(&NbtValue::IntArray(vec![0, 1, 0])), "modern={modern}");
        assert!(!entity.nbt.contains_key("UUID"), "placement drops the saved UUID");
        assert!(entity.placement.is_none(), "the placement is applied once");
        assert_disjoint(entity);
    }
}

/// A classic MCEdit root: `width` cells along x at y = z = 0.
fn classic_root(blocks: &[u8], data: &[u8], tiles: Vec<NbtMap>) -> NbtMap {
    let mut root = NbtMap::new();
    root.set_short("Width", blocks.len() as i16);
    root.set_short("Height", 1);
    root.set_short("Length", 1);
    root.set_string("Materials", "Alpha");
    root.set_generic("Blocks", NbtValue::ByteArray(blocks.iter().map(|&b| b as i8).collect()));
    root.set_generic("Data", NbtValue::ByteArray(data.iter().map(|&b| b as i8).collect()));
    root.set_list("TileEntities", tiles.into_iter().map(NbtValue::Compound).collect::<Vec<_>>());
    root.set_list("Entities", Vec::new());
    root
}

fn tile(id: &str, x: i32) -> NbtMap {
    let mut tile = NbtMap::new();
    tile.set_string("id", id);
    tile.set_i32("x", x);
    tile.set_i32("y", 0);
    tile.set_i32("z", 0);
    tile
}

#[test]
fn a_classic_skull_and_note_block_keep_their_tile_derived_state() {
    let mut skull = tile("Skull", 0);
    skull.set_byte("SkullType", 3);
    skull.set_byte("Rot", 11);
    let mut owner = NbtMap::new();
    owner.set_string("Name", "Steve");
    skull.set_map("Owner", owner);
    let mut note = tile("Music", 1);
    note.set_byte("note", 17);
    note.set_byte("powered", 1);
    let root = classic_root(&[144, 25], &[1, 0], vec![skull, note]);
    let mut schematic = classic::read(&root).unwrap();
    convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION).unwrap();
    let state_at = |x: i32| {
        let row = (0..schematic.cells.len()).find(|&i| schematic.cells.x[i] == x).expect("a non-air cell");
        schematic.palette[schematic.cells.state[row] as usize].clone()
    };
    let head = state_at(0);
    assert_eq!(head.name, "minecraft:player_head");
    assert!(head.properties.contains(&("rotation".to_owned(), "11".to_owned())), "{head:?}");
    let note_block = state_at(1);
    assert_eq!(note_block.name, "minecraft:note_block");
    assert!(note_block.properties.contains(&("note".to_owned(), "17".to_owned())), "{note_block:?}");
    assert!(note_block.properties.contains(&("powered".to_owned(), "true".to_owned())), "{note_block:?}");
    assert_eq!(schematic.cells.len(), 2, "both cells survive");
    let head_entity = schematic.block_entities.iter().find(|be| be.pos == [0, 0, 0]).expect("the skull keeps its block entity");
    assert!(
        ["profile", "SkullOwner", "Owner"].iter().any(|key| head_entity.nbt.contains_key(key)),
        "the player profile survives: {head_entity:?}"
    );
}

// --- merged-main audit 2026-11-10, lane D: positioned records, schemas and admission -------------------------

use schematic_io::formats::{litematic, BlockEntityEnvelope, BlockStateSchema, FrameShift};
use schematic_io::model::{BlockEntity, BlockState};
use schematic_io::nbt::binary;

fn raw_nbt(root: &NbtMap) -> Vec<u8> {
    binary::write_compound("", root, binary::Endian::Big).unwrap()
}

fn compound(pairs: Vec<(&str, NbtValue)>) -> NbtMap {
    let mut map = NbtMap::new();
    for (key, value) in pairs {
        map.set_generic(key, value);
    }
    map
}

/// WC-001: one schema-aware visitor moves every semantic position a record holds — never a UUID or a leash that
/// names an entity — and accepts the block-position codec's list spelling.
#[test]
fn a_frame_shift_moves_every_semantic_position_and_leaves_identities() {
    let global = |p: [i32; 3]| compound(vec![("dimension", NbtValue::String("minecraft:overworld".into())), ("pos", NbtValue::IntArray(p.to_vec()))]);
    let mut memories = NbtMap::new();
    memories.set_map("minecraft:home", compound(vec![("value", NbtValue::Compound(global([110, 64, 120])))]));
    memories.set_map("minecraft:visited_block_positions", compound(vec![("value", NbtValue::list(vec![NbtValue::Compound(global([101, 65, 102]))]))]));
    let rider = compound(vec![
        ("id", NbtValue::String("minecraft:pig".into())),
        ("Pos", doubles([101.0, 65.0, 100.0])),
        ("leash", NbtValue::Compound(compound(vec![("UUID", NbtValue::IntArray(vec![1, 2, 3, 4]))]))),
    ]);
    let nbt = compound(vec![
        ("UUID", NbtValue::IntArray(vec![100, 64, 100, 7])),
        ("sleeping_pos", NbtValue::IntArray(vec![100, 64, 101])),
        ("home_pos", ints([105, 64, 105])),
        ("leash", NbtValue::IntArray(vec![102, 64, 100])),
        ("flower_pos", NbtValue::IntArray(vec![103, 64, 103])),
        ("Brain", NbtValue::Compound(compound(vec![("memories", NbtValue::Compound(memories))]))),
        ("Passengers", NbtValue::list(vec![NbtValue::Compound(rider)])),
    ]);
    let mut entity = Entity { id: "minecraft:bee".into(), pos: [100.5, 64.0, 100.5], nbt, placement: None };
    FrameShift([-100, -64, -100]).entity(&mut entity);
    assert_eq!(entity.pos, [0.5, 0.0, 0.5]);
    let n = &entity.nbt;
    assert_eq!(n.get("UUID"), Some(&NbtValue::IntArray(vec![100, 64, 100, 7])), "a UUID is not a position");
    assert_eq!(n.get("sleeping_pos"), Some(&NbtValue::IntArray(vec![0, 0, 1])));
    assert_eq!(n.get("home_pos"), Some(&NbtValue::IntArray(vec![5, 0, 5])), "the codec's list spelling moves too");
    assert_eq!(n.get("leash"), Some(&NbtValue::IntArray(vec![2, 0, 0])), "a block-knot leash moves");
    assert_eq!(n.get("flower_pos"), Some(&NbtValue::IntArray(vec![3, 0, 3])));
    let memories = n.get_map("Brain").unwrap().get_map("memories").unwrap();
    let home = memories.get_map("minecraft:home").unwrap().get_map("value").unwrap();
    assert_eq!(home.get("pos"), Some(&NbtValue::IntArray(vec![10, 0, 20])));
    let visited = memories.get_map("minecraft:visited_block_positions").unwrap().get_list_unchecked("value").unwrap();
    assert_eq!(visited[0].as_compound_ref().unwrap().get("pos"), Some(&NbtValue::IntArray(vec![1, 1, 2])));
    let rider = n.get_list_unchecked("Passengers").unwrap()[0].as_compound_ref().unwrap();
    assert_eq!(rider.get("Pos"), Some(&doubles([1.0, 1.0, 0.0])));
    assert!(matches!(rider.get("leash"), Some(NbtValue::Compound(_))), "an entity leash is not a position");

    let mut hive = BlockEntity { pos: [100, 64, 100], id: "minecraft:beehive".into(), nbt: compound(vec![("flower_pos", NbtValue::IntArray(vec![104, 64, 100]))]) };
    let mut gateway = BlockEntity { pos: [100, 70, 100], id: "minecraft:end_gateway".into(), nbt: compound(vec![("exit_portal", NbtValue::IntArray(vec![200, 70, 300]))]) };
    let shift = FrameShift([-100, -64, -100]);
    shift.block_entity(&mut hive);
    shift.block_entity(&mut gateway);
    assert_eq!((hive.pos, hive.nbt.get("flower_pos")), ([0, 0, 0], Some(&NbtValue::IntArray(vec![4, 0, 0]))));
    assert_eq!(gateway.nbt.get("exit_portal"), Some(&NbtValue::IntArray(vec![100, 6, 200])));
    shift.inverse().block_entity(&mut gateway);
    assert_eq!(gateway.nbt.get("exit_portal"), Some(&NbtValue::IntArray(vec![200, 70, 300])), "the inverse undoes it");
}

/// WC-002: a schematic export moves each record as a whole, so a passenger stays beside its vehicle.
#[test]
fn an_exported_passenger_moves_with_its_vehicle() {
    let rider = compound(vec![("id", NbtValue::String("minecraft:pig".into())), ("Pos", doubles([101.0, 1.0, 100.0]))]);
    let mut schematic = Schematic::default();
    schematic.meta.data_version = Some(CANONICAL_DATA_VERSION);
    schematic.palette.push(BlockState::new("minecraft:stone"));
    schematic.cells.push(100, 0, 100, 0);
    schematic.entities.push(Entity {
        id: "minecraft:oak_boat".into(),
        pos: [100.0, 1.0, 100.0],
        nbt: compound(vec![("Passengers", NbtValue::list(vec![NbtValue::Compound(rider)]))]),
        placement: None,
    });
    for format in [schematic_io::ExportFormat::Sponge, schematic_io::ExportFormat::Structure, schematic_io::ExportFormat::Litematic] {
        let (bytes, _) = schematic_io::export(schematic.clone(), format, 0, 0).unwrap();
        let image = schematic_io::import(&bytes).unwrap();
        let boat = &image.entities[0];
        assert_eq!(boat.pos, [0.0, 1.0, 0.0], "{format:?}");
        let rider = boat.nbt.get_list_unchecked("Passengers").unwrap()[0].as_compound_ref().unwrap();
        assert_eq!(rider.get("Pos"), Some(&doubles([1.0, 1.0, 0.0])), "{format:?}");
    }
}

/// WC-005: a schematic newer than the converters is refused at the one checked boundary, as is an export target
/// outside their range.
#[test]
fn a_future_schematic_version_is_refused_not_relabelled() {
    let mut root = structure_root(Some(i32::MAX), NbtMap::new(), [0.5, 1.0, 0.5], [0, 1, 0]);
    root.set_list("entities", Vec::new());
    let error = schematic_io::import(&raw_nbt(&root)).expect_err("a future data version holds unknown semantics");
    assert!(error.to_string().contains("newer than this application supports"), "{error}");
    let mut schematic = Schematic::default();
    schematic.meta.data_version = Some(CANONICAL_DATA_VERSION);
    assert!(convert::convert_to(&mut schematic, DATACONVERTER_FORWARD_MAX + 1).is_err());
    assert_eq!(schematic.meta.data_version, Some(CANONICAL_DATA_VERSION), "a refused conversion relabels nothing");
}

/// WC-008: a later air write at a cell erases the earlier block before the sparse image drops air.
#[test]
fn a_later_air_record_erases_an_earlier_block() {
    // From 5006 a state's name is `id` (`BlockStateFieldNamesFix`).
    let state = |name: &str| NbtValue::Compound(compound(vec![("id", NbtValue::String(name.into()))]));
    let block = |state: i32| NbtValue::Compound(compound(vec![("pos", ints([0, 0, 0])), ("state", NbtValue::Int(state))]));
    let mut root = NbtMap::new();
    root.set_i32("DataVersion", CANONICAL_DATA_VERSION);
    root.set_generic("size", ints([1, 1, 1]));
    root.set_list("palette", vec![state("minecraft:stone"), state("minecraft:air")]);
    root.set_list("blocks", vec![block(0), block(1)]);
    root.set_list("entities", Vec::new());
    let image = schematic_io::import(&raw_nbt(&root)).unwrap();
    assert_eq!(image.block_count, 0, "stone then air at one cell leaves no block");
    root.set_list("blocks", vec![block(1), block(0)]);
    assert_eq!(schematic_io::import(&raw_nbt(&root)).unwrap().block_count, 1, "air then stone leaves the stone");
}

fn litematic_root(position: [i32; 3], size: [i32; 3], palette: Vec<NbtValue>, states: Vec<i64>) -> NbtMap {
    let xyz = |v: [i32; 3]| NbtValue::Compound(compound(vec![("x", NbtValue::Int(v[0])), ("y", NbtValue::Int(v[1])), ("z", NbtValue::Int(v[2]))]));
    let region = compound(vec![
        ("Position", xyz(position)),
        ("Size", xyz(size)),
        ("BlockStatePalette", NbtValue::list(palette)),
        ("BlockStates", NbtValue::LongArray(states)),
    ]);
    let mut root = NbtMap::new();
    root.set_i32("Version", 6);
    root.set_i32("MinecraftDataVersion", 3700);
    root.set_map("Metadata", NbtMap::new());
    root.set_map("Regions", compound(vec![("Main", NbtValue::Compound(region))]));
    root
}

#[test]
fn idless_litematic_inventories_convert_counts_and_nested_boxes_from_their_blocks() {
    let palette = ["air", "hopper", "chest", "dispenser", "white_shulker_box"].map(|name| {
        let mut state = NbtMap::new();
        state.set_string("Name", format!("minecraft:{name}"));
        NbtValue::Compound(state)
    });
    // Entry 21 starts at bit 63: recovering its type must read across the long boundary.
    let mut words = vec![0u64; 2];
    for index in 0..23 {
        let entry = if index == 21 {4u64} else {1};
        let bit = index * 3;
        words[bit / 64] |= entry << (bit % 64);
        if bit % 64 + 3 > 64 {words[bit / 64 + 1] |= entry >> (64 - bit % 64);}
    }
    let mut root = litematic_root([40, 0, 0], [-23, 1, 1], palette.to_vec(), words.into_iter().map(|word| word as i64).collect());
    root.set_i32("MinecraftDataVersion", 2975);
    let hopper = schematic_io::nbt::snbt::parse_compound(r#"{x:0,y:0,z:0,Items:[{Slot:0b,id:"minecraft:bone_meal",Count:64b},{Slot:1b,id:"minecraft:white_shulker_box",Count:1b,tag:{BlockEntityTag:{id:"minecraft:shulker_box",Items:[{Slot:0b,id:"minecraft:bone_meal",Count:37b}]}}}]}"#).unwrap();
    let placed_box = schematic_io::nbt::snbt::parse_compound(r#"{x:21,y:0,z:0,Items:[{Slot:0b,id:"minecraft:bone_meal",Count:12b}]}"#).unwrap();
    let explicit = schematic_io::nbt::snbt::parse_compound(r#"{id:"example:custom_container",x:22,y:0,z:0,Items:[]}"#).unwrap();
    root.get_map_mut("Regions").unwrap().get_map_mut("Main").unwrap()
        .set_list("TileEntities", vec![NbtValue::Compound(hopper), NbtValue::Compound(placed_box), NbtValue::Compound(explicit)]);
    let read = schematic_io::formats::litematic::read(&root).unwrap();
    assert_eq!(read.block_entities[0].id, "minecraft:hopper");
    assert_eq!(read.block_entities[1].id, "minecraft:shulker_box");
    assert_eq!(read.block_entities[1].pos, [39, 0, 0], "tile positions are relative to the negative region's min corner");
    assert_eq!(read.block_entities[2].id, "example:custom_container", "an explicit type is never overwritten");
    let image = schematic_io::import(&raw_nbt(&root)).unwrap();
    let hopper = image.block_entities.iter().find(|be| be.id == "minecraft:hopper").unwrap();
    let items = hopper.nbt.get_list_unchecked("Items").unwrap();
    let bone_meal = items[0].as_compound().unwrap();
    assert_eq!(bone_meal.get_int("count"), Some(64));
    assert!(!bone_meal.contains_key("Count"));
    let shulker = items[1].as_compound().unwrap();
    let contents = shulker.get_map("components").unwrap().get_list_unchecked("minecraft:container").unwrap();
    let item = contents[0].as_compound().unwrap().get_map("item").unwrap();
    assert_eq!(item.get_java_string("id").and_then(|id| id.as_str()), Some("minecraft:bone_meal"));
    assert_eq!(item.get_int("count"), Some(37));
    let placed_box = image.block_entities.iter().find(|be| be.id == "minecraft:shulker_box").unwrap();
    assert_eq!(placed_box.nbt.get_list_unchecked("Items").unwrap()[0].as_compound().unwrap().get_int("count"), Some(12));
}

/// WC-016, WC-017: a Litematica region's box is admitted before arithmetic can wrap, and a damaged palette entry
/// keeps its slot (air), so the later indices and the bit width stay the file's.
#[test]
fn litematic_regions_admit_their_box_and_keep_palette_slots() {
    let state = |name: &str| NbtValue::Compound(compound(vec![("Name", NbtValue::String(name.into()))]));
    let damaged = NbtValue::Compound(compound(vec![("Properties", NbtValue::Compound(NbtMap::new()))]));
    // Two-bit entries: cell 0 is index 1 (the damaged slot), cell 1 index 2 (dirt).
    let root = litematic_root([0, 0, 0], [2, 1, 1], vec![state("minecraft:stone"), damaged, state("minecraft:dirt")], vec![0b10_01]);
    let schematic = litematic::read(&root).unwrap();
    let names: Vec<(i32, &str)> = (0..schematic.cells.len()).map(|i| (schematic.cells.x[i], schematic.palette[schematic.cells.state[i] as usize].name.as_str())).collect();
    assert_eq!(names, vec![(1, "minecraft:dirt")], "slot 1 is air and slot 2 is still dirt");
    for (position, size) in [([i32::MAX, 0, 0], [1, 1, 1]), ([i32::MIN, 0, 0], [-2, 1, 1]), ([0, 0, 0], [i32::MAX, 1, 1])] {
        let root = litematic_root(position, size, vec![state("minecraft:stone")], vec![0]);
        assert!(litematic::read(&root).is_err(), "{position:?} {size:?} is refused, never wrapped");
    }
}

/// Litematica's palette is the mod's own record, not the game's versioned codec: Litematica for 26.3 writes
/// `{Name, Properties}` at data version 5023, and reads `id`/`properties` first where present. A 26.3 litematic (the
/// Storage Catalog's PU007) once loaded as no blocks because 5006's field rename was applied to it.
#[test]
fn a_litematic_palette_keeps_litematicas_spelling_at_every_data_version() {
    let props = |key: &str, value: &str| NbtValue::Compound(compound(vec![(key, NbtValue::String(value.into()))]));
    let palette = vec![
        NbtValue::Compound(compound(vec![("Name", NbtValue::String("minecraft:air".into()))])),
        NbtValue::Compound(compound(vec![("Name", NbtValue::String("minecraft:hopper".into())), ("Properties", props("facing", "east"))])),
        NbtValue::Compound(compound(vec![("id", NbtValue::String("minecraft:dropper".into())), ("properties", props("facing", "down"))])),
    ];
    // Two-bit entries: cells 0..3 are air, hopper, dropper.
    let mut root = litematic_root([0, 0, 0], [3, 1, 1], palette, vec![0b10_01_00]);
    root.set_i32("Version", 7);
    root.set_i32("MinecraftDataVersion", CANONICAL_DATA_VERSION);
    let schematic = litematic::read(&root).unwrap();
    let states: Vec<(&str, &[(String, String)])> = (0..schematic.cells.len())
        .map(|i| { let s = &schematic.palette[schematic.cells.state[i] as usize]; (s.name.as_str(), s.properties.as_slice()) })
        .collect();
    let facing = |v: &str| vec![("facing".to_string(), v.to_string())];
    assert_eq!(states, vec![("minecraft:hopper", facing("east").as_slice()), ("minecraft:dropper", facing("down").as_slice())]);
    assert_eq!(schematic_io::import(&raw_nbt(&root)).unwrap().block_count, 2, "a 26.3 litematic places its blocks");

    let written = litematic::write(&schematic, 0).unwrap();
    let (_, written) = binary::read_compound_bounded(&schematic_io::compress::inflate_any(&written).unwrap(), binary::Endian::Big, usize::MAX).unwrap();
    let Some(NbtValue::Compound(regions)) = written.get("Regions") else { panic!("an export has regions") };
    let (_, NbtValue::Compound(region)) = regions.iter().next().unwrap() else { panic!("a region is a compound") };
    let Some(NbtValue::List(palette)) = region.get("BlockStatePalette") else { panic!("a region has a palette") };
    for entry in palette.iter() {
        let entry = entry.as_compound().unwrap();
        assert!(entry.contains_key("Name") && !entry.contains_key("id"), "an export writes Litematica's Name: {entry:?}");
    }
}

/// WC-024: an entity position is read by the game's `Vec3` codec: any three numbers.
#[test]
fn an_entity_position_of_ints_or_floats_is_its_position() {
    for pos in [ints([1, 64, 2]), NbtValue::list(vec![NbtValue::Float(1.0), NbtValue::Float(64.0), NbtValue::Float(2.0)])] {
        let record = compound(vec![("id", NbtValue::String("minecraft:pig".into())), ("Pos", pos)]);
        let entity = schematic_io::formats::entity_from_nbt(&record).expect("the codec reads any numeric vector");
        assert_eq!(entity.pos, [1.0, 64.0, 2.0]);
        assert!(!entity.nbt.contains_key("Pos"));
    }
    let short = compound(vec![("id", NbtValue::String("minecraft:pig".into())), ("Pos", NbtValue::list(vec![NbtValue::Int(1), NbtValue::Int(2)]))]);
    assert!(schematic_io::formats::entity_from_nbt(&short).is_none(), "two numbers are no position");
}

/// WC-026, WM-002: the container schema and the data version select the structural keys; another spelling's
/// keys stay opaque.
#[test]
fn record_schemas_choose_their_keys_by_container_and_version() {
    let world = compound(vec![
        ("id", NbtValue::String("minecraft:chest".into())),
        ("x", NbtValue::Int(3)),
        ("y", NbtValue::Int(4)),
        ("z", NbtValue::Int(5)),
        ("Pos", NbtValue::IntArray(vec![9, 9, 9])),
        ("Id", NbtValue::String("minecraft:furnace".into())),
    ]);
    let chest = BlockEntityEnvelope::Vanilla.decode(world);
    assert_eq!((chest.id.as_str(), chest.pos), ("minecraft:chest", [3, 4, 5]));
    assert_eq!(chest.nbt.get("Pos"), Some(&NbtValue::IntArray(vec![9, 9, 9])), "a foreign Pos stays opaque");
    assert!(chest.nbt.contains_key("Id"), "a foreign Id stays opaque");
    let sponge = compound(vec![("Id", NbtValue::String("minecraft:chest".into())), ("Pos", NbtValue::IntArray(vec![1, 2, 3])), ("Items", NbtValue::list(Vec::new()))]);
    let chest = BlockEntityEnvelope::Sponge.decode(sponge);
    assert_eq!((chest.id.as_str(), chest.pos, chest.nbt.len()), ("minecraft:chest", [1, 2, 3], 1));

    let state = compound(vec![("id", NbtValue::String("minecraft:stone".into())), ("Name", NbtValue::String("minecraft:air".into()))]);
    assert_eq!(BlockStateSchema::at(5006).read(&state).map(|s| s.name), Some("minecraft:stone".into()));
    assert_eq!(BlockStateSchema::at(5005).read(&state).map(|s| s.name), Some("minecraft:air".into()));
}

/// WM-008: a classic schematic's pre-1.11 records take the converters' own identity migrations once: `Trap` is a
/// dispenser, `Pig` is `minecraft:pig`, and a type-1 `EntityHorse` is a donkey.
#[test]
fn classic_legacy_records_reuse_the_converters_identity_tables() {
    let mut root = classic_root(&[23], &[3], vec![tile("Trap", 0)]);
    let entity = |id: &str, extra: Vec<(&str, NbtValue)>| {
        let mut record = compound(vec![("id", NbtValue::String(id.into())), ("Pos", doubles([0.5, 1.0, 0.5]))]);
        for (key, value) in extra {
            record.set_generic(key, value);
        }
        NbtValue::Compound(record)
    };
    root.set_list("Entities", vec![entity("Pig", vec![]), entity("EntityHorse", vec![("Type", NbtValue::Int(1))]), entity("minecraft:cow", vec![])]);
    let mut schematic = classic::read(&root).unwrap();
    convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION).unwrap();
    let dispenser = schematic.block_entities.iter().find(|be| be.pos == [0, 0, 0]).expect("the tile entity survives");
    assert_eq!(dispenser.id, "minecraft:dispenser");
    let ids: Vec<&str> = schematic.entities.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec!["minecraft:pig", "minecraft:donkey", "minecraft:cow"]);
}

// --- WC-025: the Flattening's deferred neighbor repair ----------------------------------------------------------

use schematic_io::model::ChunkUpgrade;

/// WC-025: a classic schematic's cells come out of the game's chunk Flattening, which leaves the cells whose shape
/// depends on their neighbors (here oak fences) at their unconnected table default and records them as the chunk's
/// `UpgradeData` — inside cells by position, a cell on the chunk's edge as that edge's band. The record comes back
/// with each column, and the image moves it into its frame with the cells.
#[test]
fn a_classic_schematic_keeps_the_flattening_deferred_upgrade() {
    let (w, l) = (32usize, 8usize);
    let mut blocks = vec![0u8; w * l];
    for x in [4usize, 5, 6, 15, 16] {
        blocks[x + 4 * w] = 85;
    }
    let mut root = classic_root(&blocks, &vec![0; w * l], Vec::new());
    root.set_short("Width", w as i16);
    root.set_short("Length", l as i16);
    let schematic = classic::read(&root).unwrap();
    assert_eq!(
        schematic.upgrades,
        vec![
            // Direction8 EAST (ordinal 2) for the fence on x = 15, WEST (ordinal 6) for the one on x = 16.
            ChunkUpgrade { corner: [0, 0], sides: 4, cells: vec![[4, 0, 4], [5, 0, 4], [6, 0, 4]] },
            ChunkUpgrade { corner: [16, 0], sides: 64, cells: vec![] },
        ]
    );
    let image = schematic_io::import(&raw_nbt(&root)).unwrap();
    assert_eq!(
        image.upgrades,
        vec![
            ChunkUpgrade { corner: [-4, -4], sides: 4, cells: vec![[0, 0, 0], [1, 0, 0], [2, 0, 0]] },
            ChunkUpgrade { corner: [12, -4], sides: 64, cells: vec![] },
        ]
    );
}
