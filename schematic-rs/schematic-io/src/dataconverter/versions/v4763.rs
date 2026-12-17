//! V4763 (V4763.java) — sets `VillagerDataFinalized = true` on existing
//! villager-type ENTITY data (V4763.java:13-22). Registered for both
//! `minecraft:villager` and `minecraft:zombie_villager`. ENTITY is a
//! schematic-relevant type, so this is ported in full. Nothing in this version
//! targets a non-schematic type.
//!
//! VERSION = MCVersions.V1_21_11 (4671) + 92 = 4763.

use super::super::loss::retire_additive_field;
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ValueExt};

const VERSION: i32 = 4763;

pub fn register(reg: &mut RegistryBuilder) {
    // setBoolean stores a Byte(1) — see MapExt::set_bool (matches Java setBoolean).
    reg.entity.add_converter_for_id(
        "minecraft:villager",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.set_bool("VillagerDataFinalized", true);
        }),
    );
    // Reverse of the additive field: before V4763 every villager's data was final, the `true` the forward
    // writes; an authored `false` cannot be carried and is reported (`retire_additive_field`).
    reg.entity.add_reverse_converter_for_id(
        "minecraft:villager",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            retire_additive_field(data, VERSION, "VillagerDataFinalized", |v| v.as_byte().is_some_and(|b| b != 0), "VillagerDataFinalized=false");
        }),
    );
    reg.entity.add_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.set_bool("VillagerDataFinalized", true);
        }),
    );
    // Reverse: the villager case's additive field, for zombie villagers.
    reg.entity.add_reverse_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            retire_additive_field(data, VERSION, "VillagerDataFinalized", |v| v.as_byte().is_some_and(|b| b != 0), "VillagerDataFinalized=false");
        }),
    );
}
