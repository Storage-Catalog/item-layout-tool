//! The `MapType` / `ListType` equivalent for the Rust engine.
//!
//! DataConverter abstracts NBT and JSON behind `MapType`/`ListType` so converters are backend-agnostic. We only
//! ever need the NBT backend (`types/nbt/NBTMapType.java`, `NBTListType.java`), so instead of a trait-object
//! indirection these extension traits mirror that backend's accessors directly over [`NbtMap`]/[`NbtValue`], each
//! named after the reference operation it performs, so a converter performs the same *kind* of access as its
//! reference:
//!
//! - `get_byte`/`get_short`/`get_int`/`get_long`/`get_float`/`get_double`/`get_boolean` are `NumericTag`
//!   conversions (`getInt` floors a floating tag with `Mth.floor`);
//! - `get_number` is `getNumber`: the boxed `java.lang.Number` ([`JavaNumber`]), whose `intValue()` truncates
//!   and saturates instead;
//! - `get_list_unchecked` is `getListUnchecked`; `get_list_of(key, ObjectType::X)` is `getList(key, X)`, which
//!   admits only a list whose uniform element type is `X` (or an empty list);
//! - `get_java_string` is `getString`: the exact Java string, which may hold isolated UTF-16 surrogates. There is
//!   no scalar-only text accessor: a converter that interprets the text (compares, matches, looks it up) does so
//!   explicitly on the Java string, and identifiers go through `helpers::correct_namespace`;
//! - `rename_keys_batch` is `renameKeys`.
//!
//! A getter for the wrong type returns `None` (Java returns the default the caller passes).

use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;

use super::java_text::{java_double_to_string, java_float_to_string};

/// `ObjectType`: a value's kind as `NBTTypeUtil.getType` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectType {
    Byte,
    Short,
    Int,
    Long,
    Float,
    Double,
    ByteArray,
    String,
    List,
    Map,
    IntArray,
    LongArray,
}

impl ObjectType {
    /// `NBTTypeUtil.getType(tag.getId())`.
    pub fn of(value: &NbtValue) -> ObjectType {
        match value {
            NbtValue::Byte(_) => ObjectType::Byte,
            NbtValue::Short(_) => ObjectType::Short,
            NbtValue::Int(_) => ObjectType::Int,
            NbtValue::Long(_) => ObjectType::Long,
            NbtValue::Float(_) => ObjectType::Float,
            NbtValue::Double(_) => ObjectType::Double,
            NbtValue::ByteArray(_) => ObjectType::ByteArray,
            NbtValue::String(_) => ObjectType::String,
            NbtValue::List(_) => ObjectType::List,
            NbtValue::Compound(_) => ObjectType::Map,
            NbtValue::IntArray(_) => ObjectType::IntArray,
            NbtValue::LongArray(_) => ObjectType::LongArray,
        }
    }
}

/// `NBTMapType.getList(key, type)`'s admission over `NBTListType.getUniformType`: a list whose elements all have
/// the requested type, or an empty list (`NONE`). A mixed list is refused.
fn admits_list_of(items: &[NbtValue], element: ObjectType) -> bool {
    items.iter().all(|item| ObjectType::of(item) == element)
}

/// A boxed `java.lang.Number`, as `NumericTag.box()` produces it. The conversions are the boxed class's own:
/// integral narrowing wraps, floating-to-integral narrowing truncates toward zero and saturates at `int`/`long`
/// range (NaN is 0), and `long`-to-`float` converts directly, never through `double`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JavaNumber {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
}

impl JavaNumber {
    /// `NumericTag.box()`; `None` for a non-numeric tag.
    pub fn of(value: &NbtValue) -> Option<JavaNumber> {
        Some(match *value {
            NbtValue::Byte(v) => JavaNumber::Byte(v),
            NbtValue::Short(v) => JavaNumber::Short(v),
            NbtValue::Int(v) => JavaNumber::Int(v),
            NbtValue::Long(v) => JavaNumber::Long(v),
            NbtValue::Float(v) => JavaNumber::Float(v),
            NbtValue::Double(v) => JavaNumber::Double(v),
            _ => return None,
        })
    }

