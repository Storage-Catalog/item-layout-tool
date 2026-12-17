//! V101 (MCVersions.V15W32A + 1 = 101) — schematic-relevant subset of V101.java.
//!
//! - TILE_ENTITY "Sign": rewrites Text1/Text2/Text3/Text4 from lenient legacy
//!   strings into proper JSON text components via ComponentUtils.convertFromLenient
//!   (only when the line is present, matching Java's null-guard).
//! - ENTITY "Villager": sets CanPickUpLoot = true.

use crate::nbt::NbtMap;

use super::super::helpers::{convert_from_lenient, legacy_text_preimage};
use super::super::loss::retire_additive_field;
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ValueExt};

const VERSION: i32 = 101;

fn update_line(data: &mut NbtMap, path: &str) {
    // Java: getString returns null when absent; only rewrite present lines.
    let text = data.get_java_string(path).cloned();
    if let Some(text) = text {
        data.set_string(path, &convert_from_lenient(&text));
    }
}

/// Inverse of `update_line`: the legacy lenient line the forward reads back as the same component
/// (`helpers::legacy_text_preimage`). An absent line stays absent.
fn revert_line(data: &mut NbtMap, path: &str) {
    if let Some(text) = data.get_java_string(path).map(legacy_text_preimage) {
        data.set_string(path, text);
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.tile_entity.add_converter_for_id(
        "Sign",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            update_line(data, "Text1");
            update_line(data, "Text2");
            update_line(data, "Text3");
            update_line(data, "Text4");
        }),
    );

    // Reverse: turn the JSON text components back into legacy lenient strings.
    reg.tile_entity.add_reverse_converter_for_id(
        "Sign",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            revert_line(data, "Text1");
            revert_line(data, "Text2");
            revert_line(data, "Text3");
            revert_line(data, "Text4");
        }),
    );

    reg.entity.add_converter_for_id(
        "Villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            data.set_bool("CanPickUpLoot", true);
        }),
    );

    // Reverse: CanPickUpLoot is an additive default (forward always set it true).
    // Drop it only when it is exactly the value the forward wrote, so we never
    // clobber a meaningful pre-existing flag carried by genuinely old data.
    reg.entity.add_reverse_converter_for_id(
        "Villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            retire_additive_field(data, VERSION, "CanPickUpLoot", |v| v.as_byte().is_some_and(|b| b != 0), "villager CanPickUpLoot=false");
        }),
    );
}
