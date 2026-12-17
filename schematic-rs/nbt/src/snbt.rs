//! SNBT, the text form: the carrier a block entity's NBT crosses to TypeScript in (`EditableBlock.blockEntity.snbt`)
//! and comes back in on export.
//!
//! THE WRITER is the TS writer's (`app/simulation/integration/nbt/snbt.ts` `writeSnbt`), byte for byte, so the
//! two languages emit one dialect: compact `{key:value,...}`, `B`/`S`/`L`/`F`/`D` suffixes (Int bare), typed arrays
//! `[B;..]`/`[I;..]`/`[L;..]`, booleans as `1B`/`0B`, and a string bare only when it matches
//! `[A-Za-z_+][A-Za-z0-9_+.-]*` — everything else quoted. That last rule is the fix the TS made over quartz_nbt,
//! whose `should_quote` let a SPACE through (`{name:Unique Blocker 5}`), which a strict reader cannot read back.
//! Numbers print in JavaScript's `Number#toString` form over the value's SHORTEST round-trip digits — a Float's
//! shortest `f32` digits (`0.1F`, as the game writes it), not the digits of its `f64` widening.
//!
//! THE PARSER accepts everything the TS parser does (a superset): quoted or bare keys and strings, a bare value
//! running to the next structural delimiter with its spaces (the quartz dialect above), whitespace anywhere,
//! lowercase suffixes, `true`/`false` as bytes, typed arrays, and a token that only looks numeric read as a string.
//! Where the TS parser is lenient by accident (JS `parseInt` reading `12abc` as 12, a `300B` kept as 300), this one
//! is exact: an invalid or out-of-range number is a string. Divergences are listed in `tests::ts_divergences`.

use super::{JavaString, JavaText, JavaStringBuilder, NbtList, NbtMap, NbtValue, MAX_DEPTH};

// --- number formatting -------------------------------------------------------------------------------------------

/// Format the shortest round-trip digits Rust's `{:e}` produced (`d.ddde±x`) the way JavaScript's
/// `Number#toString` lays them out (ECMA-262 Number::toString): positional for exponents in [-7, 21), else
/// `d.ddde+x`.
fn js_layout(exp_form: &str, out: &mut String) {
    let (mantissa, exponent) = exp_form.split_once('e').expect("{:e} always has an exponent");
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if digits == "0" {
        // ±0: JavaScript prints both as "0".
        out.push('0');
        return;
    }
    if negative {
        out.push('-');
    }
    let k = digits.len() as i32;
    // value = 0.digits × 10^n
    let n = exponent.parse::<i32>().expect("integer exponent") + 1;
    if k <= n && n <= 21 {
        out.push_str(digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        let e = n - 1;
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.unsigned_abs().to_string());
    }
}

/// `f64` as JavaScript prints it.
pub fn js_number_f64(value: f64, out: &mut String) {
    out.push_str(&crate::number::num_to_string(value));
}

/// `f32` as JavaScript would print its shortest `f32` digits.
pub fn js_number_f32(value: f32, out: &mut String) {
    if value.is_nan() {
        out.push_str("NaN");
    } else if value.is_infinite() {
        out.push_str(if value > 0.0 { "Infinity" } else { "-Infinity" });
    } else {
        js_layout(&format!("{value:e}"), out);
    }
}

// --- writer ------------------------------------------------------------------------------------------------------

/// Whether a compound KEY may be written unquoted. A key is always read back as a string, so the bare spelling
/// is safe for any token of this character class; a VALUE never uses it ([`write_string`]).
fn bare_key(s: &(impl JavaText + ?Sized)) -> bool {
    let mut bytes = s.as_wtf8().iter().copied();
    match bytes.next() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' || b == b'+' => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'.' | b'-'))
}

fn quote(s: &(impl JavaText + ?Sized), out: &mut JavaStringBuilder) {
    let surround = if s.utf16().any(|unit| unit == u16::from(b'"')) && !s.utf16().any(|unit| unit == u16::from(b'\'')) { '\'' } else { '"' };
    out.push(surround);
    for unit in s.utf16() {
        match unit {
            10 => out.push_str("\\n"),
            13 => out.push_str("\\r"),
            9 => out.push_str("\\t"),
            unit => {
                if unit == surround as u16 || unit == u16::from(b'\\') {out.push('\\');}
                out.push_unit(unit);
            }
        }
    }
    out.push(surround);
}

