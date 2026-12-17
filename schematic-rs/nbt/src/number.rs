//! ECMAScript number text for boundary codecs: `String(n)` layout, and the `Number(string)` / `Number.parseInt(s, 10)`
//! conversions the TypeScript oracle applies to authored text (release audit repair 2026-11-09, NN-001/NN-002).
//!
//! The conversions read UTF-16 code units (`JavaText`), so a retained lone surrogate reaches them, and skip exactly
//! ECMAScript's WhiteSpace and LineTerminator set, never Rust's Unicode `White_Space` (which adds U+0085 and lacks
//! U+FEFF). `sim_core::js` re-exports them.

use crate::JavaText;

/// `Number.prototype.toString()` / `String(n)` / template-literal number formatting.
pub fn num_to_string(x: f64) -> String {
    if x == 0.0 {
        return "0".to_string(); // String(-0) is "0"
    }
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".to_string() } else { "-Infinity".to_string() };
    }
    // Integers in the safe range: the common case, formatted without the float machinery.
    if x.fract() == 0.0 && x.abs() < 1e21 {
        if x.abs() <= 9007199254740992.0 {
            return format!("{}", x as i64);
        }
    }
    js_format_finite(x)
}

/// Number::toString (ECMA-262 §6.1.6.1.20) for a finite non-zero `x`: the SHORTEST decimal digits that round-trip
/// (closest to `x` when several are shortest) laid out by the spec's rules. Rust's `{:e}` finds the shortest LENGTH
/// (core's flt2dec shortest mode) but, among several shortest digit strings, need not pick the closest; the exact
/// correctly-rounded `{:.p$e}` at that length is the closest (ties to even, as the spec's last rule), and it
/// round-trips because a round-tripping string of that length exists and is no closer.
fn js_format_finite(x: f64) -> String {
    let shortest = format!("{:e}", x);
    let length = shortest.split_once('e').expect("{:e} has an exponent").0.bytes().filter(|b| b.is_ascii_digit()).count();
    let sci = format!("{:.*e}", length - 1, x);
    let (mantissa, exp) = sci.split_once('e').expect("{:e} has an exponent");
    let exp: i32 = exp.parse().expect("{:e} exponent is an integer");
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let k = digits.len() as i32;
    // The spec's n: the decimal point sits after the n-th digit.
    let n = exp + 1;
    let mut out = String::with_capacity(k as usize + 8);
    if negative {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if n - 1 < 0 { '-' } else { '+' });
        out.push_str(&(n - 1).abs().to_string());
    }
    out
}


/// ECMAScript WhiteSpace or LineTerminator (ECMA-262 §12.2, §12.3) as one UTF-16 code unit: TAB, VT, FF, SP, NBSP,
/// ZWNBSP (U+FEFF), the Unicode `Zs` spaces, LF, CR, LS and PS. Not U+0085 or U+180E.
pub const fn ecma_is_whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0009 | 0x000A | 0x000B | 0x000C | 0x000D | 0x0020 | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F
            | 0x205F | 0x3000 | 0xFEFF
    )
}

/// `Number(text)`: ECMA-262 StringToNumber (§7.1.4.1.1). Surrounding WhiteSpace/LineTerminators are ignored; empty
/// text is 0; a StrNumericLiteral is a NonDecimalIntegerLiteral (`0b`, `0o`, `0x`, unsigned, any length, rounded to
/// nearest) or a StrDecimalLiteral (optional sign, then `Infinity` or decimal digits with an optional fraction and
/// exponent, rounded to nearest); anything else is NaN.
pub fn ecma_string_to_number(text: impl JavaText) -> f64 {
    let units: Vec<u16> = text.utf16().collect();
    let start = units.iter().position(|&unit| !ecma_is_whitespace(unit)).unwrap_or(units.len());
    let end = units.iter().rposition(|&unit| !ecma_is_whitespace(unit)).map_or(start, |last| last + 1);
    let literal = &units[start..end];
    if literal.is_empty() {
        return 0.0;
    }
    // Every StrNumericLiteral code unit is ASCII.
    if literal.iter().any(|&unit| unit >= 0x80) {
        return f64::NAN;
    }
    let ascii: Vec<u8> = literal.iter().map(|&unit| unit as u8).collect();
    if let [b'0', prefix, digits @ ..] = ascii.as_slice() {
        let bits = match prefix {
            b'b' | b'B' => Some(1),
            b'o' | b'O' => Some(3),
            b'x' | b'X' => Some(4),
            _ => None,
        };
        if let Some(bits) = bits {
            return power_of_two_radix_value(digits, bits);
        }
    }
    let (negative, body) = match ascii.as_slice() {
        [b'+', body @ ..] => (false, body),
        [b'-', body @ ..] => (true, body),
        body => (false, body),
    };
    let magnitude = if body == b"Infinity" {
        f64::INFINITY
    } else if is_unsigned_decimal(body) {
        // Validated ASCII in the shared grammar: Rust's parser rounds it to nearest, as V8 does.
        std::str::from_utf8(body).ok().and_then(|text| text.parse::<f64>().ok()).unwrap_or(f64::NAN)
    } else {
        return f64::NAN;
    };
    if negative { -magnitude } else { magnitude }
}

