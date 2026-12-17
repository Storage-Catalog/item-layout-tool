//! JSON: our own parser and value tree (it replaced `serde_json`, which the port used with `preserve_order` and
//! `float_roundtrip`). The embedded game data, the build script's code generation and the few JSON strings the
//! boundaries carry (container items, entity JSON, sign text) all parse here.
//!
//! Semantics kept from what the port relied on:
//! - objects keep their members in document order (a repeated key keeps its first position, last value wins);
//! - numbers parse correctly rounded (`str::parse::<f64>`, so `float_roundtrip`'s exactness), and an integer literal
//!   that fits stays an exact integer: `as_i64`/`as_u64` answer only for those, `as_f64` for every number;
//! - indexing a missing key or index answers `Null` rather than panicking.
//!
//! Only RFC 8259 JSON is accepted (no comments, no trailing commas); strings decode every escape, surrogate pairs
//! included. Nesting is capped (`MAX_DEPTH`) so a hostile string cannot exhaust the stack.

use crate::ordered_map::OrderedMap;
use crate::{JavaString, JavaText};
use std::hash::Hash;

/// JSON object keys use exactly the same text domain as values. Scalar protocol
/// lookups borrow canonical bytes without fabricating a `str` for a surrogate key.
#[derive(Clone, Debug, PartialEq)]
pub struct Map<K: Hash + Eq + Clone = JavaString, V = Value>(OrderedMap<K, V>);
impl<K: Hash + Eq + Clone, V> Default for Map<K, V> {
    fn default() -> Self { Self(OrderedMap::default()) }
}
impl<K: Hash + Eq + Clone, V> Map<K, V> {
    pub fn new() -> Self { Self::default() }
    pub fn with_capacity(capacity: usize) -> Self { Self(OrderedMap::with_capacity(capacity)) }
}
impl<K: Hash + Eq + Clone, V> std::ops::Deref for Map<K, V> {
    type Target = OrderedMap<K, V>;
    fn deref(&self) -> &Self::Target { &self.0 }
}
impl<K: Hash + Eq + Clone, V> std::ops::DerefMut for Map<K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.0 }
}
impl<V> Map<JavaString, V> {
    pub fn get(&self, key: &(impl AsRef<[u8]> + ?Sized)) -> Option<&V> { self.0.get(key.as_ref()) }
    pub fn get_mut(&mut self, key: &(impl AsRef<[u8]> + ?Sized)) -> Option<&mut V> { self.0.get_mut(key.as_ref()) }
    pub fn get_key_value(&self, key: &(impl AsRef<[u8]> + ?Sized)) -> Option<(&JavaString, &V)> { self.0.get_key_value(key.as_ref()) }
    pub fn contains_key(&self, key: &(impl AsRef<[u8]> + ?Sized)) -> bool { self.0.contains_key(key.as_ref()) }
    pub fn remove(&mut self, key: &(impl AsRef<[u8]> + ?Sized)) -> Option<V> { self.0.remove(key.as_ref()) }
}
impl<K: Hash + Eq + Clone, V> FromIterator<(K, V)> for Map<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self { Self(iter.into_iter().collect()) }
}
impl<K: Hash + Eq + Clone, V> Extend<(K, V)> for Map<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) { self.0.extend(iter); }
}
impl<K: Hash + Eq + Clone, V> IntoIterator for Map<K, V> {
    type Item = (K, V);
    type IntoIter = <OrderedMap<K, V> as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter { self.0.into_iter() }
}
impl<'a, K: Hash + Eq + Clone, V> IntoIterator for &'a Map<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = <&'a OrderedMap<K, V> as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter { (&self.0).into_iter() }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(Number),
    String(JavaString),
    Array(Vec<Value>),
    Object(Map),
}

/// A JSON number as written: an exact integer when the literal is one and fits, else the nearest double.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    /// A non-negative integer literal (fits u64).
    PosInt(u64),
    /// A negative integer literal (fits i64).
    NegInt(i64),
    Float(f64),
}

impl Number {
    #[inline]
    pub fn as_f64(&self) -> Option<f64> {
        Some(match *self {
            Number::PosInt(u) => u as f64,
            Number::NegInt(i) => i as f64,
            Number::Float(f) => f,
        })
    }