    /// `Number.intValue()`.
    pub fn int_value(self) -> i32 {
        match self {
            JavaNumber::Byte(v) => i32::from(v),
            JavaNumber::Short(v) => i32::from(v),
            JavaNumber::Int(v) => v,
            JavaNumber::Long(v) => v as i32,
            JavaNumber::Float(v) => v as i32,
            JavaNumber::Double(v) => v as i32,
        }
    }

    /// `Number.longValue()`.
    pub fn long_value(self) -> i64 {
        match self {
            JavaNumber::Byte(v) => i64::from(v),
            JavaNumber::Short(v) => i64::from(v),
            JavaNumber::Int(v) => i64::from(v),
            JavaNumber::Long(v) => v,
            JavaNumber::Float(v) => v as i64,
            JavaNumber::Double(v) => v as i64,
        }
    }

    /// `Number.shortValue()`: a floating value narrows to `int` first, then wraps (JLS 5.1.3).
    pub fn short_value(self) -> i16 {
        match self {
            JavaNumber::Long(v) => v as i16,
            other => other.int_value() as i16,
        }
    }

    /// `Number.byteValue()`: a floating value narrows to `int` first, then wraps (JLS 5.1.3).
    pub fn byte_value(self) -> i8 {
        match self {
            JavaNumber::Long(v) => v as i8,
            other => other.int_value() as i8,
        }
    }

    /// `Number.floatValue()`: the original width converts directly.
    pub fn float_value(self) -> f32 {
        match self {
            JavaNumber::Byte(v) => f32::from(v),
            JavaNumber::Short(v) => f32::from(v),
            JavaNumber::Int(v) => v as f32,
            JavaNumber::Long(v) => v as f32,
            JavaNumber::Float(v) => v,
            JavaNumber::Double(v) => v as f32,
        }
    }

    /// `Number.doubleValue()`.
    pub fn double_value(self) -> f64 {
        match self {
            JavaNumber::Byte(v) => f64::from(v),
            JavaNumber::Short(v) => f64::from(v),
            JavaNumber::Int(v) => f64::from(v),
            JavaNumber::Long(v) => v as f64,
            JavaNumber::Float(v) => f64::from(v),
            JavaNumber::Double(v) => v,
        }
    }

    /// `Number.toString()`: the boxed class's own spelling (`Float.toString(1.0f)` is `1.0`).
    pub fn to_java_string(self) -> String {
        match self {
            JavaNumber::Byte(v) => v.to_string(),
            JavaNumber::Short(v) => v.to_string(),
            JavaNumber::Int(v) => v.to_string(),
            JavaNumber::Long(v) => v.to_string(),
            JavaNumber::Float(v) => java_float_to_string(v),
            JavaNumber::Double(v) => java_double_to_string(v),
        }
    }
}

/// `NumericTag.intValue()`: `IntTag`/`ShortTag`/`ByteTag` widen, `LongTag` wraps, and `FloatTag`/`DoubleTag`
/// use `Mth.floor` (truncate, then decrement when below; the decrement wraps under `Integer.MIN_VALUE`).
fn tag_int_value(value: &NbtValue) -> Option<i32> {
    let floating = match *value {
        NbtValue::Float(v) => f64::from(v),
        NbtValue::Double(v) => v,
        _ => return JavaNumber::of(value).map(JavaNumber::int_value),
    };
    let truncated = floating as i32;
    Some(if floating < f64::from(truncated) {
        truncated.wrapping_sub(1)
    } else {
        truncated
    })
}

