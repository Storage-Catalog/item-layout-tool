//! Options, statistics, advancement progress and recipe identities omitted by the schematic-only port.
//! Conversion is local to the selected document; no game registries or network lookups are needed.

use std::collections::HashMap;
use std::sync::Arc;

use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;

use super::engine::{DataType, MCValueType};
use super::helpers::{map_renamer, register_value_rename};
use super::java_double::java_parse_double;
use super::java_text::{java_double_to_string, java_parse_int, java_to_lower_case_root};
use super::loss::{self, JavaException, LossKind, Severity, report_java_throw};
use super::registry::RegistryBuilder;
use super::types::{MapExt, ValueExt};
use super::version::EncodedVersion;

#[path = "full_misc_tables.rs"]
mod tables;
use tables::*;

/// NBT compounds use insertion-ordered vectors. These documents can contain thousands of counters,
/// so build once with an index instead of performing linear map lookups for every insertion.
#[derive(Default)]
struct IndexedMap {
    positions: HashMap<JavaString, usize>,
    entries: Vec<(JavaString, NbtValue)>,
}
impl IndexedMap {
    fn insert(&mut self, key: impl Into<JavaString>, value: NbtValue) -> bool {
        let key = key.into();
        if let Some(&at) = self.positions.get(&key) {
            self.entries[at].1 = value;
            true
        } else {
            self.positions.insert(key.clone(), self.entries.len());
            self.entries.push((key, value));
            false
        }
    }
    fn finish(self) -> NbtMap {
        let mut map = NbtMap::with_capacity(self.entries.len());
        for (key, value) in self.entries {
            map.push_unique(key, value);
        }
        map
    }
}

/// `WalkerUtils.convertKeys`: each key is converted as a value of `ty`; a key whose conversion changes it is
/// renamed through `MapType.renameKeys` (`MapExt::rename_keys_batch`), so a moved value overwrites an existing
/// destination key whatever the keys' order.
pub(super) fn convert_keys(
    ty: &MCValueType,
    data: &mut NbtMap,
    path: &str,
    from: EncodedVersion,
    to: EncodedVersion,
) {
    if let Some(map) = data.get_map_mut(path) {
        map.rename_keys_batch(|key| {
            let mut value = NbtValue::String(key.clone());
            ty.convert(&mut value, from, to);
            match value {
                NbtValue::String(converted) if converted != *key => Some(converted),
                _ => None,
            }
        });
    }
}

fn lookup<'a>(pairs: &'a [(&str, &str)], key: &str, reverse: bool) -> Option<&'a str> {
    pairs.iter().find_map(|&(old, new)| {
        if reverse {
            (new == key).then_some(old)
        } else {
            (old == key).then_some(new)
        }
    })
}

/// A table rename over a map's keys (`ConverterAbstractAdvancementsRename`, the stats/criteria renames):
/// `RenameHelper.renameKeys` with the table as the renamer, which returns null (keep) for an unlisted key.
fn rename_table(data: &mut NbtMap, pairs: &[(&str, &str)], reverse: bool) {
    data.rename_keys_batch(|key| {
        key.as_str()
            .and_then(|s| lookup(pairs, s, reverse))
            .map(JavaString::from)
    });
}

fn register_map_rename(
    ty: &mut DataType,
    version: i32,
    pairs: &'static [(&'static str, &'static str)],
) {
    ty.add_structure_converter(
        version,
        0,
        Box::new(move |data, _, _| rename_table(data, pairs, false)),
    );
    ty.add_reverse_converter(
        version,
        0,
        Box::new(move |data, _, _| rename_table(data, pairs, true)),
    );
}

fn register_criteria_rename(
    reg: &mut RegistryBuilder,
    version: i32,
    path: &'static str,
    pairs: &'static [(&'static str, &'static str)],
) {
    reg.advancements.add_structure_converter(
        version,
        0,
        Box::new(move |data, _, _| {
            if let Some(criteria) = data
                .get_map_mut(path)
                .and_then(|m| m.get_map_mut("criteria"))
            {
                rename_table(criteria, pairs, false);
            }
        }),
    );
    reg.advancements.add_reverse_converter(
        version,
        0,
        Box::new(move |data, _, _| {
            if let Some(criteria) = data
                .get_map_mut(path)
                .and_then(|m| m.get_map_mut("criteria"))
            {
                rename_table(criteria, pairs, true);
            }
        }),
    );
}

/// ConverterFlattenStats.convertLegacyKey. Unknown counters deliberately have no modern equivalent.
pub(super) fn legacy_stat(key: &str) -> Option<(String, String)> {
    if let Some(custom) = lookup(CUSTOM_MAP, key, false) {
        return Some(("minecraft:custom".into(), custom.into()));
    }
    let dot = key.match_indices('.').nth(1)?.0;
    let (kind, value) = (&key[..dot], &key[dot + 1..]);
    let id = value.replace('.', ":");
    if kind == "stat.mineBlock" {
        return Some((
            "minecraft:mined".into(),
            super::flattening::get_new_block_name(&id),
        ));
    }
    if let Some(category) = lookup(ITEM_KEYS, kind, false) {
        if id == "minecraft:spawn_egg" {
            return None;
        }
        let name = super::flattening::flatten_item(&id, 0)
            .unwrap_or(&id)
            .to_owned();
        return Some((category.into(), name));
    }
    let category = lookup(ENTITY_KEYS, kind, false)?;
    Some((
        category.into(),
        lookup(ENTITIES, &id, false).unwrap_or(&id).into(),
    ))
}

pub(super) fn reverse_stat(category: &str, id: &str) -> Option<String> {
    if category == "minecraft:custom" {
        return lookup(CUSTOM_MAP, id, true).map(str::to_owned);
    }
    if category == "minecraft:mined" {
        return Some(format!(
            "stat.mineBlock.{}",
            super::flattening::get_old_block_name(id).replace(':', ".")
        ));
    }
    if let Some(kind) = lookup(ITEM_KEYS, category, true) {
        let old = super::flattening::unflatten_item(id).map_or(id, |(name, _)| name);
        return Some(format!("{kind}.{}", old.replace(':', ".")));
    }
    let kind = lookup(ENTITY_KEYS, category, true)?;
    Some(format!(
        "{kind}.{}",
        lookup(ENTITIES, id, true).unwrap_or(id).replace(':', ".")
    ))
}

