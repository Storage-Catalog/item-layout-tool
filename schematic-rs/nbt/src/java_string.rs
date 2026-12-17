//! Java/JavaScript text is a sequence of UTF-16 code units, not necessarily Unicode scalar values.
//!
//! Valid scalar strings keep Rust's ordinary shared UTF-8 representation. Strings with isolated
//! surrogates keep canonical WTF-8 bytes. This is one value domain: construction normalizes pairs,
//! equality and hashing compare its unique byte spelling, and scalar-only consumers must explicitly
//! ask for `as_str`. No replacement character or in-band escape stands in for authored data.

use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct JavaString(Storage);

/// The spellings are one value domain: equality, order and hashing compare `as_bytes`. A `Static` text is a scalar
/// string the program spells (an object key, a fixed name), held without an allocation or a count.
#[derive(Clone, Debug)]
enum Storage {
    Static(&'static str),
    Scalar(Arc<str>),
    Surrogate(Arc<[u8]>),
}

impl PartialEq for JavaString {
    /// A surrogate spelling is never valid UTF-8, so equal bytes are equal texts whatever the storage.
    fn eq(&self, other: &Self) -> bool { self.as_bytes() == other.as_bytes() }
}
impl Eq for JavaString {}

impl JavaString {
    /// A text the program spells, shared without an allocation.
    pub const fn from_static(text: &'static str) -> Self { Self(Storage::Static(text)) }

    /// The program's own spelling when this text is one (`from_static`): its address identifies it for a memo.
    pub fn as_static(&self) -> Option<&'static str> {
        match self.0 {
            Storage::Static(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match &self.0 {
            Storage::Static(text) => Some(text),
            Storage::Scalar(text) => Some(text),
            Storage::Surrogate(_) => None,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            Storage::Static(text) => text.as_bytes(),
            Storage::Scalar(text) => text.as_bytes(),
            Storage::Surrogate(bytes) => bytes,
        }
    }

    pub fn is_empty(&self) -> bool { self.as_bytes().is_empty() }

    pub fn len_utf16(&self) -> usize { self.utf16().count() }

    /// Rust's Unicode whitespace policy over Java text. Isolated surrogate units are literal,
    /// non-whitespace data. An unchanged value shares its owner and allocates nothing.
    pub fn trim(&self) -> Self {
        let bytes = self.as_bytes();
        let (mut start, mut end) = (0, bytes.len());
        while start < end {
            let next = match bytes[start] { 0..=0x7f => start + 1, 0xc0..=0xdf => start + 2, 0xe0..=0xef => start + 3, _ => start + 4 };
            if !std::str::from_utf8(&bytes[start..next]).is_ok_and(|point| point.chars().all(char::is_whitespace)) { break; }
            start = next;
        }
        while end > start {
            let mut previous = end - 1;
            while bytes[previous] & 0xc0 == 0x80 { previous -= 1; }
            if !std::str::from_utf8(&bytes[previous..end]).is_ok_and(|point| point.chars().all(char::is_whitespace)) { break; }
            end = previous;
        }
        if start == 0 && end == bytes.len() { self.clone() }
        else { Self::from_wtf8(&bytes[start..end]).expect("a code-point slice of canonical text") }
    }

    pub fn concat(parts: &[&dyn JavaText]) -> Self {
        let mut text = JavaStringBuilder::new();
        for part in parts { text.push_str(*part); }
        text.finish()
    }

    pub fn join<'a>(parts: impl IntoIterator<Item = &'a Self>, separator: &str) -> Self {
        let mut units = Vec::new();
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 { units.extend(separator.encode_utf16()); }
            units.extend(part.utf16());
        }
        Self::from_utf16(&units)
    }

    pub fn utf16(&self) -> Utf16<'_> {
        Utf16 { bytes: self.as_bytes(), at: 0, low: None }
    }

    /// A diagnostic rendering, never a conversion for retained or executable text.
    pub fn diagnostic(&self) -> String {
        let mut text = String::new();
        for point in char::decode_utf16(self.utf16()) {
            match point {
                Ok(point) => text.push(point),
                Err(unit) => text.push_str(&format!("\\u{:04x}", unit.unpaired_surrogate())),
            }
        }
        text
    }

