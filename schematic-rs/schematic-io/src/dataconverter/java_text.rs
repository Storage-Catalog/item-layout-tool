//! The Java text contracts DataConverter's converters rely on: `Float.toString` / `Double.toString` (JDK 19+, the
//! shortest-decimal algorithm), `Integer.parseInt` / Commons `NumberUtils.toInt`, and `Character.digit` over UTF-16
//! code units (Unicode 16's BMP decimal digits). These are not the ECMAScript contracts of `nbt::number`: Java prints
//! `1.0` and `1.0E10` where ECMAScript prints `1` and `10000000000`, and Java's integer parser reads any script's
//! decimal digits.

use nbt::JavaString;

/// Unicode 16's BMP decimal digit zeros (`Character.getType == DECIMAL_DIGIT_NUMBER`, each starting a run of ten).
const DIGIT_ZEROS: [u16; 37] = [
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6,
    0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90, 0x1b50,
    0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
];

/// `Character.digit(char, radix)`: a decimal digit of any script, or a Latin or fullwidth Latin letter. A Java
/// `char` is one UTF-16 unit, so a supplementary digit (a surrogate pair) is never a digit.
pub fn java_digit(unit: u16, radix: u32) -> Option<u32> {
    let value = DIGIT_ZEROS
        .iter()
        .find(|&&zero| unit >= zero && unit < zero + 10)
        .map(|&zero| u32::from(unit - zero))
        .or(match unit {
            0x41..=0x5a => Some(u32::from(unit - 0x41) + 10),
            0x61..=0x7a => Some(u32::from(unit - 0x61) + 10),
            0xff21..=0xff3a => Some(u32::from(unit - 0xff21) + 10),
            0xff41..=0xff5a => Some(u32::from(unit - 0xff41) + 10),
            _ => None,
        })?;
    (value < radix).then_some(value)
}

/// `Integer.parseInt(text)`: an optional `+`/`-`, then at least one radix-10 digit (`Character.digit`), within
/// `int` range. `None` where Java throws `NumberFormatException`; callers keep their own fallback, as
/// `NumberUtils.toInt(text, default)` does.
pub fn java_parse_int(text: &JavaString) -> Option<i32> {
    let units: Vec<u16> = text.utf16().collect();
    let (&first, _) = units.split_first()?;
    let signed = first == u16::from(b'-') || first == u16::from(b'+');
    let digits = &units[usize::from(signed)..];
    if digits.is_empty() {
        return None;
    }
    let mut magnitude: i64 = 0;
    for &unit in digits {
        magnitude = magnitude
            .checked_mul(10)?
            .checked_add(i64::from(java_digit(unit, 10)?))?;
        if magnitude > 1 << 31 {
            return None;
        }
    }
    let value = if first == u16::from(b'-') {
        -magnitude
    } else {
        magnitude
    };
    i32::try_from(value).ok()
}

/// `String.toLowerCase(Locale.ROOT)`: every code point lowercases as Unicode says (scalar text through Rust's
/// context-aware `str::to_lowercase`); an isolated surrogate unit is kept.
pub fn java_to_lower_case_root(text: &JavaString) -> JavaString {
    if let Some(text) = text.as_str() {
        return text.to_lowercase().into();
    }
    let mut out = nbt::JavaStringBuilder::new();
    for point in char::decode_utf16(text.utf16()) {
        match point {
            Ok(point) => point.to_lowercase().for_each(|lower| out.push(lower)),
            Err(unit) => out.push_unit(unit.unpaired_surrogate()),
        }
    }
    out.finish()
}

/// `Double.toString(double)`.
pub fn java_double_to_string(value: f64) -> String {
    let magnitude = value.abs();
    java_decimal(
        value,
        magnitude.is_nan(),
        magnitude.is_infinite(),
        magnitude == 0.0,
        || format!("{magnitude:e}"),
        || format!("{magnitude:.1e}"),
        |text| text.parse::<f64>().ok() == Some(magnitude),
    )
}

