//! Reusable converter helpers — the rename infrastructure that the bulk of the
//! version files (bucket A in the findings) are built on, plus the value-rename
//! primitive. Ported from `converters/helpers/`, `converters/blockname/`,
//! `converters/itemname/`, `converters/entity/`.

use std::collections::HashMap;
use std::sync::Arc;

use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaText;

use super::engine::{Hook, MCValueType, ValueHook};
use super::registry::RegistryBuilder;
use super::types::MapExt;

/// A rename function: returns `Some(new_id)` to rename, `None` to leave as-is.
/// (Java models this as `Function<String,String>` returning the new name or
/// null.)
pub type Renamer = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A rename registration that knows *both* directions. The `register_*_rename`
/// helpers consume this and register a forward converter **and** its inverse, so
/// every table-driven rename (bucket A in the findings) is reversed for free —
/// without touching any of the ~90 `map_renamer(TABLE)` call sites, which now
/// produce a [`RenameSpec`] instead of a bare [`Renamer`].
pub enum RenameSpec {
    /// A static `(old, new)` table — the inverse is `(new, old)` (first-wins on
    /// the rare many-to-one collision).
    Pairs(&'static [(&'static str, &'static str)]),
    /// A bespoke forward closure with an explicit inverse. Constructed via
    /// [`RenameSpec::custom`]; a plain [`Renamer`] converts to this with a
    /// **no-op** reverse (the safe default when an inverse can't be derived).
    Custom { forward: Renamer, reverse: Renamer },
}

impl RenameSpec {
    /// A bespoke rename with an explicit inverse renamer.
    pub fn custom(forward: Renamer, reverse: Renamer) -> Self {
        RenameSpec::Custom { forward, reverse }
    }

    /// The forward (old -> new) renamer.
    pub fn forward(&self) -> Renamer {
        match self {
            RenameSpec::Pairs(pairs) => map_table_renamer(pairs.iter().map(|(o, n)| (*o, *n))),
            RenameSpec::Custom { forward, .. } => forward.clone(),
        }
    }

