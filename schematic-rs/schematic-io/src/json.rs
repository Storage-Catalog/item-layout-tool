//! A small JSON value, parser and compact writer — what the DataConverter's text-component fixers and the
//! entity-NBT carrier need, and nothing more.
//!
//! Objects keep their key order and numbers keep their source text, as Gson (the game's and DataConverter's JSON)
//! does: a fixer that parses a component and writes it back changes only what it edits.

use nbt::{JavaString, JavaText};

/// One JSON value.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// The number's text as written (validated JSON number syntax).
    Number(String),
    String(JavaString),
    Array(Vec<Json>),
    Object(JsonObject),
}

/// An object's members, in order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JsonObject(pub Vec<(JavaString, Json)>);

impl JsonObject {
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &(JavaString, Json)> {
        self.0.iter()
    }
}

impl Json {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => s.as_str(),
            _ => None,
        }
    }

    pub fn as_java_string(&self) -> Option<&JavaString> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// The member `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(members) => members.get(key),
            _ => None,
        }
    }

    pub fn is_primitive(&self) -> bool {
        !matches!(self, Json::Array(_) | Json::Object(_))
    }

    /// An object of the given members, in order.
    pub fn object(members: impl IntoIterator<Item = (&'static str, Json)>) -> Json {
        Json::Object(JsonObject(
            members.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        ))
    }

    pub fn as_object(&self) -> Option<&JsonObject> {
        match self {
            Json::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The number's value, when it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Number(text) => text.parse().ok(),
            _ => None,
        }
    }
}

/// Parse strict JSON (one value, surrounding whitespace allowed). Nesting is bounded.
pub fn parse(text: impl JavaText) -> Result<Json, String> {
    parse_with_mode(&text, ParseMode::Strict)
}

/// Gson-compatible input syntax used by Minecraft's persisted text/generator fixers.
/// Protocol callers retain strict JSON; both modes share the grammar, depth bound and value tree.
pub fn parse_lenient(text: impl JavaText) -> Result<Json, String> {
    parse_with_mode(&text, ParseMode::Lenient)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParseMode {
    Strict,
    Lenient,
}

fn parse_with_mode(text: &dyn JavaText, mode: ParseMode) -> Result<Json, String> {
    let mut p = Parser {
        b: text.as_wtf8(),
        text,
        i: 0,
        mode,
    };
    if mode == ParseMode::Lenient && p.b.starts_with(&[0xef, 0xbb, 0xbf]) {
        p.i = 3;
    }
    p.ws()?;
    if mode == ParseMode::Lenient {
        if p.b
            .get(p.i..)
            .is_some_and(|tail| tail.starts_with(b")]}'\n"))
        {
            p.i += 5;
            p.ws()?;
        }
        if p.i == p.b.len() {
            return Ok(Json::Null);
        }
    }
    let value = p.value(0)?;
    // JsonParser.parseString restores strict mode before checking the trailing token.
    p.mode = ParseMode::Strict;
    p.ws()?;
    if p.i != p.b.len() {
        return Err(format!("trailing characters at {}", p.i));
    }
    Ok(value)
}

const MAX_JSON_DEPTH: usize = 512;

struct Parser<'a> {
    b: &'a [u8],
    text: &'a dyn JavaText,
    i: usize,
    mode: ParseMode,
}