/// `Float.toString(float)`.
pub fn java_float_to_string(value: f32) -> String {
    let magnitude = value.abs();
    java_decimal(
        f64::from(value),
        magnitude.is_nan(),
        magnitude.is_infinite(),
        magnitude == 0.0,
        || format!("{magnitude:e}"),
        || format!("{magnitude:.1e}"),
        |text| text.parse::<f32>().ok() == Some(magnitude),
    )
}

/// The shared layout of `Float.toString`/`Double.toString`. The digits are the shortest decimal that rounds to the
/// value (Rust's shortest `{:e}` form); where that has one digit, Java chooses the closest decimal of length one or
/// two that still rounds to the value (`4.9E-324`, not `5.0E-324`). A magnitude in [10^-3, 10^7) prints as plain
/// decimal with at least one fraction digit; any other as `d.dddE±n` with at least one fraction digit.
fn java_decimal(
    value: f64,
    nan: bool,
    infinite: bool,
    zero: bool,
    shortest: impl FnOnce() -> String,
    two_digits: impl FnOnce() -> String,
    rounds_to_value: impl FnOnce(&str) -> bool,
) -> String {
    let negative = value.is_sign_negative();
    if nan {
        return "NaN".to_owned();
    }
    if infinite {
        return if negative { "-Infinity" } else { "Infinity" }.to_owned();
    }
    if zero {
        return if negative { "-0.0" } else { "0.0" }.to_owned();
    }
    let mut scientific = shortest();
    if scientific.split('e').next().is_some_and(|mantissa| mantissa.len() == 1) {
        let candidate = two_digits();
        if rounds_to_value(&candidate) {
            scientific = candidate;
        }
    }
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("Rust's {:e} form always has an exponent");
    let exponent: i32 = exponent.parse().expect("Rust's {:e} exponent is an integer");
    let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let mut out = String::with_capacity(digits.len() + 8);
    if negative {
        out.push('-');
    }
    if (-3..7).contains(&exponent) {
        if exponent >= 0 {
            let integer_len = exponent as usize + 1;
            if digits.len() <= integer_len {
                out.push_str(&digits);
                out.extend(std::iter::repeat_n('0', integer_len - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..integer_len]);
                out.push('.');
                out.push_str(&digits[integer_len..]);
            }
        } else {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        out.push('.');
        out.push_str(if digits.len() > 1 { &digits[1..] } else { "0" });
        out.push('E');
        out.push_str(&exponent.to_string());
    }
    out
}

/// `new URI(text).getScheme()`: the scheme of a string `java.net.URI`'s parser accepts (RFC 2396 with RFC 2732's
/// IPv6 literals and the JDK's deviations: an empty authority before a path, query or fragment; any non-ASCII
/// `char` that is neither a space nor a control as an "other" character), or `None` when the parser throws
/// `URISyntaxException` or the URI has no scheme. Works on UTF-16 units, as Java does.
pub fn java_uri_scheme(text: impl nbt::JavaText) -> Option<String> {
    let input: Vec<u16> = text.utf16().collect();
    JavaUri { s: &input }.parse()
}

/// The parser state: the input's `char`s.
struct JavaUri<'a> {
    s: &'a [u16],
}