/// `NumericTag.longValue()`: `DoubleTag` floors before narrowing; `FloatTag` casts directly.
fn tag_long_value(value: &NbtValue) -> Option<i64> {
    match *value {
        NbtValue::Double(v) => Some(v.floor() as i64),
        _ => JavaNumber::of(value).map(JavaNumber::long_value),
    }
}

/// `NumericTag.shortValue()`: `LongTag` masks, every other tag masks its `intValue()`.
fn tag_short_value(value: &NbtValue) -> Option<i16> {
    match *value {
        NbtValue::Long(v) => Some(v as i16),
        _ => tag_int_value(value).map(|v| v as i16),
    }
}

/// `NumericTag.byteValue()`: `LongTag` masks, every other tag masks its `intValue()`.
fn tag_byte_value(value: &NbtValue) -> Option<i8> {
    match *value {
        NbtValue::Long(v) => Some(v as i8),
        _ => tag_int_value(value).map(|v| v as i8),
    }
}

/// Typed access over one [`NbtValue`], mirroring `NBTListType`'s element reads and `Types.NBT`'s generic casts.
pub trait ValueExt {
    /// `getString(index)`: the exact Java string.
    fn as_java_string(&self) -> Option<&JavaString>;
    fn as_compound_ref(&self) -> Option<&NbtMap>;
    fn as_compound_mut(&mut self) -> Option<&mut NbtMap>;
    /// `getListUnchecked(index)`.
    fn as_list_ref(&self) -> Option<&[NbtValue]>;
    fn as_list_mut(&mut self) -> Option<&mut Vec<NbtValue>>;
    /// `getList(index, type)`: the list only when its uniform element type is `element` or it is empty.
    fn as_list_of(&self, element: ObjectType) -> Option<&[NbtValue]>;
    /// `getNumber(index)`: the boxed number.
    fn as_number(&self) -> Option<JavaNumber>;
    /// `getByte(index)`: `NumericTag.byteValue()`.
    fn as_byte(&self) -> Option<i8>;
    /// `getShort(index)`: `NumericTag.shortValue()`.
    fn as_short(&self) -> Option<i16>;
    /// `getInt(index)`: `NumericTag.intValue()`.
    fn as_int(&self) -> Option<i32>;
    /// `getLong(index)`: `NumericTag.longValue()`.
    fn as_long(&self) -> Option<i64>;
    /// `getFloat(index)`: `NumericTag.floatValue()`, the same as the boxed conversion.
    fn as_float(&self) -> Option<f32>;
    /// `getDouble(index)`: `NumericTag.doubleValue()`, the same as the boxed conversion.
    fn as_double(&self) -> Option<f64>;
}

impl ValueExt for NbtValue {
    fn as_java_string(&self) -> Option<&JavaString> {
        match self {
            NbtValue::String(text) => Some(text),
            _ => None,
        }
    }
    fn as_compound_ref(&self) -> Option<&NbtMap> {
        match self {
            NbtValue::Compound(m) => Some(m),
            _ => None,
        }
    }
    fn as_compound_mut(&mut self) -> Option<&mut NbtMap> {
        match self {
            NbtValue::Compound(m) => Some(m),
            _ => None,
        }
    }
    fn as_list_ref(&self) -> Option<&[NbtValue]> {
        match self {
            NbtValue::List(l) => Some(l.as_slice()),
            _ => None,
        }
    }
    fn as_list_mut(&mut self) -> Option<&mut Vec<NbtValue>> {
        match self {
            NbtValue::List(l) => Some(l),
            _ => None,
        }
    }
    fn as_list_of(&self, element: ObjectType) -> Option<&[NbtValue]> {
        self.as_list_ref()
            .filter(|items| admits_list_of(items, element))
    }
    fn as_number(&self) -> Option<JavaNumber> {
        JavaNumber::of(self)
    }
    fn as_byte(&self) -> Option<i8> {
        tag_byte_value(self)
    }
    fn as_short(&self) -> Option<i16> {
        tag_short_value(self)
    }
    fn as_int(&self) -> Option<i32> {
        tag_int_value(self)
    }
    fn as_long(&self) -> Option<i64> {
        tag_long_value(self)
    }
    fn as_float(&self) -> Option<f32> {
        JavaNumber::of(self).map(JavaNumber::float_value)
    }
    fn as_double(&self) -> Option<f64> {
        JavaNumber::of(self).map(JavaNumber::double_value)
    }
}