impl Parser<'_> {
    fn ws(&mut self) -> Result<(), String> {
        loop {
            while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            }
            if self.mode == ParseMode::Strict {
                return Ok(());
            }
            match self.b.get(self.i..) {
                Some(tail) if tail.starts_with(b"/*") => {
                    let start = self.i;
                    self.i += 2;
                    let end = self.b[self.i..]
                        .windows(2)
                        .position(|pair| pair == b"*/")
                        .ok_or_else(|| format!("unterminated comment at {start}"))?;
                    self.i += end + 2;
                }
                Some(tail) if tail.starts_with(b"//") || tail.starts_with(b"#") => {
                    while self.i < self.b.len() && !matches!(self.b[self.i], b'\r' | b'\n') {
                        self.i += 1;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(value)
        } else {
            Err(format!("invalid literal at {}", self.i))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth >= MAX_JSON_DEPTH {
            return Err("JSON nested too deeply".into());
        }
        match self.b.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws()?;
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Object(JsonObject(members)));
                }
                loop {
                    self.ws()?;
                    let key = match self.b.get(self.i) {
                        Some(b'"') => self.string()?,
                        Some(b'\'') if self.mode == ParseMode::Lenient => self.string()?,
                        _ if self.mode == ParseMode::Lenient => self.unquoted()?,
                        _ => return Err(format!("expected a key at {}", self.i)),
                    };
                    self.ws()?;
                    match self.b.get(self.i) {
                        Some(b':') => self.i += 1,
                        Some(b'=') if self.mode == ParseMode::Lenient => {
                            self.i += 1;
                            if self.b.get(self.i) == Some(&b'>') {
                                self.i += 1;
                            }
                        }
                        _ => return Err(format!("expected ':' at {}", self.i)),
                    }
                    self.ws()?;
                    let value = self.value(depth + 1)?;
                    // A repeated key keeps the last value in the first one's place (a map's semantics).
                    match members
                        .iter_mut()
                        .find(|(k, _): &&mut (JavaString, Json)| *k == key)
                    {
                        Some(slot) => slot.1 = value,
                        None => members.push((key, value)),
                    }
                    self.ws()?;
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b';') if self.mode == ParseMode::Lenient => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Json::Object(JsonObject(members)));
                        }
                        _ => return Err(format!("expected ',' or '}}' at {}", self.i)),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws()?;
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Array(items));
                }
                loop {
                    self.ws()?;
                    if self.mode == ParseMode::Lenient
                        && matches!(self.b.get(self.i), Some(b',' | b';' | b']'))
                    {
                        items.push(Json::Null);
                    } else {
                        items.push(self.value(depth + 1)?);
                    }
                    self.ws()?;
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b';') if self.mode == ParseMode::Lenient => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Json::Array(items));
                        }
                        _ => return Err(format!("expected ',' or ']' at {}", self.i)),
                    }
                }
            }
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'\'') if self.mode == ParseMode::Lenient => Ok(Json::String(self.string()?)),
            Some(_) if self.mode == ParseMode::Lenient => {
                let token = self.unquoted()?;
                if let Some(word) = token.as_str() {
                    if word.eq_ignore_ascii_case("true") {
                        return Ok(Json::Bool(true));
                    }
                    if word.eq_ignore_ascii_case("false") {
                        return Ok(Json::Bool(false));
                    }
                    if word.eq_ignore_ascii_case("null") {
                        return Ok(Json::Null);
                    }
                    let mut number = Parser {
                        b: word.as_bytes(),
                        text: &token,
                        i: 0,
                        mode: ParseMode::Strict,
                    };
                    if let Ok(value) = number.number() {
                        if number.i == number.b.len() {
                            return Ok(value);
                        }
                    }
                }
                Ok(Json::String(token))
            }
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(format!("unexpected character at {}", self.i)),
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.i;
        let digits = |p: &mut Self| {
            let s = p.i;
            while p.i < p.b.len() && p.b[p.i].is_ascii_digit() {
                p.i += 1;
            }
            p.i > s
        };
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        if self.b.get(self.i) == Some(&b'0') {
            self.i += 1;
        } else if !digits(self) {
            return Err(format!("invalid number at {start}"));
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if !digits(self) {
                return Err(format!("invalid number at {start}"));
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !digits(self) {
                return Err(format!("invalid number at {start}"));
            }
        }
        Ok(Json::Number(
            std::str::from_utf8(&self.b[start..self.i])
                .expect("JSON number is ASCII")
                .to_owned(),
        ))
    }

    fn unquoted(&mut self) -> Result<JavaString, String> {
        let start = self.i;
        while self.i < self.b.len()
            && !matches!(
                self.b[self.i],
                b' ' | b'\t'
                    | b'\r'
                    | b'\n'
                    | b'\x0c'
                    | b'{'
                    | b'}'
                    | b'['
                    | b']'
                    | b':'
                    | b','
                    | b';'
                    | b'='
                    | b'/'
                    | b'#'
                    | b'\\'
            )
        {
            self.i += 1;
        }
        if self.i == start {
            return Err(format!("expected a value at {start}"));
        }
        JavaString::from_wtf8(&self.b[start..self.i]).map_err(str::to_owned)
    }

    fn string(&mut self) -> Result<JavaString, String> {
        if self.mode == ParseMode::Lenient {
            return self.lenient_string();
        }
        let (text, next) =
            nbt::json::parse_string_at(self.text, self.i).map_err(|error| error.to_string())?;
        self.i = next;
        Ok(text)
    }

    fn lenient_string(&mut self) -> Result<JavaString, String> {
        let quote = self.b[self.i];
        self.i += 1;
        let mut out = nbt::JavaStringBuilder::new();
        loop {
            let start = self.i;
            while self.i < self.b.len() && self.b[self.i] != quote && self.b[self.i] != b'\\' {
                self.i += 1;
            }
            out.push_str(&JavaString::from_wtf8(&self.b[start..self.i]).map_err(str::to_owned)?);
            match self.b.get(self.i) {
                Some(byte) if *byte == quote => {
                    self.i += 1;
                    return Ok(out.finish());
                }
                Some(b'\\') => {
                    self.i += 1;
                    let escape = *self
                        .b
                        .get(self.i)
                        .ok_or_else(|| "unterminated escape".to_owned())?;
                    self.i += 1;
                    let unit = match escape {
                        b'\'' | b'"' | b'\\' | b'/' | b'\n' => escape as u16,
                        b'b' => 8,
                        b'f' => 12,
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'u' => {
                            let digits = self
                                .b
                                .get(self.i..self.i + 4)
                                .ok_or_else(|| "short unicode escape".to_owned())?;
                            let mut unit = 0u16;
                            for byte in digits {
                                unit = unit * 16
                                    + (*byte as char)
                                        .to_digit(16)
                                        .ok_or_else(|| "invalid unicode escape".to_owned())?
                                        as u16;
                            }
                            self.i += 4;
                            unit
                        }
                        _ => return Err("invalid escape".into()),
                    };
                    out.push_unit(unit);
                }
                _ => return Err("unterminated string".into()),
            }
        }
    }
}