fn flatten_stats(data: &mut NbtMap) {
    // The category count is fixed (nine); only counter insertion needs an index.
    let mut categories: Vec<(String, IndexedMap)> = Vec::new();
    for (key, value) in std::mem::take(data) {
        // `getNumber(statKey)`: non-numeric counters are dropped.
        if value.as_number().is_none() {
            continue;
        }
        let Some((category, name)) = key.as_str().and_then(legacy_stat) else {
            continue;
        };
        let at = categories
            .iter()
            .position(|(key, _)| key == &category)
            .unwrap_or_else(|| {
                categories.push((category, IndexedMap::default()));
                categories.len() - 1
            });
        categories[at].1.insert(name, value);
    }
    let mut stats = NbtMap::with_capacity(categories.len());
    for (category, map) in categories {
        stats.push_unique(category.into(), NbtValue::Compound(map.finish()));
    }
    data.set_map("stats", stats);
}

fn unflatten_stats(data: &mut NbtMap) {
    let Some(NbtValue::Compound(stats)) = data.take("stats") else {
        return;
    };
    let mut out = IndexedMap::default();
    for (category, value) in stats {
        let NbtValue::Compound(values) = value else {
            continue;
        };
        for (id, value) in values {
            if let Some(key) = category
                .as_str()
                .zip(id.as_str())
                .and_then(|(c, i)| reverse_stat(c, i))
            {
                if legacy_stat(&key)
                    .as_ref()
                    .map(|(c, i)| (c.as_str(), i.as_str()))
                    != category.as_str().zip(id.as_str())
                {
                    loss::report_loss(
                        1451,
                        LossKind::FlatteningAmbiguous,
                        Severity::Loss,
                        "statistics identity is more specific than its pre-flattening counter",
                    );
                }
                let detail =
                    format!("several modern counters share the legacy statistics key {key}");
                if out.insert(key, value) {
                    loss::report_loss(1451, LossKind::FlatteningAmbiguous, Severity::Loss, detail);
                }
            } else {
                loss::report_loss(
                    1451,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    "statistics counter has no pre-flattening representation",
                );
            }
        }
    }
    *data = out.finish();
}

fn register_statistics(reg: &mut RegistryBuilder) {
    reg.stats
        .add_structure_converter(1451, 6, Box::new(|data, _, _| flatten_stats(data)));
    reg.stats
        .add_reverse_converter(1451, 6, Box::new(|data, _, _| unflatten_stats(data)));
    reg.stats.add_structure_walker(
        1451,
        6,
        Arc::new(|reg, data, from, to| {
            let Some(stats) = data.get_map_mut("stats") else {
                return;
            };
            convert_keys(&reg.block_name, stats, "minecraft:mined", from, to);
            for path in [
                "minecraft:crafted",
                "minecraft:used",
                "minecraft:broken",
                "minecraft:picked_up",
                "minecraft:dropped",
            ] {
                convert_keys(&reg.item_name, stats, path, from, to);
            }
            for path in ["minecraft:killed", "minecraft:killed_by"] {
                convert_keys(&reg.entity_name, stats, path, from, to);
            }
        }),
    );
    for (version, pairs) in [
        (
            1510,
            &[
                ("minecraft:swim_one_cm", "minecraft:walk_on_water_one_cm"),
                ("minecraft:dive_one_cm", "minecraft:walk_under_water_one_cm"),
            ][..],
        ),
        (
            2710,
            &[("minecraft:play_one_minute", "minecraft:play_time")][..],
        ),
    ] {
        reg.stats.add_structure_converter(
            version,
            0,
            Box::new(move |data, _, _| {
                if let Some(custom) = data
                    .get_map_mut("stats")
                    .and_then(|s| s.get_map_mut("minecraft:custom"))
                {
                    rename_table(custom, pairs, false);
                }
            }),
        );
        reg.stats.add_reverse_converter(
            version,
            0,
            Box::new(move |data, _, _| {
                if let Some(custom) = data
                    .get_map_mut("stats")
                    .and_then(|s| s.get_map_mut("minecraft:custom"))
                {
                    rename_table(custom, pairs, true);
                }
            }),
        );
        for reverse in [false, true] {
            let converter: super::engine::Converter = Box::new(move |data, _, _| {
                if let Some(criteria) = data.get_map_mut("CriteriaType") {
                    if criteria.get_java_string("type").and_then(nbt::JavaString::as_str) == Some("minecraft:custom") {
                        if let Some(name) = criteria
                            .get_java_string("id").and_then(nbt::JavaString::as_str)
                            .and_then(|id| lookup(pairs, id, reverse))
                        {
                            criteria.set_string("id", name);
                        }
                    }
                }
            });
            if reverse {
                reg.objective.add_reverse_converter(version, 0, converter);
            } else {
                reg.objective.add_structure_converter(version, 0, converter);
            }
        }
    }
}

fn register_advancements(reg: &mut RegistryBuilder) {
    reg.advancements.add_structure_walker(
        1125,
        0,
        Arc::new(|reg, data, from, to| {
            if let Some(progress) = data.get_map_mut("minecraft:adventure/adventuring_time") {
                convert_keys(&reg.biome, progress, "criteria", from, to);
            }
            for path in [
                "minecraft:adventure/kill_a_mob",
                "minecraft:adventure/kill_all_mobs",
                "minecraft:husbandry/bred_all_animals",
            ] {
                if let Some(progress) = data.get_map_mut(path) {
                    convert_keys(&reg.entity_name, progress, "criteria", from, to);
                }
            }
        }),
    );
    for (version, pairs) in [
        (1501, V1501_RENAMES),
        (
            2100,
            &[(
                "minecraft:recipes/misc/sugar",
                "minecraft:recipes/misc/sugar_from_sugar_cane",
            )][..],
        ),
        (
            2503,
            &[(
                "minecraft:recipes/misc/composter",
                "minecraft:recipes/decorations/composter",
            )][..],
        ),
        (
            2846,
            &[
                (
                    "minecraft:husbandry/play_jukebox_in_meadows",
                    "minecraft:adventure/play_jukebox_in_meadows",
                ),
                (
                    "minecraft:adventure/caves_and_cliff",
                    "minecraft:adventure/fall_from_world_height",
                ),
                (
                    "minecraft:adventure/ride_strider_in_overworld_lava",
                    "minecraft:nether/ride_strider_in_overworld_lava",
                ),
            ][..],
        ),
        (
            4311,
            &[(
                "minecraft:nether/use_lodestone",
                "minecraft:adventure/use_lodestone",
            )][..],
        ),
        (4769, V4769_ADVANCEMENT_UPDATES),
    ] {
        register_map_rename(&mut reg.advancements, version, pairs);
    }
    register_criteria_rename(
        reg,
        3086,
        "minecraft:husbandry/complete_catalogue",
        V3086_CAT_ADVANCEMENTS_CONVERSION,
    );
    register_criteria_rename(
        reg,
        3097,
        "minecraft:husbandry/complete_catalogue",
        &[("minecraft:british", "minecraft:british_shorthair")],
    );

    for (version, pairs) in [
        (1502, V1502_RECIPES_UPDATES),
        (1510, V1510_RECIPES_UPDATES),
        (
            2100,
            &[("minecraft:sugar", "minecraft:sugar_from_sugar_cane")][..],
        ),
        (4769, V4769_RECIPES_UPDATES),
    ] {
        register_value_rename(&mut reg.recipe, version, 0, map_renamer(pairs));
    }
}

