//! Shared UUID shape conversions used by players, entities, items and level metadata.

use super::java_text::java_digit;
use super::types::MapExt;
use crate::nbt::{NbtMap, NbtValue};

// --- UUID helpers (V2514.java:114-178) --------------------------------------

/// `createUUIDArray(most, least)`: pack two longs into an int[4].
pub(super) fn create_uuid_array(most: i64, least: i64) -> Vec<i32> {
    vec![
        (((most as u64) >> 32) as u32) as i32,
        (most as u32) as i32,
        (((least as u64) >> 32) as u32) as i32,
        (least as u32) as i32,
    ]
}

/// `Character.digit(char, 16)` over the UTF-16 units Java reads: BMP decimal digits of any script and
/// fullwidth A–F count. A supplementary character is a surrogate pair in a Java string, never a digit.
fn java_hex_digit(character: char) -> Option<i64> {
    let unit = u16::try_from(u32::from(character)).ok()?;
    java_digit(unit, 16).map(i64::from)
}

/// `UUID.fromString`: at most 36 UTF-16 units and five signed-long hex groups.
/// Java permits short and oversized groups, masking each to its UUID field, but
/// rejects a group beyond signed-long range and an overlong complete string.
/// Split lazily so parsing canonical UUIDs needs no temporary allocation.
pub(super) fn parse_uuid(s: &str) -> Option<(i64, i64)> {
    if s.encode_utf16().count() > 36 {
        return None;
    }
    let mut parts = s.split('-');
    let parse = |hex: &str| -> Option<u64> {
        let hex = hex.strip_prefix('+').unwrap_or(hex);
        if hex.is_empty() {
            return None;
        }
        hex.chars()
            .try_fold(0i64, |value, character| {
                value
                    .checked_mul(16)?
                    .checked_add(java_hex_digit(character)?)
            })
            .map(|value| value as u64)
    };
    let first = parse(parts.next()?)?;
    let second = parse(parts.next()?)?;
    let third = parse(parts.next()?)?;
    let fourth = parse(parts.next()?)?;
    let fifth = parse(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let most = ((first & 0xffff_ffff) << 32) | ((second & 0xffff) << 16) | (third & 0xffff);
    let least = ((fourth & 0xffff) << 48) | (fifth & 0xffff_ffff_ffff);
    Some((most as i64, least as i64))
}

/// `createUUIDFromString(data, path)`: parse a UUID string into an int[4].
pub(super) fn create_uuid_from_string(data: &NbtMap, path: &str) -> Option<Vec<i32>> {
    let s = data.get_java_string(path).and_then(nbt::JavaString::as_str)?;
    let (most, least) = parse_uuid(s)?;
    Some(create_uuid_array(most, least))
}

/// `createUUIDFromLongs(data, most, least)`: int[4] iff EITHER half is non-zero
/// (Java uses `||` here — note the contrast with V2511's `&&`).
pub(super) fn create_uuid_from_longs(data: &NbtMap, most: &str, least: &str) -> Option<Vec<i32>> {
    let most_bits = data.get_long(most).unwrap_or(0);
    let least_bits = data.get_long(least).unwrap_or(0);
    if most_bits != 0 || least_bits != 0 {
        Some(create_uuid_array(most_bits, least_bits))
    } else {
        None
    }
}

/// `replaceUUIDString(data, oldPath, newPath)`.
pub(super) fn replace_uuid_string(data: &mut NbtMap, old_path: &str, new_path: &str) {
    if let Some(new_uuid) = create_uuid_from_string(data, old_path) {
        data.take(old_path);
        data.set_generic(new_path, NbtValue::IntArray(new_uuid));
    }
}

/// `replaceUUIDMLTag(data, oldPath, newPath)`: read the `M`/`L` compound at
/// `oldPath`, remove it, then write the int-array (if non-zero) at `newPath`.
pub(super) fn replace_uuid_ml_tag(data: &mut NbtMap, old_path: &str, new_path: &str) {
    let uuid = data
        .get_map(old_path)
        .and_then(|m| create_uuid_from_longs(m, "M", "L"));
    data.take(old_path);
    if let Some(uuid) = uuid {
        data.set_generic(new_path, NbtValue::IntArray(uuid));
    }
}

/// `replaceUUIDLeastMost(data, prefix, newPath)`: read `<prefix>Most`/`<prefix>Least`.
pub(super) fn replace_uuid_least_most(data: &mut NbtMap, prefix: &str, new_path: &str) {
    let most_path = format!("{prefix}Most");
    let least_path = format!("{prefix}Least");
    if let Some(uuid) = create_uuid_from_longs(data, &most_path, &least_path) {
        data.take(&most_path);
        data.take(&least_path);
        data.set_generic(new_path, NbtValue::IntArray(uuid));
    }
}

// --- reverse UUID helpers ---------------------------------------------------
//
// All three forward forms pack a UUID into an int[4] via `create_uuid_array`
// (most-hi, most-lo, least-hi, least-lo). The reverse simply unpacks that int[4]
// back into the original (most, least) pair, which is exact: each i32 is a 32-bit
// slice of a 64-bit long, so recombining loses nothing. Absent / wrong-length
// arrays restore nothing (mirroring the forward's "EITHER half non-zero" guard,
// which dropped all-zero UUIDs).

/// Read an `int[4]` field as a `(most, least)` long pair — the exact inverse of
/// `create_uuid_array`. Returns `None` if the field is missing or not length 4.
pub(super) fn read_uuid_array(data: &NbtMap, path: &str) -> Option<(i64, i64)> {
    let arr = match data.get(path) {
        Some(NbtValue::IntArray(v)) => v.as_slice(),
        _ => return None,
    };
    uuid_from_ints(arr)
}

/// The shared four-word layout for every UUID converter and its inverse.
pub(super) fn uuid_from_ints(arr: &[i32]) -> Option<(i64, i64)> {
    let [a, b, c, d] = arr else { return None };
    let most = ((*a as i64) << 32) | ((*b as i64) & 0xFFFF_FFFF);
    let least = ((*c as i64) << 32) | ((*d as i64) & 0xFFFF_FFFF);
    Some((most, least))
}

/// Port of `java.util.UUID.toString` (8-4-4-4-12 lowercase hex) — the canonical
/// inverse of `parse_uuid` (`UUID.fromString` round-trips to canonical form).
pub(super) fn format_uuid(most: i64, least: i64) -> String {
    let (most, least) = (most as u64, least as u64);
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (most >> 32) & 0xFFFF_FFFF,
        (most >> 16) & 0xFFFF,
        most & 0xFFFF,
        (least >> 48) & 0xFFFF,
        least & 0xFFFF_FFFF_FFFF,
    )
}

