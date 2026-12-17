//! `Double.parseDouble` (`FloatingDecimal.readJavaFormatString`): the Java floating-point lexical grammar the
//! options converters parse with. It is not Rust's `str::parse::<f64>`: Java trims every char up to U+0020 from both
//! ends (not Unicode whitespace), accepts a `f`/`F`/`d`/`D` type suffix, hexadecimal significands with a binary
//! exponent (`0x1.0p-1`), and spells the specials `NaN` and `Infinity` exactly (Rust also takes `inf`, `nan` in any
//! case). The decimal digits are ASCII only. The result is the correctly rounded double, as Java's is.

use nbt::JavaString;

/// `Double.parseDouble(text)`; `None` where Java throws `NumberFormatException` (callers keep their own fallback).
pub fn java_parse_double(text: &JavaString) -> Option<f64> {
    let units: Vec<u16> = text.utf16().collect();
    // `String.trim`: every leading and trailing char <= U+0020.
    let start = units.iter().position(|&u| u > 0x20)?;
    let end = units.iter().rposition(|&u| u > 0x20)? + 1;
    let mut ascii = Vec::with_capacity(end - start);
    for &unit in &units[start..end] {
        // Every accepted spelling is ASCII; any other char is a NumberFormatException.
        ascii.push(u8::try_from(unit).ok().filter(u8::is_ascii)?);
    }
    parse_ascii(&ascii)
}

fn parse_ascii(text: &[u8]) -> Option<f64> {
    let (negative, body) = match text.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, text),
    };
    let magnitude = match body {
        b"NaN" => f64::NAN,
        b"Infinity" => f64::INFINITY,
        [b'0', b'x' | b'X', rest @ ..] => parse_hex(rest)?,
        _ => parse_decimal(body)?,
    };
    Some(if negative { -magnitude } else { magnitude })
}

/// Strip one trailing type suffix (`f`, `F`, `d`, `D`); the value is parsed as a double either way.
fn without_suffix(text: &[u8]) -> &[u8] {
    match text.split_last() {
        Some((b'f' | b'F' | b'd' | b'D', rest)) => rest,
        _ => text,
    }
}

/// `digits [. digits] [(e|E) [sign] digits] [suffix]` with at least one significand digit.
fn parse_decimal(text: &[u8]) -> Option<f64> {
    let text = without_suffix(text);
    let mut i = 0;
    let digits = |i: &mut usize| {
        let from = *i;
        while text.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - from
    };
    let mut significand = digits(&mut i);
    if text.get(i) == Some(&b'.') {
        i += 1;
        significand += digits(&mut i);
    }
    if significand == 0 {
        return None;
    }
    if matches!(text.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(text.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return None;
        }
    }
    if i != text.len() {
        return None;
    }
    // The text is now exactly the decimal grammar Rust reads, which also rounds correctly.
    std::str::from_utf8(text).ok()?.parse::<f64>().ok()
}

/// After `0x`: `hex [. hex] (p|P) [sign] digits [suffix]`, at least one hex digit, the binary exponent required.
fn parse_hex(text: &[u8]) -> Option<f64> {
    let text = without_suffix(text);
    let p = text.iter().position(|&b| b == b'p' || b == b'P')?;
    let (significand, exponent) = (&text[..p], &text[p + 1..]);
    let (integer, fraction) = match significand.iter().position(|&b| b == b'.') {
        Some(dot) => (&significand[..dot], &significand[dot + 1..]),
        None => (significand, &significand[..0]),
    };
    if integer.len() + fraction.len() == 0 {
        return None;
    }
    let (exponent_negative, exponent_digits) = match exponent.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, exponent),
    };
    if exponent_digits.is_empty() || !exponent_digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // A binary exponent past any representable scale saturates (the value is then zero or infinite either way).
    let mut binary: i64 = 0;
    for &digit in exponent_digits {
        binary = (binary * 10 + i64::from(digit - b'0')).min(1 << 40);
    }
    if exponent_negative {
        binary = -binary;
    }
    // Up to 60 significant bits exactly; any later nonzero digit is a sticky bit for the rounding.
    let mut mantissa: u64 = 0;
    let mut scale: i64 = 0;
    let mut sticky = false;
    for (index, &b) in integer.iter().chain(fraction).enumerate() {
        let digit = u64::from(char::from(b).to_digit(16)?);
        let fractional = index >= integer.len();
        if mantissa >> 56 == 0 {
            mantissa = mantissa * 16 + digit;
            if fractional {
                scale -= 4;
            }
        } else {
            sticky |= digit != 0;
            if !fractional {
                scale += 4;
            }
        }
    }
    Some(compose(mantissa, binary + scale, sticky))
}