    pub fn from_utf16(units: &[u16]) -> Self {
        if let Ok(text) = String::from_utf16(units) {
            return Self::from(text);
        }
        let mut bytes = Vec::with_capacity(units.len() * 3);
        for point in char::decode_utf16(units.iter().copied()) {
            match point {
                Ok(point) => {
                    let mut buffer = [0; 4];
                    bytes.extend_from_slice(point.encode_utf8(&mut buffer).as_bytes());
                }
                Err(surrogate) => {
                    let unit = surrogate.unpaired_surrogate();
                    bytes.extend_from_slice(&[
                        (0xe0 | (unit >> 12)) as u8,
                        (0x80 | ((unit >> 6) & 0x3f)) as u8,
                        (0x80 | (unit & 0x3f)) as u8,
                    ]);
                }
            }
        }
        Self(Storage::Surrogate(bytes.into()))
    }

    /// Admit the common WTF-8 grammar used by world images and the native command wire.
    /// Malformed byte sequences refuse; surrogate pairs have one canonical four-byte spelling.
    pub fn from_wtf8(bytes: &[u8]) -> Result<Self, &'static str> {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return Ok(Self::from(text));
        }
        let mut units = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let first = bytes[at];
            let (width, mut point, minimum) = match first {
                0x00..=0x7f => (1, u32::from(first), 0),
                0xc2..=0xdf => (2, u32::from(first & 0x1f), 0x80),
                0xe0..=0xef => (3, u32::from(first & 0x0f), 0x800),
                0xf0..=0xf4 => (4, u32::from(first & 0x07), 0x10000),
                _ => return Err("invalid WTF-8 lead byte"),
            };
            let tail = bytes.get(at + 1..at + width).ok_or("truncated WTF-8 sequence")?;
            for &byte in tail {
                if byte & 0xc0 != 0x80 { return Err("invalid WTF-8 continuation"); }
                point = (point << 6) | u32::from(byte & 0x3f);
            }
            if point < minimum || point > 0x10ffff { return Err("invalid WTF-8 code point"); }
            if point <= 0xffff {
                units.push(point as u16);
            } else {
                let pair = point - 0x10000;
                units.extend_from_slice(&[0xd800 | (pair >> 10) as u16, 0xdc00 | (pair & 0x3ff) as u16]);
            }
            at += width;
        }
        Ok(Self::from_utf16(&units))
    }
}

impl PartialEq<String> for JavaString {
    fn eq(&self, other: &String) -> bool { self.as_bytes() == other.as_bytes() }
}
impl PartialEq<JavaString> for String {
    fn eq(&self, other: &JavaString) -> bool { self.as_bytes() == other.as_bytes() }
}
impl PartialEq<JavaString> for str {
    fn eq(&self, other: &JavaString) -> bool { self.as_bytes() == other.as_bytes() }
}
impl PartialEq<JavaString> for &str {
    fn eq(&self, other: &JavaString) -> bool { self.as_bytes() == other.as_bytes() }
}
impl std::hash::Hash for JavaString {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) { std::hash::Hash::hash(self.as_bytes(), state); }
}
impl std::borrow::Borrow<[u8]> for JavaString {
    fn borrow(&self) -> &[u8] { self.as_bytes() }
}

impl AsRef<[u8]> for JavaString {
    fn as_ref(&self) -> &[u8] { self.as_bytes() }
}

impl Default for JavaString {
    fn default() -> Self { Self::from("") }
}
impl From<&str> for JavaString {
    fn from(text: &str) -> Self { Self(Storage::Scalar(Arc::from(text))) }
}
impl From<&&str> for JavaString {
    fn from(text: &&str) -> Self { Self::from(*text) }
}
impl From<&Rc<str>> for JavaString {
    fn from(text: &Rc<str>) -> Self { Self::from(text.clone()) }
}
impl From<&std::borrow::Cow<'_, str>> for JavaString {
    fn from(text: &std::borrow::Cow<'_, str>) -> Self { Self::from(text.as_ref()) }
}
impl From<&String> for JavaString {
    fn from(text: &String) -> Self { Self::from(text.as_str()) }
}
impl From<&JavaString> for JavaString {
    fn from(text: &JavaString) -> Self { text.clone() }
}
impl From<String> for JavaString {
    fn from(text: String) -> Self { Self(Storage::Scalar(text.into())) }
}
impl From<Arc<str>> for JavaString {
    fn from(text: Arc<str>) -> Self { Self(Storage::Scalar(text)) }
}
impl From<&Arc<str>> for JavaString {
    fn from(text: &Arc<str>) -> Self { Self::from(text.clone()) }
}
impl From<Rc<str>> for JavaString {
    fn from(text: Rc<str>) -> Self { Self::from(text.as_ref()) }
}
impl PartialEq<str> for JavaString {
    fn eq(&self, text: &str) -> bool { self.as_bytes() == text.as_bytes() }
}
impl PartialEq<&str> for JavaString {
    fn eq(&self, text: &&str) -> bool { self == *text }
}
impl PartialOrd for JavaString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
}
impl Ord for JavaString {
    /// Code-point order, the image codec's canonical object-key order. Java String ordering is
    /// explicitly `a.utf16().cmp(b.utf16())` where that semantic is required.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.as_bytes().cmp(other.as_bytes()) }
}