fn java_round_long(value: f64) -> i64 {
    // Adding 0.5 first rounds the representable value immediately below 0.5
    // up to 1.0. Compare the fractional part instead, preserving Math.round's
    // ties toward positive infinity and the saturating float-to-long cast.
    let floor = value.floor();
    if value - floor >= 0.5 {
        (floor + 1.0) as i64
    } else {
        floor as i64
    }
}

fn register_options(reg: &mut RegistryBuilder) {
    let ty = &mut reg.options;
    register_map_rename(ty, 2558, &[("key_key.swapHands", "key_key.swapOffhand")]);
    ty.add_structure_converter(
        505,
        0,
        Box::new(|data, _, _| data.set_string("useVbo", "true")),
    );
    // useVbo already existed before V505; retain the modern enabled value on downgrade.
    ty.add_structure_converter(
        816,
        0,
        Box::new(|data, _, _| {
            // V816: `lang.toLowerCase(Locale.ROOT)`; isolated surrogates are kept as they are.
            if let Some(lang) = data.get_java_string("lang") {
                let lower = java_to_lower_case_root(lang);
                data.set_string("lang", lower);
            }
        }),
    );
    // Lower-case language codes work in both versions; the forward spelling normalization needs no inverse.
    ty.add_structure_converter(
        1344,
        0,
        Box::new(|data, _, _| {
            for (key, value) in data.iter_mut() {
                if !key.as_bytes().starts_with(b"key_") {
                    continue;
                }
                // V1344: `Integer.parseInt(getString(key))`.
                let Some(code) = value.as_java_string().and_then(java_parse_int) else {
                    continue;
                };
                let name: String = if code < 0 {
                    match code + 100 {
                        0 => "key.mouse.left".into(),
                        1 => "key.mouse.right".into(),
                        2 => "key.mouse.middle".into(),
                        mouse => format!("key.mouse.{}", mouse + 1),
                    }
                } else {
                    LEGACY_KEYS
                        .iter()
                        .find(|(number, _)| *number == code)
                        .map_or("key.unknown", |(_, name)| *name)
                        .into()
                };
                *value = NbtValue::String(name.into());
            }
        }),
    );
    ty.add_reverse_converter(
        1344,
        0,
        Box::new(|data, _, _| {
            for (key, value) in data.iter_mut() {
                if !key.as_bytes().starts_with(b"key_") {
                    continue;
                }
                let Some(name) = value.as_java_string().and_then(JavaString::as_str) else {
                    continue;
                };
                let code = if let Some(mouse) = name.strip_prefix("key.mouse.") {
                    match mouse {
                        "left" => Some(-100),
                        "right" => Some(-99),
                        "middle" => Some(-98),
                        _ => mouse.parse::<i32>().ok().and_then(|n| n.checked_sub(101)),
                    }
                } else {
                    LEGACY_KEYS
                        .iter()
                        .find(|(_, key)| *key == name)
                        .map(|(code, _)| *code)
                };
                if let Some(code) = code {
                    *value = NbtValue::String(code.to_string().into());
                } else {
                    loss::report_loss(
                        1344,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "key binding has no legacy LWJGL key code",
                    );
                    *value = NbtValue::String("0".into());
                }
            }
        }),
    );
    ty.add_structure_converter(
        1446,
        0,
        Box::new(|data, _, _| {
            for (key, value) in data.iter_mut() {
                if !key.as_bytes().starts_with(b"key_") {
                    continue;
                }
                // V1446: every other binding becomes `"key.keyboard." + value.substring(4)`, whatever its first
                // four chars. A shorter value makes `substring` throw, and `Options.load` then loads none of the
                // file, so the options are refused.
                let Some(name) = value.as_java_string() else {
                    continue;
                };
                if name.as_bytes().starts_with(b"key.mouse") || name.as_bytes().starts_with(b"scancode.") {
                    continue;
                }
                let units: Vec<u16> = name.utf16().collect();
                if units.len() < 4 {
                    return report_java_throw(
                        1446,
                        JavaException::StringIndexOutOfBounds,
                        format!("{} binding {} is shorter than 4 characters", key.diagnostic(), name.diagnostic()),
                    );
                }
                *value = NbtValue::String(JavaString::concat(&[
                    &"key.keyboard.",
                    &JavaString::from_utf16(&units[4..]),
                ]));
            }
        }),
    );
    ty.add_reverse_converter(
        1446,
        0,
        Box::new(|data, _, _| {
            for (key, value) in data.iter_mut() {
                if key.as_bytes().starts_with(b"key_") {
                    if let Some(name) = value.as_java_string().and_then(JavaString::as_str).and_then(|s| s.strip_prefix("key.keyboard."))
                    {
                        *value = NbtValue::String(format!("key.{name}").into());
                    }
                }
            }
        }),
    );
    ty.add_structure_converter(
        1936,
        0,
        Box::new(|data, _, _| {
            // V1936: any present `chatOpacity` string, read by `Double.parseDouble`; an unparseable one gives 0.5.
            if let Some(opacity) = data.get_java_string("chatOpacity") {
                let background = java_parse_double(opacity).map_or(0.5, |value| (0.9 * value + 0.1) / 2.0);
                data.set_string("textBackgroundOpacity", java_double_to_string(background));
            }
        }),
    );
    ty.add_reverse_converter(
        1936,
        0,
        Box::new(|data, _, _| {
            if let Some(background) = data.get_java_string("textBackgroundOpacity").and_then(java_parse_double) {
                let implied = data.get_java_string("chatOpacity").and_then(java_parse_double)
                    .map_or(0.5, |value| (0.9 * value + 0.1) / 2.0);
                if background != implied && !(background.is_nan() && implied.is_nan()) {
                    loss::report_loss(1936, LossKind::UnsupportedInTarget, Severity::Loss,
                        "independent text background opacity is unavailable in the older options format");
                }
            }
            data.take("textBackgroundOpacity");
        }),
    );
    ty.add_structure_converter(
        2556,
        0,
        Box::new(|data, _, _| {
            if let Some(fancy) = data.get_java_string("fancyGraphics") {
                let graphics = if *fancy == "true" { "1" } else { "0" };
                data.take("fancyGraphics");
                data.set_string("graphicsMode", graphics);
            }
        }),
    );
    ty.add_reverse_converter(
        2556,
        0,
        Box::new(|data, _, _| {
            if let Some(mode) = data.get_java_string("graphicsMode") {
                let fancy = *mode != "0";
                if *mode != "0" && *mode != "1" {
                    loss::report_loss(
                        2556,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "graphics mode has no fancyGraphics equivalent; using fancy graphics",
                    );
                }
                data.take("graphicsMode");
                data.set_string("fancyGraphics", if fancy { "true" } else { "false" });
            }
        }),
    );
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |data, _, _| {
            let (old, new) = if reverse {
                ("\"programmer_art\"", "\"programer_art\"")
            } else {
                ("\"programer_art\"", "\"programmer_art\"")
            };
            for path in ["resourcePacks", "incompatibleResourcePacks"] {
                if let Some(value) = data.get_java_string(path) {
                    let value = super::helpers::replace_ascii_text(value, old, new);
                    data.set_string(path, value);
                }
            }
        });
        if reverse {
            ty.add_reverse_converter(3201, 0, converter);
        } else {
            ty.add_structure_converter(3201, 0, converter);
        }
    }
    ty.add_structure_converter(
        3214,
        0,
        Box::new(|data, _, _| match data.get_java_string("ao").and_then(nbt::JavaString::as_str) {
            Some("0") => data.set_string("ao", "false"),
            Some("1" | "2") => data.set_string("ao", "true"),
            _ => {}
        }),
    );
    ty.add_reverse_converter(
        3214,
        0,
        Box::new(|data, _, _| match data.get_java_string("ao").and_then(nbt::JavaString::as_str) {
            Some("false") => data.set_string("ao", "0"),
            Some("true") => data.set_string("ao", "2"),
            _ => {}
        }),
    );
    ty.add_structure_converter(
        3319,
        0,
        Box::new(|data, _, _| data.set_string("onboardAccessibility", "false")),
    );
    ty.add_reverse_converter(
        3319,
        0,
        Box::new(|data, _, _| {
            data.take("onboardAccessibility");
        }),
    );
    ty.add_structure_converter(
        3943,
        0,
        Box::new(|data, _, _| {
            // `Double.parseDouble(getString(key, "0.5"))`; an unparseable value gives 5.
            let value = match data.get_java_string("menuBackgroundBlurriness") {
                Some(text) => java_parse_double(text),
                None => Some(0.5),
            };
            // Math.round(double) saturates to long, then the explicit Java int cast wraps.
            let rounded = value.map_or(5, |v| java_round_long(v * 10.0) as i32);
            data.set_string("menuBackgroundBlurriness", rounded.to_string());
        }),
    );
    ty.add_reverse_converter(
        3943,
        0,
        Box::new(|data, _, _| {
            if let Some(value) = data
                .get_java_string("menuBackgroundBlurriness").and_then(nbt::JavaString::as_str)
                .and_then(|s| s.parse::<i32>().ok())
            {
                data.set_string(
                    "menuBackgroundBlurriness",
                    java_double_to_string(value as f64 / 10.0),
                );
            }
        }),
    );
    ty.add_structure_converter(
        4651,
        0,
        Box::new(|data, _, _| {
            let mode = data.get_java_string("graphicsMode").and_then(nbt::JavaString::as_str);
            let (leaves, radius, vignette, transparent) = match mode {
                Some("0") => ("false", "5", "false", "false"),
                Some("2") => ("true", "10", "true", "true"),
                _ => ("true", "10", "true", "false"),
            };
            for (key, value) in [
                ("cutoutLeaves", leaves),
                ("weatherRadius", radius),
                ("vignette", vignette),
                ("improvedTransparency", transparent),
                ("graphicsPreset", "custom"),
            ] {
                data.set_string(key, value);
            }
        }),
    );
    ty.add_reverse_converter(
        4651,
        0,
        Box::new(|data, _, _| {
            let mode = if data.get_java_string("improvedTransparency").and_then(nbt::JavaString::as_str) == Some("true") {
                "2"
            } else if data.get_java_string("cutoutLeaves").and_then(nbt::JavaString::as_str) == Some("false") {
                "0"
            } else {
                "1"
            };
            let expected = if mode == "0" { [("cutoutLeaves", "false"), ("weatherRadius", "5"), ("vignette", "false"), ("improvedTransparency", "false")] }
                else { [("cutoutLeaves", "true"), ("weatherRadius", "10"), ("vignette", "true"), ("improvedTransparency", if mode == "2" { "true" } else { "false" })] };
            if expected.iter().any(|(key, value)| data.get_java_string(key).is_some_and(|actual| *actual != *value)) {
                loss::report_loss(4651, LossKind::UnsupportedInTarget, Severity::Loss,
                    "custom independent graphics settings were approximated by a legacy graphics preset");
            }
            data.set_string("graphicsMode", mode);
            for key in [
                "cutoutLeaves",
                "weatherRadius",
                "vignette",
                "improvedTransparency",
                "graphicsPreset",
            ] {
                data.take(key);
            }
        }),
    );
    ty.add_structure_converter(
        4661,
        0,
        Box::new(|data, _, _| {
            if data.has_key("showNowPlayingToast") {
                // `"false".equals(getString(key, "false"))`: a present non-"false" string enables the toast.
                let toast = if data
                    .get_java_string("showNowPlayingToast")
                    .is_none_or(|value| *value == "false")
                {
                    "never"
                } else {
                    "pause_and_toast"
                };
                data.set_string("musicToast", toast);
                data.take("showNowPlayingToast");
            }
        }),
    );
    ty.add_reverse_converter(
        4661,
        0,
        Box::new(|data, _, _| {
            if let Some(toast) = data.get_java_string("musicToast") {
                let enabled = *toast != "never";
                if *toast != "never" && *toast != "pause_and_toast" {
                    loss::report_loss(
                        4661,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "music toast mode has no showNowPlayingToast equivalent",
                    );
                }
                data.take("musicToast");
                data.set_string(
                    "showNowPlayingToast",
                    if enabled { "true" } else { "false" },
                );
            }
        }),
    );
    ty.add_structure_converter(
        4892,
        0,
        Box::new(|data, _, _| data.set_string("preferredGraphicsBackend", "default")),
    );
    ty.add_reverse_converter(
        4892,
        0,
        Box::new(|data, _, _| {
            if data
                .get_java_string("preferredGraphicsBackend")
                .is_some_and(|value| *value != "default")
            {
                loss::report_loss(
                    4892,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    "preferred graphics backend is unavailable in the older options format",
                );
            }
            data.take("preferredGraphicsBackend");
        }),
    );
    // 26.4 moved `OptionsForceDefaultGraphicsApiFix` to DataFixers 5117, so a 26.3 options file is reset to the
    // default backend again. 4892 stays for conversions that end in 26.3. The 26.3 options keep the field, so the
    // reset has no inverse.
    ty.add_structure_converter(
        5117,
        0,
        Box::new(|data, _, _| data.set_string("preferredGraphicsBackend", "default")),
    );
    // DataFixers 5121: `OptionsRenameFieldFix` "Rename socialInteractions setting".
    register_map_rename(ty, 5121, &[("key_key.socialInteractions", "key_key.otherPlayers")]);
}