/// Typed access over an [`NbtMap`], mirroring `NBTMapType`.
pub trait MapExt {
    fn has_key(&self, key: impl AsRef<[u8]>) -> bool;
    fn is_empty(&self) -> bool;
    fn len(&self) -> usize;
    /// A snapshot of the keys, safe to iterate while mutating the map.
    fn keys(&self) -> Vec<JavaString>;

    /// `getString(key)`: the exact Java string, including isolated UTF-16 surrogates.
    fn get_java_string(&self, key: impl AsRef<[u8]>) -> Option<&JavaString>;
    fn get_map(&self, key: impl AsRef<[u8]>) -> Option<&NbtMap>;
    fn get_map_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut NbtMap>;
    /// `getListUnchecked(key)`: any list, whatever its elements.
    fn get_list_unchecked(&self, key: impl AsRef<[u8]>) -> Option<&[NbtValue]>;
    fn get_list_unchecked_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut Vec<NbtValue>>;
    /// `getList(key, type)`: the list only when its uniform element type is `element` or it is empty.
    fn get_list_of(&self, key: impl AsRef<[u8]>, element: ObjectType) -> Option<&[NbtValue]>;
    fn get_list_of_mut(
        &mut self,
        key: impl AsRef<[u8]>,
        element: ObjectType,
    ) -> Option<&mut Vec<NbtValue>>;
    /// `getOrCreateList(key, type)`: the admitted list, or a new empty list put in place of whatever was there.
    fn get_or_create_list_of(&mut self, key: impl Into<JavaString>, element: ObjectType) -> &mut Vec<NbtValue>;
    /// `getNumber(key)`: the boxed number.
    fn get_number(&self, key: impl AsRef<[u8]>) -> Option<JavaNumber>;
    /// `getByte(key)`: `NumericTag.byteValue()`.
    fn get_byte(&self, key: impl AsRef<[u8]>) -> Option<i8>;
    /// `getShort(key)`: `NumericTag.shortValue()`.
    fn get_short(&self, key: impl AsRef<[u8]>) -> Option<i16>;
    /// `getInt(key)`: `NumericTag.intValue()`.
    fn get_int(&self, key: impl AsRef<[u8]>) -> Option<i32>;
    /// `getLong(key)`: `NumericTag.longValue()`.
    fn get_long(&self, key: impl AsRef<[u8]>) -> Option<i64>;
    /// `getFloat(key)`: `NumericTag.floatValue()`.
    fn get_float(&self, key: impl AsRef<[u8]>) -> Option<f32>;
    /// `getDouble(key)`: `NumericTag.doubleValue()`.
    fn get_double(&self, key: impl AsRef<[u8]>) -> Option<f64>;
    /// `getBoolean(key)`: `NumericTag.byteValue() != 0`.
    fn get_boolean(&self, key: impl AsRef<[u8]>) -> Option<bool>;

    fn set_string(&mut self, key: impl Into<JavaString>, v: impl Into<JavaString>);
    fn set_byte(&mut self, key: impl Into<JavaString>, v: i8);
    fn set_short(&mut self, key: impl Into<JavaString>, v: i16);
    fn set_i32(&mut self, key: impl Into<JavaString>, v: i32);
    fn set_i64(&mut self, key: impl Into<JavaString>, v: i64);
    fn set_f32(&mut self, key: impl Into<JavaString>, v: f32);
    fn set_f64(&mut self, key: impl Into<JavaString>, v: f64);
    fn set_bool(&mut self, key: impl Into<JavaString>, v: bool);
    fn set_map(&mut self, key: impl Into<JavaString>, v: NbtMap);
    fn set_list(&mut self, key: impl Into<JavaString>, v: impl Into<crate::nbt::NbtList>);
    fn set_generic(&mut self, key: impl Into<JavaString>, v: NbtValue);