    /// The reverse (new -> old) renamer.
    pub fn reverse(&self) -> Renamer {
        match self {
            RenameSpec::Pairs(pairs) => map_table_renamer(pairs.iter().map(|(o, n)| (*n, *o))),
            RenameSpec::Custom { reverse, .. } => reverse.clone(),
        }
    }
}

impl From<Renamer> for RenameSpec {
    fn from(forward: Renamer) -> Self {
        // No safe automatic inverse for an opaque closure; default to a no-op
        // reverse (leave the value unchanged on downgrade). The two closure-based
        // rename sites that need a real inverse build a `RenameSpec::custom`.
        RenameSpec::Custom {
            forward,
            reverse: Arc::new(|_| None),
        }
    }
}

/// Build a renamer from `(from, to)` pairs, first-wins on duplicate `from` keys.
fn map_table_renamer(pairs: impl Iterator<Item = (&'static str, &'static str)>) -> Renamer {
    let mut map: HashMap<&'static str, &'static str> = HashMap::new();
    for (from, to) in pairs {
        map.entry(from).or_insert(to);
    }
    Arc::new(move |id: &str| map.get(id).map(|s| s.to_string()))
}

/// Build a rename spec from a static `(old, new)` table. The reverse engine
/// inverts the table automatically (see [`RenameSpec`]).
pub fn map_renamer(pairs: &'static [(&'static str, &'static str)]) -> RenameSpec {
    RenameSpec::Pairs(pairs)
}

/// Invert a rename table for reverse conversion. Panics in debug if the forward
/// table is not injective (two old ids map to one new id), which would make the
/// inverse ambiguous — those must be handled as lossy (bucket C).
pub fn invert_pairs(
    pairs: &'static [(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    let mut seen: HashMap<&'static str, &'static str> = HashMap::new();
    let mut out = Vec::with_capacity(pairs.len());
    for (old, new) in pairs {
        debug_assert!(
            seen.insert(*new, *old).is_none(),
            "non-injective rename table: {new} has multiple preimages"
        );
        out.push((*new, *old));
    }
    out
}

/// Build a value-rename converter closure from a renamer.
fn value_rename_converter(renamer: Renamer) -> super::engine::ValueConverter {
    Box::new(move |val: &mut NbtValue, _from, _to| {
        if let NbtValue::String(s) = val {
            if let Some(new) = s.as_str().and_then(|text| renamer(text)) {
                *s = new.into();
            }
        }
    })
}

/// Build a `{Name}`-field rename converter closure (for BLOCK_STATE).
fn name_field_rename_converter(renamer: Renamer) -> super::engine::Converter {
    Box::new(move |data: &mut NbtMap, _from, _to| {
        if let Some(name) = data.get_java_string("Name").and_then(nbt::JavaString::as_str).map(|s| s.to_string()) {
            if let Some(new) = renamer(&name) {
                data.set_string("Name", new);
            }
        }
    })
}

/// Build an `{id}`-field rename converter closure (for ENTITY).
fn id_field_rename_converter(renamer: Renamer) -> super::engine::Converter {
    Box::new(move |data: &mut NbtMap, _from, _to| {
        if let Some(id) = data.get_java_string("id").and_then(nbt::JavaString::as_str).map(|s| s.to_string()) {
            if let Some(new) = renamer(&id) {
                data.set_string("id", new);
            }
        }
    })
}

/// Build a flattened-blockstate-string rename converter closure (renames only
/// the block-name prefix before the first `[` / `{`).
fn flat_state_rename_converter(renamer: Renamer) -> super::engine::ValueConverter {
    Box::new(move |val: &mut NbtValue, _from, _to| {
        if let NbtValue::String(s) = val {
            if s.is_empty() {
                return;
            }
            let bytes = s.as_bytes();
            let end = bytes
                .iter()
                .enumerate()
                .find(|(index, byte)| *index > 0 && matches!(**byte, b'[' | b'{'))
                .map_or(bytes.len(), |(index, _)| index);
            if let Ok(name) = std::str::from_utf8(&bytes[..end]) {
                if let Some(new) = renamer(name) {
                    let rest = nbt::JavaString::from_wtf8(&bytes[end..])
                        .expect("admitted flat-state suffix");
                    *s = nbt::JavaString::concat(&[&new, &rest]);
                }
            }
        }
    })
}

/// `ConverterAbstractStringValueTypeRename.register` — register a value-type
/// rename converter (e.g. on ITEM_NAME / ENTITY_NAME / BLOCK_NAME / BIOME) and
/// its inverse for the reverse engine.
pub fn register_value_rename(
    ty: &mut MCValueType,
    version: i32,
    step: i32,
    spec: impl Into<RenameSpec>,
) {
    let spec = spec.into();
    ty.add_converter(version, step, value_rename_converter(spec.forward()));
    ty.add_reverse_converter(version, step, value_rename_converter(spec.reverse()));
}

/// `ConverterAbstractItemRename.register` — rename on ITEM_NAME (both directions).
pub fn register_item_rename(reg: &mut RegistryBuilder, version: i32, spec: impl Into<RenameSpec>) {
    register_value_rename(&mut reg.item_name, version, 0, spec);
}

/// `ConverterAbstractEntityRename.register` — rename the entity `id` field and
/// the ENTITY_NAME value type, plus the inverses.
pub fn register_entity_rename(
    reg: &mut RegistryBuilder,
    version: i32,
    spec: impl Into<RenameSpec>,
) {
    let spec = spec.into();
    reg.entity
        .add_structure_converter(version, 0, id_field_rename_converter(spec.forward()));
    reg.entity
        .add_reverse_converter(version, 0, id_field_rename_converter(spec.reverse()));
    register_value_rename(&mut reg.entity_name, version, 0, spec);
}

/// `ConverterAbstractBlockRename.register` — rename BLOCK_NAME, the BLOCK_STATE
/// `Name` field, and the FLAT_BLOCK_STATE string prefix, plus the inverses.
pub fn register_block_rename(reg: &mut RegistryBuilder, version: i32, spec: impl Into<RenameSpec>) {
    let spec = spec.into();

    register_value_rename(
        &mut reg.block_name,
        version,
        0,
        RenameSpec::custom(spec.forward(), spec.reverse()),
    );

    reg.block_state.add_structure_converter(
        version,
        0,
        name_field_rename_converter(spec.forward()),
    );
    reg.block_state
        .add_reverse_converter(version, 0, name_field_rename_converter(spec.reverse()));

    reg.flat_block_state
        .add_converter(version, 0, flat_state_rename_converter(spec.forward()));
    reg.flat_block_state.add_reverse_converter(
        version,
        0,
        flat_state_rename_converter(spec.reverse()),
    );
}

// --- namespace enforcement (hooks/DataHook*EnforceNamespaced) ---------------

/// `NamespaceUtil.correctNamespaceOrNull` — mirrors Java, which delegates to
/// `Identifier.tryParse(value)`: an unnamespaced *valid* path gains the
/// `minecraft:` namespace, an already-namespaced value is unchanged, and a value
/// that is **not a parseable resource location** (e.g. a CamelCase legacy id like
/// `Chest`) is left untouched (`tryParse` returns null → no change). Returns the
/// corrected string only when it actually differs from the input. An omitted
/// namespace (`stone` or `:stone`) defaults to `minecraft`, including empty paths.
pub fn correct_namespace_or_null(value: &str) -> Option<String> {
    let (namespace, path) = identifier_parts(value)?;
    // Canonical qualified names keep their allocation; only aliases need a new string.
    (value.find(':').is_none_or(|index| index == 0)).then(|| format!("{namespace}:{path}"))
}

/// `NamespaceUtil.correctNamespace` — `Identifier.tryParse(value)?.toString()`,
/// falling back to the original value when it does not parse as a resource
/// location. Mojang's `ResourceLocation` accepts `[a-z0-9._-]` in the namespace
/// and `[a-z0-9._/-]` in the path; an absent namespace defaults to `minecraft`.
pub fn correct_namespace(value: &str) -> String {
    match identifier_parts(value) {
        Some((namespace, path)) => format!("{namespace}:{path}"),
        None => value.to_string(),
    }
}

/// Port of `Identifier.tryBySeparator` / `Identifier.tryParse`: the `(namespace, path)` of a valid identifier,
/// with an omitted namespace defaulting to `minecraft`. Shared by every identifier reader.
pub(crate) fn identifier_parts(value: &str) -> Option<(&str, &str)> {
    let (namespace, path) = match value.find(':') {
        Some(0) => ("minecraft", &value[1..]),
        Some(i) => (&value[..i], &value[i + 1..]),
        None => ("minecraft", value),
    };
    if !is_valid_namespace(namespace) || !is_valid_path(path) {
        return None;
    }
    Some((namespace, path))
}

fn is_valid_namespace(namespace: &str) -> bool {
    namespace
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

fn is_valid_path(path: &str) -> bool {
    path.bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' | b'/'))
}

/// 26.4's `NamespacedSchema.ensureNamespaced`, used by the fixes 26.4 adds: it splits at the first `:` without
/// validating the identifier (`DUMMY` is kept as the game's placeholder). A leading `:` or no `:` takes the default
/// namespace. 26.3 and earlier read through `Identifier.tryParse` ([`correct_namespace`]); the two differ only for
/// text that is not an identifier.
pub fn ensure_namespaced(value: &str) -> String {
    match value.find(':') {
        _ if value == "DUMMY" => value.to_owned(),
        Some(0) => format!("minecraft{value}"),
        Some(_) => value.to_owned(),
        None => format!("minecraft:{value}"),
    }
}

/// `ExtraDataFixUtils.fixComponentsIds` (26.4): a component id fix also reaches the ids that name components
/// without holding them. Each `tooltip_display.hidden_components` entry and each removed-component key (`!id`) is
/// namespaced and passed through `manipulate` (which returns the ids the one becomes: itself, renamed, split or
/// none); with `rename_values`, so is every other component key, which then carries its value to each new id.
pub(crate) fn fix_component_ids(components: &mut NbtMap, manipulate: &dyn Fn(&str) -> Vec<String>, rename_values: bool) {
    if let Some(hidden) = components
        .get_map_mut("minecraft:tooltip_display")
        .and_then(|display| display.get_list_unchecked_mut("hidden_components"))
    {
        for entry in std::mem::take(hidden) {
            match entry.as_java_string().and_then(nbt::JavaString::as_str) {
                Some(id) => hidden.extend(manipulate(&ensure_namespaced(id)).into_iter().map(|id| NbtValue::String(id.into()))),
                None => hidden.push(entry),
            }
        }
    }
    for key in components.keys() {
        let Some(text) = key.as_str() else { continue };
        let ids = match text.strip_prefix('!') {
            Some(removed) => manipulate(&ensure_namespaced(removed)).into_iter().map(|id| format!("!{id}")).collect(),
            None if rename_values => manipulate(&ensure_namespaced(text)),
            None => continue,
        };
        if ids.len() == 1 && ids[0] == text {
            continue;
        }
        let Some(value) = components.take(&key) else { continue };
        for id in ids {
            components.set_generic(id, value.clone());
        }
    }
}

/// `DataHookEnforceNamespacedID` — pre-hook that namespaces the `id` (or other
/// path) field of a compound.
pub fn enforce_namespaced_id_hook(path: &'static str) -> Hook {
    Hook {
        pre: Some(Box::new(move |data, _from, _to| {
            if let Some(id) = data.get_java_string(path).and_then(nbt::JavaString::as_str).map(|s| s.to_string()) {
                if let Some(new) = correct_namespace_or_null(&id) {
                    data.set_string(path, new);
                }
            }
        })),
        post: None,
    }
}

/// `DataHookValueTypeEnforceNamespaced` — pre-hook that namespaces a value-type
/// string (block/item id).
pub fn enforce_namespaced_value_hook() -> ValueHook {
    ValueHook {
        pre: Some(Box::new(|val, _from, _to| {
            if let NbtValue::String(s) = val {
                if let Some(new) = s.as_str().and_then(correct_namespace_or_null) {
                    *s = new.into();
                }
            }
        })),
        post: None,
    }
}

// --- block positions (V4309 / V3807) ---------------------------------------

/// `V4309.makeBlockPosition` over the boxed `getNumber` reads of `x`/`y`/`z`: each coordinate's `intValue()`,
/// which truncates toward zero and saturates (`-0.5d` is 0), unlike NumericTag's floor. `None` when any
/// coordinate is absent or not a number.
pub(crate) fn make_block_position(data: &NbtMap, x: &str, y: &str, z: &str) -> Option<[i32; 3]> {
    let (x, y, z) = (data.get_number(x)?, data.get_number(y)?, data.get_number(z)?);
    Some([x.int_value(), y.int_value(), z.int_value()])
}

/// `V4309.convertBlockPosition`: move the three boxed coordinates into the `int[3]` at `to`; a missing or
/// non-numeric coordinate leaves the originals in place.
pub(crate) fn convert_block_position(data: &mut NbtMap, x: &str, y: &str, z: &str, to: &str) {
    let Some(position) = make_block_position(data, x, y, z) else {
        return;
    };
    data.take(x);
    data.take(y);
    data.take(z);
    data.set_generic(to, NbtValue::IntArray(position.to_vec()));
}

/// `V3807.flattenBlockPos`: a `{X,Y,Z}` compound at `path` whose coordinates are numbers becomes the `int[3]`
/// of their boxed `intValue()`s.
pub(crate) fn flatten_block_pos(data: &mut NbtMap, path: &str) {
    let Some(position) = data
        .get_map(path)
        .and_then(|position| make_block_position(position, "X", "Y", "Z"))
    else {
        return;
    };
    data.set_generic(path, NbtValue::IntArray(position.to_vec()));
}

// --- text-component helpers (ComponentUtils) --------------------------------

/// `ComponentUtils.createPlainTextComponent` — `{"text": text}` as stable JSON.
pub fn create_plain_text_component(text: impl JavaText) -> String {
    crate::json::to_string(&crate::json::Json::object([(
        "text",
        crate::json::Json::String(text.to_java_string()),
    )]))
}

/// `ComponentUtils.createTranslatableComponent` — `{"translate": key}` as JSON.
pub fn create_translatable_component(key: impl JavaText) -> String {
    crate::json::to_string(&crate::json::Json::object([(
        "translate",
        crate::json::Json::String(key.to_java_string()),
    )]))
}

/// `ComponentUtils.isValidJson` — whether the string parses as JSON.
pub fn is_valid_json(input: impl JavaText) -> bool {
    crate::json::parse_lenient(input).is_ok()
}

/// `ComponentUtils.convertFromLenient` — coerce a legacy lenient string into a
/// proper JSON text component: empty/"null" → `{"text":""}`; a value that looks
/// like JSON (matching quote/brace/bracket delimiters) is parsed — a JSON
/// primitive becomes `{"text": <its string>}`, anything else is re-emitted as
/// stable JSON; otherwise the raw string is wrapped as plain text.
pub fn convert_from_lenient(input: impl JavaText) -> String {
    if input.as_wtf8().is_empty() || input.as_wtf8() == b"null" {
        return create_plain_text_component("");
    }
    let bytes = input.as_wtf8();
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    let looks_json = (first == b'"' && last == b'"')
        || (first == b'{' && last == b'}')
        || (first == b'[' && last == b']');
    if looks_json {
        if let Ok(json) = crate::json::parse_lenient(&input) {
            if let crate::json::Json::String(s) = &json {
                return create_plain_text_component(s);
            }
            return crate::json::to_string(&json);
        }
    }
    create_plain_text_component(input)
}

/// The legacy lenient string an inverse converter writes for a JSON text `component`, so that the forward
/// [`convert_from_lenient`] (V101 sign lines, V165 book pages) reads it back as the same component. A component
/// that is only `{"text": s}` unwraps to the raw `s` when the lenient reading of `s` gives that component back
/// (`hello`); otherwise the component JSON itself is kept, which the lenient reader re-reads verbatim (`null`
/// would read as the empty component, and JSON-looking text such as `{"text":"x"}` would be parsed). Text that
/// is not JSON (forward never emits it) is foreign data and is kept as it is.
pub fn legacy_text_preimage(component: &nbt::JavaString) -> nbt::JavaString {
    let Ok(crate::json::Json::Object(object)) = crate::json::parse_lenient(component) else {
        return component.clone();
    };
    let raw = match (object.len(), object.get("text")) {
        (1, Some(crate::json::Json::String(raw))) => raw,
        _ => return component.clone(),
    };
    if convert_from_lenient(raw) == convert_from_lenient(component) {
        raw.clone()
    } else {
        component.clone()
    }
}

/// Replace an ASCII protocol spelling without reinterpreting surrounding authored Java text.
/// ASCII matches cannot cut a multi-byte WTF-8 code point.
pub fn replace_ascii_text(input: &nbt::JavaString, from: &str, to: &str) -> nbt::JavaString {
    debug_assert!(from.is_ascii() && to.is_ascii() && !from.is_empty());
    let mut bytes = Vec::new();
    let mut rest = input.as_bytes();
    while let Some(at) = rest
        .windows(from.len())
        .position(|part| part == from.as_bytes())
    {
        bytes.extend_from_slice(&rest[..at]);
        bytes.extend_from_slice(to.as_bytes());
        rest = &rest[at + from.len()..];
    }
    bytes.extend_from_slice(rest);
    nbt::JavaString::from_wtf8(&bytes).expect("replacement preserves admitted Java text")
}

#[cfg(test)]
mod java_text_tests {
    use super::*;

    #[test]
    fn identifier_canonicalization_matches_the_games_default_namespace() {
        for (input, canonical) in [
            ("stone", "minecraft:stone"),
            (":stone", "minecraft:stone"),
            ("", "minecraft:"),
            (":", "minecraft:"),
            ("minecraft:stone", "minecraft:stone"),
            ("custom:path", "custom:path"),
            ("Chest", "Chest"),
            (":INVALID", ":INVALID"),
            ("minecraft:stone:bad", "minecraft:stone:bad"),
        ] {
            assert_eq!(correct_namespace(input), canonical, "{input:?}");
            assert_eq!(
                correct_namespace_or_null(input),
                (input != canonical).then(|| canonical.to_owned()),
                "{input:?}"
            );
        }
    }

    #[test]
    fn default_namespace_aliases_reach_versioned_renames() {
        use super::super::registry::{ConversionType, convert_data, convert_value};
        let mut item = NbtValue::String(":cactus_green".into());
        convert_value(ConversionType::ItemName, &mut item, 1631, 1800).unwrap();
        assert_eq!(item, NbtValue::String("minecraft:green_dye".into()));
        let mut entity = NbtMap::new();
        entity.set_string("id", ":salmon_mob");
        convert_data(ConversionType::Entity, &mut entity, 1485, 1486).unwrap();
        assert_eq!(entity.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:salmon"));
    }

    #[test]
    fn identifier_rename_interprets_only_the_scalar_prefix_of_opaque_flat_state() {
        let suffix = nbt::JavaString::from_utf16(&[b'{' as u16, 0xd800, b'}' as u16]);
        let mut value = NbtValue::String(nbt::JavaString::concat(&[
            &"minecraft:melon_block",
            &suffix,
        ]));
        let converter = flat_state_rename_converter(Arc::new(|name| {
            (name == "minecraft:melon_block").then(|| "minecraft:melon".to_owned())
        }));
        converter(&mut value, 0, 1);
        assert_eq!(
            value,
            NbtValue::String(nbt::JavaString::concat(&[&"minecraft:melon", &suffix]))
        );
    }
}
