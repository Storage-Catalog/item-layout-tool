use nbt::{JavaString, NbtMap, NbtValue};
use schematic_io::{formats, model::{BlockState, BlockEntity, Cells, Metadata, Schematic}};

#[test]
fn real_litematic_round_trip_keeps_metadata_and_open_nbt_code_units() {
    let opaque = JavaString::from_utf16(&[b'A' as u16, 0xd800, 0xdc01, 0xdc00]);
    let key = JavaString::from_utf16(&[0xd801]);
    let mut contents = NbtMap::new();
    contents.insert(key.clone(), NbtValue::String(opaque.clone()));
    let mut cells = Cells::default(); cells.push(0, 0, 0, 0);
    let schematic = Schematic {
        meta: Metadata {
            name: Some(opaque.clone()), author: Some(opaque.clone()), description: Some(opaque.clone()),
            data_version: Some(schematic_io::CANONICAL_DATA_VERSION), ..Metadata::default()
        },
        palette: vec![BlockState::new("minecraft:chest")], cells,
        block_entities: vec![BlockEntity { id: "minecraft:chest".into(), pos: [0;3], nbt: contents }],
        ..Schematic::default()
    };
    let bytes = formats::litematic::write(&schematic, 0).unwrap();
    let (_, restored) = formats::read(&bytes).unwrap();
    assert_eq!(restored.meta.name.as_ref(), Some(&opaque));
    assert_eq!(restored.meta.author.as_ref(), Some(&opaque));
    assert_eq!(restored.meta.description.as_ref(), Some(&opaque));
    assert_eq!(restored.block_entities[0].nbt.get(&key).and_then(NbtValue::as_java_string), Some(&opaque));
}