    /// Remove and return the value at `key` (MapType.remove).
    fn take(&mut self, key: impl AsRef<[u8]>) -> Option<NbtValue>;

    /// `rename(from, to)`: move a value, overwriting `to`. No-op if `from` is absent (`RenameHelper.renameSingle`).
    fn rename_key(&mut self, from: &str, to: &str);

    /// `renameKeys(renamer)`: `renamer` returns the new key, or `None` to keep the key. Unchanged entries stay
    /// where they are; every renamed entry is removed in one pass, then re-inserted after it, so a renamed value
    /// overwrites a pre-existing destination whatever the two keys' order, and names never cascade through a
    /// rename chain. Returns whether anything was renamed.
    fn rename_keys_batch(
        &mut self,
        renamer: impl FnMut(&JavaString) -> Option<JavaString>,
    ) -> bool;
}

impl MapExt for NbtMap {
    fn has_key(&self, key: impl AsRef<[u8]>) -> bool {
        self.get(key).is_some()
    }
    fn is_empty(&self) -> bool {
        NbtMap::is_empty(self)
    }
    fn len(&self) -> usize {
        NbtMap::len(self)
    }
    fn keys(&self) -> Vec<JavaString> {
        self.key_iter().cloned().collect()
    }
    fn get_java_string(&self, key: impl AsRef<[u8]>) -> Option<&JavaString> {
        self.get(key).and_then(ValueExt::as_java_string)
    }
    fn get_map(&self, key: impl AsRef<[u8]>) -> Option<&NbtMap> {
        self.get(key).and_then(ValueExt::as_compound_ref)
    }
    fn get_map_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut NbtMap> {
        self.get_mut(key).and_then(ValueExt::as_compound_mut)
    }
    fn get_list_unchecked(&self, key: impl AsRef<[u8]>) -> Option<&[NbtValue]> {
        self.get(key).and_then(ValueExt::as_list_ref)
    }
    fn get_list_unchecked_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut Vec<NbtValue>> {
        self.get_mut(key).and_then(ValueExt::as_list_mut)
    }
    fn get_list_of(&self, key: impl AsRef<[u8]>, element: ObjectType) -> Option<&[NbtValue]> {
        self.get(key).and_then(|value| value.as_list_of(element))
    }
    fn get_list_of_mut(
        &mut self,
        key: impl AsRef<[u8]>,
        element: ObjectType,
    ) -> Option<&mut Vec<NbtValue>> {
        self.get_mut(key)
            .and_then(ValueExt::as_list_mut)
            .filter(|items| admits_list_of(items, element))
    }
    fn get_or_create_list_of(&mut self, key: impl Into<JavaString>, element: ObjectType) -> &mut Vec<NbtValue> {
        let key = key.into();
        if self.get_list_of(&key, element).is_none() {
            self.insert(key.clone(), NbtValue::List(Vec::new().into()));
        }
        self.get_list_unchecked_mut(&key)
            .expect("the list was just admitted or created")
    }
    fn get_number(&self, key: impl AsRef<[u8]>) -> Option<JavaNumber> {
        self.get(key).and_then(JavaNumber::of)
    }
    fn get_byte(&self, key: impl AsRef<[u8]>) -> Option<i8> {
        self.get(key).and_then(tag_byte_value)
    }
    fn get_short(&self, key: impl AsRef<[u8]>) -> Option<i16> {
        self.get(key).and_then(tag_short_value)
    }
    fn get_int(&self, key: impl AsRef<[u8]>) -> Option<i32> {
        self.get(key).and_then(tag_int_value)
    }
    fn get_long(&self, key: impl AsRef<[u8]>) -> Option<i64> {
        self.get(key).and_then(tag_long_value)
    }
    fn get_float(&self, key: impl AsRef<[u8]>) -> Option<f32> {
        self.get(key).and_then(ValueExt::as_float)
    }
    fn get_double(&self, key: impl AsRef<[u8]>) -> Option<f64> {
        self.get(key).and_then(ValueExt::as_double)
    }
    fn get_boolean(&self, key: impl AsRef<[u8]>) -> Option<bool> {
        self.get(key).and_then(tag_byte_value).map(|v| v != 0)
    }