/// A string VALUE: always quoted (`StringTag.quoteAndEscape`, as the game's SNBT printer writes every string
/// value). A bare value token is classified by the reader (`true`, `+1`, `1B` are numbers), so only the quoted
/// spelling reads back as exactly this string.
pub fn write_string(s: &(impl JavaText + ?Sized), out: &mut JavaStringBuilder) {
    quote(s, out);
}

/// A compound KEY: bare when its characters allow, else quoted. Keys are never retyped by the reader.
pub fn write_key(s: &(impl JavaText + ?Sized), out: &mut JavaStringBuilder) {
    if bare_key(s) { out.push_str(s); return; }
    quote(s, out);
}

/// Append the SNBT of `value`.
pub fn write_value(value: &NbtValue, out: &mut JavaStringBuilder) {
    use std::fmt::Write;
    match value {
        NbtValue::Byte(v) => {
            let _ = write!(out, "{v}B");
        }
        NbtValue::Short(v) => {
            let _ = write!(out, "{v}S");
        }
        NbtValue::Int(v) => {
            let _ = write!(out, "{v}");
        }
        NbtValue::Long(v) => {
            let _ = write!(out, "{v}L");
        }
        NbtValue::Float(v) => {
            let mut number = String::new();
            js_number_f32(*v, &mut number); out.push_str(&number);
            out.push('F');
        }
        NbtValue::Double(v) => {
            out.push_str(&crate::number::num_to_string(*v));
            out.push('D');
        }
        NbtValue::String(s) => write_string(s, out),
        NbtValue::ByteArray(values) => {
            out.push_str("[B;");
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{v}B");
            }
            out.push(']');
        }
        NbtValue::IntArray(values) => {
            out.push_str("[I;");
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{v}");
            }
            out.push(']');
        }
        NbtValue::LongArray(values) => {
            out.push_str("[L;");
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{v}L");
            }
            out.push(']');
        }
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
        NbtValue::Compound(map) => write_compound_into(map, out),
    }
}

fn write_compound_into(map: &NbtMap, out: &mut JavaStringBuilder) {
    out.push('{');
    for (i, (key, value)) in map.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_key(key, out);
        out.push(':');
        write_value(value, out);
    }
    out.push('}');
}

/// The SNBT of `value`.
pub fn to_snbt(value: &NbtValue) -> JavaString {
    let mut out = JavaStringBuilder::new();
    write_value(value, &mut out);
    out.finish()
}

/// The SNBT of a compound (`writeCompoundSnbt`).
pub fn compound_to_snbt(map: &NbtMap) -> JavaString {
    let mut out = JavaStringBuilder::with_capacity(64);
    write_compound_into(map, &mut out);
    out.finish()
}

// --- parser ------------------------------------------------------------------------------------------------------

/// Why a parse failed, and at which byte.
#[derive(Clone, Debug, PartialEq)]
pub struct SnbtError {
    pub offset: usize,
    pub message: String,
}