/// The debug-overlay entries whose names split at 4763: the looked-at block and fluid became their state entries.
const LOOKING_AT_SPLIT: [(&str, &str); 2] = [
    ("minecraft:looking_at_block", "minecraft:looking_at_block_state"),
    ("minecraft:looking_at_fluid", "minecraft:looking_at_fluid_state"),
];

/// 4650: an entry shown "in F3" is now shown "in overlay" (and back). Only a string value with exactly that
/// spelling changes; any other value (another word, a number) is kept, as the game reads a non-string as "".
fn rename_overlay_values(custom: &mut NbtMap, reverse: bool) {
    let (from, to) = if reverse { ("inOverlay", "inF3") } else { ("inF3", "inOverlay") };
    for (_, value) in custom.iter_mut() {
        if value.as_java_string().is_some_and(|text| text.as_bytes() == from.as_bytes()) {
            *value = NbtValue::String(to.into());
        }
    }
}

/// 4763: the looked-at block/fluid entries take their state names. Where the profile already has the new name,
/// that entry's own value wins and the old entry is dropped (the game rebuilds the map putting the old entry
/// only if absent and every other entry unconditionally). The downgrade mirrors it.
fn split_looking_at(custom: &mut NbtMap, reverse: bool) {
    for (old, new) in LOOKING_AT_SPLIT {
        let (from, to) = if reverse { (new, old) } else { (old, new) };
        let Some(value) = custom.remove(from) else { continue };
        if custom.contains_key(to) {
            if reverse {
                loss::report_loss(
                    4763,
                    LossKind::Other,
                    Severity::Loss,
                    format!("debug profile entry {to} already present; the downgraded {from} was dropped"),
                );
            }
        } else {
            custom.insert(to.into(), value);
        }
    }
}