fn ascii(c: u16, set: &str) -> bool {
    c < 128 && set.as_bytes().contains(&(c as u8))
}
fn is_alpha(c: u16) -> bool {
    c < 128 && (c as u8).is_ascii_alphabetic()
}
fn is_digit(c: u16) -> bool {
    c < 128 && (c as u8).is_ascii_digit()
}
fn is_hex(c: u16) -> bool {
    c < 128 && (c as u8).is_ascii_hexdigit()
}
fn is_alphanum(c: u16) -> bool {
    is_alpha(c) || is_digit(c)
}
/// RFC 2396 `unreserved`: alphanum and `mark`.
fn is_unreserved(c: u16) -> bool {
    is_alphanum(c) || ascii(c, "-_.!~*'()")
}
/// `uric`'s literal characters: `reserved` (with RFC 2732's brackets) and `unreserved`.
fn is_uric(c: u16) -> bool {
    is_unreserved(c) || ascii(c, ";/?:@&=+$,[]")
}
/// `path`'s literal characters: `pchar` and `;/`.
fn is_path(c: u16) -> bool {
    is_unreserved(c) || ascii(c, ":@&=+$,;/")
}
fn is_userinfo(c: u16) -> bool {
    is_unreserved(c) || ascii(c, ";:&=+$,")
}
fn is_reg_name(c: u16) -> bool {
    is_unreserved(c) || ascii(c, "$,;:@&=+")
}
fn is_server(c: u16) -> bool {
    is_userinfo(c) || ascii(c, "-.:@[]")
}
fn is_scheme(c: u16) -> bool {
    is_alphanum(c) || ascii(c, "+-.")
}
fn is_scope_id(c: u16) -> bool {
    is_alphanum(c) || ascii(c, "_.")
}
/// `Character.isSpaceChar` over one `char` (Unicode categories Zs, Zl, Zp).
fn is_space_char(c: u16) -> bool {
    matches!(c, 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000)
}

