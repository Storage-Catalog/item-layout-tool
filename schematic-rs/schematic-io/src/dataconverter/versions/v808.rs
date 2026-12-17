//! V808 (16w38a+1) — schematic-relevant subset.
//!
//! Port of DataConverterJava .../versions/V808.java:
//!   * ENTITY `minecraft:shulker`: default `Color` byte to 10 when absent
//!     (registered at step 1, matching the Java `new DataConverter<>(VERSION, 1)`).
//!   * TILE_ENTITY `minecraft:shulker_box`: walk its `Items` item list.
//!
//! Nothing is skipped — both registrations target schematic types.

use super::super::loss::retire_additive_field;
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ValueExt};
use super::super::walker::item_lists;

const VERSION: i32 = 808;

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_converter_for_id(
        "minecraft:shulker",
        VERSION,
        1,
        Box::new(|data, _from, _to| {
            // hasKey("Color", NUMBER): default only when no numeric Color present.
            if data.get_long("Color").is_none() {
                data.set_byte("Color", 10);
            }
        }),
    );

    // Reverse of the additive field: before V808 a shulker had no `Color` and was the purple (10) the forward
    // writes; another authored color cannot be carried and is reported (`retire_additive_field`).
    reg.entity.add_reverse_converter_for_id(
        "minecraft:shulker",
        VERSION,
        1,
        Box::new(|data, _from, _to| {
            retire_additive_field(data, VERSION, "Color", |v| v.as_long() == Some(10), "shulker Color");
        }),
    );

    reg.tile_entity
        .add_walker(VERSION, 0, "minecraft:shulker_box", item_lists(&["Items"]));
}
