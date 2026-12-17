//! V4302 (25w02a + 4) — schematic-relevant subset of `V4302.java`.
//!
//! TILE_ENTITY walker for `minecraft:test_instance_block`, following the 26.3 game's schema (`V4302`), whose
//! component edges sit one field below the wrappers upstream's port walked:
//!   * `data.error_message` -> a TEXT_COMPONENT (`data` is a wrapper compound, not a component);
//!   * `errors[].text`      -> a TEXT_COMPONENT in each error marker (the marker also holds its `pos`).
//!
//! VERSION = V25W02A(4298) + 4. Entirely schematic-relevant (TILE_ENTITY).

use std::sync::Arc;

use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;
use super::super::walker::{convert, convert_list_path};

const VERSION: i32 = 4302;

pub fn register(reg: &mut RegistryBuilder) {
    reg.tile_entity.add_walker(
        VERSION,
        0,
        "minecraft:test_instance_block",
        Arc::new(|reg, data, from, to| {
            if let Some(wrapper) = data.get_map_mut("data") {
                convert(reg, &reg.text_component, wrapper, "error_message", from, to);
            }
            convert_list_path(reg, &reg.text_component, data, "errors", "text", from, to);
        }),
    );
}