    fn set_string(&mut self, key: impl Into<JavaString>, v: impl Into<JavaString>) {
        self.insert(key.into(), NbtValue::String(v.into()));
    }
    fn set_byte(&mut self, key: impl Into<JavaString>, v: i8) {
        self.insert(key.into(), NbtValue::Byte(v));
    }
    fn set_short(&mut self, key: impl Into<JavaString>, v: i16) {
        self.insert(key.into(), NbtValue::Short(v));
    }
    fn set_i32(&mut self, key: impl Into<JavaString>, v: i32) {
        self.insert(key.into(), NbtValue::Int(v));
    }
    fn set_i64(&mut self, key: impl Into<JavaString>, v: i64) {
        self.insert(key.into(), NbtValue::Long(v));
    }
    fn set_f32(&mut self, key: impl Into<JavaString>, v: f32) {
        self.insert(key.into(), NbtValue::Float(v));
    }
    fn set_f64(&mut self, key: impl Into<JavaString>, v: f64) {
        self.insert(key.into(), NbtValue::Double(v));
    }
    fn set_bool(&mut self, key: impl Into<JavaString>, v: bool) {
        self.insert(key.into(), NbtValue::Byte(if v { 1 } else { 0 }));
    }
    fn set_map(&mut self, key: impl Into<JavaString>, v: NbtMap) {
        self.insert(key.into(), NbtValue::Compound(v));
    }
    fn set_list(&mut self, key: impl Into<JavaString>, v: impl Into<crate::nbt::NbtList>) {
        self.insert(key.into(), NbtValue::List(v.into()));
    }
    fn set_generic(&mut self, key: impl Into<JavaString>, v: NbtValue) {
        self.insert(key.into(), v);
    }
    fn take(&mut self, key: impl AsRef<[u8]>) -> Option<NbtValue> {
        self.remove(key)
    }
    fn rename_key(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        if let Some(v) = self.remove(from) {
            self.insert(to.into(), v);
        }
    }
    fn rename_keys_batch(
        &mut self,
        mut renamer: impl FnMut(&JavaString) -> Option<JavaString>,
    ) -> bool {
        // Statistics documents hold thousands of keys and `NbtMap` lookups are linear, so the kept entries are
        // indexed once rather than searched per queued rename.
        let entries: Vec<(JavaString, NbtValue)> = std::mem::take(self).into_iter().collect();
        let mut kept: Vec<(JavaString, NbtValue)> = Vec::with_capacity(entries.len());
        let mut renamed: Vec<(JavaString, NbtValue)> = Vec::new();
        for (key, value) in entries {
            match renamer(&key) {
                Some(new_key) => renamed.push((new_key, value)),
                None => kept.push((key, value)),
            }
        }
        let any = !renamed.is_empty();
        let mut positions: std::collections::HashMap<JavaString, usize> = kept
            .iter()
            .enumerate()
            .map(|(at, (key, _))| (key.clone(), at))
            .collect();
        for (key, value) in renamed {
            match positions.get(&key) {
                Some(&at) => kept[at].1 = value,
                None => {
                    positions.insert(key.clone(), kept.len());
                    kept.push((key, value));
                }
            }
        }
        let mut map = NbtMap::with_capacity(kept.len());
        for (key, value) in kept {
            map.push_unique(key, value);
        }
        *self = map;
        any
    }
}

