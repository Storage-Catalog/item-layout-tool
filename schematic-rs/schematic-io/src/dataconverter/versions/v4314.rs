//! V4314 (25w06a + 1) — content and player conversions of `V4314.java`.
//!
//! ENTITY converters that collapse split `X/Y/Z` block-position fields into a
//! single int-array field, plus a few field renames:
//!   * all living entities: `SleepingX/Y/Z` -> `sleeping_pos` (V4314.java:933-941,
//!     shared by ENTITY and PLAYER).
//!   * `minecraft:vex`: `BoundX/Y/Z` -> `bound_pos`, `LifeTicks` -> `life_ticks`.
//!   * `minecraft:phantom`: `AX/AY/AZ` -> `anchor_pos`, `Size` -> `size`.
//!   * `minecraft:turtle`: drop `TravelPosX/Y/Z`, `HomePosX/Y/Z` -> `home_pos`,
//!     `HasEgg` -> `has_egg`.
//!   * attached-block entities (item_frame / glow_item_frame / painting /
//!     leash_knot): `TileX/Y/Z` -> `block_pos`.
//!
//! PLAYER spawn/respawn and enteredNetherPosition migrations live in full_players.
//!
//! `convertBlockPosition` is V4309's shared helper (boxed `getNumber` reads),
//! inlined here; saved-data families use the same position layout.
//!
//! VERSION = V25W06A(4313) + 1.

use crate::nbt::{NbtMap, NbtValue};

use super::super::loss::{LossKind, Severity, report_loss};
use super::super::helpers::convert_block_position;
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 4314;

/// Inverse of `convert_block_position`: if `data[to_path]` is an `int[3]`
/// `[x,y,z]`, remove it and write the three split `x_path/y_path/z_path` ints.
/// Lossless (bucket B) — the array uniquely encodes the three ints the old split
/// fields held; a missing/wrong-length array aborts (leaving data untouched).
fn unconvert_block_position(
    data: &mut NbtMap,
    x_path: &str,
    y_path: &str,
    z_path: &str,
    to_path: &str,
) {
    let (x, y, z) = match data.get(to_path) {
        Some(NbtValue::IntArray(v)) if v.len() == 3 => (v[0], v[1], v[2]),
        _ => return,
    };
    data.take(to_path);
    data.set_i32(x_path, x);
    data.set_i32(y_path, y);
    data.set_i32(z_path, z);
}