/// `Number.parseInt(text, 10)` (ECMA-262 §19.2.5): leading WhiteSpace/LineTerminators skipped, an optional sign, then
/// the longest run of decimal digits (the rest, a lone surrogate included, ends it); NaN when no digit leads. The
/// digits' value is rounded to nearest, and `-0` keeps its sign.
pub fn ecma_parse_int10(text: impl JavaText) -> f64 {
    let mut units = text.utf16().skip_while(|&unit| ecma_is_whitespace(unit)).peekable();
    let negative = units.peek() == Some(&u16::from(b'-'));
    if matches!(units.peek(), Some(0x002b | 0x002d)) {
        units.next();
    }
    let digits: String = units.map_while(|unit| char::from_u32(u32::from(unit)).filter(char::is_ascii_digit)).collect();
    if digits.is_empty() {
        return f64::NAN;
    }
    let magnitude = digits.parse::<f64>().unwrap_or(f64::NAN);
    if negative { -magnitude } else { magnitude }
}

/// StrUnsignedDecimalLiteral without `Infinity`: `digits [. digits?] [exp]` or `. digits [exp]`, exp `e|E [+|-] digits`.
fn is_unsigned_decimal(text: &[u8]) -> bool {
    let digits_at = |at: usize| text[at.min(text.len())..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let mut at = 0;
    let whole = digits_at(at);
    at += whole;
    let mut fraction = 0;
    if text.get(at) == Some(&b'.') {
        at += 1;
        fraction = digits_at(at);
        at += fraction;
    }
    if whole + fraction == 0 {
        return false;
    }
    if matches!(text.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(text.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let exponent = digits_at(at);
        if exponent == 0 {
            return false;
        }
        at += exponent;
    }
    at == text.len()
}

/// The value of base-2^`bits` digits, rounded to the nearest double (ties to even); NaN when there are none or one is
/// not a digit of the base. The first 124 significant bits are kept exactly, the rest only as a sticky bit.
fn power_of_two_radix_value(digits: &[u8], bits: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let (mut mantissa, mut dropped_bits, mut sticky) = (0u128, 0i32, false);
    for &digit in digits {
        let value = match digit {
            b'0'..=b'9' => u32::from(digit - b'0'),
            b'a'..=b'f' => u32::from(digit - b'a') + 10,
            b'A'..=b'F' => u32::from(digit - b'A') + 10,
            _ => return f64::NAN,
        };
        if value >= 1 << bits {
            return f64::NAN;
        }
        if mantissa >> 124 == 0 {
            mantissa = (mantissa << bits) | u128::from(value);
        } else {
            dropped_bits += bits as i32;
            sticky |= value != 0;
        }
    }
    if mantissa == 0 {
        return 0.0;
    }
    let width = 128 - mantissa.leading_zeros();
    if width <= 53 {
        return mantissa as f64;
    }
    let shift = width - 53;
    let mut top = (mantissa >> shift) as u64;
    let rest = mantissa & ((1u128 << shift) - 1);
    let half = 1u128 << (shift - 1);
    if rest > half || (rest == half && (sticky || top & 1 == 1)) {
        top += 1;
    }
    let exponent = shift as i32 + dropped_bits;
    // `top` has at most 54 bits and the power of two is exact: one rounding happened above; overflow is Infinity.
    if exponent > 1023 { f64::INFINITY } else { top as f64 * f64::from_bits(((exponent + 1023) as u64) << 52) }
}

#[cfg(test)]
mod ecma_text_tests {
    use super::{ecma_is_whitespace, ecma_parse_int10, ecma_string_to_number};
    use crate::JavaString;

    /// `Number(text)` as ECMA-262 StringToNumber (and V8) gives it.
    #[test]
    fn string_to_number_grammar() {
        let table: &[(&str, f64)] = &[
            ("", 0.0), (" \n\t", 0.0), ("1", 1.0), ("+1", 1.0), ("-1", -1.0), ("1.", 1.0), (".5", 0.5), ("1.5e3", 1500.0),
            ("1E-2", 0.01), ("\u{feff}1", 1.0), ("1\u{2028}", 1.0), ("\u{3000}2\u{a0}", 2.0), ("Infinity", f64::INFINITY),
            ("-Infinity", f64::NEG_INFINITY), ("0b101", 5.0), ("0B1", 1.0), ("0o17", 15.0), ("0O7", 7.0), ("0x1f", 31.0),
            ("0XFF", 255.0), ("00012", 12.0), ("1e400", f64::INFINITY), ("0x20000000000001", 9007199254740992.0),
            ("0x20000000000003", 9007199254740996.0), ("0x1fffffffffffff", 9007199254740991.0),
        ];
        for &(text, expected) in table {
            assert_eq!(ecma_string_to_number(text), expected, "Number({text:?})");
        }
        assert_eq!(ecma_string_to_number("-0").to_bits(), (-0.0f64).to_bits());
        let nan = [
            ".", "+", "-", "e1", "1e", "1e+", "0x", "0b2", "0o8", "-0x1", "+0b1", "1_000", "infinity", "inf", "NaN", "1 2",
            "\u{85}1", "\u{180e}1", "1a", "0x1g", "１",
        ];
        for text in nan {
            assert!(ecma_string_to_number(text).is_nan(), "Number({text:?}) is NaN");
        }
        assert!(ecma_string_to_number(JavaString::from_utf16(&[0x31, 0xd800])).is_nan());
        // A long hexadecimal literal rounds once, to nearest even, using every dropped digit.
        let long = format!("0x1{}", "0".repeat(300));
        assert_eq!(ecma_string_to_number(long.as_str()), f64::INFINITY);
        // Exact halfway cases 201 bits below the 53-bit mantissa: even stays, odd rounds up, and a set bit past the
        // 124 kept bits (sticky) makes the even case round up too.
        let tie = |tail: &str| ecma_string_to_number(format!("0x20000000000001000000000000000000000000000000000000000000000000{tail}").as_str()).to_bits();
        assert_eq!(tie("00"), 5746593124524752896);
        assert_eq!(tie("01"), 5746593124524752897);
        let odd = ecma_string_to_number("0x2000000000000300000000000000000000000000000000000000000000000000").to_bits();
        assert_eq!(odd, 5746593124524752898);
    }

    /// `Number.parseInt(text, 10)`.
    #[test]
    fn parse_int10_grammar() {
        assert_eq!(ecma_parse_int10("12px"), 12.0);
        assert_eq!(ecma_parse_int10("  -12"), -12.0);
        assert_eq!(ecma_parse_int10("+7"), 7.0);
        assert_eq!(ecma_parse_int10("\u{feff}1"), 1.0);
        assert_eq!(ecma_parse_int10("1.9"), 1.0);
        assert_eq!(ecma_parse_int10("0x10"), 0.0);
        assert_eq!(ecma_parse_int10("-0").to_bits(), (-0.0f64).to_bits());
        assert_eq!(ecma_parse_int10("123456789012345678901234567890"), 1.2345678901234568e29);
        assert_eq!(ecma_parse_int10(JavaString::from_utf16(&[0x31, 0xd800])), 1.0);
        for text in ["", "-", "x1", "\u{85}1", "\u{180e}1", " ", "１"] {
            assert!(ecma_parse_int10(text).is_nan(), "parseInt({text:?})");
        }
        assert!(ecma_parse_int10(JavaString::from_utf16(&[0xd800, 0x31])).is_nan());
    }

    #[test]
    fn whitespace_is_ecmascripts_set() {
        for unit in [0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20, 0xa0, 0x1680, 0x2000, 0x200a, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff] {
            assert!(ecma_is_whitespace(unit), "{unit:#x}");
        }
        for unit in [0x85, 0x180e, 0x200b, 0x1c, 0x1f, 0xd800, 0x30] {
            assert!(!ecma_is_whitespace(unit), "{unit:#x}");
        }
    }
}
