//! Game-derived aliases normalize saved rules once at import, not in simulation hot paths.
//!
//! Two representations, two owners: the legacy `GameRules` compound holds strings, parsed by its versioned rule
//! (`GameRules.Value.deserialize`); the modern `game_rules` saved data is decoded by each rule's codec
//! (`GameRuleMap.CODEC` over `NbtOps`: `Codec.BOOL` is `doubleValue() != 0`, `Codec.intRange` narrows by
//! `intValue()` and refuses outside its range). A value its codec refuses is dropped from the partial result, so
//! the rule keeps its default.
use crate::{
    dataconverter::types::{JavaNumber, MapExt, ValueExt},
    nbt::{NbtMap, NbtValue},
};
fn boolean(v: &NbtValue) -> Option<bool> {
    match v {
        NbtValue::String(s) => Some(s.as_str()?.eq_ignore_ascii_case("true")),
        _ => crate::codec::bool(v),
    }
}
fn integer(v: &NbtValue, min: i32, max: i32) -> Option<i32> {
    match v {
        NbtValue::String(s) => s.as_str()?.parse::<i32>().ok().map(|n| n.clamp(min, max)),
        _ => crate::codec::int_range(v, min, max),
    }
}
pub fn normalize(source: &NbtMap) -> NbtMap {
    crate::game_facts::with(|facts| {
        let mut out = NbtMap::new();
        for rule in facts["gameRules"].as_array().unwrap() {
            if rule["enabled"].as_bool() != Some(true) {
                continue;
            }
            let id = rule["id"].as_str().unwrap();
            let alias = facts["ruleAliases"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .find(|a| {
                    a["id"].as_str() == Some(id)
                        && a["old"].as_str().is_some_and(|key| source.has_key(key))
                });
            let value = alias
                .and_then(|a| a["old"].as_str())
                .and_then(|key| source.get(key))
                .or_else(|| source.get(id))
                .or_else(|| source.get(format!("minecraft:{id}")));
            let default = &rule["default"];
            if rule["type"].as_str() == Some("boolean") {
                let mut value = value
                    .and_then(boolean)
                    .unwrap_or(default.as_bool().unwrap());
                if alias.is_some_and(|a| a["inverted"].as_bool() == Some(true)) {
                    value = !value;
                }
                out.set_bool(id, value);
            } else {
                let (min, max) = (rule["min"].as_i64().unwrap() as i32, rule["max"].as_i64().unwrap() as i32);
                let value = value
                    .and_then(|v| integer(v, min, max))
                    .unwrap_or(default.as_i64().unwrap() as i32);
                out.set_i32(id, value);
            }
        }
        if source.has_key("doFireTick") || source.has_key("allowFireTicksAwayFromPlayer") {
            let fire = source.get("doFireTick").and_then(boolean).unwrap_or(true);
            let away = source
                .get("allowFireTicksAwayFromPlayer")
                .and_then(boolean)
                .unwrap_or(false);
            out.set_i32(
                "fire_spread_radius_around_player",
                if !fire {
                    0
                } else if away {
                    -1
                } else {
                    128
                },
            );
        }
        out
    })
}
/// Update the source representation without renaming its world schema or dropping unknown game rules.
pub fn update(source: &mut NbtMap, normalized: &NbtMap, legacy: bool) {
    crate::game_facts::with(|facts| {
        for (key, value) in normalized.iter() {
            let Some(id) = key.as_str() else { continue };
            if !legacy {
                source.set_generic(format!("minecraft:{id}"), value.clone());
                continue;
            }
            for alias in facts["ruleAliases"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|a| a["id"].as_str() == Some(id))
            {
                let old = alias["old"].as_str().unwrap();
                let text = if let NbtValue::Byte(v) = value {
                    let b = (*v != 0) ^ (alias["inverted"].as_bool() == Some(true));
                    b.to_string()
                } else {
                    value.as_number().map(JavaNumber::long_value).unwrap_or(0).to_string()
                };
                source.set_string(old, text);
            }
        }
        if legacy {
            if let Some(radius) = normalized.get_int("fire_spread_radius_around_player") {
                source.set_string("doFireTick", (radius != 0).to_string());
                source.set_string("allowFireTicksAwayFromPlayer", (radius < 0).to_string());
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WC-021: modern saved rules decode through the rules' codecs, not a long getter.
    #[test]
    fn modern_rules_decode_through_their_codecs() {
        let mut source = NbtMap::new();
        source.set_generic("minecraft:advance_time", NbtValue::Double(0.5));
        source.set_generic("minecraft:random_tick_speed", NbtValue::Long(4_294_967_297));
        let rules = normalize(&source);
        assert_eq!(rules.get_boolean("advance_time"), Some(true), "Codec.BOOL is doubleValue() != 0");
        assert_eq!(rules.get_int("random_tick_speed"), Some(1), "Codec.INT wraps a long");
        let mut legacy = NbtMap::new();
        legacy.set_string("randomTickSpeed", "7");
        assert_eq!(normalize(&legacy).get_int("random_tick_speed"), Some(7), "the legacy string rule parses");
    }
}