pub fn register(reg: &mut RegistryBuilder) {
    // The same schema applies to ENTITY and PLAYER.
    for ty in [&mut reg.entity, &mut reg.player] {
        // Living-entity sleeping position (registered on every ENTITY).
        ty.add_structure_converter(
            VERSION,
            0,
            Box::new(|data, _from, _to| {
                convert_block_position(data, "SleepingX", "SleepingY", "SleepingZ", "sleeping_pos");
            }),
        );
        // Reverse (lossless, bucket B): sleeping_pos int[3] -> SleepingX/Y/Z.
        ty.add_reverse_converter(
            VERSION,
            0,
            Box::new(|data, _from, _to| {
                unconvert_block_position(
                    data,
                    "SleepingX",
                    "SleepingY",
                    "SleepingZ",
                    "sleeping_pos",
                );
            }),
        );
    }

    reg.entity.add_converter_for_id(
        "minecraft:vex",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            convert_block_position(data, "BoundX", "BoundY", "BoundZ", "bound_pos");
            data.rename_key("LifeTicks", "life_ticks");
        }),
    );
    // Reverse (lossless, bucket B): life_ticks -> LifeTicks, bound_pos int[3] ->
    // BoundX/Y/Z. (Both field renames here are inline closure renames, not
    // map_renamer registrations, so they need explicit inversion.)
    reg.entity.add_reverse_converter_for_id(
        "minecraft:vex",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.rename_key("life_ticks", "LifeTicks");
            unconvert_block_position(data, "BoundX", "BoundY", "BoundZ", "bound_pos");
        }),
    );
    reg.entity.add_converter_for_id(
        "minecraft:phantom",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            convert_block_position(data, "AX", "AY", "AZ", "anchor_pos");
            data.rename_key("Size", "size");
        }),
    );
    // Reverse (lossless, bucket B): size -> Size, anchor_pos int[3] -> AX/AY/AZ.
    reg.entity.add_reverse_converter_for_id(
        "minecraft:phantom",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.rename_key("size", "Size");
            unconvert_block_position(data, "AX", "AY", "AZ", "anchor_pos");
        }),
    );
    reg.entity.add_converter_for_id(
        "minecraft:turtle",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.take("TravelPosX");
            data.take("TravelPosY");
            data.take("TravelPosZ");
            convert_block_position(data, "HomePosX", "HomePosY", "HomePosZ", "home_pos");
            data.rename_key("HasEgg", "has_egg");
        }),
    );
    // Reverse: has_egg -> HasEgg (lossless), home_pos int[3] -> HomePosX/Y/Z
    // (lossless). TravelPosX/Y/Z (the turtle's travel target) was DROPPED by the
    // forward with no modern representation, so it cannot be restored — bucket C,
    // report_loss. The old turtle defaults a missing travel target, so we add
    // nothing back.
    reg.entity.add_reverse_converter_for_id(
        "minecraft:turtle",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            data.rename_key("has_egg", "HasEgg");
            unconvert_block_position(data, "HomePosX", "HomePosY", "HomePosZ", "home_pos");
            report_loss(
                VERSION,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "turtle TravelPosX/Y/Z was dropped on upgrade and cannot be restored",
            );
        }),
    );

    // Attached-block entities: TileX/Y/Z -> block_pos.
    for id in [
        "minecraft:item_frame",
        "minecraft:glow_item_frame",
        "minecraft:painting",
        "minecraft:leash_knot",
    ] {
        reg.entity.add_converter_for_id(
            id,
            VERSION,
            0,
            Box::new(|data, _from, _to| {
                convert_block_position(data, "TileX", "TileY", "TileZ", "block_pos");
            }),
        );
        // Reverse (lossless, bucket B): block_pos int[3] -> TileX/Y/Z.
        reg.entity.add_reverse_converter_for_id(
            id,
            VERSION,
            0,
            Box::new(|data, _from, _to| {
                unconvert_block_position(data, "TileX", "TileY", "TileZ", "block_pos");
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::dataconverter::registry::{ConversionType, convert_data};
    use crate::dataconverter::types::MapExt;
    use crate::nbt::{NbtMap, NbtValue};

    fn sleeping(x: NbtValue) -> NbtMap {
        let mut data = NbtMap::new();
        data.set_string("id", "minecraft:pig");
        data.set_generic("SleepingX", x);
        data.set_i32("SleepingY", 64);
        data.set_i32("SleepingZ", 0);
        data
    }

    /// WC-006: `Number.intValue()` truncates the boxed double, so `-0.5d` is 0 (NumericTag would floor to -1).
    #[test]
    fn sleeping_position_uses_boxed_int_value() {
        for (x, expected) in [
            (NbtValue::Double(-0.5), 0),
            (NbtValue::Double(-1.5), -1),
            (NbtValue::Double(1.0e20), i32::MAX),
            (NbtValue::Long((1 << 32) + 7), 7),
            (NbtValue::Int(-3), -3),
        ] {
            let mut data = sleeping(x.clone());
            convert_data(ConversionType::Entity, &mut data, 4313, 4314).unwrap();
            assert_eq!(
                data.get("sleeping_pos"),
                Some(&NbtValue::IntArray(vec![expected, 64, 0])),
                "{x:?}"
            );
            assert!(!data.has_key("SleepingX"));
        }
        let mut data = sleeping(NbtValue::String("1".into()));
        convert_data(ConversionType::Entity, &mut data, 4313, 4314).unwrap();
        assert!(!data.has_key("sleeping_pos"));
        assert!(data.has_key("SleepingY"));
    }

    #[test]
    fn attachment_anchor_round_trips() {
        let mut data = NbtMap::new();
        data.set_string("id", "minecraft:item_frame");
        data.set_f64("TileX", -0.5);
        data.set_i32("TileY", 65);
        data.set_i32("TileZ", 1000);
        convert_data(ConversionType::Entity, &mut data, 4313, 4314).unwrap();
        assert_eq!(data.get("block_pos"), Some(&NbtValue::IntArray(vec![0, 65, 1000])));
        convert_data(ConversionType::Entity, &mut data, 4314, 4313).unwrap();
        assert_eq!(
            (data.get_int("TileX"), data.get_int("TileY"), data.get_int("TileZ")),
            (Some(0), Some(65), Some(1000))
        );
    }
}
