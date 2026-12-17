//! Dynamic content conversions omitted by the original compound-only port.
//!
//! Text, particles and the command marker use the same NBT-value dispatch as
//! compound types. In particular JSON text is decoded at V4290.0, before the
//! V4290.1 breakpoint allows nested strings to be read as literal text.
use std::sync::Arc;

use super::helpers::correct_namespace;
use super::loss::{LossKind, Severity, report_loss};
use super::registry::{Registry, RegistryBuilder, registry};
use super::types::{MapExt, ValueExt};
use super::version::EncodedVersion;
use super::walker::{convert, convert_list, convert_value};
use crate::json::{Json, JsonObject};
use crate::nbt::{NbtMap, NbtValue};

pub(super) fn register(reg: &mut RegistryBuilder) {
    reg.entity_chunk.add_structure_walker(
        99,
        0,
        Arc::new(|reg, data, from, to| {
            convert_list(reg, &reg.entity, data, "Entities", from, to);
        }),
    );
    reg.particle.add_value_converter(
        3818,
        4,
        Box::new(|value, _, _| {
            if let NbtValue::String(text) = value {
                if let Some(text) = text.as_str() {
                    *value = NbtValue::Compound(particle(text));
                }
            }
        }),
    );
    reg.particle.add_reverse_value_converter(
        3818,
        4,
        Box::new(|value, _, _| {
            if let NbtValue::Compound(map) = value {
                if let Some(text) = reverse_particle(map) {
                    *value = NbtValue::String(text.into());
                }
            }
        }),
    );
    reg.text_component.add_value_converter(
        4290,
        0,
        Box::new(|value, from, to| {
            match value {
                NbtValue::Compound(_) | NbtValue::List(_) => return,
                NbtValue::String(text) => {
                    let Ok(json) = crate::json::parse_lenient(&*text) else {
                        return;
                    };
                    if let Some(mut parsed) = json_to_nbt(json) {
                        // Gson's numeric/boolean root encodings denote literal text.
                        normalize_text_primitive(&mut parsed);
                        migrate_legacy_hover(&mut parsed);
                        direct_walk(registry(), &mut parsed, from, to);
                        *value = parsed;
                    }
                }
                _ => normalize_text_primitive(value),
            }
        }),
    );
    reg.text_component.add_reverse_value_converter(
        4290,
        0,
        Box::new(|value, _, _| {
            // The V4290.1 breakpoint makes this a root operation: nested component
            // converters have already run, and the old schema has no text walker.
            let json = nbt_to_json(value);
            *value = NbtValue::String(crate::json::to_string(&json).into());
        }),
    );
    // Custom commands are an upstream identity marker/extension point; no
    // command rewriting is invented here. These paths still belong in walkers.
    for (version, id) in [(99, "Control"), (1488, "minecraft:command_block")] {
        reg.tile_entity.add_walker(
            version,
            0,
            id,
            Arc::new(|reg, data, from, to| {
                convert(
                    reg,
                    &reg.dataconverter_custom_type_command,
                    data,
                    "Command",
                    from,
                    to,
                );
            }),
        );
    }
}

/// Both the filterable wrapper and bare text component encode as compounds.
/// Schema selection uses the source version, so JSON-looking modern strings
/// remain literal text and one inverse serialization happens at each page root.
pub(super) fn walk_written_book_pages(
    reg: &Registry,
    root: &mut NbtMap,
    from: EncodedVersion,
    to: EncodedVersion,
) {
    let Some(book) = root.get_map_mut("minecraft:written_book_content") else {
        return;
    };
    let Some(pages) = book.get_list_unchecked_mut("pages") else {
        return;
    };
    let nbt_format = from >= super::version::encode_versions(4290, 0);
    for page in pages.iter_mut() {
        if let NbtValue::Compound(map) = page {
            if map.has_key("raw") || map.has_key("filtered") {
                convert(reg, &reg.text_component, map, "raw", from, to);
                convert(reg, &reg.text_component, map, "filtered", from, to);
            } else if nbt_format {
                reg.text_component.convert_value(reg, page, from, to);
            }
        } else if matches!(page, NbtValue::String(_))
            || (nbt_format && matches!(page, NbtValue::List(_)))
        {
            reg.text_component.convert_value(reg, page, from, to);
        }
    }
}

