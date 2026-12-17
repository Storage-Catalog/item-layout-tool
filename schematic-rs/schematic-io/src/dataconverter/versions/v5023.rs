//! 26.3 content fixes, traced against DataFixers.java and its named fixes in the locked 26.3 source.
//! World containers keep their source schema on save-back; these registrations own nested content semantics.
use super::super::{
    helpers::{correct_namespace, fix_component_ids, identifier_parts},
    loss::{LossKind, Severity, report_loss},
    registry::RegistryBuilder,
    types::{MapExt, ValueExt},
};
use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;
const SIDES: [&str; 4] = ["back", "left", "right", "front"];
const SWING: &str = "minecraft:swing_animation";
const ATTACK: &str = "minecraft:attack_animation";
const INTERACT: &str = "minecraft:interact_animation";
const MAPS: [(&str, &str, &str); 11] = [
    ("mansion", "woodland_explorer_map", "filled_map.mansion"),
    ("monument", "ocean_explorer_map", "filled_map.monument"),
    (
        "trial_chambers",
        "trial_explorer_map",
        "filled_map.trial_chambers",
    ),
    (
        "jungle_temple",
        "jungle_explorer_map",
        "filled_map.explorer_jungle",
    ),
    (
        "swamp_hut",
        "swamp_explorer_map",
        "filled_map.explorer_swamp",
    ),
    (
        "village_desert",
        "desert_village_map",
        "filled_map.village_desert",
    ),
    (
        "village_plains",
        "plains_village_map",
        "filled_map.village_plains",
    ),
    (
        "village_savanna",
        "savanna_village_map",
        "filled_map.village_savanna",
    ),
    (
        "village_snowy",
        "snowy_village_map",
        "filled_map.village_snowy",
    ),
    (
        "village_taiga",
        "taiga_village_map",
        "filled_map.village_taiga",
    ),
    ("red_x", "buried_treasure_map", "filled_map.buried_treasure"),
];
const RENAMES: [(&str, &str); 5] = [
    ("ocean_explorer_map", "ocean_monument_map"),
    ("swamp_explorer_map", "swamp_hut_map"),
    ("trial_explorer_map", "buried_trial_chambers_map"),
    ("woodland_explorer_map", "woodland_mansion_map"),
    ("jungle_explorer_map", "jungle_pyramid_map"),
];
fn unflatten(map: &mut NbtMap, key: &str) {
    let Some(list) = map.get_list_unchecked(key) else {
        return;
    };
    // Item ids are carried as exact Java text; a missing or non-string side is a brick.
    let ids: Vec<JavaString> = (0..4)
        .map(|i| {
            list.get(i)
                .and_then(ValueExt::as_java_string)
                .cloned()
                .unwrap_or_else(|| JavaString::from("minecraft:brick"))
        })
        .collect();
    if ids.iter().any(|s| s.is_empty()) {
        return;
    }
    let mut sides = NbtMap::new();
    for (side, id) in SIDES.into_iter().zip(ids) {
        let mut item = NbtMap::new();
        item.set_string("id", id);
        sides.set_map(side, item);
    }
    map.set_map(key, sides);
}
fn flatten(map: &mut NbtMap, key: &str) {
    let Some(sides) = map.get_map(key) else {
        return;
    };
    let mut ids = Vec::new();
    for side in SIDES {
        let item = sides.get_map(side);
        let id = item
            .and_then(|m| m.get_java_string("id"))
            .cloned()
            .unwrap_or_else(|| JavaString::from("minecraft:brick"));
        if item.is_some_and(|m| m.get_map("components").is_some()) {
            report_loss(
                4996,
                LossKind::ComponentDropped,
                Severity::Loss,
                "Pot decoration item components have no list-of-item-ids representation",
            );
        }
        ids.push(NbtValue::String(id));
    }
    map.set_list(key, ids);
}
pub fn register(reg: &mut RegistryBuilder) {
    // V4997's schema adds the poplar boats; the chest boat's `Items` is a list of item stacks.
    reg.entity.add_walker(4997, 0, "minecraft:poplar_chest_boat", super::super::walker::item_lists(&["Items"]));
    reg.data_components.add_structure_walker(
        4996,
        0,
        std::sync::Arc::new(|reg, m, from, to| {
            super::v4307::data_components_walker(reg, m, from, to);
            if let Some(sides) = m.get_map_mut("minecraft:pot_decorations") {
                for side in SIDES {
                    super::super::walker::convert(reg, &reg.item_stack, sides, side, from, to);
                }
            }
        }),
    );
    reg.tile_entity.add_walker(
        4996,
        1,
        "minecraft:decorated_pot",
        std::sync::Arc::new(|reg, m, from, to| {
            super::super::walker::convert(reg, &reg.item_stack, m, "item", from, to);
            if let Some(sides) = m.get_map_mut("sherds") {
                for side in SIDES {
                    super::super::walker::convert(reg, &reg.item_stack, sides, side, from, to);
                }
            }
        }),
    );
    reg.block_state.add_structure_walker(
        5006,
        0,
        std::sync::Arc::new(|reg, m, from, to| {
            super::super::walker::convert_value(&reg.block_name, m, "id", from, to)
        }),
    );

    reg.data_components.add_structure_converter(
        4996,
        0,
        Box::new(|m, _, _| unflatten(m, "minecraft:pot_decorations")),
    );
    reg.data_components.add_reverse_converter(
        4996,
        0,
        Box::new(|m, _, _| flatten(m, "minecraft:pot_decorations")),
    );
    reg.tile_entity.add_converter_for_id(
        "minecraft:decorated_pot",
        4996,
        1,
        Box::new(|m, _, _| {
            if !m.has_key("sherds") {
                m.set_list("sherds", Vec::<NbtValue>::new());
            }
            unflatten(m, "sherds")
        }),
    );
    reg.tile_entity.add_reverse_converter(
        4996,
        1,
        Box::new(|m, _, _| {
            if m.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:decorated_pot") {
                flatten(m, "sherds");
            }
        }),
    );
    for id in ["minecraft:sign", "minecraft:hanging_sign"] {
        reg.tile_entity.add_converter_for_id(
            id,
            5002,
            0,
            Box::new(|m, _, _| m.set_bool("allow_op_features", true)),
        );
        reg.tile_entity.add_reverse_converter(
            5002,
            0,
            Box::new(|m, _, _| {
                if matches!(
                    m.get_java_string("id").and_then(nbt::JavaString::as_str),
                    Some("minecraft:sign" | "minecraft:hanging_sign")
                ) {
                    if m.get_boolean("allow_op_features") == Some(false) {
                        report_loss(
                            5002,
                            LossKind::Other,
                            Severity::Loss,
                            "Older signs cannot disable operator features",
                        );
                    }
                    m.take("allow_op_features");
                }
            }),
        );
    }
    reg.block_state.add_structure_converter(
        5006,
        0,
        Box::new(|m, _, _| {
            m.rename_key("Name", "id");
            m.rename_key("Properties", "properties");
        }),
    );
    reg.block_state.add_reverse_converter(
        5006,
        0,
        Box::new(|m, _, _| {
            m.rename_key("id", "Name");
            m.rename_key("properties", "Properties");
        }),
    );
    // `SwingAnimationComponentSplitFix` as 26.4 edits it in place: `ExtraDataFixUtils.fixComponentsIds` with values
    // renamed, so the component, a hidden tooltip naming it and its removed-component key (`!id`) all split in two.
    reg.data_components.add_structure_converter(
        5007,
        0,
        Box::new(|m, _, _| {
            fix_component_ids(
                m,
                &|id| {
                    if id == SWING {
                        vec![ATTACK.to_owned(), INTERACT.to_owned()]
                    } else {
                        vec![id.to_owned()]
                    }
                },
                true,
            )
        }),
    );
    reg.data_components.add_reverse_converter(
        5007,
        0,
        Box::new(|m, _, _| {
            let a = m.take(ATTACK);
            let b = m.take(INTERACT);
            if a != b && (a.is_some() || b.is_some()) {
                report_loss(
                    5007,
                    LossKind::Other,
                    Severity::Approximated,
                    "Attack and interaction animations merged into one swing animation",
                );
            }
            if let Some(v) = a.or(b) {
                m.set_generic(SWING, v);
            }
            let a = m.take(format!("!{ATTACK}"));
            let b = m.take(format!("!{INTERACT}"));
            if a.is_some() != b.is_some() {
                report_loss(5007, LossKind::Other, Severity::Approximated, "Removing only one of the attack and interaction animations removes the swing animation");
            }
            if let Some(v) = a.or(b) {
                m.set_generic(format!("!{SWING}"), v);
            }
            if let Some(hidden) = m
                .get_map_mut("minecraft:tooltip_display")
                .and_then(|display| display.get_list_unchecked_mut("hidden_components"))
            {
                let split = |entry: &NbtValue| {
                    entry
                        .as_java_string()
                        .and_then(nbt::JavaString::as_str)
                        .map(correct_namespace)
                        .filter(|id| id == ATTACK || id == INTERACT)
                };
                let hid: Vec<String> = hidden.iter().filter_map(split).collect();
                if !hid.is_empty() {
                    hidden.retain(|entry| split(entry).is_none());
                    hidden.push(NbtValue::String(SWING.into()));
                    if !(hid.iter().any(|id| id == ATTACK) && hid.iter().any(|id| id == INTERACT)) {
                        report_loss(5007, LossKind::Other, Severity::Approximated, "Hiding only one of the attack and interaction animations hides the swing animation");
                    }
                }
            }
        }),
    );
    reg.item_stack.add_structure_converter(
        5008,
        0,
        Box::new(|m, _, _| {
            // The item id and the decoration type are identifiers (`NamespacedSchema.ensureNamespaced`): `mansion`,
            // `:mansion` and `minecraft:mansion` are one type.
            let item = m.get_java_string("id").and_then(nbt::JavaString::as_str).and_then(identifier_parts);
            if item != Some(("minecraft", "filled_map")) {
                return;
            }
            let ty = m
                .get_map("components")
                .and_then(|c| c.get_map("minecraft:map_decorations"))
                .and_then(|d| d.get_map("+"))
                .and_then(|d| d.get_java_string("type").and_then(nbt::JavaString::as_str))
                .and_then(identifier_parts)
                .filter(|(namespace, _)| *namespace == "minecraft")
                .map(|(_, path)| path.to_owned());
            if let Some((_, id, name)) = ty.and_then(|ty| MAPS.iter().find(|(d, _, _)| *d == ty)) {
                m.set_string("id", format!("minecraft:{id}"));
                if let Some(c) = m.get_map_mut("components") {
                    if c.get_map("minecraft:item_name")
                        .filter(|n| n.len() == 1)
                        .and_then(|n| n.get_java_string("translate").and_then(nbt::JavaString::as_str))
                        == Some(*name)
                    {
                        c.take("minecraft:item_name");
                    }
                }
            }
        }),
    );
    reg.item_stack.add_reverse_converter(
        5008,
        0,
        Box::new(|m, _, _| {
            let id = m
                .get_java_string("id").and_then(nbt::JavaString::as_str)
                .and_then(identifier_parts)
                .filter(|(namespace, _)| *namespace == "minecraft")
                .map(|(_, path)| path.to_owned());
            if let Some((_, _, name)) = id.and_then(|id| MAPS.iter().find(|(_, v, _)| *v == id)) {
                m.set_string("id", "minecraft:filled_map");
                // The explorer item's own default title is the target's `item_name`: built whether or not the
                // stack had any component overrides (a bare `{id, count}` explorer map is valid).
                if m.get_map("components").is_none() {
                    m.set_map("components", NbtMap::new());
                }
                if let Some(c) = m.get_map_mut("components") {
                    if !c.has_key("minecraft:item_name") {
                        let mut n = NbtMap::new();
                        n.set_string("translate", *name);
                        c.set_map("minecraft:item_name", n);
                    }
                }
            }
        }),
    );
    // `MapColorComponentRemovalFix` became `RemoveDataComponentFix` in 26.4: the component goes, and so do a hidden
    // tooltip naming it and its removed-component key.
    reg.data_components.add_structure_converter(
        5008,
        0,
        Box::new(|m, _, _| {
            fix_component_ids(m, &|id| if id == "minecraft:map_color" { Vec::new() } else { vec![id.to_owned()] }, true)
        }),
    );
    super::super::helpers::register_item_rename(
        reg,
        5012,
        super::super::helpers::RenameSpec::custom(
            std::sync::Arc::new(|id| {
                RENAMES.iter().find_map(|(a, b)| {
                    (id == format!("minecraft:{a}")).then(|| format!("minecraft:{b}"))
                })
            }),
            std::sync::Arc::new(|id| {
                RENAMES.iter().find_map(|(a, b)| {
                    (id == format!("minecraft:{b}")).then(|| format!("minecraft:{a}"))
                })
            }),
        ),
    );
    reg.data_components.add_structure_converter(
        5014,
        0,
        Box::new(|m, _, _| {
            m.take("minecraft:block_transformer");
        }),
    );
    reg.item_stack.add_structure_converter(
        5016,
        0,
        Box::new(|m, _, _| {
            if m.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:map") {
                if let Some(n) = m
                    .get_map_mut("components")
                    .and_then(|m| m.get_map_mut("minecraft:item_name"))
                {
                    if n.len() == 1
                        && n.get_java_string("translate").and_then(nbt::JavaString::as_str) == Some("filled_map.buried_treasure")
                    {
                        n.set_string("translate", "item.minecraft.buried_treasure_map");
                    }
                }
            }
        }),
    );
    reg.item_stack.add_reverse_converter(
        5016,
        0,
        Box::new(|m, _, _| {
            if m.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:map") {
                if let Some(n) = m
                    .get_map_mut("components")
                    .and_then(|m| m.get_map_mut("minecraft:item_name"))
                {
                    if n.len() == 1
                        && n.get_java_string("translate").and_then(nbt::JavaString::as_str) == Some("item.minecraft.buried_treasure_map")
                    {
                        n.set_string("translate", "filled_map.buried_treasure");
                    }
                }
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explorer_map_rename_is_shared_by_nested_item_walkers_in_both_directions() {
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:stick");
        let mut components = NbtMap::new();
        let mut sides = NbtMap::new();
        let mut decoration = NbtMap::new();
        decoration.set_string("id", "minecraft:woodland_explorer_map");
        sides.set_map("front", decoration);
        components.set_map("minecraft:pot_decorations", sides);
        item.set_map("components", components);
        super::super::super::registry::convert_item_stack(&mut item, 5008, 5023);
        let name = |item: &NbtMap| {
            item.get_map("components")
                .unwrap()
                .get_map("minecraft:pot_decorations")
                .unwrap()
                .get_map("front")
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str)
                .unwrap()
                .to_owned()
        };
        assert_eq!(name(&item), "minecraft:woodland_mansion_map");
        super::super::super::registry::convert_item_stack_reverse(&mut item, 5023, 5008);
        assert_eq!(name(&item), "minecraft:woodland_explorer_map");
    }
}