#[cfg(test)]
mod numeric_tests {
    use super::*;

    #[test]
    fn java_float_value_does_not_double_round_long_tags() {
        let value = (1i64 << 62) + (1i64 << 38) + 1;
        let tag = NbtValue::Long(value);
        assert_ne!(value as f32, value as f64 as f32);
        assert_eq!(tag.as_float(), Some(value as f32));
        let mut map = NbtMap::new();
        map.set_i64("value", value);
        assert_eq!(map.get_float("value"), Some(value as f32));
        assert_eq!(
            map.get_number("value").map(JavaNumber::float_value),
            Some(value as f32)
        );
    }

    #[test]
    fn boxed_int_value_saturates_floating_numbers_and_wraps_integers() {
        let int = |tag: NbtValue| JavaNumber::of(&tag).map(JavaNumber::int_value);
        assert_eq!(int(NbtValue::Double(1.0e20)), Some(i32::MAX));
        assert_eq!(int(NbtValue::Double(-1.0e20)), Some(i32::MIN));
        assert_eq!(int(NbtValue::Float(f32::INFINITY)), Some(i32::MAX));
        assert_eq!(int(NbtValue::Float(f32::NEG_INFINITY)), Some(i32::MIN));
        assert_eq!(int(NbtValue::Double(f64::NAN)), Some(0));
        assert_eq!(int(NbtValue::Double(-0.5)), Some(0));
        assert_eq!(int(NbtValue::Long(i64::MAX)), Some(-1));
        assert_eq!(int(NbtValue::String("1".into())), None);
        let mut map = NbtMap::new();
        map.set_f64("value", 1.0e20);
        assert_eq!(map.get_int("value"), Some(i32::MAX));
    }

    #[test]
    fn boxed_short_value_narrows_floating_values_through_int() {
        let short = |tag: NbtValue| JavaNumber::of(&tag).map(JavaNumber::short_value);
        // (short)(int)65536.0 == 0, whereas a direct saturating cast would give 32767.
        assert_eq!(short(NbtValue::Double(65536.0)), Some(0));
        assert_eq!(short(NbtValue::Double(-0.5)), Some(0));
        assert_eq!(short(NbtValue::Int(65536 + 14)), Some(14));
        assert_eq!(short(NbtValue::Long((1 << 40) + 3)), Some(3));
        assert_eq!(short(NbtValue::Double(1.0e20)), Some(-1));
    }

    #[test]
    fn nbt_getters_keep_tag_coercion_distinct_from_boxed_numbers() {
        let mut map = NbtMap::new();
        for (tag, int, long, short, boolean) in [
            (NbtValue::Double(-1.5), -2, -2, -2, true),
            (NbtValue::Float(-1.5), -2, -1, -2, true),
            (NbtValue::Int(256), 256, 256, 256, false),
            (NbtValue::Int(65536), 65536, 65536, 0, false),
            (NbtValue::Long(1i64 << 32), 0, 1i64 << 32, 0, false),
            (NbtValue::Double(256.9), 256, 256, 256, false),
            (NbtValue::Double(-0.5), -1, -1, -1, true),
            (NbtValue::Double(-1e20), i32::MAX, i64::MIN, -1, true),
            (
                NbtValue::Float(f32::NEG_INFINITY),
                i32::MAX,
                i64::MIN,
                -1,
                true,
            ),
            (NbtValue::Double(f64::NAN), 0, 0, 0, false),
        ] {
            map.set_generic("value", tag.clone());
            assert_eq!(map.get_int("value"), Some(int), "int: {tag:?}");
            assert_eq!(map.get_long("value"), Some(long), "long: {tag:?}");
            assert_eq!(map.get_short("value"), Some(short), "short: {tag:?}");
            assert_eq!(map.get_boolean("value"), Some(boolean), "boolean: {tag:?}");
        }
        map.set_string("value", "true");
        assert_eq!(map.get_boolean("value"), None);
        assert_eq!(map.get_number("value"), None);
        assert_eq!(map.get_int("absent"), None);
    }