/// Borrowed text read by Java algorithms. Accepting scalar Rust text and retained Java text through
/// this view avoids allocating a second UTF-8 owner merely to build a command's UTF-16 reader.
pub trait JavaText {
    fn utf16(&self) -> Utf16<'_>;
    fn as_wtf8(&self) -> &[u8];
    fn as_scalar_str(&self) -> Option<&str>;
    fn to_java_string(&self) -> JavaString;
}
impl JavaText for JavaString {
    fn as_scalar_str(&self) -> Option<&str> { self.as_str() }
    fn to_java_string(&self) -> JavaString { self.clone() }
    fn utf16(&self) -> Utf16<'_> { JavaString::utf16(self) }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl JavaText for str {
    fn as_scalar_str(&self) -> Option<&str> { Some(self) }
    fn to_java_string(&self) -> JavaString { JavaString::from(self) }
    fn utf16(&self) -> Utf16<'_> { Utf16 { bytes: self.as_bytes(), at: 0, low: None } }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl JavaText for String {
    fn as_scalar_str(&self) -> Option<&str> { Some(self.as_str()) }
    fn to_java_string(&self) -> JavaString { JavaString::from(self.as_str()) }
    fn utf16(&self) -> Utf16<'_> { JavaText::utf16(self.as_str()) }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl JavaText for Arc<str> {
    fn as_scalar_str(&self) -> Option<&str> { Some(self.as_ref()) }
    fn to_java_string(&self) -> JavaString { JavaString::from(self.clone()) }
    fn utf16(&self) -> Utf16<'_> { JavaText::utf16(self.as_ref()) }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl JavaText for Rc<str> {
    fn as_scalar_str(&self) -> Option<&str> { Some(self.as_ref()) }
    fn to_java_string(&self) -> JavaString { JavaString::from(self.as_ref()) }
    fn utf16(&self) -> Utf16<'_> { JavaText::utf16(self.as_ref()) }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl JavaText for std::borrow::Cow<'_, str> {
    fn as_scalar_str(&self) -> Option<&str> { Some(self.as_ref()) }
    fn to_java_string(&self) -> JavaString { JavaString::from(self.as_ref()) }
    fn utf16(&self) -> Utf16<'_> { JavaText::utf16(self.as_ref()) }
    fn as_wtf8(&self) -> &[u8] { self.as_bytes() }
}
impl<T: JavaText + ?Sized> JavaText for &T {
    fn as_scalar_str(&self) -> Option<&str> { T::as_scalar_str(self) }
    fn to_java_string(&self) -> JavaString { T::to_java_string(self) }
    fn utf16(&self) -> Utf16<'_> { T::utf16(self) }
    fn as_wtf8(&self) -> &[u8] { T::as_wtf8(self) }
}
impl<T: JavaText + ?Sized> JavaText for std::cell::Ref<'_, T> {
    fn as_scalar_str(&self) -> Option<&str> { T::as_scalar_str(self) }
    fn to_java_string(&self) -> JavaString { T::to_java_string(self) }
    fn utf16(&self) -> Utf16<'_> { T::utf16(self) }
    fn as_wtf8(&self) -> &[u8] { T::as_wtf8(self) }
}

/// A text producer's mutable buffer. Code units stay literal until one canonical shared value is finished.
#[derive(Default)]
pub struct JavaStringBuilder {
    units: Vec<u16>,
}
impl JavaStringBuilder {
    pub fn new() -> Self { Self::default() }
    pub fn with_capacity(capacity: usize) -> Self { Self { units: Vec::with_capacity(capacity) } }
    pub fn push(&mut self, point: char) {
        let mut units = [0; 2];
        self.units.extend_from_slice(point.encode_utf16(&mut units));
    }
    pub fn push_unit(&mut self, unit: u16) { self.units.push(unit); }
    pub fn push_str(&mut self, text: &(impl JavaText + ?Sized)) { self.units.extend(text.utf16()); }
    pub fn finish(self) -> JavaString { JavaString::from_utf16(&self.units) }
}
impl std::fmt::Write for JavaStringBuilder {
    fn write_str(&mut self, text: &str) -> std::fmt::Result { self.push_str(text); Ok(()) }
    fn write_char(&mut self, point: char) -> std::fmt::Result { self.push(point); Ok(()) }
}