impl JavaUri<'_> {
    fn n(&self) -> usize {
        self.s.len()
    }
    fn at(&self, p: usize, end: usize, c: u8) -> bool {
        p < end && self.s[p] == u16::from(c)
    }
    /// `scanEscape`: past one escape (`%` and two hex digits) or "other" character; `Err` for a `%` without its
    /// hex pair (`Malformed escape pair`); `Ok(p)` unchanged when neither.
    fn escape(&self, p: usize, end: usize) -> Result<usize, ()> {
        let c = self.s[p];
        if c == u16::from(b'%') {
            if p + 3 <= end && is_hex(self.s[p + 1]) && is_hex(self.s[p + 2]) {
                return Ok(p + 3);
            }
            return Err(());
        }
        // `c > 128 && !isSpaceChar(c) && !isISOControl(c)`: the controls run to U+009F.
        if c > 0x9f && !is_space_char(c) {
            return Ok(p + 1);
        }
        Ok(p)
    }
    /// `scan(start, end, mask)`: past every character in the class (and, when `escaped`, every escape).
    fn scan(&self, mut p: usize, end: usize, class: fn(u16) -> bool, escaped: bool) -> Result<usize, ()> {
        while p < end {
            if class(self.s[p]) {
                p += 1;
                continue;
            }
            if escaped {
                let q = self.escape(p, end)?;
                if q > p {
                    p = q;
                    continue;
                }
            }
            break;
        }
        Ok(p)
    }
    /// `checkChars`: the whole range is in the class.
    fn check(&self, p: usize, end: usize, class: fn(u16) -> bool, escaped: bool) -> Result<(), ()> {
        if self.scan(p, end, class, escaped)? < end { Err(()) } else { Ok(()) }
    }
    /// The first index in `p..end` holding one of `stop` (`scan(start, end, "", stop)`), else `end`.
    fn find(&self, p: usize, end: usize, stop: &str) -> usize {
        (p..end).find(|&i| ascii(self.s[i], stop)).unwrap_or(end)
    }

    fn parse(&self) -> Option<String> {
        let n = self.n();
        let colon = (0..n).take_while(|&i| !ascii(self.s[i], "/?#")).find(|&i| self.s[i] == u16::from(b':'));
        let mut scheme = None;
        let mut p = match colon {
            Some(c) => {
                if c == 0 || !is_alpha(self.s[0]) {
                    return None;
                }
                self.check(1, c, is_scheme, false).ok()?;
                scheme = Some(String::from_utf16_lossy(&self.s[..c]));
                let p = c + 1;
                if self.at(p, n, b'/') {
                    self.hierarchical(p)?
                } else {
                    // An opaque part: at least one character before any fragment.
                    let q = self.find(p, n, "#");
                    if q <= p {
                        return None;
                    }
                    self.check(p, q, is_uric, true).ok()?;
                    q
                }
            }
            None => self.hierarchical(0)?,
        };
        if self.at(p, n, b'#') {
            self.check(p + 1, n, is_uric, true).ok()?;
            p = n;
        }
        if p < n {
            return None;
        }
        scheme
    }

    fn hierarchical(&self, mut p: usize) -> Option<usize> {
        let n = self.n();
        if self.at(p, n, b'/') && self.at(p + 1, n, b'/') {
            p += 2;
            let q = self.find(p, n, "/?#");
            if q > p {
                self.authority(p, q)?;
                p = q;
            } else if q >= n {
                // The JDK allows an empty authority only before a path, query or fragment.
                return None;
            }
        }
        let q = self.find(p, n, "?#");
        self.check(p, q, is_path, true).ok()?;
        p = q;
        if self.at(p, n, b'?') {
            p += 1;
            let q = self.find(p, n, "#");
            self.check(p, q, is_uric, true).ok()?;
            p = q;
        }
        Some(p)
    }

    /// `parseAuthority`: a registry-based authority (reg_name characters), or a server one; an authority holding
    /// a bracket can only be a server (`[IPv6]`), which must then parse.
    fn authority(&self, p: usize, end: usize) -> Option<()> {
        // With a closing bracket present the authority holds an IPv6 literal, whose zone may follow a bare `%`.
        let literal = (p + 1..end).any(|i| self.s[i] == u16::from(b']'));
        let server_class: fn(u16) -> bool = if literal { |c| is_server(c) || c == u16::from(b'%') } else { is_server };
        let server_chars = self.scan(p, end, server_class, true).ok()? == end;
        let reg_chars = self.scan(p, end, is_reg_name, true).ok()? == end;
        if reg_chars {
            return Some(());
        }
        if server_chars && self.server(p, end) == Some(end) {
            return Some(());
        }
        None
    }

    /// `parseServer` for the bracketed case: `[userinfo@]host[:port]`.
    fn server(&self, mut p: usize, end: usize) -> Option<usize> {
        let at = self.find(p, end, "@");
        if at < end {
            self.check(p, at, is_userinfo, true).ok()?;
            p = at + 1;
        }
        if self.at(p, end, b'[') {
            p += 1;
            let q = self.find(p, end, "]");
            if q >= end || q == p {
                return None;
            }
            let r = self.find(p, q, "%");
            if r < q {
                self.ipv6(p, r)?;
                if r + 1 == q {
                    return None;
                }
                self.check(r + 1, q, is_scope_id, false).ok()?;
            } else {
                self.ipv6(p, q)?;
            }
            p = q + 1;
        } else {
            // A bracket elsewhere is no hostname or IPv4 character.
            p = self.hostname_or_ipv4(p, end)?;
        }
        if self.at(p, end, b':') {
            p += 1;
            let q = self.scan(p, end, is_digit, false).ok()?;
            if q > p {
                let digits = String::from_utf16_lossy(&self.s[p..q]);
                digits.parse::<i32>().ok()?;
                p = q;
            }
        }
        (p == end).then_some(p)
    }

    /// A host that is not bracketed, in an authority that also holds a bracket: neither a hostname nor an IPv4
    /// address may contain one, so the host ends at the first non-host character.
    fn hostname_or_ipv4(&self, p: usize, end: usize) -> Option<usize> {
        let q = self.scan(p, end, |c| is_alphanum(c) || ascii(c, "-."), false).ok()?;
        (q > p).then_some(q)
    }

    /// `parseIPv6Reference` over `p..end`.
    fn ipv6(&self, start: usize, end: usize) -> Option<()> {
        let mut bytes = 0usize;
        let mut compressed = false;
        let mut p = start;
        match self.hex_seq(p, end, &mut bytes)? {
            Some(q) => {
                p = q;
                if self.at(p, end, b':') && self.at(p + 1, end, b':') {
                    compressed = true;
                    p = self.hex_post(p + 2, end, &mut bytes)?;
                } else if self.at(p, end, b':') {
                    p = self.ipv4(p + 1, end)?;
                    bytes += 4;
                }
            }
            None if self.at(p, end, b':') && self.at(p + 1, end, b':') => {
                compressed = true;
                p = self.hex_post(p + 2, end, &mut bytes)?;
            }
            None => {}
        }
        if p < end || bytes > 16 || (!compressed && bytes < 16) || (compressed && bytes == 16) {
            return None;
        }
        Some(())
    }

    /// `scanHexSeq`: `Some(None)` where no hex group starts (or an IPv4 address does), `None` for a malformed
    /// group (the parser throws).
    fn hex_seq(&self, mut p: usize, end: usize, bytes: &mut usize) -> Option<Option<usize>> {
        let q = self.scan(p, end, is_hex, false).ok()?;
        if q <= p || self.at(q, end, b'.') {
            return Some(None);
        }
        if q > p + 4 {
            return None;
        }
        *bytes += 2;
        p = q;
        while p < end {
            if !self.at(p, end, b':') || self.at(p + 1, end, b':') {
                break;
            }
            p += 1;
            let q = self.scan(p, end, is_hex, false).ok()?;
            if q <= p {
                return None;
            }
            if self.at(q, end, b'.') {
                p -= 1;
                break;
            }
            if q > p + 4 {
                return None;
            }
            *bytes += 2;
            p = q;
        }
        Some(Some(p))
    }

    /// `scanHexPost`: after `::`, more hex groups and an optional trailing IPv4 address.
    fn hex_post(&self, p: usize, end: usize, bytes: &mut usize) -> Option<usize> {
        if p == end {
            return Some(p);
        }
        match self.hex_seq(p, end, bytes)? {
            Some(q) if self.at(q, end, b':') => {
                let r = self.ipv4(q + 1, end)?;
                *bytes += 4;
                Some(r)
            }
            Some(q) => Some(q),
            None => {
                let r = self.ipv4(p, end)?;
                *bytes += 4;
                Some(r)
            }
        }
    }

    /// `takeIPv4Address` in strict mode: four dotted bytes (each at most 255) ending exactly at `end`.
    fn ipv4(&self, start: usize, end: usize) -> Option<usize> {
        let m = self.scan(start, end, |c| is_digit(c) || c == u16::from(b'.'), false).ok()?;
        if m <= start || m != end {
            return None;
        }
        let mut p = start;
        for part in 0..4 {
            if part > 0 {
                if !self.at(p, m, b'.') {
                    return None;
                }
                p += 1;
            }
            let q = self.scan(p, m, is_digit, false).ok()?;
            if q <= p || String::from_utf16_lossy(&self.s[p..q]).parse::<u64>().map_or(true, |v| v > 255) {
                return None;
            }
            p = q;
        }
        (p == m).then_some(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DC-005: a finite corpus of `new URI(..)` outcomes (JDK 21): the parsed scheme, or `None` where the parser
    /// throws or the URI is relative.
    #[test]
    fn java_uri_parse_contract() {
        let scheme = |text: &str| java_uri_scheme(&JavaString::from(text));
        for valid in [
            "https://example.com/a",
            "HTTP://Example.COM:8080/p?q=1#frag",
            "http://user:pw@host/",
            "http://[::1]:80/",
            "http://[fe80::1%eth0]/",
            "http://[2001:db8::7]/",
            "http://[::ffff:192.0.2.1]/",
            "http://h/%41%42",
            "http://h/caf\u{e9}",
            "http:opaque-part",
            "http:///path",
            "http://a_b.c/",
            "https://ex.com/!$&'()*+,;=:@~",
        ] {
            let expected = if valid.to_ascii_lowercase().starts_with("https") { "https" } else { "http" };
            assert_eq!(scheme(valid).map(|s| s.to_ascii_lowercase()).as_deref(), Some(expected), "{valid}");
        }
        for invalid in [
            "https://example.com/a b",
            "http://h/%zz",
            "http://h/%4",
            "http://",
            "http:",
            "http:#frag",
            "1http://h/",
            "ht tp://h/",
            "http://h/a<b",
            "http://h/a\"b",
            "http://h/a{b}",
            "http://[::1/",
            "http://[1:2:3]/",
            "http://[::1]x/",
            "http://h/\u{a0}",
            "http://[::1]:99999999999/",
        ] {
            assert_eq!(scheme(invalid), None, "{invalid}");
        }
        assert_eq!(scheme("/relative/path"), None, "a relative URI has no scheme");
        assert_eq!(scheme("mailto:a@b.c").as_deref(), Some("mailto"));
    }

    #[test]
    fn double_to_string_follows_java_layout() {
        for (value, java) in [
            (1.0, "1.0"),
            (-1.0, "-1.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (100.0, "100.0"),
            (0.5, "0.5"),
            (0.001, "0.001"),
            (0.0001, "1.0E-4"),
            (1234567.0, "1234567.0"),
            (1.0e7, "1.0E7"),
            (12345678.9, "1.23456789E7"),
            (1.0e23, "1.0E23"),
            (2.0e-3, "0.002"),
            (f64::MIN_POSITIVE, "2.2250738585072014E-308"),
            (5e-324, "4.9E-324"),
            (f64::MAX, "1.7976931348623157E308"),
            (0.1 + 0.2, "0.30000000000000004"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ] {
            assert_eq!(java_double_to_string(value), java, "{value:e}");
        }
    }

    #[test]
    fn float_to_string_follows_java_layout() {
        for (value, java) in [
            (1.0f32, "1.0"),
            (-0.0, "-0.0"),
            (0.1, "0.1"),
            (1.0e10, "1.0E10"),
            (3.4028235e38, "3.4028235E38"),
            (1.4e-45, "1.4E-45"),
            (16777216.0, "1.6777216E7"),
            (9999999.0, "9999999.0"),
        ] {
            assert_eq!(java_float_to_string(value), java, "{value:e}");
        }
    }

    #[test]
    fn parse_int_reads_bmp_decimal_digits_like_character_digit() {
        let parse = |text: &str| java_parse_int(&JavaString::from(text));
        assert_eq!(parse("2"), Some(2));
        assert_eq!(parse("+17"), Some(17));
        assert_eq!(parse("-0"), Some(0));
        assert_eq!(parse("\u{0662}"), Some(2));
        assert_eq!(parse("1\u{0663}\u{ff15}"), Some(135));
        assert_eq!(parse("2147483647"), Some(i32::MAX));
        assert_eq!(parse("-2147483648"), Some(i32::MIN));
        assert_eq!(parse("2147483648"), None);
        assert_eq!(parse("-2147483649"), None);
        assert_eq!(parse(""), None);
        assert_eq!(parse("-"), None);
        assert_eq!(parse("+"), None);
        assert_eq!(parse("1.0"), None);
        assert_eq!(parse(" 1"), None);
        assert_eq!(parse("a"), None);
        // A supplementary decimal digit is a surrogate pair: two non-digit Java chars.
        assert_eq!(parse("\u{1d7ce}"), None);
        assert_eq!(java_parse_int(&JavaString::from_utf16(&[0xd800])), None);
    }

    #[test]
    fn lower_case_keeps_isolated_surrogates() {
        let mixed = JavaString::from_utf16(&[u16::from(b'A'), 0xd800, u16::from(b'B')]);
        assert_eq!(
            java_to_lower_case_root(&mixed),
            JavaString::from_utf16(&[u16::from(b'a'), 0xd800, u16::from(b'b')])
        );
        assert_eq!(java_to_lower_case_root(&JavaString::from("EN_US")), "en_us");
    }

    #[test]
    fn digit_admits_latin_letters_only_within_the_radix() {
        assert_eq!(java_digit(u16::from(b'f'), 16), Some(15));
        assert_eq!(java_digit(u16::from(b'f'), 10), None);
        assert_eq!(java_digit(0xff26, 16), Some(15));
        assert_eq!(java_digit(0x0669, 10), Some(9));
    }
}