/// The game's `debug_profile` fixes; each edits only the profile's `custom` entry map (a non-map is kept).
fn register_debug_profile(reg: &mut RegistryBuilder) {
    let ty = &mut reg.debug_profile;
    let custom = |data: &mut NbtMap, edit: fn(&mut NbtMap, bool), reverse: bool| {
        if let Some(custom) = data.get_map_mut("custom") {
            edit(custom, reverse);
        }
    };
    ty.add_structure_converter(4650, 0, Box::new(move |data, _, _| custom(data, rename_overlay_values, false)));
    ty.add_reverse_converter(4650, 0, Box::new(move |data, _, _| custom(data, rename_overlay_values, true)));
    ty.add_structure_converter(4763, 0, Box::new(move |data, _, _| custom(data, split_looking_at, false)));
    ty.add_reverse_converter(4763, 0, Box::new(move |data, _, _| custom(data, split_looking_at, true)));
    // 5001: the post-effect entry became "post effects"; the renamed entry replaces one already of the new name.
    ty.add_structure_converter(
        5001,
        0,
        Box::new(move |data, _, _| {
            custom(data, |c, _| c.rename_key("minecraft:post_effect", "minecraft:post_effects"), false)
        }),
    );
    ty.add_reverse_converter(
        5001,
        0,
        Box::new(move |data, _, _| {
            custom(data, |c, _| c.rename_key("minecraft:post_effects", "minecraft:post_effect"), true)
        }),
    );
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    register_statistics(reg);
    register_advancements(reg);
    register_options(reg);
    register_debug_profile(reg);
}

#[cfg(test)]
mod tests {
    use super::super::registry::{ConversionType, convert_data, registry};
    use super::*;

    #[test]
    fn stat_flattening_covers_blocks_items_entities_and_custom_counters() {
        let mut data = NbtMap::new();
        data.set_i32("stat.mineBlock.minecraft.grass", 4);
        data.set_i32("stat.craftItem.minecraft.wool", 5);
        data.set_i32("stat.killEntity.PigZombie", 6);
        data.set_i64("stat.playOneMinute", 7);
        data.set_i32("stat.useItem.minecraft.spawn_egg", 9);
        flatten_stats(&mut data);
        let stats = data.get_map("stats").unwrap();
        assert_eq!(
            stats
                .get_map("minecraft:mined")
                .unwrap()
                .get_int("minecraft:grass_block"),
            Some(4)
        );
        assert_eq!(
            stats
                .get_map("minecraft:crafted")
                .unwrap()
                .get_int("minecraft:white_wool"),
            Some(5)
        );
        assert_eq!(
            stats
                .get_map("minecraft:killed")
                .unwrap()
                .get_int("minecraft:zombie_pigman"),
            Some(6)
        );
        assert_eq!(
            stats
                .get_map("minecraft:custom")
                .unwrap()
                .get_long("minecraft:play_one_minute"),
            Some(7)
        );
        assert!(stats.get_map("minecraft:used").is_none());
    }

    /// WC-004: the options fixes read their floats with `Double.parseDouble`, so a hex float and a type suffix
    /// are the numbers Java reads, and only Java's grammar falls back.
    #[test]
    fn options_floats_parse_with_the_java_double_grammar() {
        let opacity = |text: &str| {
            let mut data = NbtMap::new();
            data.set_string("chatOpacity", text);
            convert_data(ConversionType::Options, &mut data, 1935, 1936).unwrap();
            data.get_java_string("textBackgroundOpacity").and_then(nbt::JavaString::as_str).map(str::to_owned)
        };
        assert_eq!(opacity("0x1.0p-1").as_deref(), Some("0.275"));
        assert_eq!(opacity(" 0.5f ").as_deref(), Some("0.275"));
        assert_eq!(opacity("inf").as_deref(), Some("0.5"), "Rust's spelling of infinity is not Java's");
        let blur = |text: Option<&str>| {
            let mut data = NbtMap::new();
            if let Some(text) = text {
                data.set_string("menuBackgroundBlurriness", text);
            }
            convert_data(ConversionType::Options, &mut data, 3942, 3943).unwrap();
            data.get_java_string("menuBackgroundBlurriness").and_then(nbt::JavaString::as_str).map(str::to_owned)
        };
        assert_eq!(blur(Some("0x1.0p-2")).as_deref(), Some("3"), "Math.round(2.5) is 3");
        assert_eq!(blur(Some("0.7d")).as_deref(), Some("7"));
        assert_eq!(blur(Some("seven")).as_deref(), Some("5"));
        assert_eq!(blur(None).as_deref(), Some("5"));
    }