/// Allocation-free UTF-16 view over an admitted canonical spelling.
pub struct Utf16<'a> {
    bytes: &'a [u8],
    at: usize,
    low: Option<u16>,
}
impl<'a> Utf16<'a> {
    /// A code-point-aligned slice of already admitted canonical Java text. Internal parsers
    /// split only at ASCII syntax boundaries; validation remains at their input owner.
    pub(crate) fn from_canonical_bytes(bytes: &'a [u8]) -> Self { Self { bytes, at: 0, low: None } }
}
impl Iterator for Utf16<'_> {
    type Item = u16;
    fn next(&mut self) -> Option<u16> {
        if let Some(low) = self.low.take() { return Some(low); }
        let &first = self.bytes.get(self.at)?;
        let (width, mut point) = match first {
            0x00..=0x7f => (1, u32::from(first)),
            0xc2..=0xdf => (2, u32::from(first & 0x1f)),
            0xe0..=0xef => (3, u32::from(first & 0x0f)),
            _ => (4, u32::from(first & 0x07)),
        };
        for &byte in &self.bytes[self.at + 1..self.at + width] {
            point = (point << 6) | u32::from(byte & 0x3f);
        }
        self.at += width;
        if point <= 0xffff { return Some(point as u16); }
        let pair = point - 0x10000;
        self.low = Some(0xdc00 | (pair & 0x3ff) as u16);
        Some(0xd800 | (pair >> 10) as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::JavaString;

    #[test]
    fn a_static_spelling_is_the_same_text_as_an_owned_one() {
        use std::hash::{BuildHasher, BuildHasherDefault};
        let hash = |text: &JavaString| BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(text);
        let (fixed, owned) = (JavaString::from_static("tickCount"), JavaString::from(String::from("tickCount")));
        assert_eq!(fixed, owned);
        assert_eq!(hash(&fixed), hash(&owned));
        assert_eq!(fixed.cmp(&owned), std::cmp::Ordering::Equal);
        assert_eq!((fixed.as_static(), owned.as_static()), (Some("tickCount"), None));
        assert_eq!(fixed.as_str(), Some("tickCount"));
        assert_ne!(fixed, JavaString::from_static("tickCounts"));
        assert_ne!(JavaString::from_static(""), JavaString::from_utf16(&[0xd800]));
    }

    #[test]
    fn preserves_utf16_and_canonical_wtf8_across_all_unit_values() {
        for unit in 0..=u16::MAX {
            let units = [b'a' as u16, unit, b'z' as u16];
            let text = JavaString::from_utf16(&units);
            assert_eq!(text.utf16().collect::<Vec<_>>(), units);
            assert_eq!(JavaString::from_wtf8(text.as_bytes()).unwrap(), text);
        }
    }

    #[test]
    fn pairs_and_real_replacement_characters_never_alias_lone_surrogates() {
        let units = [0xd800, 0xd83d, 0xde00, 0xdc00, 0, 0xfffd, 0xfeff];
        let text = JavaString::from_utf16(&units);
        assert_eq!(text.utf16().collect::<Vec<_>>(), units);
        assert_eq!(JavaString::from_wtf8(text.as_bytes()).unwrap(), text);
        assert_ne!(JavaString::from_utf16(&[0xd800]), JavaString::from("\u{fffd}"));
        assert_eq!(JavaString::from_utf16(&[0xd83d, 0xde00]), JavaString::from("😀"));
        assert_eq!(JavaString::from_wtf8(&[0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80]).unwrap(), JavaString::from("😀"));
    }

    #[test]
    fn malformed_text_refuses_instead_of_replacing_data() {
        for bytes in [&[0xff][..], &[0xc0, 0x80], &[0xe0, 0x80, 0x80], &[0xed, 0xa0], &[0xf4, 0x90, 0x80, 0x80]] {
            assert!(JavaString::from_wtf8(bytes).is_err());
        }
    }
}