/// Inverse of `replace_uuid_string`: int-array at `new_path` -> canonical UUID
/// string at `old_path`.
pub(super) fn restore_uuid_string(data: &mut NbtMap, old_path: &str, new_path: &str) {
    if let Some((most, least)) = read_uuid_array(data, new_path) {
        data.take(new_path);
        data.set_string(old_path, format_uuid(most, least));
    }
}

/// Inverse of `replace_uuid_ml_tag`: int-array at `new_path` -> `{M, L}` compound
/// at `old_path`.
pub(super) fn restore_uuid_ml_tag(data: &mut NbtMap, old_path: &str, new_path: &str) {
    if let Some((most, least)) = read_uuid_array(data, new_path) {
        data.take(new_path);
        let mut ml = NbtMap::new();
        ml.set_i64("M", most);
        ml.set_i64("L", least);
        data.set_map(old_path, ml);
    }
}

/// Inverse of `replace_uuid_least_most`: int-array at `new_path` -> `<prefix>Most`
/// / `<prefix>Least` longs.
pub(super) fn restore_uuid_least_most(data: &mut NbtMap, prefix: &str, new_path: &str) {
    if let Some((most, least)) = read_uuid_array(data, new_path) {
        data.take(new_path);
        data.set_i64(&format!("{prefix}Most"), most);
        data.set_i64(&format!("{prefix}Least"), least);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity;

    #[test]
    fn uuid_parser_matches_java_signed_groups_and_utf16_width() {
        // Expected outputs recorded from java.util.UUID.fromString (JDK23).
        for (input, expected) in [
            ("1-2-3-4-5", "00000001-0002-0003-0004-000000000005"),
            ("+1-+2-+3-+4-+5", "00000001-0002-0003-0004-000000000005"),
            ("100000000-1-1-1-1", "00000000-0001-0001-0001-000000000001"),
            ("１２３４-1-1-1-1", "00001234-0001-0001-0001-000000000001"),
            ("ＡＢＣＤ-١-۲-３-4", "0000abcd-0001-0002-0003-000000000004"),
            (
                "000000000000000000000000001-2-3-4-5",
                "00000001-0002-0003-0004-000000000005",
            ),
        ] {
            let (most, least) = parse_uuid(input).expect(input);
            assert_eq!(format_uuid(most, least), expected, "{input}");
        }
        for input in [
            "ffffffffffffffff-1-1-1-1",
            "00000000000000000000000000001-2-3-4-5",
            "1-2-3-4-5-6",
            "1-2-3-4-",
            "𝟙-2-3-4-5",
        ] {
            assert_eq!(parse_uuid(input), None, "{input}");
        }
    }

    #[test]
    fn entity_and_owner_uuid_migrations_share_java_admission() {
        let invalid = "ffffffffffffffff-1-1-1-1";
        let mut old_entity = NbtMap::new();
        old_entity.set_string("id", "Pig");
        old_entity.set_string("UUID", invalid);
        convert_entity(&mut old_entity, 107, 108);
        assert!(!old_entity.has_key("UUIDMost"));
        assert!(!old_entity.has_key("UUIDLeast"));
        let mut wolf = NbtMap::new();
        wolf.set_string("id", "minecraft:wolf");
        wolf.set_string("OwnerUUID", invalid);
        convert_entity(&mut wolf, 2513, 2514);
        assert_eq!(wolf.get_java_string("OwnerUUID").and_then(nbt::JavaString::as_str), Some(invalid));
        assert!(!wolf.has_key("Owner"));
    }
}
