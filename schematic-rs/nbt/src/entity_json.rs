//! The entity-NBT carrier `EditableEntity.nbt`: a JSON object whose every value is externally tagged with its NBT
//! type — `{"Health":{"Float":20.0},"Motion":{"List":[{"Double":0.0},..]}}` — the shape
//! `entityJson.ts` and sim-core's `entity_json.rs` read and write.
//!
//! Kept only for those readers. Its faults, which the binary/SNBT forms do not have: a Long is a JSON number (past
//! 2^53 a JS reader rounds it), a NaN is `null`, and an empty list's element type is not carried.

use super::snbt::{js_number_f32, js_number_f64};
use super::{JavaString, JavaText, NbtList, NbtMap, NbtValue};
use crate::json::{self, Value as Json};

fn number_f32(v: f32, out: &mut String) {
    if v.is_finite() { js_number_f32(v, out) } else { out.push_str("null") }
}

fn number_f64(v: f64, out: &mut String) {
    if v.is_finite() { js_number_f64(v, out) } else { out.push_str("null") }
}

fn write_value(value: &NbtValue, out: &mut String) {
    use std::fmt::Write;
    let variant = match value {
        NbtValue::Byte(_) => "Byte",
        NbtValue::Short(_) => "Short",
        NbtValue::Int(_) => "Int",
        NbtValue::Long(_) => "Long",
        NbtValue::Float(_) => "Float",
        NbtValue::Double(_) => "Double",
        NbtValue::String(_) => "String",
        NbtValue::ByteArray(_) => "ByteArray",
        NbtValue::IntArray(_) => "IntArray",
        NbtValue::LongArray(_) => "LongArray",
        NbtValue::List(_) => "List",
        NbtValue::Compound(_) => "Compound",
    };
    out.push_str("{\"");
    out.push_str(variant);
    out.push_str("\":");
    match value {
        NbtValue::Byte(v) => {
            let _ = write!(out, "{v}");
        }
        NbtValue::Short(v) => {
            let _ = write!(out, "{v}");
        }
        NbtValue::Int(v) => {
            let _ = write!(out, "{v}");
        }
        NbtValue::Long(v) => {
            let _ = write!(out, "{v}");
        }
        NbtValue::Float(v) => number_f32(*v, out),
        NbtValue::Double(v) => number_f64(*v, out),
        NbtValue::String(s) => json::write_js_string(out, s).expect("writing to a String cannot fail"),
        NbtValue::ByteArray(values) => write_ints(values.iter().map(|&v| v as i64), out),
        NbtValue::IntArray(values) => write_ints(values.iter().map(|&v| v as i64), out),
        NbtValue::LongArray(values) => write_ints(values.iter().copied(), out),
        NbtValue::List(list) => {
            out.push('[');
            for (i, item) in list.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        NbtValue::Compound(map) => write_map(map, out),
    }
    out.push('}');
}

fn write_ints(values: impl Iterator<Item = i64>, out: &mut String) {
    use std::fmt::Write;
    out.push('[');
    for (i, v) in values.enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{v}");
    }
    out.push(']');
}

fn write_map(map: &NbtMap, out: &mut String) {
    out.push('{');
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by_key(|(key, _)| index_key(key).map_or((1, 0), |index| (0, index)));
    for (i, (key, value)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json::write_js_string(out, key).expect("writing to a String cannot fail");
        out.push(':');
        write_value(value, out);
    }
    out.push('}');
}

/// The carrier JSON of an entity's NBT.
pub fn to_json(map: &NbtMap) -> String {
    let mut out = String::with_capacity(128);
    write_map(map, &mut out);
    out
}

/// Object.entries/JSON.stringify enumerate canonical array-index keys before other strings.
fn index_key(key: &JavaString) -> Option<u32> {
    let index = key.as_str()?.parse::<u32>().ok()?;
    (index != u32::MAX && key.as_str() == Some(index.to_string().as_str())).then_some(index)
}

fn ordered_members(map: &json::Map) -> Vec<(&JavaString, &Json)> {
    let mut members: Vec<_> = map.iter().collect();
    members.sort_by_key(|(key, _)| index_key(key).map_or((1, 0), |index| (0, index)));
    members
}

/// The carrier's legacy coercion rules, expressed over the exact JSON tree rather than a lossy JS value tree.
fn string(value: &Json) -> JavaString {
    match value {
        Json::Null => "null".into(),
        Json::Bool(value) => value.to_string().into(),
        Json::Number(_) => crate::number::num_to_string(value.as_f64().unwrap()).into(),
        Json::String(value) => value.clone(),
        Json::Array(values) => {
            let parts: Vec<_> = values.iter().map(|value| if matches!(value, Json::Null) {JavaString::default()} else {string(value)}).collect();
            JavaString::join(parts.iter(), ",")
        },
        Json::Object(_) => "[object Object]".into(),
    }
}