/// A numeric primitive component becomes its text as the boxed `Number.toString` spells it (V4290): `1.0E-4`,
/// `1.0E20`, `1.0` — Java's number spelling, never Rust's.
fn normalize_text_primitive(value: &mut NbtValue) {
    let Some(number) = super::types::JavaNumber::of(value) else { return };
    *value = NbtValue::String(number.to_java_string().into());
}
fn json_to_nbt(mut value: Json) -> Option<NbtValue> {
    normalize_json_component(&mut value);
    json_property_to_nbt(value)
}
/// Normalize only component positions while JSON still distinguishes booleans from byte tags.
/// Arbitrary numeric/style/item properties retain their own schema and numeric types.
fn normalize_json_component(value: &mut Json) {
    match value {
        Json::Bool(boolean) => *value = Json::String(boolean.to_string().into()),
        Json::Number(number) => {
            if let Some(mut tag) = json_number(number) {
                normalize_text_primitive(&mut tag);
                if let NbtValue::String(text) = tag {
                    *value = Json::String(text);
                }
            }
        }
        Json::Array(values) => {
            for value in values {
                normalize_json_component(value);
            }
        }
        Json::Object(root) => {
            for (key, value) in &mut root.0 {
                match key.as_str() {
                    Some("extra" | "with" | "separator") => normalize_json_component(value),
                    Some("hoverEvent") => {
                        if let Json::Object(event) = value {
                            let action = event.get("action").and_then(Json::as_str);
                            match action {
                                Some("show_text") => {
                                    for (key, value) in &mut event.0 {
                                        if key == "contents" || key == "value" {
                                            normalize_json_component(value);
                                        }
                                    }
                                }
                                Some("show_entity") => {
                                    for (key, contents) in &mut event.0 {
                                        if key == "contents" {
                                            if let Json::Object(contents) = contents {
                                                for (key, value) in &mut contents.0 {
                                                    if key == "name" {
                                                        normalize_json_component(value);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn json_property_to_nbt(value: Json) -> Option<NbtValue> {
    Some(match value {
        Json::Null => return None,
        Json::Bool(value) => NbtValue::Byte(i8::from(value)),
        Json::String(value) => NbtValue::String(value),
        Json::Number(value) => json_number(&value)?,
        Json::Array(values) => NbtValue::List(
            values
                .into_iter()
                .map(json_property_to_nbt)
                .collect::<Option<Vec<_>>>()?
                .into(),
        ),
        Json::Object(object) => {
            let mut map = NbtMap::new();
            for (key, value) in object.0 {
                // JsonTypeUtil.convertJson skips null-valued object properties.
                if !matches!(value, Json::Null) {
                    map.push_unique(key, json_property_to_nbt(value)?);
                }
            }
            NbtValue::Compound(map)
        }
    })
}
fn json_number(text: &str) -> Option<NbtValue> {
    // JsonTypeUtil.convertBDToGeneric chooses the narrowest exact numeric tag.
    // Decimal/exponent spellings can still denote an exact long: do not route
    // them through f64, which would round authored UUID-scale integral values.
    let (mantissa, exponent) = text
        .split_once(['e', 'E'])
        .map_or((text, Some(0)), |(m, e)| (m, e.parse::<i32>().ok()));
    let exponent = exponent?;
    let mut integral = mantissa.replace('.', "");
    let sign = usize::from(integral.starts_with('-'));
    // Decimal scale can move a long run of fractional zeroes into the integer
    // part. Count significant digits, rather than source digits, before deciding
    // whether the exact value can fit in a long (BigDecimal.longValueExact).
    let Some(first) = integral.as_bytes()[sign..].iter().position(|b| *b != b'0') else {
        return Some(NbtValue::Byte(0));
    };
    integral.drain(sign..sign + first);
    let fraction = mantissa.split_once('.').map_or(0, |(_, f)| f.len() as i64);
    let scale = i64::from(exponent) - fraction;
    let exact = if scale < 0 {
        let removed = scale.unsigned_abs() as usize;
        if removed <= integral.len()
            && integral.as_bytes()[integral.len() - removed..]
                .iter()
                .all(|b| *b == b'0')
        {
            integral.truncate(integral.len() - removed);
            integral.parse::<i64>().ok()
        } else {
            None
        }
    } else if scale <= 19 && integral.len() + scale as usize <= 20 {
        integral.extend(std::iter::repeat_n('0', scale as usize));
        integral.parse::<i64>().ok()
    } else {
        None
    };
    if let Some(value) = exact {
        return Some(if let Ok(value) = i8::try_from(value) {
            NbtValue::Byte(value)
        } else if let Ok(value) = i16::try_from(value) {
            NbtValue::Short(value)
        } else if let Ok(value) = i32::try_from(value) {
            NbtValue::Int(value)
        } else {
            NbtValue::Long(value)
        });
    }
    let value = text.parse::<f64>().ok()?;
    let narrowed = value as f32;
    Some(if f64::from(narrowed) == value {
        NbtValue::Float(narrowed)
    } else {
        NbtValue::Double(value)
    })
}

fn nbt_to_json(value: &NbtValue) -> Json {
    match value {
        NbtValue::String(v) => Json::String(v.clone()),
        NbtValue::Compound(map) => Json::Object(JsonObject(
            map.iter()
                .map(|(k, v)| (k.clone(), nbt_to_json(v)))
                .collect(),
        )),
        NbtValue::List(list) => Json::Array(list.iter().map(nbt_to_json).collect()),
        NbtValue::Byte(v) => Json::Number(v.to_string()),
        NbtValue::Short(v) => Json::Number(v.to_string()),
        NbtValue::Int(v) => Json::Number(v.to_string()),
        NbtValue::Long(v) => Json::Number(v.to_string()),
        NbtValue::Float(v) => {
            if v.is_finite() {
                Json::Number(v.to_string())
            } else {
                Json::Null
            }
        }
        NbtValue::Double(v) => {
            if v.is_finite() {
                Json::Number(v.to_string())
            } else {
                Json::Null
            }
        }
        NbtValue::ByteArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
        NbtValue::IntArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
        NbtValue::LongArray(v) => {
            Json::Array(v.iter().map(|v| Json::Number(v.to_string())).collect())
        }
    }
}
fn migrate_legacy_hover(value: &mut NbtValue) {
    match value {
        NbtValue::List(values) => {
            for value in values.iter_mut() {
                migrate_legacy_hover(value)
            }
        }
        NbtValue::Compound(root) => {
            if let Some(event) = root.get_map_mut("hoverEvent") {
                let action = event.get_java_string("action").and_then(nbt::JavaString::as_str).unwrap_or("").to_owned();
                if matches!(action.as_str(), "show_text" | "show_item" | "show_entity") {
                    if let Some(legacy) = event.take("value") {
                        if action == "show_text" {
                            event.set_generic("contents", legacy)
                        } else if let NbtValue::String(text) = legacy {
                            match crate::nbt::snbt::parse_compound(&text) {
                                Ok(mut data) => {
                                    if action == "show_entity" {
                                        data.retain(|key, _| {
                                            matches!(key.as_str(), Some("name" | "type" | "id"))
                                        });
                                        if let Some(name) = data.get_mut("name") {
                                            if let NbtValue::String(text) = name {
                                                if let Ok(json) = crate::json::parse_lenient(&*text)
                                                {
                                                    if let Some(parsed) = json_to_nbt(json) {
                                                        *name = parsed;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    event.set_map("contents", data);
                                }
                                // Upstream removes the invalid legacy value, logs,
                                // and keeps browsing valid surrounding content.
                                Err(_) => {}
                            }
                        }
                    }
                }
            }
            for key in ["extra", "with"] {
                if let Some(NbtValue::List(values)) = root.get_mut(key) {
                    for value in values.iter_mut() {
                        migrate_legacy_hover(value)
                    }
                }
            }
            if let Some(value) = root.get_mut("separator") {
                migrate_legacy_hover(value)
            }
            if let Some(event) = root.get_map_mut("hoverEvent") {
                match event.get_java_string("action").and_then(nbt::JavaString::as_str) {
                    Some("show_text") => {
                        if let Some(value) = event.get_mut("contents") {
                            migrate_legacy_hover(value)
                        }
                    }
                    Some("show_entity") => {
                        if let Some(value) = event
                            .get_map_mut("contents")
                            .and_then(|c| c.get_mut("name"))
                        {
                            migrate_legacy_hover(value)
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}
/// The component schema owns every nested text/identity path in both directions.
/// Direct traversal visits already-decoded JSON children without decoding literal strings again.
#[derive(Clone, Copy)]
pub(super) enum TextSchema {
    NestedHover,
    FlatHover,
}

pub(super) fn walk_text(
    reg: &Registry,
    value: &mut NbtValue,
    from: EncodedVersion,
    to: EncodedVersion,
    schema: TextSchema,
) {
    visit_text(reg, value, from, to, schema, false);
}

fn direct_walk(reg: &Registry, value: &mut NbtValue, from: EncodedVersion, to: EncodedVersion) {
    visit_text(reg, value, from, to, TextSchema::NestedHover, true);
}

fn visit_text(
    reg: &Registry,
    value: &mut NbtValue,
    from: EncodedVersion,
    to: EncodedVersion,
    schema: TextSchema,
    direct: bool,
) {
    let child = |value: &mut NbtValue| {
        if direct {
            visit_text(reg, value, from, to, schema, true);
        } else {
            reg.text_component.convert_value(reg, value, from, to);
        }
    };
    let root = match value {
        NbtValue::List(values) => {
            for value in values.iter_mut() {
                child(value);
            }
            return;
        }
        NbtValue::Compound(root) => root,
        _ => return,
    };
    for key in ["extra", "with"] {
        if let Some(values) = root.get_list_unchecked_mut(key) {
            for value in values.iter_mut() {
                child(value);
            }
        }
    }
    if let Some(value) = root.get_mut("separator") {
        child(value);
    }
    let (hover_key, click_key, command_key) = match schema {
        TextSchema::NestedHover => ("hoverEvent", "clickEvent", "value"),
        TextSchema::FlatHover => ("hover_event", "click_event", "command"),
    };
    if let Some(event) = root.get_map_mut(click_key) {
        if matches!(
            event.get_java_string("action").and_then(nbt::JavaString::as_str),
            Some("run_command" | "suggest_command")
        ) {
            convert(
                reg,
                &reg.dataconverter_custom_type_command,
                event,
                command_key,
                from,
                to,
            );
        }
    }
    let Some(event) = root.get_map_mut(hover_key) else {
        return;
    };
    match event.get_java_string("action").and_then(nbt::JavaString::as_str) {
        Some("show_text") => {
            let key = match schema {
                TextSchema::NestedHover => "contents",
                TextSchema::FlatHover => "value",
            };
            if let Some(value) = event.get_mut(key) {
                child(value);
            }
        }
        Some("show_item") => match schema {
            TextSchema::NestedHover => {
                if matches!(event.get("contents"), Some(NbtValue::String(_))) {
                    convert_value(&reg.item_name, event, "contents", from, to);
                } else {
                    convert(reg, &reg.item_stack, event, "contents", from, to);
                }
            }
            TextSchema::FlatHover => reg.item_stack.convert(reg, event, from, to),
        },
        Some("show_entity") => {
            let (contents, id) = match schema {
                TextSchema::NestedHover => (event.get_map_mut("contents"), "type"),
                TextSchema::FlatHover => (Some(event), "id"),
            };
            if let Some(contents) = contents {
                convert_value(&reg.entity_name, contents, id, from, to);
                if let Some(value) = contents.get_mut("name") {
                    child(value);
                }
            }
        }
        _ => {}
    }
}

fn particle(text: &str) -> NbtMap {
    let (name, args) = text.split_once(' ').unwrap_or((text, ""));
    let name = correct_namespace(name);
    let mut out = NbtMap::new();
    out.set_string("type", &name);
    if args.is_empty() {
        return out;
    }
    let words: Vec<_> = args.splitn(8, ' ').collect();
    let floats = |count: usize| {
        words
            .iter()
            .take(count)
            .map(|v| v.parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .ok()
    };
    match name.as_str() {
        "minecraft:item" => {
            // 26.4 edits `ParticleUnflatteningFix.updateItem` in place: the text after the id's `{` is no longer
            // parsed as the item's tag, so the particle's item is the bare id.
            let id = args.find('{').map_or(args, |i| &args[..i]);
            let mut item = NbtMap::new();
            item.set_string("id", correct_namespace(id));
            item.set_i32("Count", 1);
            out.set_map("item", item);
        }
        "minecraft:block"
        | "minecraft:block_marker"
        | "minecraft:falling_dust"
        | "minecraft:dust_pillar" => {
            let (id, props) = args
                .find('[')
                .map(|i| (&args[..i], Some(&args[i + 1..])))
                .unwrap_or((args, None));
            let mut state = NbtMap::new();
            state.set_string("Name", correct_namespace(id));
            if let Some(props) = props
                .and_then(|p| p.strip_suffix(']'))
                .and_then(parse_properties)
            {
                if !props.is_empty() {
                    state.set_map("Properties", props)
                }
            }
            out.set_map("block_state", state);
        }
        "minecraft:dust" | "minecraft:dust_color_transition" => {
            let transition = name == "minecraft:dust_color_transition";
            if let Some(v) = floats(if transition { 7 } else { 4 }) {
                if v.len() >= if transition { 7 } else { 4 } {
                    out.set_list(
                        if transition { "from_color" } else { "color" },
                        v[..3]
                            .iter()
                            .copied()
                            .map(NbtValue::Float)
                            .collect::<Vec<_>>(),
                    );
                    out.set_f32("scale", v[3]);
                    if transition {
                        out.set_list(
                            "to_color",
                            v[4..7]
                                .iter()
                                .copied()
                                .map(NbtValue::Float)
                                .collect::<Vec<_>>(),
                        );
                    }
                }
            }
        }
        "minecraft:sculk_charge" => {
            if let Some(value) = words.first().and_then(|v| v.parse::<f32>().ok()) {
                out.set_f32("roll", value)
            }
        }
        "minecraft:shriek" => {
            if let Some(value) = words.first().and_then(|v| v.parse::<i32>().ok()) {
                out.set_i32("delay", value)
            }
        }
        "minecraft:vibration" => {
            if words.len() >= 4 {
                if let (Ok(x), Ok(y), Ok(z), Ok(t)) = (
                    words[0].parse::<f64>(),
                    words[1].parse::<f64>(),
                    words[2].parse::<f64>(),
                    words[3].parse::<i32>(),
                ) {
                    let mut dest = NbtMap::new();
                    dest.set_string("type", "minecraft:block");
                    dest.set_list(
                        "pos",
                        [x, y, z]
                            .into_iter()
                            .map(|v| NbtValue::Int(v.floor() as i32))
                            .collect::<Vec<_>>(),
                    );
                    out.set_map("destination", dest);
                    out.set_i32("arrival_in_ticks", t);
                }
            }
        }
        _ => {}
    }
    out
}
fn parse_properties(text: &str) -> Option<NbtMap> {
    struct Reader<'a> {
        text: &'a str,
        at: usize,
    }
    impl Reader<'_> {
        fn whitespace(&mut self) {
            while self
                .text
                .as_bytes()
                .get(self.at)
                .is_some_and(u8::is_ascii_whitespace)
            {
                self.at += 1;
            }
        }
        fn take(&mut self, expected: u8) -> Option<()> {
            self.whitespace();
            if self.text.as_bytes().get(self.at) == Some(&expected) {
                self.at += 1;
                Some(())
            } else {
                None
            }
        }
        fn string(&mut self) -> Option<nbt::JavaString> {
            self.whitespace();
            let start = self.at;
            let first = *self.text.as_bytes().get(start)?;
            if matches!(first, b'\'' | b'"') {
                self.at += 1;
                let mut escaped = false;
                while let Some(&byte) = self.text.as_bytes().get(self.at) {
                    self.at += 1;
                    if escaped {
                        if byte != first && byte != b'\\' {
                            return None;
                        }
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == first {
                        return match crate::nbt::snbt::parse(&self.text[start..self.at]).ok()? {
                            NbtValue::String(value) => Some(value),
                            _ => None,
                        };
                    }
                }
                None
            } else {
                while self.text.as_bytes().get(self.at).is_some_and(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+')
                }) {
                    self.at += 1;
                }
                (self.at > start).then(|| self.text[start..self.at].into())
            }
        }
    }
    let mut reader = Reader { text, at: 0 };
    let mut properties = NbtMap::new();
    reader.whitespace();
    if reader.at == text.len() {
        return Some(properties);
    }
    loop {
        let key = reader.string()?;
        reader.take(b'=')?;
        let value = reader.string()?;
        properties.insert(key, NbtValue::String(value));
        reader.whitespace();
        if reader.at == text.len() {
            return Some(properties);
        }
        reader.take(b',')?;
    }
}

/// THE accepted `ItemStackTemplate` representation (`ItemStackTemplate.CODEC`, the item particle's option): a stack
/// map, or a bare item identifier meaning one of that item. Walked as the shape it has — the identifier through the
/// item-name type, the map through the item-stack type — so a renamed item follows its migrations either way.
pub(crate) fn convert_item_template(reg: &Registry, data: &mut NbtMap, path: &str, from: EncodedVersion, to: EncodedVersion) {
    if matches!(data.get(path), Some(NbtValue::String(_))) {
        convert_value(&reg.item_name, data, path, from, to);
    } else {
        convert(reg, &reg.item_stack, data, path, from, to);
    }
}

/// The item a template holds and its legacy tag, if any: a bare identifier or a stack map's `id`.
fn item_template(value: &NbtValue) -> Option<(&str, Option<&NbtMap>)> {
    match value {
        NbtValue::String(id) => Some((id.as_str()?, None)),
        NbtValue::Compound(stack) => Some((stack.get_java_string("id").and_then(nbt::JavaString::as_str)?, stack.get_map("tag"))),
        _ => None,
    }
}

/// `ExtraCodecs.RGB_COLOR_CODEC`: a packed `0xRRGGBB` int (the primary encoding) or a three-number vector, as the
/// `0..1` channels `ARGB.vector3fFromRGB24` gives.
fn rgb_color(value: &NbtValue) -> Option<[f32; 3]> {
    if let Some(packed) = value.as_number().filter(|_| !matches!(value, NbtValue::Float(_) | NbtValue::Double(_))) {
        let rgb = packed.int_value();
        return Some([(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff].map(|c| c as f32 / 255.0));
    }
    crate::codec::fixed_doubles::<3>(value).map(|v| v.map(|c| c as f32))
}

/// Whether `text` is an unquoted word of the legacy argument reader (`StringReader.isAllowedInUnquotedString`).
fn is_bare_word(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
}

/// A value of the legacy particle argument (`StringReader.readString`): bare when it is an unquoted word, quoted
/// otherwise.
fn argument_word(text: &nbt::JavaString) -> Option<String> {
    match text.as_str() {
        Some(word) if is_bare_word(word) => Some(word.to_owned()),
        _ => crate::nbt::snbt::to_snbt(&NbtValue::String(text.clone())).as_str().map(str::to_owned),
    }
}

/// The legacy (pre-1.20.5) particle text for a canonical particle. Each option is first decoded through its
/// codec's accepted alternatives (a packed or vector color, an int-stream or list position, a bare or stacked item
/// template); an option the particle requires that cannot be decoded is a reported loss, never counted as
/// represented, and so is any option the legacy text has no place for.
fn reverse_particle(map: &NbtMap) -> Option<String> {
    use super::java_text::java_float_to_string;
    let name = map.get_java_string("type").and_then(nbt::JavaString::as_str)?;
    let mut out = name.to_owned();
    let mut handled: Vec<&str> = vec!["type"];
    let mut append = |text: String| {
        out.push(' ');
        out.push_str(&text);
    };
    let mut required = |keys: &[&'static str], text: Option<String>, append: &mut dyn FnMut(String)| {
        handled.extend_from_slice(keys);
        match text {
            Some(text) => append(text),
            None => report_loss(
                3818,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                format!("{name} particle option {} could not be read for its legacy form", keys.join("/")),
            ),
        }
    };
    match name {
        "minecraft:item" => {
            let text = map.get("item").and_then(item_template).and_then(|(id, tag)| {
                let mut text = id.to_owned();
                if let Some(tag) = tag {
                    text.push_str(crate::nbt::snbt::compound_to_snbt(tag).as_str()?);
                }
                Some(text)
            });
            required(&["item"], text, &mut append);
        }
        "minecraft:block" | "minecraft:block_marker" | "minecraft:falling_dust" | "minecraft:dust_pillar" => {
            let text = map.get_map("block_state").and_then(|state| {
                let mut text = state.get_java_string("Name").and_then(nbt::JavaString::as_str)?.to_owned();
                if let Some(props) = state.get_map("Properties") {
                    // The block-state argument grammar: `name[key=value,...]`, unquoted words.
                    text.push('[');
                    for (i, (k, v)) in props.iter().enumerate() {
                        if i > 0 {
                            text.push(',');
                        }
                        // A property name is read unquoted.
                        text.push_str(k.as_str().filter(|k| is_bare_word(k))?);
                        text.push('=');
                        text.push_str(&argument_word(v.as_java_string()?)?);
                    }
                    text.push(']');
                }
                Some(text)
            });
            required(&["block_state"], text, &mut append);
        }
        "minecraft:dust" | "minecraft:dust_color_transition" => {
            let transition = name == "minecraft:dust_color_transition";
            let key = if transition { "from_color" } else { "color" };
            let words = |c: [f32; 3]| c.map(java_float_to_string).join(" ");
            let first = map.get(key).and_then(rgb_color);
            let scale = map.get("scale").and_then(ValueExt::as_float);
            let mut text = first.zip(scale).map(|(color, scale)| format!("{} {}", words(color), java_float_to_string(scale)));
            if transition {
                text = text.zip(map.get("to_color").and_then(rgb_color)).map(|(text, to)| format!("{text} {}", words(to)));
            }
            let keys: &[&'static str] = if transition { &["from_color", "scale", "to_color"] } else { &["color", "scale"] };
            required(keys, text, &mut append);
        }
        "minecraft:sculk_charge" => {
            let text = map.get("roll").and_then(ValueExt::as_float).map(java_float_to_string);
            required(&["roll"], text, &mut append);
        }
        "minecraft:shriek" => {
            let text = map.get("delay").and_then(crate::codec::int).map(|v| v.to_string());
            required(&["delay"], text, &mut append);
        }
        "minecraft:vibration" => {
            handled.extend(["destination", "arrival_in_ticks"]);
            if let Some(dest) = map.get_map("destination") {
                if dest.get_java_string("type").and_then(nbt::JavaString::as_str).and_then(super::helpers::identifier_parts) == Some(("minecraft", "block")) {
                    // `BlockPos.CODEC` is an int stream: an int array as saved, or a list.
                    match dest.get("pos").and_then(crate::codec::fixed_ints::<3>) {
                        Some([x, y, z]) => append(format!("{x} {y} {z} {}", map.get_int("arrival_in_ticks").unwrap_or(0))),
                        None => report_loss(3818, LossKind::UnsupportedInTarget, Severity::Loss, "vibration particle destination position could not be read for its legacy form"),
                    }
                } else {
                    report_loss(
                        3818,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "Legacy vibration particles cannot target an entity",
                    );
                }
            } else {
                report_loss(3818, LossKind::UnsupportedInTarget, Severity::Loss, "vibration particle has no destination for its legacy form");
            }
        }
        _ => {}
    }
    if map.iter().any(|(key, _)| !handled.iter().any(|known| key == *known)) {
        report_loss(
            3818,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            "Particle options have no pre-1.20.5 flat representation",
        );
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::registry::{ConversionType, convert_data, convert_value as convert_root};
    use super::*;

    fn component(text: &str) -> NbtValue {
        NbtValue::String(text.into())
    }

    #[test]
    fn gson_style_legacy_components_keep_their_formatting() {
        let mut text = component("{text:'Legacy',bold:TRUE,with:[{text:'arg'}]}");
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let root = text.as_compound_ref().unwrap();
        assert_eq!(root.get_java_string("text").and_then(nbt::JavaString::as_str), Some("Legacy"));
        assert_eq!(root.get_boolean("bold"), Some(true));
        assert_eq!(
            root.get_list_unchecked("with").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("text").and_then(nbt::JavaString::as_str),
            Some("arg")
        );
    }

    #[test]
    fn numeric_and_boolean_text_list_entries_become_literals_without_changing_properties() {
        let mut text =
            component(r#"[true,1.5,{"translate":"key","with":[false,2.0],"color":123}]"#);
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let NbtValue::List(list) = text else { panic!() };
        assert_eq!(list[0].as_string(), Some("true"));
        assert_eq!(list[1].as_string(), Some("1.5"));
        let translation = list[2].as_compound_ref().unwrap();
        assert_eq!(
            translation.get_list_unchecked("with").unwrap()[0].as_string(),
            Some("false")
        );
        assert_eq!(translation.get_list_unchecked("with").unwrap()[1].as_string(), Some("2"));
        assert_eq!(translation.get_int("color"), Some(123));
    }

    #[test]
    fn translation_arguments_migrate_hover_events_and_round_trip_as_components() {
        let mut text = component(
            r#"{"translate":"key","with":[{"text":"argument","hoverEvent":{"action":"show_text","value":{"text":"tip"}}}]}"#,
        );
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let root = text.as_compound_ref().unwrap();
        let argument = root.get_list_unchecked("with").unwrap()[0].as_compound_ref().unwrap();
        let tip = argument
            .get_map("hover_event")
            .unwrap()
            .get_map("value")
            .unwrap();
        assert_eq!(tip.get_java_string("text").and_then(nbt::JavaString::as_str), Some("tip"));
        assert!(!argument.has_key("hoverEvent"));
        convert_root(ConversionType::TextComponent, &mut text, 4292, 4189).unwrap();
        let json = crate::json::parse(text.as_string().unwrap()).unwrap();
        let Json::Array(arguments) = json.get("with").unwrap() else {
            panic!()
        };
        assert!(arguments[0].get("hoverEvent").is_some());
        assert!(arguments[0].get("hover_event").is_none());
        assert!(matches!(arguments[0].get("text"), Some(Json::String(_))));
    }

    #[test]
    fn entity_hover_name_is_walked_inside_contents_in_both_directions() {
        let mut text = component(
            r#"{"text":"outer","hoverEvent":{"action":"show_entity","contents":{"type":"minecraft:pig","id":"00000000-0000-0000-0000-000000000001","name":{"text":"Pig","hoverEvent":{"action":"show_text","contents":{"text":"nested"}}}}}}"#,
        );
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let hover = text
            .as_compound_ref()
            .unwrap()
            .get_map("hover_event")
            .unwrap();
        let name = hover.get_map("name").unwrap();
        assert!(name.has_key("hover_event"));
        assert!(!name.has_key("hoverEvent"));
        convert_root(ConversionType::TextComponent, &mut text, 4292, 4189).unwrap();
        let json = crate::json::parse(text.as_string().unwrap()).unwrap();
        let name = json
            .get("hoverEvent")
            .unwrap()
            .get("contents")
            .unwrap()
            .get("name")
            .unwrap();
        assert!(name.get("hoverEvent").is_some());
        assert!(name.get("hover_event").is_none());
    }

    #[test]
    fn legacy_entity_hover_decodes_json_name_before_flattening() {
        let mut text = component(
            r#"{"text":"outer","hoverEvent":{"action":"show_entity","value":"{type:'minecraft:pig',id:'00000000-0000-0000-0000-000000000001',name:'{\"text\":\"Pig\"}'}"}}"#,
        );
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let name = text
            .as_compound_ref()
            .unwrap()
            .get_map("hover_event")
            .unwrap()
            .get_map("name")
            .unwrap();
        assert_eq!(name.get_java_string("text").and_then(nbt::JavaString::as_str), Some("Pig"));
    }

    #[test]
    fn entity_hover_identity_conversion_uses_contents_and_preserves_uuid() {
        use super::super::version::encode_versions;
        let mut text = NbtValue::Compound(NbtMap::new());
        let root = text.as_compound_mut().unwrap();
        let mut contents = NbtMap::new();
        contents.set_string("type", "minecraft:salmon_mob");
        contents.set_string("id", "uuid");
        let mut hover = NbtMap::new();
        hover.set_string("action", "show_entity");
        hover.set_map("contents", contents);
        root.set_map("hoverEvent", hover);
        walk_text(
            registry(),
            &mut text,
            encode_versions(1485, 0),
            encode_versions(1486, i32::MAX),
            TextSchema::NestedHover,
        );
        let contents = text
            .as_compound_ref()
            .unwrap()
            .get_map("hoverEvent")
            .unwrap()
            .get_map("contents")
            .unwrap();
        assert_eq!(contents.get_java_string("type").and_then(nbt::JavaString::as_str), Some("minecraft:salmon"));
        assert_eq!(contents.get_java_string("id").and_then(nbt::JavaString::as_str), Some("uuid"));
    }

    #[test]
    fn bed_retirement_removes_only_obsolete_payload_and_preserves_blocks() {
        use crate::model::{BlockEntity, BlockState, Metadata, Schematic};
        let mut chest = NbtMap::new();
        chest.set_string("CustomName", "Storage");
        let chest = BlockEntity {
            pos: [1, 0, 0],
            id: "minecraft:chest".into(),
            nbt: chest,
        };
        let mut s = Schematic {
            meta: Metadata {
                data_version: Some(4884),
                ..Metadata::default()
            },
            palette: vec![
                BlockState::new("minecraft:red_bed"),
                BlockState::new("minecraft:chest"),
            ],
            block_entities: vec![
                BlockEntity {
                    pos: [0, 0, 0],
                    id: "minecraft:bed".into(),
                    nbt: NbtMap::new(),
                },
                chest.clone(),
            ],
            ..Schematic::default()
        };
        s.cells.push(0, 0, 0, 0);
        s.cells.push(1, 0, 0, 1);
        let cells = s.cells.clone();
        let states = s.palette.clone();
        crate::convert::convert_to(&mut s, 4884).unwrap();
        assert_eq!(s.block_entities.len(), 2);
        crate::convert::convert_to(&mut s, 4885).unwrap();
        assert_eq!(s.block_entities, vec![chest]);
        assert_eq!(s.cells, cells);
        assert_eq!(s.palette, states);
    }
    #[test]
    fn malformed_legacy_hover_snbt_does_not_reject_surrounding_content() {
        let mut text = NbtValue::String(
            r#"{"text":"valid","hoverEvent":{"action":"show_item","value":"{broken"}}"#.into(),
        );
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4290).unwrap();
        let NbtValue::Compound(root) = text else {
            panic!()
        };
        assert_eq!(root.get_java_string("text").and_then(nbt::JavaString::as_str), Some("valid"));
        let hover = root.get_map("hoverEvent").unwrap();
        assert!(!hover.has_key("value"));
        assert!(!hover.has_key("contents"));
    }
    #[test]
    fn json_numbers_keep_exact_integral_values_and_null_properties_are_omitted() {
        assert_eq!(
            json_number("9223372036854775807.0"),
            Some(NbtValue::Long(i64::MAX))
        );
        assert_eq!(json_number("1.0"), Some(NbtValue::Byte(1)));
        assert_eq!(json_number("-12e2"), Some(NbtValue::Short(-1200)));
        assert_eq!(json_number("1e-1"), Some(NbtValue::Double(0.1)));
        let mut text = NbtValue::String(r#"{"text":"ok","color":null}"#.into());
        convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
        let NbtValue::Compound(root) = text else {
            panic!()
        };
        assert_eq!(root.get_java_string("text").and_then(nbt::JavaString::as_str), Some("ok"));
        assert!(!root.has_key("color"));
    }

    #[test]
    fn decimal_scale_does_not_round_exact_long_values_or_change_zero_tags() {
        for (source, expected) in [
            ("0.00009223372036854775807e23", i64::MAX),
            ("-0.00009223372036854775808e23", i64::MIN),
            ("0.0000000000000000000001e40", 1_000_000_000_000_000_000),
        ] {
            assert_eq!(
                json_number(source),
                Some(NbtValue::Long(expected)),
                "{source}"
            );
            let mut text = component(&format!("[{source}]"));
            convert_root(ConversionType::TextComponent, &mut text, 4189, 4292).unwrap();
            let NbtValue::List(values) = text else {
                panic!()
            };
            assert_eq!(values[0].as_string(), Some(expected.to_string().as_str()));
        }
        for zero in ["0e-1000", "-0.000000000000000000000000000000", "0e1000"] {
            assert_eq!(json_number(zero), Some(NbtValue::Byte(0)), "{zero}");
        }
    }
    #[test]
    fn separate_entity_chunk_walks_each_entity_and_keeps_container_fields() {
        let mut fish = NbtMap::new();
        fish.set_string("id", "minecraft:salmon_mob");
        let mut chunk = NbtMap::new();
        chunk.set_generic("Position", NbtValue::IntArray(vec![-1, 3]));
        chunk.set_list("Entities", vec![NbtValue::Compound(fish)]);
        convert_data(ConversionType::EntityChunk, &mut chunk, 1485, 1486).unwrap();
        let NbtValue::Compound(fish) = &chunk.get_list_unchecked("Entities").unwrap()[0] else {
            panic!()
        };
        assert_eq!(fish.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:salmon"));
        assert_eq!(
            chunk.get("Position"),
            Some(&NbtValue::IntArray(vec![-1, 3]))
        );
    }
    #[test]
    fn json_components_become_real_nbt_in_names_books_and_nested_lists() {
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:written_book");
        item.set_i32("count", 1);
        let mut components = NbtMap::new();
        components.set_string(
            "minecraft:custom_name",
            r#"{"text":"Book","extra":[{"text":"!","bold":"true"}]}"#,
        );
        let mut book = NbtMap::new();
        book.set_list(
            "pages",
            vec![NbtValue::String(
                r#"[{"text":"first"},{"text":"second","italic":"true"}]"#.into(),
            )],
        );
        components.set_map("minecraft:written_book_content", book);
        item.set_map("components", components);
        convert_data(ConversionType::ItemStack, &mut item, 4189, 4292).unwrap();
        let c = item.get_map("components").unwrap();
        let name = c.get_map("minecraft:custom_name").unwrap();
        assert_eq!(name.get_java_string("text").and_then(nbt::JavaString::as_str), Some("Book"));
        let NbtValue::Compound(extra) = &name.get_list_unchecked("extra").unwrap()[0] else {
            panic!()
        };
        assert_eq!(extra.get("bold"), Some(&NbtValue::Byte(1)));
        let NbtValue::List(pages) = &c
            .get_map("minecraft:written_book_content")
            .unwrap()
            .get_list_unchecked("pages")
            .unwrap()[0]
        else {
            panic!()
        };
        let NbtValue::Compound(second) = &pages[1] else {
            panic!()
        };
        assert_eq!(second.get("italic"), Some(&NbtValue::Byte(1)));
        convert_data(ConversionType::ItemStack, &mut item, 4292, 4189).unwrap();
        let name = item
            .get_map("components")
            .unwrap()
            .get_java_string("minecraft:custom_name").and_then(nbt::JavaString::as_str)
            .unwrap();
        let json = crate::json::parse(name).unwrap();
        let Json::Array(extra) = json.get("extra").unwrap() else {
            panic!()
        };
        assert!(
            matches!(extra[0], Json::Object(_)),
            "nested components must not become double-encoded JSON strings"
        );
    }
    #[test]
    fn legacy_hover_snbt_reaches_item_component_conversion() {
        let mut value=NbtValue::String(r#"{"text":"hover","hoverEvent":{"action":"show_item","value":"{id:'minecraft:stone',count:1}"}}"#.into());
        convert_root(ConversionType::TextComponent, &mut value, 4189, 4292).unwrap();
        let NbtValue::Compound(root) = value else {
            panic!()
        };
        let hover = root.get_map("hover_event").unwrap();
        assert_eq!(hover.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:stone"));
        assert!(!hover.has_key("value"));
    }
    #[test]
    fn particle_string_is_upgraded_and_nested_item_uses_registry() {
        let mut value =
            NbtValue::String("item minecraft:stone{display:{Name:'{\"text\":\"Rock\"}'}}".into());
        convert_root(ConversionType::Particle, &mut value, 3700, 4292).unwrap();
        let NbtValue::Compound(root) = &value else {
            panic!()
        };
        let item = root.get_map("item").unwrap();
        assert_eq!(item.get_int("count"), Some(1));
        assert_eq!(item.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:stone"));
        // 26.4's `ParticleUnflatteningFix` no longer reads the legacy text's item tag.
        assert!(item.get_map("components").is_none_or(|components| !components.has_key("minecraft:custom_name")));
        convert_root(ConversionType::Particle, &mut value, 4292, 3700).unwrap();
        assert!(matches!(value, NbtValue::String(_)));
    }
    #[test]
    fn particle_vectors_vibration_and_properties_follow_reference() {
        let dust = particle("dust_color_transition 1 0.5 0 2 0 0.5 1");
        assert_eq!(dust.get_double("scale"), Some(2.0));
        assert_eq!(dust.get_list_unchecked("to_color").unwrap().len(), 3);
        let block = particle("block stone[\"axis\" = \"x\", waterlogged=false]");
        assert_eq!(
            block
                .get_map("block_state")
                .unwrap()
                .get_map("Properties")
                .unwrap()
                .get_java_string("axis").and_then(nbt::JavaString::as_str),
            Some("x")
        );
        let vib = particle("vibration -0.2 64.9 3.1 4");
        assert_eq!(
            vib.get_map("destination").unwrap().get_list_unchecked("pos").unwrap()[0],
            NbtValue::Int(-1)
        );
    }
    #[test]
    fn dynamic_engine_interleaves_compound_and_scalar_steps_without_copying() {
        use super::super::engine::DataType;
        use super::super::version::encode_versions;
        let mut ty = DataType::new("TestDynamic");
        ty.add_value_converter(
            100,
            0,
            Box::new(|value, _, _| {
                if let NbtValue::String(name) = value {
                    let mut map = NbtMap::new();
                    map.set_string("text", name.clone());
                    *value = NbtValue::Compound(map);
                }
            }),
        );
        ty.add_structure_converter(
            101,
            0,
            Box::new(|map, _, _| map.set_bool("converted", true)),
        );
        ty.finalize();
        let mut value = NbtValue::String("hello".into());
        ty.convert_value(
            registry(),
            &mut value,
            encode_versions(99, 0),
            encode_versions(101, 0),
        );
        let NbtValue::Compound(map) = value else {
            panic!()
        };
        assert_eq!(map.get_java_string("text").and_then(nbt::JavaString::as_str), Some("hello"));
        assert_eq!(map.get("converted"), Some(&NbtValue::Byte(1)));
    }
}