    #[test]
    fn boxed_number_text_is_java_number_to_string() {
        assert_eq!(JavaNumber::Float(1.0).to_java_string(), "1.0");
        assert_eq!(JavaNumber::Double(-0.0).to_java_string(), "-0.0");
        assert_eq!(JavaNumber::Double(1.0e10).to_java_string(), "1.0E10");
        assert_eq!(JavaNumber::Int(1).to_java_string(), "1");
        assert_eq!(JavaNumber::Byte(-3).to_java_string(), "-3");
    }

    #[test]
    fn typed_list_admission_follows_get_uniform_type() {
        let ints = NbtValue::list(vec![NbtValue::Int(1), NbtValue::Int(2)]);
        let maps = NbtValue::list(vec![NbtValue::Compound(NbtMap::new())]);
        let mixed = NbtValue::list(vec![NbtValue::Int(1), NbtValue::Float(2.0)]);
        let empty = NbtValue::list(Vec::new());
        assert!(ints.as_list_of(ObjectType::Map).is_none());
        assert_eq!(ints.as_list_of(ObjectType::Int).map(<[_]>::len), Some(2));
        assert_eq!(maps.as_list_of(ObjectType::Map).map(<[_]>::len), Some(1));
        assert!(mixed.as_list_of(ObjectType::Int).is_none());
        assert_eq!(empty.as_list_of(ObjectType::Map).map(<[_]>::len), Some(0));
        let mut map = NbtMap::new();
        map.set_generic("list", ints);
        assert!(map.get_list_of("list", ObjectType::Map).is_none());
        assert!(map.get_list_of_mut("list", ObjectType::Map).is_none());
        assert!(map.get_list_unchecked("list").is_some());
        // getOrCreateList replaces a wrong-typed list and keeps an admitted one.
        map.get_or_create_list_of("list", ObjectType::Map).push(NbtValue::Compound(NbtMap::new()));
        assert_eq!(map.get_list_of("list", ObjectType::Map).map(<[_]>::len), Some(1));
        map.get_or_create_list_of("list", ObjectType::Map).push(NbtValue::Compound(NbtMap::new()));
        assert_eq!(map.get_list_of("list", ObjectType::Map).map(<[_]>::len), Some(2));
    }

    #[test]
    fn batch_rename_applies_moves_after_keeping_unchanged_keys() {
        for source_first in [true, false] {
            let mut map = NbtMap::new();
            if source_first {
                map.set_string("old", "SOURCE");
                map.set_string("new", "DESTINATION");
            } else {
                map.set_string("new", "DESTINATION");
                map.set_string("old", "SOURCE");
            }
            map.set_string("kept", "KEPT");
            let renamed = map.rename_keys_batch(|key| (key == "old").then(|| "new".into()));
            assert!(renamed);
            assert_eq!(map.len(), 2, "source_first={source_first}");
            assert_eq!(
                map.get_java_string("new"),
                Some(&JavaString::from("SOURCE")),
                "source_first={source_first}"
            );
            assert_eq!(map.get_java_string("kept"), Some(&JavaString::from("KEPT")));
        }
        // A chain a→b, b→c moves each value once.
        let mut map = NbtMap::new();
        map.set_i32("a", 1);
        map.set_i32("b", 2);
        map.rename_keys_batch(|key| match key.as_str() {
            Some("a") => Some("b".into()),
            Some("b") => Some("c".into()),
            _ => None,
        });
        assert_eq!((map.get_int("b"), map.get_int("c")), (Some(1), Some(2)));
        assert!(!map.rename_keys_batch(|_| None));
    }
}
