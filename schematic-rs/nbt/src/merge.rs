//! Three-way projection merge. Apply modeled changes to an original record while retaining fields that a
//! version conversion/model cannot represent. Used only at explicit file boundaries, never during ticking.
use crate::{NbtMap, NbtValue};
fn same(a: &NbtValue, b: &NbtValue) -> bool {
    match (a, b) {
        (NbtValue::Float(a), NbtValue::Float(b)) => {
            a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
        }
        (NbtValue::Double(a), NbtValue::Double(b)) => {
            a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
        }
        (NbtValue::Compound(a), NbtValue::Compound(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        (NbtValue::List(a), NbtValue::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same(a, b))
        }
        _ => a == b,
    }
}
fn identity(v: &NbtValue) -> Option<(String, crate::JavaString)> {
    let m = v.as_compound()?;
    for key in ["Slot", "slot", "UUID"] {
        if let Some(v) = m.get(key) {
            return Some((key.into(), crate::snbt::to_snbt(v)));
        }
    }
    None
}
pub fn compound(original: &NbtMap, baseline: &NbtMap, current: &NbtMap) -> NbtMap {
    let mut out = original.clone();
    // An item/entity changing identity is a replacement, not an opportunity to attach its predecessor's data.
    if baseline.get("id").is_some()
        && current.get("id").is_some()
        && baseline.get("id") != current.get("id")
    {
        return current.clone();
    }
    for (key, before) in baseline.iter() {
        match current.get(key) {
            None => {
                out.remove(key);
            }
            Some(after) if !same(before, after) => {
                let original = original.get(key).unwrap_or(before);
                out.insert(key.clone(), value(original, before, after));
            }
            _ => {}
        }
    }
    for (key, after) in current.iter() {
        if baseline.get(key).is_none() {
            let merged = match (original.get(key), after) {
                (Some(NbtValue::Compound(old)), NbtValue::Compound(new)) => {
                    NbtValue::Compound(compound(old, &NbtMap::new(), new))
                }
                _ => after.clone(),
            };
            out.insert(key.clone(), merged);
        }
    }
    out
}
pub fn value(original: &NbtValue, baseline: &NbtValue, current: &NbtValue) -> NbtValue {
    if same(baseline, current) {
        return original.clone();
    }
    match (original, baseline, current) {
        (NbtValue::Compound(o), NbtValue::Compound(b), NbtValue::Compound(c)) => {
            NbtValue::Compound(compound(o, b, c))
        }
        (NbtValue::List(o), NbtValue::List(b), NbtValue::List(c)) => {
            let keyed = (!b.is_empty() || !c.is_empty())
                && o.iter()
                    .chain(b.iter())
                    .chain(c.iter())
                    .all(|v| identity(v).is_some());
            if keyed {
                let old: std::collections::HashMap<_, _> =
                    o.iter().map(|v| (identity(v).unwrap(), v)).collect();
                let before: std::collections::HashMap<_, _> =
                    b.iter().map(|v| (identity(v).unwrap(), v)).collect();
                NbtValue::list(
                    c.iter()
                        .map(|after| {
                            let key = identity(after).unwrap();
                            match (old.get(&key), before.get(&key)) {
                                (Some(old), Some(before)) => value(old, before, after),
                                _ => after.clone(),
                            }
                        })
                        .collect(),
                )
            } else if o.len() == b.len() && b.len() == c.len() {
                NbtValue::list(
                    o.iter()
                        .zip(b.iter())
                        .zip(c.iter())
                        .map(|((o, b), c)| value(o, b, c))
                        .collect(),
                )
            } else {
                current.clone()
            }
        }
        _ => current.clone(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::snbt::parse_compound;
    #[test]
    fn unrepresented_old_item_fields_survive_inventory_edits() {
        let o=parse_compound("{Items:[{Slot:1b,id:'minecraft:filled_map',tag:{oldColor:123,other:7},Count:2b},{Slot:0b,id:'minecraft:stone',Count:1b}],opaque:42L}").unwrap();
        let b=parse_compound("{Items:[{Slot:0b,id:'minecraft:stone',Count:1b},{Slot:1b,id:'minecraft:filled_map',tag:{other:7},Count:2b}]}").unwrap();
        let c=parse_compound("{Items:[{Slot:0b,id:'minecraft:stone',Count:3b},{Slot:1b,id:'minecraft:filled_map',tag:{other:7},Count:2b}]}").unwrap();
        let m = compound(&o, &b, &c);
        let NbtValue::List(items) = m.get("Items").unwrap() else {
            panic!()
        };
        assert_eq!(m.get("opaque"), o.get("opaque"));
        assert_eq!(
            items[1].as_compound().unwrap().get("tag"),
            o.get("Items").and_then(|v| if let NbtValue::List(l) = v {
                l[0].as_compound()?.get("tag")
            } else {
                None
            })
        );
    }
    #[test]
    fn replacing_an_item_does_not_inherit_old_components() {
        let o = parse_compound("{id:'minecraft:diamond',opaque:2}").unwrap();
        let b = parse_compound("{id:'minecraft:diamond'}").unwrap();
        let c = parse_compound("{id:'minecraft:stone'}").unwrap();
        assert_eq!(compound(&o, &b, &c), c);
    }
}
