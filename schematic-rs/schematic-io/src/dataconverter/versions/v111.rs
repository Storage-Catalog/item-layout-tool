//! V111 (15w33b = 111) — EntityRotationFix for legacy `Painting` and
//! `ItemFrame` entities; cites V111.java.
//!
//! Migrates pre-1.9 hanging entities that lack a `Facing` key: the old
//! `Direction`/`Dir` byte is consumed and re-emitted as a new `Facing` byte.
//! When `Direction` is present, the entity's `TileX/TileY/TileZ` are offset by
//! the direction unit vector and (for `ItemFrame`) `ItemRotation` is doubled.
//!
//! Registered on the legacy ids `Painting` and `ItemFrame` (entity namespacing
//! happens later, at V704), matching the exact id strings the Java converter
//! checks against. Nothing skipped — the file contains only these two ENTITY
//! registrations sharing one `EntityRotationFix` instance.

use crate::nbt::NbtMap;

use super::super::loss::{JavaException, LossKind, Severity, report_java_throw, report_loss};
use super::super::registry::RegistryBuilder;
use super::super::types::{JavaNumber, MapExt};

const VERSION: i32 = 111;

/// Java `EntityRotationFix.DIRECTIONS` — unit offsets indexed by `facing`.
const DIRECTIONS: [[i32; 3]; 4] = [[0, 0, 1], [-1, 0, 0], [0, 0, -1], [1, 0, 0]];

fn entity_rotation_fix(data: &mut NbtMap) {
    // Java: if (data.getNumber("Facing") != null) return null; — already migrated.
    if data.get_number("Facing").is_some() {
        return;
    }

    let facing: i32;
    // Java: final Number direction = data.getNumber("Direction");
    if let Some(direction) = data.get_number("Direction").map(JavaNumber::int_value) {
        // facing = direction.intValue() % DIRECTIONS.length;
        facing = direction % (DIRECTIONS.len() as i32);
        let Some(offsets) = DIRECTIONS.get(facing as usize) else {
            // `DIRECTIONS[facing]` with a negative remainder.
            report_java_throw(111, JavaException::ArrayIndexOutOfBounds, format!("hanging-entity Direction: {direction}"));
            return;
        };
        data.take("Direction");
        // data.setInt("TileX", data.getInt("TileX") + offsets[0]); (getInt default 0)
        for (key, offset) in ["TileX", "TileY", "TileZ"].into_iter().zip(offsets) {
            data.set_i32(key, data.get_int(key).unwrap_or(0).wrapping_add(*offset));
        }

        // if ("ItemFrame".equals(data.getString("id"))) { ... }
        if data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("ItemFrame") {
            // final Number rotation = data.getNumber("ItemRotation");
            if let Some(rotation) = data.get_number("ItemRotation") {
                // data.setByte("ItemRotation", (byte)(rotation.byteValue() * 2));
                data.set_byte("ItemRotation", rotation.byte_value().wrapping_mul(2));
            }
        }
    } else {
        // facing = data.getByte("Dir") % DIRECTIONS.length; (getByte default 0)
        // getByte truncates the numeric tag to a signed byte first (byteValue()).
        facing = i32::from(data.get_byte("Dir").unwrap_or(0)) % (DIRECTIONS.len() as i32);
        data.take("Dir");
    }

    // data.setByte("Facing", (byte)facing);
    data.set_byte("Facing", facing as i8);
}