/// Append `s` as a JSON string literal (escaping `"`, `\` and control characters; everything else verbatim).
pub fn write_string(s: &(impl JavaText + ?Sized), out: &mut String) {
    nbt::json::write_string(out, s).expect("writing JSON into String cannot fail");
}

/// Append the compact form of `value`.
pub fn write(value: &Json, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(text) => out.push_str(text),
        Json::String(s) => write_string(s, out),
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, out);
            }
            out.push(']');
        }
        Json::Object(members) => {
            out.push('{');
            for (i, (k, v)) in members.0.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(k, out);
                out.push(':');
                write(v, out);
            }
            out.push('}');
        }
    }
}

/// The compact form of `value`.
pub fn to_string(value: &Json) -> String {
    let mut out = String::new();
    write(value, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_json_matches_the_games_gson_214_syntax() {
        for line in include_str!("../tests/fixtures/gson-lenient.jsonl").lines() {
            let fixture = parse(line).unwrap();
            let input = fixture.get("input").unwrap().as_java_string().unwrap();
            let actual = parse_lenient(input);
            if fixture.get("error").is_some() {
                assert!(
                    actual.is_err(),
                    "Gson rejected {input:?}; Rust returned {actual:?}"
                );
            } else {
                assert_eq!(
                    actual,
                    Ok(fixture.get("expected").unwrap().clone()),
                    "input: {input:?}"
                );
            }
        }
    }

    #[test]
    fn strict_protocol_json_does_not_accept_lenient_persisted_syntax() {
        for input in [
            "{text:'hello'}",
            "/* hi */ {}",
            "[1;2]",
            "[1,,2]",
            "{a=>1}",
            "TRUE",
        ] {
            assert!(parse(input).is_err(), "strict parser accepted {input:?}");
            assert!(
                parse_lenient(input).is_ok(),
                "lenient parser rejected {input:?}"
            );
        }
        assert!(parse_lenient("[".repeat(MAX_JSON_DEPTH + 1)).is_err());
    }

    #[test]
    fn round_trips_keeping_order_and_number_text() {
        let text = r#"{"text":"a\"b\\c\n","extra":[{"color":"red","bold":true}],"n":1.50,"z":null,"e":-2E+3}"#;
        let value = parse(text).unwrap();
        assert_eq!(to_string(&value), text.replace("1.50", "1.50"));
        assert_eq!(value.get("n").unwrap().as_f64(), Some(1.5));
    }

    #[test]
    fn unicode_escapes() {
        assert_eq!(
            parse(r#""\u00e9\ud83d\ude00""#).unwrap(),
            Json::String("é😀".into())
        );
        let mut s = String::new();
        write_string("\u{1}", &mut s);
        assert_eq!(s, "\"\\u0001\"");
    }

    #[test]
    fn opaque_component_text_and_keys_keep_every_utf16_unit_and_number_spelling() {
        let json = parse(r#"{"\ud800":"\udc00","\ufffd":"replacement","n":1.2300E+09}"#).unwrap();
        let object = json.as_object().unwrap();
        assert_eq!(object.len(), 3);
        let (key, value) = &object.0[0];
        assert_eq!(key.utf16().collect::<Vec<_>>(), [0xd800]);
        assert_eq!(
            value.as_java_string().unwrap().utf16().collect::<Vec<_>>(),
            [0xdc00]
        );
        assert_eq!(parse(to_string(&json)).unwrap(), json);
        assert!(to_string(&json).contains("1.2300E+09"));
        let raw = JavaString::from_utf16(&[b'"' as u16, 0xd800, b'"' as u16]);
        assert_eq!(
            parse(raw).unwrap(),
            Json::String(JavaString::from_utf16(&[0xd800]))
        );
    }

    #[test]
    fn refuses_invalid() {
        for bad in [
            "",
            "{",
            "[1,]",
            "01",
            "1.",
            "\"\\x\"",
            "{\"a\" 1}",
            "tru",
            "[1] 2",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
