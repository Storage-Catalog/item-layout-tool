//! V113 (15w33c + 1) — schematic-relevant subset of `V113.java`.
//!
//! VERSION = MCVersions.V15W33C (112) + 1 = 113.
//!
//! Ported (ENTITY structure converter, V113.java:27-37): the `checkList` helper
//! removes the `HandDropChances` (len 2) and `ArmorDropChances` (len 4) float
//! lists from a mob entity when they are absent, the wrong length, or entirely
//! zero. A list is kept only when it is exactly the required length AND at least
//! one element is non-zero; otherwise the key is removed (Java
//! `V113.checkList`).
//!
//! Nothing non-schematic is present in this version.

use crate::nbt::NbtMap;

use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};

const VERSION: i32 = 113;

/// `V113.checkList`: remove `data[id]` unless `getList(id, FLOAT)` admits it (a list of float tags; an int or
/// double list is refused and removed) with exactly `required_length` elements, at least one non-zero.
fn check_list(data: &mut NbtMap, id: &str, required_length: usize) {
    if let Some(list) = data.get_list_of(id, ObjectType::Float) {
        if list.len() == required_length {
            // Keep the list if any element is non-zero (Java `getFloat(i) != 0.0F`).
            if list
                .iter()
                .any(|elem| elem.as_float().is_some_and(|chance| chance != 0.0))
            {
                return;
            }
        }
    }

    data.take(id);
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            check_list(data, "HandDropChances", 2);
            check_list(data, "ArmorDropChances", 4);
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity;
    use crate::nbt::NbtValue;

    #[test]
    fn drop_chances_require_a_float_list() {
        let mut mob = NbtMap::new();
        mob.set_string("id", "Zombie");
        mob.set_list("HandDropChances", vec![NbtValue::Int(1), NbtValue::Int(1)]);
        mob.set_list(
            "ArmorDropChances",
            vec![NbtValue::Double(0.5), NbtValue::Double(0.0), NbtValue::Double(0.0), NbtValue::Double(0.0)],
        );
        convert_entity(&mut mob, 112, VERSION);
        assert!(!mob.has_key("HandDropChances"));
        assert!(!mob.has_key("ArmorDropChances"));

        let mut control = NbtMap::new();
        control.set_string("id", "Zombie");
        control.set_list("HandDropChances", vec![NbtValue::Float(0.5), NbtValue::Float(0.0)]);
        control.set_list("ArmorDropChances", vec![NbtValue::Float(0.0); 4]);
        convert_entity(&mut control, 112, VERSION);
        assert!(control.has_key("HandDropChances"));
        assert!(!control.has_key("ArmorDropChances"));
    }
}
