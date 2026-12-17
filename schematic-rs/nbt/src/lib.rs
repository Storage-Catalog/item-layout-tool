//! One typed NBT value model and its three codecs: binary (big- and little-endian, MUTF-8 strings),
//! SNBT (`snbt`) and the typed entity JSON carrier (`entity_json`).
//!
//! The model keeps exact numeric widths, compound insertion order and empty list element types.
//! Binary input is bounded by [`MAX_DEPTH`] and remaining byte lengths before allocating.

pub mod hash;
pub mod merge;
pub mod live_capacity;
pub mod json;
pub mod number;
pub mod ordered_map;
pub mod open_hash;
pub mod java_hash_map;
pub mod binary;
pub mod entity_json;
pub mod mutf8;
pub mod java_string;
pub use java_string::{JavaString, JavaStringBuilder, JavaText};
pub mod snbt;

use std::fmt;

/// The game's nesting limit (`NbtAccounter.MAX_STACK_DEPTH`).
pub const MAX_DEPTH: usize = 512;

/// Tag ids, as the binary form numbers them.
pub mod tag {
    pub const END: u8 = 0;
    pub const BYTE: u8 = 1;
    pub const SHORT: u8 = 2;
    pub const INT: u8 = 3;
    pub const LONG: u8 = 4;
    pub const FLOAT: u8 = 5;
    pub const DOUBLE: u8 = 6;
    pub const BYTE_ARRAY: u8 = 7;
    pub const STRING: u8 = 8;
    pub const LIST: u8 = 9;
    pub const COMPOUND: u8 = 10;
    pub const INT_ARRAY: u8 = 11;
    pub const LONG_ARRAY: u8 = 12;
}