    /// 26.4 resets the graphics backend again at 5117 and renames the social-interactions key binding at 5121.
    #[test]
    fn options_reset_the_graphics_backend_at_5117_and_rename_the_social_interactions_key() {
        let mut data = NbtMap::new();
        data.set_string("preferredGraphicsBackend", "vulkan");
        data.set_string("key_key.socialInteractions", "key.keyboard.p");
        convert_data(ConversionType::Options, &mut data, 5023, 5136).unwrap();
        assert_eq!(data.get_java_string("preferredGraphicsBackend").and_then(nbt::JavaString::as_str), Some("default"));
        assert!(!data.has_key("key_key.socialInteractions"));
        assert_eq!(data.get_java_string("key_key.otherPlayers").and_then(nbt::JavaString::as_str), Some("key.keyboard.p"));
        let report = convert_data(ConversionType::Options, &mut data, 5136, 5023).unwrap();
        assert!(report.entries.is_empty(), "{report:?}");
        assert_eq!(data.get_java_string("key_key.socialInteractions").and_then(nbt::JavaString::as_str), Some("key.keyboard.p"));
        assert_eq!(data.get_java_string("preferredGraphicsBackend").and_then(nbt::JavaString::as_str), Some("default"));
    }

    #[test]
    fn options_migrate_legacy_keyboard_and_mouse_codes_and_graphics() {
        let mut data = NbtMap::new();
        data.set_string("key_key.forward", "17");
        data.set_string("key_key.pickItem", "-98");
        data.set_string("key_key.extra", "-96");
        data.set_string("fancyGraphics", "false");
        data.set_string("lang", "EN_US");
        convert_data(ConversionType::Options, &mut data, 100, 5023).unwrap();
        assert_eq!(data.get_java_string("key_key.forward").and_then(nbt::JavaString::as_str), Some("key.keyboard.w"));
        assert_eq!(
            data.get_java_string("key_key.pickItem").and_then(nbt::JavaString::as_str),
            Some("key.mouse.middle")
        );
        assert_eq!(data.get_java_string("key_key.extra").and_then(nbt::JavaString::as_str), Some("key.mouse.5"));
        assert_eq!(data.get_java_string("cutoutLeaves").and_then(nbt::JavaString::as_str), Some("false"));
        assert_eq!(data.get_java_string("lang").and_then(nbt::JavaString::as_str), Some("en_us"));
        convert_data(ConversionType::Options, &mut data, 5023, 100).unwrap();
        assert_eq!(data.get_java_string("key_key.forward").and_then(nbt::JavaString::as_str), Some("17"));
        assert_eq!(data.get_java_string("key_key.pickItem").and_then(nbt::JavaString::as_str), Some("-98"));
        assert_eq!(data.get_java_string("fancyGraphics").and_then(nbt::JavaString::as_str), Some("false"));
    }

    #[test]
    fn blur_option_matches_java_round_at_half_boundaries_and_long_narrowing() {
        // Recorded with Double.parseDouble/Math.round from the reference V3943 expression.
        for (source, expected) in [
            ("0.049999999999999996", "0"),
            ("0.05", "1"),
            ("-0.05", "0"),
            ("-0.05000000000000001", "-1"),
            ("NaN", "0"),
            ("Infinity", "-1"),
            ("-Infinity", "0"),
            ("0.14999999999999997", "1"),
            ("429496729.6", "0"),
            ("not a number", "5"),
        ] {
            let mut data = NbtMap::new();
            data.set_string("menuBackgroundBlurriness", source);
            convert_data(ConversionType::Options, &mut data, 3942, 3943).unwrap();
            assert_eq!(
                data.get_java_string("menuBackgroundBlurriness").and_then(nbt::JavaString::as_str),
                Some(expected),
                "{source}"
            );
        }
    }

    #[test]
    fn advancement_criteria_and_recipe_renames_walk_nested_data() {
        let mut criteria = NbtMap::new();
        criteria.set_string("textures/entity/cat/british_shorthair.png", "done");
        let mut progress = NbtMap::new();
        progress.set_map("criteria", criteria);
        let mut data = NbtMap::new();
        data.set_map("minecraft:husbandry/complete_catalogue", progress);
        convert_data(ConversionType::Advancements, &mut data, 3085, 3097).unwrap();
        assert_eq!(
            data.get_map("minecraft:husbandry/complete_catalogue")
                .unwrap()
                .get_map("criteria")
                .unwrap()
                .get_java_string("minecraft:british_shorthair").and_then(nbt::JavaString::as_str),
            Some("done")
        );
        convert_data(ConversionType::Advancements, &mut data, 3097, 3085).unwrap();
        assert_eq!(
            data.get_map("minecraft:husbandry/complete_catalogue")
                .unwrap()
                .get_map("criteria")
                .unwrap()
                .get_java_string("textures/entity/cat/british_shorthair.png").and_then(nbt::JavaString::as_str),
            Some("done")
        );
        let reg = registry();
        let mut recipe = NbtValue::String("minecraft:acacia_wooden_slab".into());
        let (from, to) = super::super::engine::encode_endpoints(1501, 1510);
        reg.recipe.convert(&mut recipe, from, to);
        assert_eq!(recipe.as_string(), Some("minecraft:acacia_slab"));
    }

    #[test]
    fn breeding_advancement_uses_husbandry_path_for_entity_criteria() {
        // V1125's game schema and the bundled advancement put this under husbandry.
        let mut criteria = NbtMap::new();
        criteria.set_string("cow", "2026-01-01 00:00:00 +0000");
        let mut progress = NbtMap::new();
        progress.set_map("criteria", criteria);
        let mut data = NbtMap::new();
        data.set_map("minecraft:husbandry/bred_all_animals", progress.clone());
        data.set_map("minecraft:adventure/bred_all_animals", progress.clone());
        convert_data(ConversionType::Advancements, &mut data, 1125, 1126).unwrap();
        assert_eq!(
            data.get_map("minecraft:husbandry/bred_all_animals")
                .unwrap()
                .get_map("criteria")
                .unwrap()
                .get_java_string("minecraft:cow").and_then(nbt::JavaString::as_str),
            Some("2026-01-01 00:00:00 +0000"),
        );
        assert_eq!(
            data.get_map("minecraft:adventure/bred_all_animals"),
            Some(&progress)
        );
    }

