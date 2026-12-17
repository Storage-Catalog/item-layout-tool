//! 26.2 snapshot 5: `nameplate_distance` -> `name_tag_distance`.
//!
//! Ports V4888 / ConverterAbstractPostV4307AttributesRename from DataConverter
//! commit d0992c4 for ENTITY, PLAYER and DATA_COMPONENTS.
//! The post-V4307 item modifier component is a list, without a `modifiers` wrapper.

use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};
use crate::nbt::NbtMap;

const VERSION: i32 = 4888;
const OLD: &str = "minecraft:nameplate_distance";
const NEW: &str = "minecraft:name_tag_distance";

/// `ConverterAbstractPostV4307AttributesRename`: each compound of `getList(list, MAP)` renames its `key` text.
/// The reverse admits the same lists.
fn rename(data: &mut NbtMap, list: &str, key: &str, from: &str, to: &str) {
    if let Some(entries) = data.get_list_of_mut(list, ObjectType::Map) {
        for entry in entries {
            if let Some(entry) = entry.as_compound_mut() {
                if entry.get_java_string(key).and_then(nbt::JavaString::as_str) == Some(from) {
                    entry.set_string(key, to);
                }
            }
        }
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    // The same schema applies to ENTITY and PLAYER.
    for ty in [&mut reg.entity, &mut reg.player] {
        ty.add_structure_converter(
            VERSION,
            0,
            Box::new(|data, _, _| rename(data, "attributes", "id", OLD, NEW)),
        );
        ty.add_reverse_converter(
            VERSION,
            0,
            Box::new(|data, _, _| rename(data, "attributes", "id", NEW, OLD)),
        );
    }

    reg.data_components.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _, _| rename(data, "minecraft:attribute_modifiers", "type", OLD, NEW)),
    );
    reg.data_components.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data, _, _| rename(data, "minecraft:attribute_modifiers", "type", NEW, OLD)),
    );
}