/// One NBT value.
#[derive(Clone, Debug, PartialEq)]
pub enum NbtValue {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(JavaString),
    List(NbtList),
    Compound(NbtMap),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl NbtValue {
    /// This value's tag id.
    pub fn tag_id(&self) -> u8 {
        match self {
            NbtValue::Byte(_) => tag::BYTE,
            NbtValue::Short(_) => tag::SHORT,
            NbtValue::Int(_) => tag::INT,
            NbtValue::Long(_) => tag::LONG,
            NbtValue::Float(_) => tag::FLOAT,
            NbtValue::Double(_) => tag::DOUBLE,
            NbtValue::ByteArray(_) => tag::BYTE_ARRAY,
            NbtValue::String(_) => tag::STRING,
            NbtValue::List(_) => tag::LIST,
            NbtValue::Compound(_) => tag::COMPOUND,
            NbtValue::IntArray(_) => tag::INT_ARRAY,
            NbtValue::LongArray(_) => tag::LONG_ARRAY,
        }
    }

    /// A list of `items` (element type taken from them; End when empty).
    pub fn list(items: Vec<NbtValue>) -> NbtValue {
        NbtValue::List(NbtList::from(items))
    }

    /// Scalar-only consumers (identifiers and protocol discriminants) explicitly refuse
    /// strings containing isolated UTF-16 surrogates instead of replacing their data.
    pub fn as_string(&self) -> Option<&str> { self.as_java_string()?.as_str() }

    pub fn as_java_string(&self) -> Option<&JavaString> {
        match self {NbtValue::String(text) => Some(text), _ => None}
    }

    /// Byte/Short/Int widened to `i32`.
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            NbtValue::Byte(v) => Some(*v as i32),
            NbtValue::Short(v) => Some(*v as i32),
            NbtValue::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// Float/Double widened to `f64`.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            NbtValue::Float(v) => Some(*v as f64),
            NbtValue::Double(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_compound(&self) -> Option<&NbtMap> {
        match self {
            NbtValue::Compound(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_int_array(&self) -> Option<&Vec<i32>> {
        match self {
            NbtValue::IntArray(values) => Some(values),
            _ => None,
        }
    }
}

/// A list: its items. Like the game's `ListTag`, an empty one has no element type (it writes End).
#[derive(Clone, Debug, Default)]
pub struct NbtList {
    pub items: Vec<NbtValue>,
}

impl NbtList {
    pub fn new() -> NbtList {
        NbtList { items: Vec::new() }
    }

    /// The element type the binary form writes (`ListTag.identifyRawElementType`: End for an empty list).
    pub fn element_type(&self) -> u8 {
        self.items.first().map_or(tag::END, NbtValue::tag_id)
    }
}

impl PartialEq for NbtList {
    fn eq(&self, other: &NbtList) -> bool {
        self.items == other.items
    }
}

impl From<Vec<NbtValue>> for NbtList {
    fn from(items: Vec<NbtValue>) -> NbtList {
        NbtList { items }
    }
}

impl std::ops::Deref for NbtList {
    type Target = Vec<NbtValue>;
    fn deref(&self) -> &Vec<NbtValue> {
        &self.items
    }
}

impl std::ops::DerefMut for NbtList {
    fn deref_mut(&mut self) -> &mut Vec<NbtValue> {
        &mut self.items
    }
}

impl IntoIterator for NbtList {
    type Item = NbtValue;
    type IntoIter = std::vec::IntoIter<NbtValue>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl From<NbtList> for Vec<NbtValue> {
    fn from(list: NbtList) -> Vec<NbtValue> {
        list.items
    }
}

impl FromIterator<NbtValue> for NbtList {
    fn from_iter<I: IntoIterator<Item = NbtValue>>(iter: I) -> NbtList {
        NbtList::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl<'a> IntoIterator for &'a NbtList {
    type Item = &'a NbtValue;
    type IntoIter = std::slice::Iter<'a, NbtValue>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

/// A compound: string keys in insertion order (the file's order when read). Lookups are linear — compounds are
/// small; the one large kind (a Sponge palette, thousands of keys) is only ever iterated, and the binary reader
/// deduplicates a large compound's keys through a hash set rather than by scanning.
#[derive(Clone, Debug, Default)]
pub struct NbtMap {
    entries: Vec<(JavaString, NbtValue)>,
}

/// Compounds compare as the game compares them: as maps, whatever the key order.
impl PartialEq for NbtMap {
    fn eq(&self, other: &NbtMap) -> bool {
        self.entries.len() == other.entries.len() && self.entries.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl NbtMap {
    pub fn new() -> NbtMap {
        NbtMap { entries: Vec::new() }
    }

    pub fn with_capacity(capacity: usize) -> NbtMap {
        NbtMap { entries: Vec::with_capacity(capacity) }
    }

    fn position(&self, key: impl AsRef<[u8]>) -> Option<usize> {
        self.entries.iter().position(|(k, _)| k.as_bytes() == key.as_ref())
    }

    /// Set `key`, keeping its place when it is already present (and returning the old value).
    pub fn insert(&mut self, key: JavaString, value: NbtValue) -> Option<NbtValue> {
        match self.position(&key) {
            Some(at) => Some(std::mem::replace(&mut self.entries[at].1, value)),
            None => {
                self.entries.push((key, value));
                None
            }
        }
    }

    /// Append without a duplicate check — for a producer that knows `key` is new.
    pub fn push_unique(&mut self, key: JavaString, value: NbtValue) {
        self.entries.push((key, value));
    }

    pub fn get(&self, key: impl AsRef<[u8]>) -> Option<&NbtValue> {
        self.entries.iter().find(|(k, _)| k.as_bytes() == key.as_ref()).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: impl AsRef<[u8]>) -> Option<&mut NbtValue> {
        self.entries.iter_mut().find(|(k, _)| k.as_bytes() == key.as_ref()).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: impl AsRef<[u8]>) -> bool {
        self.position(key).is_some()
    }

    /// Remove `key`, keeping the others' order.
    pub fn remove(&mut self, key: impl AsRef<[u8]>) -> Option<NbtValue> {
        self.position(key).map(|at| self.entries.remove(at).1)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = (&JavaString, &NbtValue)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&JavaString, &mut NbtValue)> {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }

    /// The keys, in order (`MapExt::keys` is the converter's snapshot form).
    pub fn key_iter(&self) -> impl Iterator<Item = &JavaString> {
        self.entries.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &NbtValue> {
        self.entries.iter().map(|(_, v)| v)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&JavaString, &mut NbtValue) -> bool) {
        self.entries.retain_mut(|(k, v)| keep(k, v));
    }
}

impl IntoIterator for NbtMap {
    type Item = (JavaString, NbtValue);
    type IntoIter = std::vec::IntoIter<(JavaString, NbtValue)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a NbtMap {
    type Item = (&'a JavaString, &'a NbtValue);
    type IntoIter = std::iter::Map<std::slice::Iter<'a, (JavaString, NbtValue)>, fn(&'a (JavaString, NbtValue)) -> (&'a JavaString, &'a NbtValue)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter().map(|(k, v)| (k, v))
    }
}

impl<'a> IntoIterator for &'a mut NbtMap {
    type Item = (&'a JavaString, &'a mut NbtValue);
    type IntoIter = std::iter::Map<std::slice::IterMut<'a, (JavaString, NbtValue)>, fn(&'a mut (JavaString, NbtValue)) -> (&'a JavaString, &'a mut NbtValue)>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter_mut().map(|(k, v)| (&*k, v))
    }
}

impl FromIterator<(JavaString, NbtValue)> for NbtMap {
    fn from_iter<I: IntoIterator<Item = (JavaString, NbtValue)>>(iter: I) -> NbtMap {
        let mut map = NbtMap::new();
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

/// Why a decode failed, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct NbtError {
    pub offset: usize,
    pub message: String,
}

impl NbtError {
    pub fn at(offset: usize, message: impl Into<String>) -> NbtError {
        NbtError { offset, message: message.into() }
    }
}

impl fmt::Display for NbtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NBT error at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for NbtError {}

#[cfg(test)]
mod utf16_codecs_tests;
