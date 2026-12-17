//! V3812 (24w05b + 1) — schematic-relevant subset of `V3812.java`.
//!
//! The 1.20.5 wolf-health buff: a wolf whose `generic.max_health` attribute has
//! `Base == 20.0` gets it bumped to `40.0`, and (when that happened) its current
//! `Health` is doubled (V3812.java:14-40).
//!
//! Nothing non-schematic exists in this version file.
//!
//! The attribute `Name` is compared after `NamespaceUtil.correctNamespace`, the
//! shared `helpers::correct_namespace` (so `:generic.max_health` matches too).
//!
//! VERSION = MCVersions.V24W05B (3811) + 1 = 3812.

use crate::nbt::NbtMap;

use super::super::helpers::correct_namespace;
use super::super::loss::{report_loss, LossKind, Severity};
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};

const VERSION: i32 = 3812;

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_converter_for_id(
        "minecraft:wolf",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let mut double_health = false;

            if let Some(attributes) = data.get_list_of_mut("Attributes", ObjectType::Map) {
                for el in attributes.iter_mut() {
                    let attribute = match el.as_compound_mut() {
                        Some(a) => a,
                        None => continue,
                    };

                    let name = attribute
                        .get_java_string("Name")
                        .and_then(nbt::JavaString::as_str)
                        .map(correct_namespace);
                    if name.as_deref() != Some("minecraft:generic.max_health") {
                        continue;
                    }

                    // getDouble("Base", 0.0) — default 0.0 when absent.
                    let base = attribute.get_double("Base").unwrap_or(0.0);
                    if base == 20.0 {
                        attribute.set_f64("Base", 40.0);
                        double_health = true;
                    }
                }
            }

            if double_health {
                // getFloat("Health", 0.0) — default 0.0 when absent.
                let health = data.get_float("Health").unwrap_or(0.0);
                data.set_f32("Health", health * 2.0);
            }
        }),
    );

    // Reverse of the 1.20.5 wolf-health buff (V3812.java:14-40). The forward
    // only doubled `generic.max_health` Base when it was exactly 20.0 (the old
    // wolf default), simultaneously doubling `Health`. So a modern wolf with
    // Base == 40.0 has the unambiguous old preimage Base == 20.0 with halved
    // Health — restoring the default the old format always carried (rule 11),
    // hence lossless, no report_loss.
    reg.entity.add_reverse_converter_for_id(
        "minecraft:wolf",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let mut halve_health = false;

            if let Some(attributes) = data.get_list_of_mut("Attributes", ObjectType::Map) {
                for el in attributes.iter_mut() {
                    let attribute = match el.as_compound_mut() {
                        Some(a) => a,
                        None => continue,
                    };

                    let name = attribute
                        .get_java_string("Name")
                        .and_then(nbt::JavaString::as_str)
                        .map(correct_namespace);
                    if name.as_deref() != Some("minecraft:generic.max_health") {
                        continue;
                    }

                    let base = attribute.get_double("Base").unwrap_or(0.0);
                    if base == 40.0 {
                        report_loss(
                            VERSION,
                            LossKind::FingerprintCollapse,
                            Severity::Approximated,
                            "wolf max_health Base=40.0 may be a modern authored value; downgrading to the pre-3812 default Base=20.0",
                        );
                        attribute.set_f64("Base", 20.0);
                        halve_health = true;
                    }
                }
            }

            if halve_health {
                let health = data.get_float("Health").unwrap_or(0.0);
                data.set_f32("Health", health / 2.0);
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use crate::dataconverter::registry::{ConversionType, convert_data};
    use crate::dataconverter::types::MapExt;
    use crate::nbt::{NbtMap, NbtValue};

    fn wolf(name: &str) -> NbtMap {
        let mut attribute = NbtMap::new();
        attribute.set_string("Name", name);
        attribute.set_f64("Base", 20.0);
        let mut wolf = NbtMap::new();
        wolf.set_string("id", "minecraft:wolf");
        wolf.set_f32("Health", 20.0);
        wolf.set_list("Attributes", vec![NbtValue::Compound(attribute)]);
        wolf
    }

    /// WC-007: `NamespaceUtil.correctNamespace` reads `:generic.max_health` as the default namespace.
    #[test]
    fn empty_namespace_attribute_name_doubles_wolf_health() {
        for name in [":generic.max_health", "generic.max_health", "minecraft:generic.max_health"] {
            let mut data = wolf(name);
            convert_data(ConversionType::Entity, &mut data, 3811, 3812).unwrap();
            assert_eq!(data.get_float("Health"), Some(40.0), "{name}");
            convert_data(ConversionType::Entity, &mut data, 3812, 3811).unwrap();
            assert_eq!(data.get_float("Health"), Some(20.0), "reverse {name}");
        }
        let mut data = wolf("minecraft:generic.armor");
        convert_data(ConversionType::Entity, &mut data, 3811, 3812).unwrap();
        assert_eq!(data.get_float("Health"), Some(20.0));
    }

    /// `getList("Attributes", MAP)` refuses a list of another element type.
    #[test]
    fn non_compound_attribute_list_is_ignored() {
        let mut data = wolf("minecraft:generic.max_health");
        data.set_list("Attributes", vec![NbtValue::Int(1)]);
        convert_data(ConversionType::Entity, &mut data, 3811, 3812).unwrap();
        assert_eq!(data.get_float("Health"), Some(20.0));
    }
}