    #[test]
    fn modern_stats_walk_identifiers_and_custom_names_in_both_directions() {
        let mut killed = NbtMap::new();
        killed.set_i32("minecraft:zombie_pigman", 10);
        let mut custom = NbtMap::new();
        custom.set_i32("minecraft:play_one_minute", 12);
        let mut stats = NbtMap::new();
        stats.set_map("minecraft:killed", killed);
        stats.set_map("minecraft:custom", custom);
        let mut data = NbtMap::new();
        data.set_map("stats", stats);
        convert_data(ConversionType::Stats, &mut data, 2500, 5023).unwrap();
        assert_eq!(
            data.get_map("stats")
                .unwrap()
                .get_map("minecraft:killed")
                .unwrap()
                .get_int("minecraft:zombified_piglin"),
            Some(10)
        );
        assert_eq!(
            data.get_map("stats")
                .unwrap()
                .get_map("minecraft:custom")
                .unwrap()
                .get_int("minecraft:play_time"),
            Some(12)
        );
        convert_data(ConversionType::Stats, &mut data, 5023, 2500).unwrap();
        assert_eq!(
            data.get_map("stats")
                .unwrap()
                .get_map("minecraft:killed")
                .unwrap()
                .get_int("minecraft:zombie_pigman"),
            Some(10)
        );
    }

    #[test]
    fn rename_keys_moves_values_without_cascading_and_preserves_opaque_keys() {
        let opaque = JavaString::from_utf16(&[0xd800, 0x0061]);
        let mut map = NbtMap::new();
        map.set_i32("old", 1);
        map.set_i32("next", 2);
        map.set_i32(&opaque, 3);
        rename_table(&mut map, &[("old", "next"), ("next", "last")], false);
        assert_eq!(map.get_int("next"), Some(1));
        assert_eq!(map.get_int("last"), Some(2));
        assert_eq!(map.get_int(&opaque), Some(3));
    }

    #[test]
    fn key_option_rename_and_all_reference_recipe_tables_round_trip() {
        let mut options = NbtMap::new();
        options.set_string("key_key.swapHands", "key.keyboard.f");
        convert_data(ConversionType::Options, &mut options, 2557, 2558).unwrap();
        assert_eq!(
            options.get_java_string("key_key.swapOffhand").and_then(nbt::JavaString::as_str),
            Some("key.keyboard.f")
        );
        convert_data(ConversionType::Options, &mut options, 2558, 2557).unwrap();
        assert_eq!(
            options.get_java_string("key_key.swapHands").and_then(nbt::JavaString::as_str),
            Some("key.keyboard.f")
        );
        for (version, pairs) in [
            (1502, V1502_RECIPES_UPDATES),
            (1510, V1510_RECIPES_UPDATES),
            (4769, V4769_RECIPES_UPDATES),
        ] {
            for &(old, new) in pairs {
                let mut value = NbtValue::String(old.into());
                super::super::registry::convert_value(
                    ConversionType::Recipe,
                    &mut value,
                    version - 1,
                    version,
                )
                .unwrap();
                assert_eq!(value.as_string(), Some(new));
                super::super::registry::convert_value(
                    ConversionType::Recipe,
                    &mut value,
                    version,
                    version - 1,
                )
                .unwrap();
                assert_eq!(value.as_string(), Some(old));
            }
        }
    }

    #[test]
    fn modern_graphics_controls_override_stale_legacy_preset_when_exporting() {
        let mut data = NbtMap::new();
        data.set_string("graphicsMode", "0");
        data.set_string("cutoutLeaves", "true");
        data.set_string("weatherRadius", "10");
        data.set_string("vignette", "true");
        data.set_string("improvedTransparency", "true");
        let report = convert_data(ConversionType::Options, &mut data, 4651, 4650).unwrap();
        assert!(report.is_empty());
        assert_eq!(data.get_java_string("graphicsMode").and_then(nbt::JavaString::as_str), Some("2"));
        assert!(!data.has_key("improvedTransparency"));
        data.set_string("weatherRadius", "32");
        let report = convert_data(ConversionType::Options, &mut data, 4651, 4650).unwrap();
        assert_eq!(report.loss_count(), 1);
    }

    #[test]
    fn legacy_statistics_reverse_reports_subtype_ambiguity_and_preserves_counter_width() {
        let mut mined = NbtMap::new();
        mined.set_i64("minecraft:red_wool", i64::MAX);
        let mut stats = NbtMap::new();
        stats.set_map("minecraft:mined", mined);
        let mut data = NbtMap::new();
        data.set_map("stats", stats);
        let report = convert_data(ConversionType::Stats, &mut data, 1451, 1450).unwrap();
        assert_eq!(report.loss_count(), 1);
        assert_eq!(
            data.get_long("stat.mineBlock.minecraft.wool"),
            Some(i64::MAX)
        );
    }

    #[test]
    fn large_stat_maps_keep_all_modded_keys() {
        let mut used = NbtMap::with_capacity(10_000);
        for i in 0..10_000 {
            used.push_unique(format!("mod:item_{i}").into(), NbtValue::Long(i));
        }
        let mut stats = NbtMap::new();
        stats.set_map("minecraft:used", used);
        let mut data = NbtMap::new();
        data.set_map("stats", stats);
        convert_data(ConversionType::Stats, &mut data, 1451, 1450).unwrap();
        assert_eq!(data.len(), 10_000);
        convert_data(ConversionType::Stats, &mut data, 1450, 1451).unwrap();
        let used = data
            .get_map("stats")
            .unwrap()
            .get_map("minecraft:used")
            .unwrap();
        assert_eq!(used.len(), 10_000);
        assert_eq!(used.get_long("mod:item_9999"), Some(9999));
    }