impl std::fmt::Display for SnbtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SNBT parse error at {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for SnbtError {}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

type Res<T> = Result<T, SnbtError>;

/// The bytes that end a bare token: exactly the characters a writer must quote for.
#[inline]
fn delimiter(b: u8) -> bool {
    matches!(b, b',' | b'}' | b']' | b':' | b'[' | b'{')
}

impl<'a> Parser<'a> {
    fn err<T>(&self, message: impl Into<String>) -> Res<T> {
        Err(SnbtError { offset: self.i, message: message.into() })
    }

    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn expect(&mut self, ch: u8) -> Res<()> {
        self.skip_ws();
        if self.peek() != Some(ch) {
            let got = self.peek().map_or("EOF".to_string(), |b| (b as char).to_string());
            return self.err(format!("expected '{}', got '{got}'", ch as char));
        }
        self.i += 1;
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Res<NbtValue> {
        if depth >= MAX_DEPTH {
            return self.err(format!("nesting deeper than {MAX_DEPTH}"));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => Ok(NbtValue::Compound(self.compound(depth + 1)?)),
            Some(b'[') => self.list_or_array(depth + 1),
            Some(b'"' | b'\'') => Ok(NbtValue::String(self.quoted()?)),
            Some(_) => self.unquoted(),
            None => self.err("empty value"),
        }
    }

    fn compound(&mut self, depth: usize) -> Res<NbtMap> {
        self.expect(b'{')?;
        let mut map = NbtMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(map);
        }
        loop {
            self.skip_ws();
            let key = match self.peek() {
                Some(b'"' | b'\'') => self.quoted()?,
                _ => self.unquoted_key()?,
            };
            self.skip_ws();
            self.expect(b':')?;
            let value = self.value(depth)?;
            map.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(map);
                }
                other => return self.err(format!("expected ',' or '}}', got '{}'", other.map_or("EOF".into(), |b| (b as char).to_string()))),
            }
        }
    }

    fn list_or_array(&mut self, depth: usize) -> Res<NbtValue> {
        self.expect(b'[')?;
        if let (Some(t @ (b'B' | b'I' | b'L')), Some(b';')) = (self.b.get(self.i).copied(), self.b.get(self.i + 1).copied()) {
            self.i += 2;
            return self.typed_array(t);
        }
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(NbtValue::List(NbtList::new()));
        }
        loop {
            items.push(self.value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(NbtValue::List(NbtList::from(items)));
                }
                other => return self.err(format!("expected ',' or ']' in list, got '{}'", other.map_or("EOF".into(), |b| (b as char).to_string()))),
            }
        }
    }

    fn typed_array(&mut self, kind: u8) -> Res<NbtValue> {
        let mut nums: Vec<i64> = Vec::new();
        self.skip_ws();
        if self.peek() != Some(b']') {
            loop {
                let at = self.i;
                let n = match self.unquoted()? {
                    NbtValue::Byte(v) => v as i64,
                    NbtValue::Short(v) => v as i64,
                    NbtValue::Int(v) => v as i64,
                    NbtValue::Long(v) => v,
                    NbtValue::Float(v) => v as i64,
                    NbtValue::Double(v) => v as i64,
                    _ => return Err(SnbtError { offset: at, message: "a non-number in a typed array".into() }),
                };
                nums.push(n);
                self.skip_ws();
                match self.peek() {
                    Some(b',') => {
                        self.i += 1;
                        self.skip_ws();
                    }
                    Some(b']') => break,
                    other => return self.err(format!("expected ',' or ']' in array, got '{}'", other.map_or("EOF".into(), |b| (b as char).to_string()))),
                }
            }
        }
        self.expect(b']')?;
        Ok(match kind {
            b'B' => NbtValue::ByteArray(nums.into_iter().map(|n| n as i8).collect()),
            b'I' => NbtValue::IntArray(nums.into_iter().map(|n| n as i32).collect()),
            _ => NbtValue::LongArray(nums),
        })
    }

    fn quoted(&mut self) -> Res<JavaString> {
        let quote = self.b[self.i];
        self.i += 1;
        let mut out = Vec::new();
        while let Some(&byte) = self.b.get(self.i) {
            self.i += 1;
            if byte == quote {
                return JavaString::from_wtf8(&out).map_err(|message| SnbtError {offset: self.i, message: message.into()});
            }
            if byte != b'\\' { out.push(byte); continue; }
            let Some(&escape) = self.b.get(self.i) else {break};
            self.i += 1;
            match escape {
                b'n' => out.push(b'\n'), b'r' => out.push(b'\r'), b't' => out.push(b'\t'),
                other => out.push(other),
            }
        }
        self.err("unterminated quoted string")
    }

    fn token(&mut self, key: bool) -> Res<JavaString> {
        self.skip_ws();
        let start = self.i;
        while self.i < self.b.len() && if key {self.b[self.i] != b':'} else {!delimiter(self.b[self.i])} {
            self.i += 1;
        }
        let mut end = self.i;
        while end > start && matches!(self.b[end - 1], b' ' | b'\t' | b'\n' | b'\r') {end -= 1;}
        if start == end {return self.err(if key {"empty key"} else {"empty value"});}
        JavaString::from_wtf8(&self.b[start..end]).map_err(|message| SnbtError {offset: start, message: message.into()})
    }

    fn unquoted_key(&mut self) -> Res<JavaString> { self.token(true) }

    fn unquoted(&mut self) -> Res<NbtValue> {
        let token = self.token(false)?;
        Ok(match token.as_str() {Some(scalar) => classify(scalar), None => NbtValue::String(token)})
    }

}

