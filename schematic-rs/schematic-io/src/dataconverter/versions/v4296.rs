//! V4296 (1.21.4 + 107) — schematic-relevant subset of `V4296.java`.
//!
//! VERSION = MCVersions.V1_21_4 (4189) + 107 = 4296.
//!
//! Ported (ENTITY per-id converter, V4296.java:955-961): the
//! `minecraft:area_effect_cloud` entity gains a `potion_duration_scale` float of
//! `0.25` (the new default for migrated clouds).
//!
//! Nothing non-schematic is present in this version.

use crate::nbt::NbtMap;

use super::super::loss::retire_additive_field;
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ValueExt};

const VERSION: i32 = 4296;

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_converter_for_id(
        "minecraft:area_effect_cloud",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            data.set_f32("potion_duration_scale", 0.25);
        }),
    );

    // Reverse of the additive field: before V4296 every cloud's potion durations were scaled by the implicit
    // 0.25 the forward writes (`AreaEffectCloud`'s live `potion_duration_scale`). Any other authored scale is
    // behaviour the older game cannot carry: dropped and reported, not kept as an ignored key.
    reg.entity.add_reverse_converter_for_id(
        "minecraft:area_effect_cloud",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            retire_additive_field(data, VERSION, "potion_duration_scale", |v| v.as_double() == Some(0.25), "area_effect_cloud potion_duration_scale");
        }),
    );
}
