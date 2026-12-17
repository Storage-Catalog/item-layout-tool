//! Java's "modified UTF-8" (`DataInput.readUTF`), the binary NBT string encoding. It differs from UTF-8 in two
//! places: U+0000 is the two bytes `C0 80`, and a character past U+FFFF is its UTF-16 surrogate pair, each half
//! three bytes. Everything else is byte-identical, so the common case — a string of BMP characters with no NUL —
//! is decoded and encoded by the standard UTF-8 routines with one validation pass.

use crate::{JavaString, JavaText};

/// Decode Java's UTF-16-unit encoding without changing isolated surrogates.
pub fn decode(bytes: &[u8]) -> Result<JavaString, &'static str> {
    // `C0 80` and the surrogate halves (`ED A0..BF ..`) are not valid UTF-8, so a successful check means no
    // MUTF-8-only form occurs and the bytes ARE the string.
    if !bytes.iter().any(|byte| *byte >= 0xf0) {
        if let Ok(text) = std::str::from_utf8(bytes) { return Ok(JavaString::from(text)); }
    }
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let a = bytes[i] as u32;
        if a < 0x80 {
            units.push(a as u16);
            i += 1;
        } else if a & 0xE0 == 0xC0 {
            let b = *bytes.get(i + 1).ok_or("truncated 2-byte sequence")? as u32;
            if b & 0xC0 != 0x80 {
                return Err("malformed 2-byte sequence");
            }
            units.push((((a & 0x1F) << 6) | (b & 0x3F)) as u16);
            i += 2;
        } else if a & 0xF0 == 0xE0 {
            let b = *bytes.get(i + 1).ok_or("truncated 3-byte sequence")? as u32;
            let c = *bytes.get(i + 2).ok_or("truncated 3-byte sequence")? as u32;
            if b & 0xC0 != 0x80 || c & 0xC0 != 0x80 {
                return Err("malformed 3-byte sequence");
            }
            units.push((((a & 0x0F) << 12) | ((b & 0x3F) << 6) | (c & 0x3F)) as u16);
            i += 3;
        } else {
            return Err("invalid modified UTF-8 lead byte");
        }
    }
    Ok(JavaString::from_utf16(&units))
}

/// The encoded byte length, counted in the same UTF-16 units as DataOutput.writeUTF.
pub fn encoded_len(text: &(impl JavaText + ?Sized)) -> usize {
    text.utf16().map(|unit| if unit != 0 && unit < 0x80 {1} else if unit < 0x800 {2} else {3}).sum()
}

/// Append modified UTF-8 from the canonical Java text domain.
pub fn encode_into(text: &(impl JavaText + ?Sized), out: &mut Vec<u8>) {
    for unit in text.utf16() {
        let unit = u32::from(unit);
        if unit != 0 && unit < 0x80 {
            out.push(unit as u8);
        } else if unit < 0x800 {
            out.push((0xc0 | (unit >> 6)) as u8);
            out.push((0x80 | (unit & 0x3f)) as u8);
        } else {
            out.push((0xe0 | (unit >> 12)) as u8);
            out.push((0x80 | ((unit >> 6) & 0x3f)) as u8);
            out.push((0x80 | (unit & 0x3f)) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        encode_into(s, &mut out);
        assert_eq!(out.len(), encoded_len(s));
        assert_eq!(decode(&out).unwrap(), s);
        out
    }

    #[test]
    fn ascii_and_bmp_are_utf8() {
        assert_eq!(round("minecraft:chest"), b"minecraft:chest");
        assert_eq!(round("é→"), "é→".as_bytes());
    }

    #[test]
    fn nul_is_two_bytes() {
        assert_eq!(round("a\0b"), vec![b'a', 0xC0, 0x80, b'b']);
    }

    #[test]
    fn supplementary_is_a_surrogate_pair() {
        // U+1F600: D83D DE00 → ED A0 BD ED B8 80
        assert_eq!(round("😀"), vec![0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]);
    }

    #[test]
    fn lone_surrogate_is_retained() {
        let text = decode(&[0xed, 0xa0, 0xbd]).unwrap();
        assert_eq!(text.utf16().collect::<Vec<_>>(), [0xd83d]);
        let mut bytes = Vec::new();
        encode_into(&text, &mut bytes);
        assert_eq!(bytes, [0xed, 0xa0, 0xbd]);
    }

    #[test]
    fn malformed_is_refused() {
        assert!(decode(&[0xC3]).is_err());
        assert!(decode(&[0xFF]).is_err());
    }
}