    #[inline]
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Number::PosInt(u) => i64::try_from(u).ok(),
            Number::NegInt(i) => Some(i),
            Number::Float(_) => None,
        }
    }

    #[inline]
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Number::PosInt(u) => Some(u),
            _ => None,
        }
    }
}

static NULL: Value = Value::Null;

/// What `Value::get` and `value[...]` index by: a member name or an array position.
pub trait JsonIndex {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value>;
}

impl JsonIndex for str {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        match value {
            Value::Object(map) => map.get(self),
            _ => None,
        }
    }
}

impl JsonIndex for String {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        self.as_str().index_into(value)
    }
}

impl JsonIndex for JavaString {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        match value {Value::Object(map) => map.get(self), _ => None}
    }
}

impl JsonIndex for usize {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        match value {
            Value::Array(items) => items.get(*self),
            _ => None,
        }
    }
}

impl<T: JsonIndex + ?Sized> JsonIndex for &T {
    fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
        (**self).index_into(value)
    }
}

impl<I: JsonIndex> std::ops::Index<I> for Value {
    type Output = Value;
    fn index(&self, index: I) -> &Value {
        index.index_into(self).unwrap_or(&NULL)
    }
}

impl Value {
    #[inline]
    pub fn as_java_string(&self) -> Option<&JavaString> {
        match self {Value::String(text) => Some(text), _ => None}
    }

    #[inline]
    pub fn get<I: JsonIndex>(&self, index: I) -> Option<&Value> {
        index.index_into(self)
    }

    #[inline]
    pub fn as_str(&self) -> Option<&str> {
        self.as_java_string()?.as_str()
    }

    #[inline]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => n.as_f64(),
            _ => None,
        }
    }

    #[inline]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Number(n) => n.as_i64(),
            _ => None,
        }
    }

    #[inline]
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Number(n) => n.as_u64(),
            _ => None,
        }
    }

    #[inline]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[inline]
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    #[inline]
    pub fn as_object(&self) -> Option<&Map> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    pub fn is_boolean(&self) -> bool {
        matches!(self, Value::Bool(_))
    }
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Number(_))
    }
    pub fn is_string(&self) -> bool {
        matches!(self, Value::String(_))
    }
    pub fn is_array(&self) -> bool {
        matches!(self, Value::Array(_))
    }
    pub fn is_object(&self) -> bool {
        matches!(self, Value::Object(_))
    }
}

impl std::fmt::Display for Value {
    /// Compact JSON text (members in order; a float in Rust's shortest round-trip spelling, `1.0` style).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(Number::PosInt(u)) => write!(f, "{u}"),
            Value::Number(Number::NegInt(i)) => write!(f, "{i}"),
            Value::Number(Number::Float(x)) => if x.is_finite() { write!(f, "{x:?}") } else { f.write_str("null") },
            Value::String(s) => write_string(f, s),
            Value::Array(items) => {
                f.write_str("[")?;
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_str("]")
            }
            Value::Object(map) => {
                f.write_str("{")?;
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        f.write_str(",")?;
                    }
                    write_string(f, k)?;
                    write!(f, ":{v}")?;
                }
                f.write_str("}")
            }
        }
    }
}

pub fn write_string<W: std::fmt::Write + ?Sized>(f: &mut W, s: &(impl JavaText + ?Sized)) -> std::fmt::Result {
    write_string_dialect(f, s, false)
}

/// JSON.stringify's spelling of control characters, for the entity carrier boundary.
pub fn write_js_string<W: std::fmt::Write + ?Sized>(f: &mut W, s: &(impl JavaText + ?Sized)) -> std::fmt::Result {
    write_string_dialect(f, s, true)
}

fn write_string_dialect<W: std::fmt::Write + ?Sized>(f: &mut W, s: &(impl JavaText + ?Sized), javascript: bool) -> std::fmt::Result {
    f.write_str("\"")?;
    for point in char::decode_utf16(s.utf16()) {
        let c = match point {
            Ok(point) => point,
            Err(unit) => { write!(f, "\\u{:04x}", unit.unpaired_surrogate())?; continue; }
        };
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            '\u{8}' if javascript => f.write_str("\\b")?,
            '\u{c}' if javascript => f.write_str("\\f")?,
            c if (c as u32) < 0x20 => write!(f, "\\u{:04x}", c as u32)?,
            c => write!(f, "{c}")?,
        }
    }
    f.write_str("\"")
}

