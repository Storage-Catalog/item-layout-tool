//! 26.4 content fixes (data versions 5116-5125, world version 5136), traced against DataFixers.java and its named
//! fixes in the locked 26.4 source. The chunk fixes of these versions (`MoveNoiseBiomesFix` 5116, `BlendingDataFix`
//! 5122, the V5123 chunk schema) are registered with the other chunk converters; the options fixes (5117, 5121)
//! with the options family.
use super::super::{
    helpers::{RenameSpec, correct_namespace, enforce_namespaced_value_hook, register_value_rename},
    loss::{LossKind, Severity, report_loss},
    registry::RegistryBuilder,
    types::MapExt,
    walker::items,
};
use nbt::JavaString;
use std::sync::Arc;

/// DataFixers 5121: `AddNewChoices` "Added Frostbite" (schema V5121).
const FROSTBITE_VERSION: i32 = 5121;
/// DataFixers 5123: `FluidRenameFix` "Remove flowing fluid types fix".
const FLUID_RENAME_VERSION: i32 = super::super::version::FLUID_NAME_VERSION;
/// DataFixers 5125: `DefaultComponentSoundRemainderFix`.
const DEFAULT_SOUNDS_VERSION: i32 = 5125;

/// `DefaultComponentSoundRemainderFix`: the sound each component's codec defaulted to before 26.4 made an absent
/// sound silent, by `(component, field, sound)`.
const DEFAULT_SOUNDS: [(&str, &str, &str); 3] = [
    ("minecraft:equippable", "equip_sound", "minecraft:item.armor.equip_generic"),
    ("minecraft:equippable", "shearing_sound", "minecraft:item.shears.snip"),
    ("minecraft:consumable", "sound", "minecraft:entity.generic.eat"),
];

/// `FluidRenameFix`'s table (`createRenamer`: the namespaced id is looked up).
fn merged_fluid(id: &str) -> Option<String> {
    match id {
        "minecraft:flowing_water" => Some("minecraft:water".to_owned()),
        "minecraft:flowing_lava" => Some("minecraft:lava".to_owned()),
        _ => None,
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    // V5121 registers `frostbite` as a simple mob (the shared entity walkers reach its equipment) and `ice_ball`
    // with an `Item` item stack.
    reg.entity.add_walker(FROSTBITE_VERSION, 0, "minecraft:ice_ball", items(&["Item"]));

    // V5123 types a fluid tick's fluid as a namespaced FLUID_NAME, and `FluidRenameFix` merges the flowing fluids
    // into their still fluids. The merge is many-to-one: the leaf inverse keeps the merged id, and the chunk walk
    // resolves still or flowing from the ticked block (`split_flowing_fluid_ticks`).
    reg.fluid_name.add_structure_hook(FLUID_RENAME_VERSION, 0, enforce_namespaced_value_hook());
    register_value_rename(
        &mut reg.fluid_name,
        FLUID_RENAME_VERSION,
        0,
        RenameSpec::custom(Arc::new(merged_fluid), Arc::new(|_: &str| -> Option<String> { None })),
    );

    // `DefaultComponentSoundRemainderFix`: 26.4 reads an absent sound as none, so the older default is written out
    // where the component leaves it unset (`setFieldIfNotPresent`).
    reg.data_components.add_structure_converter(
        DEFAULT_SOUNDS_VERSION,
        0,
        Box::new(|components, _, _| {
            for (component, field, sound) in DEFAULT_SOUNDS {
                if let Some(component) = components.get_map_mut(component) {
                    if !component.has_key(field) {
                        component.set_string(field, sound);
                    }
                }
            }
        }),
    );
    // The inverse drops a sound equal to the older default, which an absent field means there. A 26.4 component with
    // no sound is silent; the older codec has no silent spelling, so it plays the default, reported.
    reg.data_components.add_reverse_converter(
        DEFAULT_SOUNDS_VERSION,
        0,
        Box::new(|components, _, _| {
            for (component, field, sound) in DEFAULT_SOUNDS {
                let Some(component) = components.get_map_mut(component) else {
                    continue;
                };
                match component.get(field) {
                    None => report_loss(
                        DEFAULT_SOUNDS_VERSION,
                        LossKind::UnsupportedInTarget,
                        Severity::Approximated,
                        format!("a silent {field} has no form before 26.4; the default sound plays"),
                    ),
                    Some(value) => {
                        let is_default = value
                            .as_java_string()
                            .and_then(JavaString::as_str)
                            .is_some_and(|id| correct_namespace(id) == sound);
                        if is_default {
                            component.take(field);
                        }
                    }
                }
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::{ConversionType, convert_data, convert_fluid_identity};
    use crate::nbt::{NbtMap, NbtValue};

    #[test]
    fn fluid_identity_merges_flowing_fluids_and_keeps_the_merged_id_on_downgrade() {
        for (old, new) in [
            ("minecraft:flowing_water", "minecraft:water"),
            ("flowing_lava", "minecraft:lava"),
            ("minecraft:water", "minecraft:water"),
        ] {
            let mut id = NbtValue::String(old.into());
            let _ = convert_fluid_identity(&mut id, 5023, 5136);
            assert_eq!(id.as_java_string().and_then(JavaString::as_str), Some(new), "{old}");
            let _ = convert_fluid_identity(&mut id, 5136, 5023);
            assert_eq!(id.as_java_string().and_then(JavaString::as_str), Some(new), "{old} downgraded");
        }
    }

    #[test]
    fn default_sounds_are_written_once_and_dropped_on_downgrade() {
        let mut equippable = NbtMap::new();
        equippable.set_string("slot", "head");
        equippable.set_string("shearing_sound", "minecraft:block.wool.break");
        let mut components = NbtMap::new();
        components.set_map("minecraft:equippable", equippable);
        components.set_map("minecraft:consumable", NbtMap::new());
        convert_data(ConversionType::DataComponents, &mut components, 5023, 5136).unwrap();
        let equippable = components.get_map("minecraft:equippable").unwrap();
        let sound = |map: &NbtMap, key: &str| map.get_java_string(key).and_then(JavaString::as_str).map(str::to_owned);
        assert_eq!(sound(equippable, "equip_sound").as_deref(), Some("minecraft:item.armor.equip_generic"));
        assert_eq!(sound(equippable, "shearing_sound").as_deref(), Some("minecraft:block.wool.break"));
        let consumable = components.get_map("minecraft:consumable").unwrap();
        assert_eq!(sound(consumable, "sound").as_deref(), Some("minecraft:entity.generic.eat"));

        let report = convert_data(ConversionType::DataComponents, &mut components, 5136, 5023).unwrap();
        assert!(report.entries.is_empty(), "{report:?}");
        let equippable = components.get_map("minecraft:equippable").unwrap();
        assert!(!equippable.has_key("equip_sound"));
        assert_eq!(sound(equippable, "shearing_sound").as_deref(), Some("minecraft:block.wool.break"));
        assert!(components.get_map("minecraft:consumable").unwrap().is_empty());

        let mut silent = NbtMap::new();
        silent.set_map("minecraft:consumable", NbtMap::new());
        let report = convert_data(ConversionType::DataComponents, &mut silent, 5136, 5023).unwrap();
        assert_eq!(report.entries.len(), 1, "{report:?}");
        assert_eq!(report.loss_count(), 0);
    }
}