    /// WC-011: `renameKeys` keeps unchanged keys and applies the queued renames afterwards, so the migrated
    /// value overwrites a pre-existing destination whatever the two keys' insertion order.
    #[test]
    fn renamed_advancement_overwrites_an_unchanged_destination_in_either_order() {
        for source_first in [true, false] {
            let progress = |marker: &str| {
                let mut map = NbtMap::new();
                map.set_string("marker", marker);
                map
            };
            let mut data = NbtMap::new();
            if source_first {
                data.set_map("minecraft:recipes/misc/sugar", progress("OLD_PROGRESS"));
                data.set_map(
                    "minecraft:recipes/misc/sugar_from_sugar_cane",
                    progress("DESTINATION_PROGRESS"),
                );
            } else {
                data.set_map(
                    "minecraft:recipes/misc/sugar_from_sugar_cane",
                    progress("DESTINATION_PROGRESS"),
                );
                data.set_map("minecraft:recipes/misc/sugar", progress("OLD_PROGRESS"));
            }
            convert_data(ConversionType::Advancements, &mut data, 2099, 2100).unwrap();
            assert_eq!(data.len(), 1, "source_first={source_first}");
            assert_eq!(
                data.get_map("minecraft:recipes/misc/sugar_from_sugar_cane")
                    .and_then(|m| m.get_java_string("marker")),
                Some(&JavaString::from("OLD_PROGRESS")),
                "source_first={source_first}"
            );
        }
    }

    /// V1446's `substring(4)` throws on a shorter binding, so the whole options document is refused.
    #[test]
    fn a_binding_shorter_than_four_characters_refuses_the_options() {
        let mut data = NbtMap::new();
        data.set_string("key_key.odd", "abc");
        let error = convert_data(ConversionType::Options, &mut data, 1445, 1446).unwrap_err();
        assert!(matches!(
            error,
            loss::ConversionError::JavaThrows { version: 1446, exception: JavaException::StringIndexOutOfBounds, .. }
        ));
    }

    /// V1344 reads key codes with `Integer.parseInt` (BMP digits) and V1446 rewrites every non-mouse,
    /// non-scancode binding as `"key.keyboard." + value.substring(4)`.
    #[test]
    fn key_binding_migrations_follow_java_string_operations() {
        let mut data = NbtMap::new();
        data.set_string("key_key.forward", "\u{0661}\u{0667}");
        convert_data(ConversionType::Options, &mut data, 1343, 1344).unwrap();
        assert_eq!(data.get_java_string("key_key.forward"), Some(&JavaString::from("key.w")));

        let mut data = NbtMap::new();
        data.set_string("key_key.odd", "abcdef");
        data.set_string("key_key.mouse", "key.mouse.left");
        convert_data(ConversionType::Options, &mut data, 1445, 1446).unwrap();
        assert_eq!(
            data.get_java_string("key_key.odd"),
            Some(&JavaString::from("key.keyboard.ef"))
        );
        assert_eq!(
            data.get_java_string("key_key.mouse"),
            Some(&JavaString::from("key.mouse.left"))
        );
    }

    /// V2556/V4661 treat any present string as present: a non-scalar `fancyGraphics` is fast graphics, a
    /// non-"false" `showNowPlayingToast` keeps the toast.
    #[test]
    fn option_strings_are_present_even_when_not_scalar() {
        let odd = JavaString::from_utf16(&[0xd800]);
        let mut data = NbtMap::new();
        data.set_string("fancyGraphics", odd.clone());
        data.set_string("showNowPlayingToast", odd.clone());
        convert_data(ConversionType::Options, &mut data, 2555, 4661).unwrap();
        assert!(!data.has_key("fancyGraphics"));
        assert_eq!(data.get_java_string("musicToast"), Some(&JavaString::from("pause_and_toast")));
    }

    #[test]
    fn debug_profile_entries_follow_the_game_fixes() {
        // WC-015: the game fixes debug_profile at 4650 (inF3 -> inOverlay values), 4763 (looked-at block/fluid
        // entries take their state names, an existing state entry winning) and 5001 (post_effect -> post_effects).
        let profile = |entries: &[(&str, NbtValue)]| {
            let mut custom = NbtMap::new();
            for (key, value) in entries {
                custom.insert((*key).into(), value.clone());
            }
            let mut data = NbtMap::new();
            data.set_map("custom", custom);
            data
        };
        let text = |s: &str| NbtValue::String(s.into());
        let mut data = profile(&[
            ("minecraft:fps", text("inF3")),
            ("minecraft:tps", text("always")),
            ("minecraft:memory", NbtValue::Int(3)),
            ("minecraft:looking_at_block", text("inF3")),
            ("minecraft:looking_at_fluid", text("always")),
            ("minecraft:looking_at_fluid_state", text("never")),
            ("minecraft:post_effect", text("always")),
        ]);
        assert!(convert_data(ConversionType::DebugProfile, &mut data, 4600, 5023).unwrap().is_empty());
        let custom = data.get_map("custom").unwrap();
        let entry = |key: &str| custom.get(key).cloned();
        assert_eq!(entry("minecraft:fps"), Some(text("inOverlay")));
        assert_eq!(entry("minecraft:tps"), Some(text("always")));
        assert_eq!(entry("minecraft:memory"), Some(NbtValue::Int(3)), "a non-string value is kept");
        assert_eq!(entry("minecraft:looking_at_block"), None);
        assert_eq!(entry("minecraft:looking_at_block_state"), Some(text("inOverlay")));
        assert_eq!(entry("minecraft:looking_at_fluid"), None);
        assert_eq!(entry("minecraft:looking_at_fluid_state"), Some(text("never")), "the existing new entry wins");
        assert_eq!(entry("minecraft:post_effect"), None);
        assert_eq!(entry("minecraft:post_effects"), Some(text("always")));

        // A profile already past a fix is left alone by it; a non-map `custom` is kept as it is.
        let mut late = profile(&[("minecraft:post_effect", text("inF3"))]);
        convert_data(ConversionType::DebugProfile, &mut late, 4763, 5000).unwrap();
        assert_eq!(late.get_map("custom").unwrap().get("minecraft:post_effect").cloned(), Some(text("inF3")));
        let mut odd = NbtMap::new();
        odd.set_string("custom", "inF3");
        convert_data(ConversionType::DebugProfile, &mut odd, 4600, 5023).unwrap();
        assert_eq!(odd.get_java_string("custom"), Some(&JavaString::from("inF3")));

        // The downgrade restores the old names and spelling.
        let report = convert_data(ConversionType::DebugProfile, &mut data, 5023, 4600).unwrap();
        assert!(report.is_empty());
        let custom = data.get_map("custom").unwrap();
        let entry = |key: &str| custom.get(key).cloned();
        assert_eq!(entry("minecraft:fps"), Some(text("inF3")));
        assert_eq!(entry("minecraft:looking_at_block"), Some(text("inF3")));
        assert_eq!(entry("minecraft:looking_at_fluid"), Some(text("never")));
        assert_eq!(entry("minecraft:post_effect"), Some(text("always")));
        assert!(!custom.contains_key("minecraft:post_effects") && !custom.contains_key("minecraft:looking_at_block_state"));
    }
}