/// Why a text is not JSON: what was expected, at which byte.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub at: usize,
    pub message: &'static str,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JSON: {} at byte {}", self.message, self.at)
    }
}

/// How deep arrays and objects may nest.
pub const MAX_DEPTH: usize = 512;

/// Parse one JSON text (surrounding whitespace allowed).
pub fn from_str(text: impl JavaText) -> Result<Value, Error> {
    let mut p = Parser { s: text.as_wtf8(), at: 0 };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.at != p.s.len() {
        return Err(p.err("trailing characters"));
    }
    Ok(v)
}

/// Decode the quoted token at a byte offset in already admitted Java text.
/// Lexical consumers with different number models borrow this same string
/// decoder instead of copying a prefix or maintaining another escape grammar.
pub fn parse_string_at(text: &(impl JavaText + ?Sized), at: usize) -> Result<(JavaString, usize), Error> {
    let mut parser = Parser {s: text.as_wtf8(), at};
    if parser.s.get(at) != Some(&b'"') {
        return Err(parser.err("expected a string"));
    }
    let value = parser.string()?;
    Ok((value, parser.at))
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn err(&self, message: &'static str) -> Error {
        Error { at: self.at, message }
    }

    #[inline]
    fn ws(&mut self) {
        while let Some(&c) = self.s.get(self.at) {
            if c == b' ' || c == b'\n' || c == b'\r' || c == b'\t' {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn literal(&mut self, word: &'static [u8], value: Value) -> Result<Value, Error> {
        if self.s[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.err("invalid literal"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        match self.s.get(self.at) {
            None => Err(self.err("unexpected end")),
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'[') => {
                if depth >= MAX_DEPTH {
                    return Err(self.err("nesting too deep"));
                }
                self.at += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s.get(self.at) == Some(&b']') {
                    self.at += 1;
                    return Ok(Value::Array(items));
                }
                loop {
                    self.ws();
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            return Ok(Value::Array(items));
                        }
                        _ => return Err(self.err("expected , or ]")),
                    }
                }
            }
            Some(b'{') => {
                if depth >= MAX_DEPTH {
                    return Err(self.err("nesting too deep"));
                }
                self.at += 1;
                let mut map = Map::new();
                self.ws();
                if self.s.get(self.at) == Some(&b'}') {
                    self.at += 1;
                    return Ok(Value::Object(map));
                }
                loop {
                    self.ws();
                    if self.s.get(self.at) != Some(&b'"') {
                        return Err(self.err("expected a member name"));
                    }
                    let key = self.string()?;
                    self.ws();
                    if self.s.get(self.at) != Some(&b':') {
                        return Err(self.err("expected :"));
                    }
                    self.at += 1;
                    self.ws();
                    let v = self.value(depth + 1)?;
                    map.insert(key, v);
                    self.ws();
                    match self.s.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            return Ok(Value::Object(map));
                        }
                        _ => return Err(self.err("expected , or }")),
                    }
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.err("unexpected character")),
        }
    }

    fn number(&mut self) -> Result<Value, Error> {
        let start = self.at;
        let s = self.s;
        let digits = |p: &mut Self| {
            let from = p.at;
            while p.s.get(p.at).is_some_and(u8::is_ascii_digit) {
                p.at += 1;
            }
            p.at - from
        };
        let negative = s[self.at] == b'-';
        if negative {
            self.at += 1;
        }
        let int_start = self.at;
        let n = digits(self);
        if n == 0 || (n > 1 && s[int_start] == b'0') {
            return Err(self.err("invalid number"));
        }
        let mut integral = true;
        if s.get(self.at) == Some(&b'.') {
            integral = false;
            self.at += 1;
            if digits(self) == 0 {
                return Err(self.err("invalid fraction"));
            }
        }
        if matches!(s.get(self.at), Some(b'e' | b'E')) {
            integral = false;
            self.at += 1;
            if matches!(s.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if digits(self) == 0 {
                return Err(self.err("invalid exponent"));
            }
        }
        let text = std::str::from_utf8(&s[start..self.at]).expect("number text is ASCII");
        if integral {
            if negative {
                if let Ok(i) = text.parse::<i64>() {
                    // "-0" is an integer literal; its value as a number is -0.0, which an i64 cannot hold.
                    return Ok(Value::Number(if i == 0 { Number::Float(-0.0) } else { Number::NegInt(i) }));
                }
            } else if let Ok(u) = text.parse::<u64>() {
                return Ok(Value::Number(Number::PosInt(u)));
            }
        }
        let f: f64 = text.parse().map_err(|_| Error { at: start, message: "invalid number" })?;
        Ok(Value::Number(Number::Float(f)))
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let digits = self.s.get(self.at..self.at + 4).ok_or_else(|| self.err("short \\u escape"))?;
        let mut v = 0u32;
        for &d in digits {
            v = v * 16 + (d as char).to_digit(16).ok_or_else(|| self.err("invalid \\u escape"))?;
        }
        self.at += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<JavaString, Error> {
        self.at += 1; // the opening quote
        let mut out: Vec<u16> = Vec::new();
        loop {
            // Copy the run up to the next quote, backslash or control character in one go.
            let run = self.at;
            while let Some(&c) = self.s.get(self.at) {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.at += 1;
            }
            // The parser borrows admitted JavaText. ASCII syntax delimiters cannot
            // split a multibyte spelling, so this run needs no new text owner or
            // repeated encoding admission before joining its units with escapes.
            out.extend(crate::java_string::Utf16::from_canonical_bytes(&self.s[run..self.at]));
            match self.s.get(self.at) {
                None => return Err(self.err("unterminated string")),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(JavaString::from_utf16(&out));
                }
                Some(b'\\') => {
                    self.at += 1;
                    let c = *self.s.get(self.at).ok_or_else(|| self.err("unterminated escape"))?;
                    self.at += 1;
                    match c {
                        b'"' => out.push(u16::from(b'"')),
                        b'\\' => out.push(u16::from(b'\\')),
                        b'/' => out.push(u16::from(b'/')),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(10),
                        b'r' => out.push(13),
                        b't' => out.push(9),
                        b'u' => {out.push(self.hex4()? as u16);}
                        _ => return Err(self.err("invalid escape")),
                    }
                }
                Some(_) => return Err(self.err("control character in string")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_the_data_holds() {
        let v = from_str(r#" {"b": [1, -2, 3.5, 1e3, -0, 18446744073709551615, 18446744073709551616], "a": {"x": null, "y": true}, "s": "q\"\u00e9\ud83d\ude00\n", "b": 7} "#).unwrap();
        // Document order; a repeated key keeps its first place and takes the last value.
        assert_eq!(v.as_object().unwrap().keys().map(|key| key.as_str().expect("scalar fixture key")).collect::<Vec<_>>(), vec!["b", "a", "s"]);
        assert_eq!(v["b"].as_i64(), Some(7));
        assert_eq!(v["a"]["y"].as_bool(), Some(true));
        assert!(v["a"]["x"].is_null() && v["missing"]["deeper"].is_null());
        assert_eq!(v["s"].as_str(), Some("q\"é😀\n"));
        let arr = from_str("[1, -2, 3.5, 1e3, -0, 18446744073709551615, 18446744073709551616, 0.1]").unwrap();
        assert_eq!(arr[0].as_u64(), Some(1));
        assert_eq!(arr[1].as_i64(), Some(-2));
        assert_eq!(arr[2].as_i64(), None);
        assert_eq!(arr[2].as_f64(), Some(3.5));
        assert_eq!(arr[3].as_f64(), Some(1000.0));
        assert!(arr[4].as_f64().unwrap().is_sign_negative());
        assert_eq!(arr[5].as_u64(), Some(u64::MAX));
        assert_eq!(arr[6].as_f64(), Some(18446744073709551616.0));
        assert_eq!(arr[7].as_f64(), Some(0.1));
        for bad in ["", "[1,]", "{\"a\" 1}", "01", "1.", "tru", "\"\\x\"", "[1] 2"] {
            assert!(from_str(bad).is_err(), "{bad}");
        }
        assert!(from_str(&"[".repeat(MAX_DEPTH + 1)).is_err());
    }
}
