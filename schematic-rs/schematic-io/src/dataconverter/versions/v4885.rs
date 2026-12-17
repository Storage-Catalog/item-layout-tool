//! 26.2 snapshot 3: remove `minecraft:bed` block-entity payloads.
//!
//! Ports V4885 and the schematic-relevant parts of
//! ConverterAbstractTileEntityRemove from DataConverter commit d0992c4.
//! full_chunks_modern owns the chunk-list removal; positioned schematic block
//! entities are removed at the schematic conversion boundary.
//! There is no reverse converter: discarded bed NBT cannot be reconstructed.

use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};
use crate::nbt::NbtMap;

const VERSION: i32 = 4885;

pub(crate) fn removes_block_entity(id: &str, from: i32, to: i32) -> bool {
    from < VERSION && to >= VERSION && id == "minecraft:bed"
}

fn remove_bed_payload(data: &mut NbtMap, key: &str) {
    if data.get_map(key).and_then(|nbt| nbt.get_java_string("id").and_then(nbt::JavaString::as_str)) == Some("minecraft:bed") {
        data.take(key);
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.item_stack.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _, _| {
            if let Some(components) = data.get_map_mut("components") {
                remove_bed_payload(components, "minecraft:block_entity_data");
            }
        }),
    );
    reg.entity.add_converter_for_id(
        "minecraft:falling_block",
        VERSION,
        0,
        Box::new(|data, _, _| remove_bed_payload(data, "TileEntityData")),
    );
    reg.structure.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _, _| {
            // `ConverterAbstractTileEntityRemove`: `getList("blocks", MAP)`.
            if let Some(blocks) = data.get_list_of_mut("blocks", ObjectType::Map) {
                for block in blocks {
                    if let Some(block) = block.as_compound_mut() {
                        remove_bed_payload(block, "nbt");
                    }
                }
            }
        }),
    );
}