/// `mantissa · 2^exponent` (plus a sticky fraction below the mantissa's last bit) rounded half-to-even to a double.
fn compose(mantissa: u64, exponent: i64, sticky: bool) -> f64 {
    if mantissa == 0 {
        return 0.0;
    }
    let leading = i64::from(mantissa.leading_zeros());
    let normalized = mantissa << leading;
    // The value is 1.xxx · 2^top.
    let top = exponent + 63 - leading;
    if top > 1023 {
        return f64::INFINITY;
    }
    // Bits to drop from the normalized 64: 11 for a normal double, more below the normal range.
    let drop = if top >= -1022 { 11 } else { 11 + (-1022 - top) };
    let (mut kept, remainder, half) = match drop {
        d if d > 64 => (0, 0, 1),
        64 => (0, normalized, 1u64 << 63),
        d => (normalized >> d, normalized & ((1u64 << d) - 1), 1u64 << (d - 1)),
    };
    if remainder > half || (remainder == half && (sticky || kept & 1 == 1)) {
        kept += 1;
    }
    let bits = if top >= -1022 {
        // `kept` carries the implicit bit at 52; adding it to the field (top + 1022) gives top + 1023, and a
        // rounding carry into bit 53 moves the exponent up once more.
        (((top + 1022) as u64) << 52) + kept
    } else {
        // A subnormal's field is the kept bits; rounding up into bit 52 is the least normal, as the layout says.
        kept
    };
    if bits >= 0x7ff0_0000_0000_0000 {
        return f64::INFINITY;
    }
    f64::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<f64> {
        java_parse_double(&JavaString::from(text))
    }

    #[test]
    fn java_double_grammar_and_rounding() {
        // WC-004: hex floats, type suffixes and Java's trim.
        assert_eq!(parse("0x1.0p-1"), Some(0.5));
        assert_eq!(parse("0x1.0p-2"), Some(0.25));
        assert_eq!(parse("-0X.8P1d"), Some(-1.0));
        assert_eq!(parse("0x1p1023"), Some(2f64.powi(1023)));
        assert_eq!(parse("0x1p1024"), Some(f64::INFINITY));
        assert_eq!(parse("0x1p-1074"), Some(f64::from_bits(1)));
        assert_eq!(parse("0x1p-1075"), Some(0.0), "half the least subnormal rounds to even (zero)");
        assert_eq!(parse("0x1.8p-1074"), Some(f64::from_bits(2)), "1.5 least subnormals round to even (two)");
        assert_eq!(parse("0x1.00000000000008p0"), Some(1.0), "a tie at 53 bits rounds to even");
        assert_eq!(parse("0x1.000000000000081p0"), Some(1.0 + f64::EPSILON), "a sticky bit breaks the tie up");
        assert_eq!(parse("0x1.fffffffffffff8p0"), Some(2.0), "a carry moves the exponent");
        assert_eq!(parse("0.5f"), Some(0.5));
        assert_eq!(parse("1e3D"), Some(1000.0));
        assert_eq!(parse(" \t5.\n"), Some(5.0));
        assert_eq!(parse(".25"), Some(0.25));
        assert_eq!(parse("+Infinity"), Some(f64::INFINITY));
        assert!(parse("-NaN").is_some_and(f64::is_nan));
        // What Java refuses.
        for refused in ["", "  ", ".", "e5", "1e", "0x1.0", "0xp1", "inf", "nan", "Infinityf", "1.0ff", "1_0", "\u{a0}1", "１"] {
            assert_eq!(parse(refused), None, "{refused:?}");
        }
    }
}