/// Whether `t` is a decimal number: an optional sign, digits with at most one point, an optional exponent — the
/// forms JavaScript's number parsers and the game's SNBT reader agree on (never `inf`/`nan`, which Rust's float
/// parser would take).
fn decimal(t: &str, allow_fraction: bool) -> bool {
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut digits = 0;
    let mut point = false;
    while i < b.len() {
        match b[i] {
            b'0'..=b'9' => digits += 1,
            b'.' if allow_fraction && !point => point = true,
            _ => break,
        }
        i += 1;
    }
    if digits == 0 {
        return false;
    }
    if allow_fraction && i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

fn integer<T: std::str::FromStr>(t: &str) -> Option<T> {
    if !decimal(t, false) {
        return None;
    }
    t.strip_prefix('+').unwrap_or(t).parse::<T>().ok()
}

fn float(t: &str) -> Option<f64> {
    if !decimal(t, true) {
        return None;
    }
    t.parse::<f64>().ok()
}

/// A bare token's type: number (by suffix, point or exponent) when it parses as one, `true`/`false` as a byte,
/// otherwise a string.
fn classify(token: &str) -> NbtValue {
    match token {
        "true" => return NbtValue::Byte(1),
        "false" => return NbtValue::Byte(0),
        _ => {}
    }
    let first = token.as_bytes()[0];
    if !(first == b'-' || first == b'+' || first == b'.' || first.is_ascii_digit()) {
        return NbtValue::String(token.into());
    }
    let (body, suffix) = token.split_at(token.char_indices().last().map_or(0, |(at, _)| at));
    let typed = match suffix {
        "b" | "B" => integer::<i8>(body).map(NbtValue::Byte),
        "s" | "S" => integer::<i16>(body).map(NbtValue::Short),
        "l" | "L" => integer::<i64>(body).map(NbtValue::Long),
        "f" | "F" => float(body).map(|v| NbtValue::Float(v as f32)),
        "d" | "D" => float(body).map(NbtValue::Double),
        _ => None,
    };
    if let Some(value) = typed {
        return value;
    }
    if token.contains(['.', 'e', 'E']) {
        if let Some(v) = float(token) {
            return NbtValue::Double(v);
        }
    } else if let Some(v) = integer::<i32>(token) {
        return NbtValue::Int(v);
    } else if let Some(v) = float(token) {
        // An integer past i32: a Double, as the TS parser intends ("highest precision" fallback).
        return NbtValue::Double(v);
    }
    NbtValue::String(token.into())
}

/// Parse any SNBT value.
pub fn parse(snbt: impl JavaText) -> Result<NbtValue, SnbtError> {
    let mut p = Parser { b: snbt.as_wtf8(), i: 0 };
    p.value(0)
}

/// Parse an SNBT compound (the block-entity carrier form).
pub fn parse_compound(snbt: impl JavaText) -> Result<NbtMap, SnbtError> {
    match parse(snbt)? {
        NbtValue::Compound(map) => Ok(map),
        _ => Err(SnbtError { offset: 0, message: "SNBT root is not a compound".into() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(snbt: &str) -> NbtMap {
        parse_compound(snbt).unwrap()
    }

    #[test]
    fn writes_the_ts_dialect() {
        assert_eq!(to_snbt(&NbtValue::Byte(5)), "5B");
        assert_eq!(to_snbt(&NbtValue::Int(5)), "5");
        assert_eq!(to_snbt(&NbtValue::Long(5)), "5L");
        assert_eq!(to_snbt(&NbtValue::Short(7)), "7S");
        assert_eq!(to_snbt(&NbtValue::Float(1.5)), "1.5F");
        assert_eq!(to_snbt(&NbtValue::Double(1.5)), "1.5D");
        // A string value is always quoted (`SnbtPrinterTagVisitor`), so it reads back as that string (WM-007).
        assert_eq!(to_snbt(&NbtValue::String("dirt".into())), "\"dirt\"");
        assert_eq!(to_snbt(&NbtValue::String("minecraft:chest".into())), "\"minecraft:chest\"");
        assert_eq!(to_snbt(&NbtValue::String("a\nb".into())), "\"a\\nb\"");
        assert_eq!(to_snbt(&NbtValue::String("".into())), "\"\"");
        assert_eq!(to_snbt(&NbtValue::String("123".into())), "\"123\"");
        assert_eq!(to_snbt(&NbtValue::String("say \"hi\"".into())), "'say \"hi\"'");
        assert_eq!(to_snbt(&NbtValue::ByteArray(vec![1, 2, 3])), "[B;1B,2B,3B]");
        assert_eq!(to_snbt(&NbtValue::IntArray(vec![1, 2])), "[I;1,2]");
        assert_eq!(to_snbt(&NbtValue::LongArray(vec![1, 2])), "[L;1L,2L]");
        assert_eq!(to_snbt(&NbtValue::list(vec![NbtValue::Int(1), NbtValue::Int(2)])), "[1,2]");
        assert_eq!(to_snbt(&NbtValue::list(vec![])), "[]");
    }

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        let f = |v: f64| {
            let mut s = String::new();
            js_number_f64(v, &mut s);
            s
        };
        assert_eq!(f(1.0), "1");
        assert_eq!(f(-0.0), "0");
        assert_eq!(f(0.1), "0.1");
        assert_eq!(f(123.456), "123.456");
        assert_eq!(f(1e21), "1e+21");
        assert_eq!(f(1e20), "100000000000000000000");
        assert_eq!(f(1e-7), "1e-7");
        assert_eq!(f(1.5e-6), "0.0000015");
        assert_eq!(f(-2.5e-10), "-2.5e-10");
        assert_eq!(f(f64::MAX), "1.7976931348623157e+308");
        let mut s = String::new();
        js_number_f32(0.1, &mut s);
        assert_eq!(s, "0.1", "a Float prints its shortest f32 digits");
    }

    #[test]
    fn reads_the_quartz_dialect_with_spaced_barewords() {
        let mc = c("{components:{\"minecraft:custom_name\":Unique Blocker 5},id:\"minecraft:blue_candle\"}");
        assert_eq!(mc.get("components").unwrap().as_compound().unwrap().get("minecraft:custom_name"), Some(&NbtValue::String("Unique Blocker 5".into())));
        let messages = c("{messages:[FLICK LEVER,TO UNLOAD,ALL FULL,SHULKERS]}");
        match messages.get("messages") {
            Some(NbtValue::List(l)) => assert_eq!(l.len(), 4),
            other => panic!("{other:?}"),
        }
        let pretty = c("{ a : 1 , b : two words , c : \"x\" }");
        assert_eq!(pretty.get("a"), Some(&NbtValue::Int(1)));
        assert_eq!(pretty.get("b"), Some(&NbtValue::String("two words".into())));
    }

    #[test]
    fn round_trips_a_block_entity() {
        let snbt = "{Items:[{Slot:0B,id:\"minecraft:redstone\",Count:64B}],CustomName:'{\"text\":\"Loot\"}',Lock:\"\",BurnTime:200S,v:9123456789012345678L,f:0.1F}";
        let parsed = c(snbt);
        assert_eq!(compound_to_snbt(&parsed), snbt);
        assert_eq!(parsed.get("v"), Some(&NbtValue::Long(9123456789012345678)));
    }

    #[test]
    fn lenient_forms() {
        let m = c("{ a : 1b , b : 2.5d , waxed : true , name : Hello , big: 3000000000, e: 1e5, n: -.5 }");
        assert_eq!(m.get("a"), Some(&NbtValue::Byte(1)));
        assert_eq!(m.get("b"), Some(&NbtValue::Double(2.5)));
        assert_eq!(m.get("waxed"), Some(&NbtValue::Byte(1)));
        assert_eq!(m.get("name"), Some(&NbtValue::String("Hello".into())));
        assert_eq!(m.get("big"), Some(&NbtValue::Double(3e9)));
        assert_eq!(m.get("e"), Some(&NbtValue::Double(1e5)));
        assert_eq!(m.get("n"), Some(&NbtValue::Double(-0.5)));
        assert_eq!(c("{a:[B;1B,2b, 3]}").get("a"), Some(&NbtValue::ByteArray(vec![1, 2, 3])));
    }

    /// Where this parser and the TS one part ways, each case the TS gets wrong (reported, not mirrored).
    #[test]
    fn ts_divergences() {
        // JS parseInt reads a numeric prefix; here an invalid number is the string it is.
        assert_eq!(c("{a:12abcB}").get("a"), Some(&NbtValue::String("12abcB".into())));
        // TS keeps 300 in a Byte (and later writes `300B`); out of range here is a string.
        assert_eq!(c("{a:300B}").get("a"), Some(&NbtValue::String("300B".into())));
        // `-inf` is not a number to the game or to JS.
        assert_eq!(c("{a:-inf}").get("a"), Some(&NbtValue::String("-inf".into())));
    }

    #[test]
    fn errors_and_depth() {
        assert!(parse_compound("{a:").is_err());
        assert!(parse_compound("{a:\"x}").is_err());
        assert!(parse_compound("[1]").is_err());
        let deep = "[".repeat(600);
        assert!(parse(&deep).unwrap_err().message.contains("nesting"));
    }
}