/// Inverse of `entity_rotation_fix`: restore the legacy hanging-entity shape
/// that the older (<1.9) game reads. The forward collapsed two distinct legacy
/// inputs — the `Direction` path (which also offset `TileX/Y/Z` and doubled an
/// `ItemFrame`'s `ItemRotation`) and the older `Dir` path (coords/rotation
/// untouched) — into a single `Facing` byte, so modern data can no longer tell
/// which one produced it. We reconstruct the canonical `Direction` preimage,
/// because that is the format 1.8-era hanging entities actually wrote (`Dir` is
/// the pre-1.8 byte form); reversing its coordinate offset and rotation doubling
/// is exact for that preimage. The `Direction`-vs-`Dir` collapse and the
/// `%4` folding of out-of-range/negative values are genuinely many-to-one, so
/// we report an approximation (the substitution is correct for the common case).
fn entity_rotation_fix_reverse(data: &mut NbtMap) {
    // If there's no Facing, the forward never ran on this entity (it bailed
    // because Facing was already present, or this isn't a migrated entity).
    let Some(facing_raw) = data.get_int("Facing") else {
        return;
    };
    // Mirror the forward's `% DIRECTIONS.length` indexing so the offset we
    // subtract matches the one the forward added.
    let facing = facing_raw % (DIRECTIONS.len() as i32);
    // Guard the index: forward only produced facing in 0..4, but be defensive
    // against negative/garbage Facing values rather than panicking.
    if !(0..DIRECTIONS.len() as i32).contains(&facing) {
        return;
    }
    let offsets = DIRECTIONS[facing as usize];

    // Reverse of the `Direction` branch: re-emit Direction, undo the TileX/Y/Z
    // offset, and (for ItemFrame) halve ItemRotation. This is the exact inverse
    // of that branch; choosing it over the `Dir` branch is the lossy part.
    data.take("Facing");
    data.set_i32("Direction", facing);
    for (key, offset) in ["TileX", "TileY", "TileZ"].into_iter().zip(offsets) {
        data.set_i32(key, data.get_int(key).unwrap_or(0).wrapping_sub(offset));
    }

    if data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("ItemFrame") {
        if let Some(rotation) = data.get_number("ItemRotation") {
            // Forward did `(byte)(rotation.byteValue() * 2)`; invert by halving.
            // Integer division is exact for the values the forward produces
            // (even bytes); odd inputs (not forward-produced) round toward zero.
            data.set_byte("ItemRotation", rotation.byte_value() / 2);
        }
    }

    report_loss(
        VERSION,
        LossKind::EntityMergeAmbiguous,
        Severity::Approximated,
        "hanging entity Facing reconstructed via the Direction preimage; the original Direction-vs-Dir form and any out-of-range/negative discriminator are not recoverable",
    );
}

pub fn register(reg: &mut RegistryBuilder) {
    // Java: ENTITY.addConverterForId("Painting", rotationFix);
    reg.entity.add_converter_for_id(
        "Painting",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| entity_rotation_fix(data)),
    );
    // Reverse: id is unchanged at this version (namespacing happens at V704),
    // so match the same legacy "Painting" id the forward registered on.
    reg.entity.add_reverse_converter_for_id(
        "Painting",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| entity_rotation_fix_reverse(data)),
    );
    // Java: ENTITY.addConverterForId("ItemFrame", rotationFix);
    reg.entity.add_converter_for_id(
        "ItemFrame",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| entity_rotation_fix(data)),
    );
    // Reverse of the ItemFrame branch (also halves ItemRotation).
    reg.entity.add_reverse_converter_for_id(
        "ItemFrame",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| entity_rotation_fix_reverse(data)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity;

    #[test]
    fn boxed_rotation_numbers_truncate_instead_of_nbt_floor() {
        let mut frame = NbtMap::new();
        frame.set_string("id", "ItemFrame");
        frame.set_f64("Direction", -0.5);
        frame.set_f64("ItemRotation", -0.5);
        convert_entity(&mut frame, 110, VERSION);
        assert_eq!(frame.get_int("Facing"), Some(0));
        assert_eq!(frame.get_int("ItemRotation"), Some(0));
        assert_eq!(frame.get_int("TileZ"), Some(1));
    }

    #[test]
    fn floating_direction_uses_java_int_narrowing_before_indexing() {
        for value in [f64::INFINITY, 4_294_967_296.0] {
            let mut frame = NbtMap::new();
            frame.set_string("id", "ItemFrame");
            frame.set_f64("Direction", value);
            frame.set_i32("TileX", 3);
            frame.set_byte("ItemRotation", 2);
            convert_entity(&mut frame, 110, VERSION);
            assert_eq!(frame.get_int("Facing"), Some(3));
            assert_eq!(frame.get_int("TileX"), Some(4));
            assert_eq!(frame.get_int("ItemRotation"), Some(4));
        }
    }

    #[test]
    fn invalid_hanging_direction_returns_a_codec_error_without_panicking() {
        use crate::dataconverter::registry::{ConversionType, convert_data};
        let mut frame = NbtMap::new();
        frame.set_string("id", "ItemFrame");
        frame.set_i32("Direction", -1);
        let error = convert_data(ConversionType::Entity, &mut frame, 110, VERSION).unwrap_err();
        assert!(error.to_string().contains("Direction: -1"));
    }

    #[test]
    fn hanging_coordinate_arithmetic_wraps_like_java_in_both_directions() {
        use crate::dataconverter::registry::convert_entity_reverse;
        let mut frame = NbtMap::new();
        frame.set_string("id", "ItemFrame");
        frame.set_i32("Direction", 3);
        frame.set_i32("TileX", i32::MAX);
        convert_entity(&mut frame, 110, VERSION);
        assert_eq!(frame.get_int("TileX"), Some(i32::MIN));
        convert_entity_reverse(&mut frame, VERSION, 110);
        assert_eq!(frame.get_int("TileX"), Some(i32::MAX));
    }
}
