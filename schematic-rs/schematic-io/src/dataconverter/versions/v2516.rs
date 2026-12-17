//! V2516 (20w12a + 1) — schematic-relevant subset of `V2516.java`.
//!
//! ENTITY `villager`/`zombie_villager`: migrate each `Gossips[].Target` UUID from
//! `TargetMost`/`TargetLeast` longs to the int-array form, reusing V2514's
//! `replaceUUIDLeastMost` (V2516.java:14-33).
//!
//! UUID packing and restoration use the shared family helpers — int[4] iff
//! EITHER half is non-zero (`||`).
//!
//! VERSION = MCVersions.V20W12A (2515) + 1 = 2516.

use crate::nbt::NbtMap;

use super::super::full_uuid::{replace_uuid_least_most, restore_uuid_least_most};
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};

const VERSION: i32 = 2516;

fn convert_gossips(data: &mut NbtMap) {
    if let Some(gossips) = data.get_list_of_mut("Gossips", ObjectType::Map) {
        for el in gossips.iter_mut() {
            if let Some(gossip) = el.as_compound_mut() {
                replace_uuid_least_most(gossip, "Target", "Target");
            }
        }
    }
}

fn restore_gossips(data: &mut NbtMap) {
    if let Some(gossips) = data.get_list_unchecked_mut("Gossips") {
        for el in gossips.iter_mut() {
            if let Some(gossip) = el.as_compound_mut() {
                restore_uuid_least_most(gossip, "Target", "Target");
            }
        }
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_converter_for_id(
        "minecraft:villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| convert_gossips(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_gossips(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| convert_gossips(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_gossips(data)),
    );
}