fn number(value: &Json) -> f64 {
    match value {
        Json::Null => 0.0,
        Json::Bool(value) => if *value { 1.0 } else { 0.0 },
        Json::Number(_) => value.as_f64().unwrap(),
        Json::String(value) => crate::number::ecma_string_to_number(value),
        Json::Array(_) => crate::number::ecma_string_to_number(string(value)),
        Json::Object(_) => f64::NAN,
    }
}

fn truthy(value: &Json) -> bool {
    match value {
        Json::Null => false,
        Json::Bool(value) => *value,
        Json::Number(_) => { let n = number(value); n != 0.0 && !n.is_nan() },
        Json::String(value) => !value.is_empty(),
        Json::Array(_) | Json::Object(_) => true,
    }
}

fn long(value: &Json) -> i64 {
    // The exact integer survives even beyond 2^53. Other legacy payloads still coerce via Number.
    value.as_i64().unwrap_or_else(|| number(value).trunc() as i64)
}

fn from_tagged(value: &Json) -> Option<NbtValue> {
    let empty = Json::String(JavaString::default());
    let (variant, payload) = match value {
        Json::Object(members) => ordered_members(members).first().copied().map(|(key, value)| (key.as_str().unwrap_or(""), value))
            .unwrap_or(("String", &empty)),
        Json::Array(items) => match items.first() {
            Some(value) => ("0", value),
            None => ("String", &empty),
        },
        other => return Some(NbtValue::String(string(other))),
    };
    Some(match variant {
        "Byte" => NbtValue::Byte(number(payload) as i64 as i8),
        "Short" => NbtValue::Short(number(payload) as i64 as i16),
        "Int" => NbtValue::Int(number(payload) as i64 as i32),
        "Long" => NbtValue::Long(long(payload)),
        "Float" => NbtValue::Float(number(payload) as f32),
        "Double" => NbtValue::Double(number(payload)),
        "Boolean" => NbtValue::Byte(truthy(payload) as i8),
        "String" => NbtValue::String(string(payload)),
        "ByteArray" => NbtValue::ByteArray(payload.as_array()?.iter().map(|v| number(v) as i64 as i8).collect()),
        "IntArray" => NbtValue::IntArray(payload.as_array()?.iter().map(|v| number(v) as i64 as i32).collect()),
        "LongArray" => NbtValue::LongArray(payload.as_array()?.iter().map(long).collect()),
        "List" => NbtValue::List(NbtList::from(payload.as_array()?.iter().map(from_tagged).collect::<Option<Vec<_>>>()?)),
        "Compound" => NbtValue::Compound(map_from(payload)?),
        _ => NbtValue::String(string(payload)),
    })
}

fn map_from(value: &Json) -> Option<NbtMap> {
    let mut map = NbtMap::new();
    match value {
        Json::Null => return None,
        Json::Object(members) => for (key, value) in ordered_members(members) {
            map.insert(key.clone(), from_tagged(value)?);
        },
        Json::Array(items) => for (index, value) in items.iter().enumerate() {
            map.insert(index.to_string().into(), from_tagged(value)?);
        },
        Json::String(value) => for (index, unit) in value.utf16().enumerate() {
            map.insert(index.to_string().into(), NbtValue::String(JavaString::from_utf16(&[unit])));
        },
        _ => {},
    }
    Some(map)
}

/// Read the carrier back (`None` when it is not an object of tagged values).
pub fn from_json(text: impl JavaText) -> Option<NbtMap> {
    let value = json::from_str(text).ok()?;
    if !matches!(value, Json::Object(_)) { return None; }
    map_from(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_serde_shape() {
        let text = r#"{"Health":{"Float":20},"Motion":{"List":[{"Double":0},{"Double":-0.078},{"Double":0}]},"Fire":{"Short":-1},"OnGround":{"Byte":1},"UUID":{"IntArray":[1,-2,3,4]},"CustomName":{"String":"Bob \"the\" pig"},"Owner":{"Long":9007199254740993},"Tags":{"List":[]}}"#;
        let map = from_json(text).unwrap();
        assert_eq!(map.get("Owner"), Some(&NbtValue::Long(9007199254740993)));
        assert_eq!(map.get("Health"), Some(&NbtValue::Float(20.0)));
        assert_eq!(to_json(&map), text);
    }

    #[test]
    fn reads_serde_float_spellings_and_booleans() {
        let map = from_json(r#"{"a":{"Float":0.1},"b":{"Double":1.0},"c":{"Boolean":true}}"#).unwrap();
        assert_eq!(map.get("a"), Some(&NbtValue::Float(0.1)));
        assert_eq!(map.get("b"), Some(&NbtValue::Double(1.0)));
        assert_eq!(map.get("c"), Some(&NbtValue::Byte(1)));
        assert!(from_json("[1]").is_none());
        assert!(from_json("not json").is_none());
    }
}
