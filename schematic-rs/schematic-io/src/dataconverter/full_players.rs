//! Player and creative-hotbar schemas omitted by the original schematic-only port.
//! Shared living-entity fixes are registered beside their ENTITY implementation;
//! this module owns player-specific layout changes and versioned child traversal.

use std::sync::Arc;

use super::engine::Walker;
use super::helpers::make_block_position;
use super::loss::{LossKind, Severity, report_loss};
use super::registry::RegistryBuilder;
use super::types::{MapExt, ObjectType, ValueExt};
use super::version::encode_versions;
use super::walker::{convert, convert_list, convert_value_list};
use crate::nbt::{NbtMap, NbtValue};

const EQUIPMENT_VERSION: i32 = 4312;
const RESPAWN_VERSION: i32 = 4314;
const RESPAWN_ROTATION_VERSION: i32 = 4548;
const PLAYER_EQUIPMENT_SLOTS: &[(i32, &str)] = &[
    (100, "feet"),
    (101, "legs"),
    (102, "chest"),
    (103, "head"),
    (-106, "offhand"),
];

/// Each registration supplies the complete schema for its version. Later walker
/// versions replace earlier ones, so shared inventory children are visited once.
fn player_walker(version: i32) -> Walker {
    Arc::new(move |reg, data, from, to| {
        convert_list(reg, &reg.item_stack, data, "Inventory", from, to);
        convert_list(reg, &reg.item_stack, data, "EnderItems", from, to);
        if version >= 135 {
            if let Some(vehicle) = data.get_map_mut("RootVehicle") {
                convert(reg, &reg.entity, vehicle, "Entity", from, to);
            }
            convert_list(reg, &reg.entity, data, "ender_pearls", from, to);
        }
        if version >= 1022 {
            convert(reg, &reg.entity, data, "ShoulderEntityLeft", from, to);
            convert(reg, &reg.entity, data, "ShoulderEntityRight", from, to);
            if let Some(book) = data.get_map_mut("recipeBook") {
                convert_value_list(&reg.recipe, book, "recipes", from, to);
                convert_value_list(&reg.recipe, book, "toBeDisplayed", from, to);
            }
        }
        if version >= 1458 {
            // TEXT_COMPONENT is a dynamic type; the shared helper handles both
            // legacy JSON strings and modern NBT component values.
            convert(reg, &reg.text_component, data, "CustomName", from, to);
        }
        if version >= EQUIPMENT_VERSION {
            reg.entity_equipment.convert(reg, data, from, to);
        }
    })
}

fn move_inventory_equipment(data: &mut NbtMap) {
    let Some(inventory) = data.get_list_unchecked_mut("Inventory") else {
        return;
    };
    let mut equipment = NbtMap::new();
    inventory.retain_mut(|entry| {
        let Some(item) = entry.as_compound_mut() else {
            return true;
        };
        let Some((_, key)) = PLAYER_EQUIPMENT_SLOTS
            .iter()
            .find(|(slot, _)| Some(*slot) == item.get_int("Slot"))
        else {
            return true;
        };
        let mut item = std::mem::take(item);
        item.take("Slot");
        equipment.set_map(*key, item);
        false
    });
    data.set_map("equipment", equipment);
}

fn restore_inventory_equipment(data: &mut NbtMap) {
    if !matches!(data.get("equipment"), Some(NbtValue::Compound(_))) {
        return;
    }
    let Some(NbtValue::Compound(equipment)) = data.take("equipment") else {
        unreachable!()
    };
    let mut items = Vec::new();
    for (key, value) in equipment {
        let slot = PLAYER_EQUIPMENT_SLOTS
            .iter()
            .find(|(_, candidate)| key == *candidate)
            .map(|(slot, _)| *slot);
        match (slot, value) {
            (Some(slot), NbtValue::Compound(mut item)) => {
                item.set_byte("Slot", slot as i8);
                items.push(NbtValue::Compound(item));
            }
            (_, value) => {
                if !matches!(&value, NbtValue::Compound(map) if map.is_empty()) {
                    report_loss(
                        EQUIPMENT_VERSION,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        format!(
                            "player equipment slot {key:?} has no legacy inventory representation"
                        ),
                    );
                }
            }
        }
    }
    if items.is_empty() {
        return;
    }
    if let Some(inventory) = data.get_list_unchecked_mut("Inventory") {
        inventory.extend(items);
    } else {
        if data.has_key("Inventory") {
            report_loss(
                EQUIPMENT_VERSION,
                LossKind::Other,
                Severity::Loss,
                "non-list player Inventory replaced to restore equipment slots",
            );
        }
        data.set_list("Inventory", items);
    }
}

fn move_respawn_position(data: &mut NbtMap) {
    // V4314: boxed `getNumber` spawn coordinates through `V4309.makeBlockPosition`.
    if let Some(position) = make_block_position(data, "SpawnX", "SpawnY", "SpawnZ") {
        for key in ["SpawnX", "SpawnY", "SpawnZ"] {
            data.take(key);
        }
        let mut respawn = NbtMap::new();
        respawn.set_generic("pos", NbtValue::IntArray(position.to_vec()));
        for (from, to) in [
            ("SpawnAngle", "angle"),
            ("SpawnDimension", "dimension"),
            ("SpawnForced", "forced"),
        ] {
            if let Some(value) = data.take(from) {
                respawn.set_generic(to, value);
            }
        }
        data.set_map("respawn", respawn);
    }
    if let Some(position) = data.get_map("enteredNetherPosition") {
        let values =
            ["x", "y", "z"].map(|key| NbtValue::Double(position.get_double(key).unwrap_or(0.0)));
        data.take("enteredNetherPosition");
        data.set_list("entered_nether_pos", Vec::from(values));
    }
}

fn restore_respawn_position(data: &mut NbtMap) {
    let position = match data
        .get_map("respawn")
        .and_then(|respawn| respawn.get("pos"))
    {
        Some(NbtValue::IntArray(pos)) if pos.len() == 3 => Some([pos[0], pos[1], pos[2]]),
        _ => None,
    };
    if let Some([x, y, z]) = position {
        let Some(NbtValue::Compound(mut respawn)) = data.take("respawn") else {
            unreachable!()
        };
        respawn.take("pos");
        data.set_i32("SpawnX", x);
        data.set_i32("SpawnY", y);
        data.set_i32("SpawnZ", z);
        for (from, to) in [
            ("angle", "SpawnAngle"),
            ("dimension", "SpawnDimension"),
            ("forced", "SpawnForced"),
        ] {
            if let Some(value) = respawn.take(from) {
                data.set_generic(to, value);
            }
        }
        if !respawn.is_empty() {
            report_loss(
                RESPAWN_VERSION,
                LossKind::UnsupportedInTarget,
                Severity::Loss,
                "player respawn fields beyond position/angle/dimension/forced cannot be represented before V4314",
            );
        }
    }
    let position = data.get_list_unchecked("entered_nether_pos").and_then(|values| {
        if values.len() != 3 {
            return None;
        }
        Some([
            values[0].as_double()?,
            values[1].as_double()?,
            values[2].as_double()?,
        ])
    });
    if let Some(position) = position {
        let mut legacy = NbtMap::new();
        for (key, value) in ["x", "y", "z"].into_iter().zip(position) {
            legacy.set_f64(key, value);
        }
        data.take("entered_nether_pos");
        data.set_map("enteredNetherPosition", legacy);
    }
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    // PLAYER only adopts the shared equipment schema at this boundary. Without
    // a segment split its reverse child traversal could run ENTITY_EQUIPMENT's
    // older V4301 inverse before the player-specific inventory inverse V4312,
    // incorrectly moving player armor into mob-only ArmorItems/HandItems.
    // Keep the traversal-ownership transition atomic in both directions.
    reg.breakpoints.push(encode_versions(EQUIPMENT_VERSION, 0));
    for version in [99, 135, 1022, 1458, EQUIPMENT_VERSION] {
        reg.player
            .add_structure_walker(version, 0, player_walker(version));
    }
    reg.hotbar.add_structure_walker(
        1022,
        0,
        Arc::new(|reg, data, from, to| {
            for (_, value) in data.iter_mut() {
                if let Some(items) = value.as_list_mut() {
                    for item in items {
                        if let Some(item) = item.as_compound_mut() {
                            reg.item_stack.convert(reg, item, from, to);
                        }
                    }
                }
            }
        }),
    );
    reg.hotbar.add_structure_converter(
        3818,
        0,
        Box::new(|data, _, _| {
            // V3818: each `getList(key, MAP)` slot list; an air id or a non-positive `getInt("Count")` empties it.
            for (_, value) in data.iter_mut() {
                if value.as_list_of(ObjectType::Map).is_none() {
                    continue;
                }
                let Some(items) = value.as_list_mut() else {
                    continue;
                };
                for item in items {
                    if let Some(item) = item.as_compound_mut() {
                        if item.get_java_string("id").is_some_and(|id| id == "minecraft:air")
                            || item.get_int("Count").unwrap_or(0) <= 0
                        {
                            *item = NbtMap::new();
                        }
                    }
                }
            }
        }),
    );
    reg.player.add_structure_converter(
        2537,
        0,
        Box::new(|data, _, _| {
            // `V2537.convertDimension`: the boxed `getNumber(path).intValue()` (`-0.5d` is the overworld).
            if let Some(dimension) = data.get_number("Dimension") {
                data.set_string(
                    "Dimension",
                    match dimension.int_value() {
                        -1 => "minecraft:the_nether",
                        1 => "minecraft:the_end",
                        _ => "minecraft:overworld",
                    },
                );
            }
        }),
    );
    reg.player.add_reverse_converter(
        2537,
        0,
        Box::new(|data, _, _| {
            let dimension = match data.get_java_string("Dimension").and_then(nbt::JavaString::as_str) {
                Some("minecraft:overworld") => 0,
                Some("minecraft:the_nether") => -1,
                Some("minecraft:the_end") => 1,
                Some(id) => {
                    report_loss(
                        2537,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        format!("player dimension {id} has no pre-V2537 numeric representation"),
                    );
                    return;
                }
                None => return,
            };
            data.set_i32("Dimension", dimension);
        }),
    );
    reg.player.add_structure_converter(
        EQUIPMENT_VERSION,
        0,
        Box::new(|data, _, _| move_inventory_equipment(data)),
    );
    reg.player.add_reverse_converter(
        EQUIPMENT_VERSION,
        0,
        Box::new(|data, _, _| restore_inventory_equipment(data)),
    );
    reg.player.add_structure_converter(
        RESPAWN_VERSION,
        0,
        Box::new(|data, _, _| move_respawn_position(data)),
    );
    reg.player.add_reverse_converter(
        RESPAWN_VERSION,
        0,
        Box::new(|data, _, _| restore_respawn_position(data)),
    );
    reg.player.add_structure_converter(
        RESPAWN_ROTATION_VERSION,
        0,
        Box::new(|data, _, _| {
            let Some(respawn) = data.get_map_mut("respawn") else {
                return;
            };
            let yaw = respawn.get_float("angle").unwrap_or(0.0);
            respawn.take("angle");
            respawn.set_f32("yaw", yaw);
            respawn.set_f32("pitch", 0.0);
            if respawn.get_java_string("dimension").is_none() {
                respawn.set_string("dimension", "minecraft:overworld");
            }
        }),
    );
    reg.player.add_reverse_converter(
        RESPAWN_ROTATION_VERSION,
        0,
        Box::new(|data, _, _| {
            let Some(respawn) = data.get_map_mut("respawn") else {
                return;
            };
            if respawn.get_double("pitch").is_some_and(|pitch| pitch != 0.0) {
                report_loss(
                    RESPAWN_ROTATION_VERSION,
                    LossKind::UnsupportedInTarget,
                    Severity::Loss,
                    "respawn pitch is not supported before V4548",
                );
            }
            respawn.take("pitch");
            respawn.rename_key("yaw", "angle");
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::{
        convert_hotbar, convert_player, convert_player_reverse as reverse_player,
    };

    fn item(id: &str, slot: i8) -> NbtValue {
        let mut item = NbtMap::new();
        item.set_string("id", id);
        item.set_byte("Count", 1);
        item.set_byte("Slot", slot);
        NbtValue::Compound(item)
    }
    fn entity(id: &str) -> NbtMap {
        let mut entity = NbtMap::new();
        entity.set_string("id", id);
        entity
    }

    #[test]
    fn player_inventory_and_ender_items_use_item_conversion() {
        let mut player = NbtMap::new();
        player.set_list("Inventory", vec![item("minecraft:pottery_shard_archer", 0)]);
        player.set_list("EnderItems", vec![item("minecraft:pottery_shard_prize", 2)]);
        convert_player(&mut player, 3437, 3438);
        assert_eq!(
            player.get_list_unchecked("Inventory").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:archer_pottery_shard")
        );
        assert_eq!(
            player.get_list_unchecked("EnderItems").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:prize_pottery_shard")
        );
    }

    #[test]
    fn player_root_vehicle_shoulders_and_ender_pearls_use_entity_conversion() {
        let mut player = NbtMap::new();
        let mut vehicle = NbtMap::new();
        vehicle.set_map("Entity", entity("minecraft:salmon_mob"));
        player.set_map("RootVehicle", vehicle);
        player.set_map("ShoulderEntityLeft", entity("minecraft:salmon_mob"));
        player.set_map("ShoulderEntityRight", entity("minecraft:salmon_mob"));
        player.set_list(
            "ender_pearls",
            vec![NbtValue::Compound(entity("minecraft:salmon_mob"))],
        );
        convert_player(&mut player, 1485, 1486);
        assert_eq!(
            player
                .get_map("RootVehicle")
                .unwrap()
                .get_map("Entity")
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:salmon")
        );
        for key in ["ShoulderEntityLeft", "ShoulderEntityRight"] {
            assert_eq!(
                player.get_map(key).unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
                Some("minecraft:salmon")
            );
        }
        assert_eq!(
            player.get_list_unchecked("ender_pearls").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:salmon")
        );
    }

    #[test]
    fn player_custom_name_uses_shared_living_conversion() {
        let mut player = NbtMap::new();
        player.set_string("CustomName", "A player");
        convert_player(&mut player, 1457, 1458);
        assert_eq!(
            player.get_java_string("CustomName").and_then(nbt::JavaString::as_str),
            Some(r#"{"text":"A player"}"#)
        );
        let losses = reverse_player(&mut player, 1458, 1457);
        assert_eq!(player.get_java_string("CustomName").and_then(nbt::JavaString::as_str), Some("A player"));
        assert!(losses.is_empty());
    }

    #[test]
    fn player_uuid_and_vehicle_attach_are_packed_and_round_trip() {
        let mut player = NbtMap::new();
        player.set_i64("UUIDMost", 1);
        player.set_i64("UUIDLeast", -2);
        let mut vehicle = NbtMap::new();
        vehicle.set_i64("AttachMost", -3);
        vehicle.set_i64("AttachLeast", 4);
        player.set_map("RootVehicle", vehicle);
        let original = player.clone();
        convert_player(&mut player, 2513, 2514);
        assert_eq!(
            player.get("UUID"),
            Some(&NbtValue::IntArray(vec![0, 1, -1, -2]))
        );
        assert_eq!(
            player.get_map("RootVehicle").unwrap().get("Attach"),
            Some(&NbtValue::IntArray(vec![-1, -3, 0, 4]))
        );
        assert!(reverse_player(&mut player, 2514, 2513).is_empty());
        assert_eq!(player, original);
    }

    #[test]
    fn player_attribute_modifiers_share_uuid_conversion() {
        let mut modifier = NbtMap::new();
        modifier.set_i64("UUIDMost", -4);
        modifier.set_i64("UUIDLeast", 5);
        let mut attribute = NbtMap::new();
        attribute.set_list("Modifiers", vec![NbtValue::Compound(modifier)]);
        let mut player = NbtMap::new();
        player.set_list("Attributes", vec![NbtValue::Compound(attribute)]);
        let original = player.clone();
        convert_player(&mut player, 2513, 2514);
        let modifier = player.get_list_unchecked("Attributes").unwrap()[0]
            .as_compound_ref()
            .unwrap()
            .get_list_unchecked("Modifiers")
            .unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            modifier.get("UUID"),
            Some(&NbtValue::IntArray(vec![-1, -4, 0, 5]))
        );
        assert!(reverse_player(&mut player, 2514, 2513).is_empty());
        assert_eq!(player, original);
    }

    #[test]
    fn player_dimensions_use_numeric_and_namespaced_schemas() {
        for (old, new) in [
            (0, "minecraft:overworld"),
            (-1, "minecraft:the_nether"),
            (1, "minecraft:the_end"),
        ] {
            let mut player = NbtMap::new();
            player.set_i32("Dimension", old);
            convert_player(&mut player, 2536, 2537);
            assert_eq!(player.get_java_string("Dimension").and_then(nbt::JavaString::as_str), Some(new));
            assert!(reverse_player(&mut player, 2537, 2536).is_empty());
            assert_eq!(player.get_int("Dimension"), Some(old));
        }
    }

    /// WC-006: V2537 reads the boxed number, whose `intValue()` truncates `-0.5d` to the overworld (0) where
    /// NumericTag's floor would give the nether (-1); an integer -1 stays the nether.
    #[test]
    fn fractional_player_dimension_uses_boxed_int_value() {
        for (dimension, expected) in [
            (NbtValue::Double(-0.5), "minecraft:overworld"),
            (NbtValue::Double(-1.5), "minecraft:the_nether"),
            (NbtValue::Float(1.9), "minecraft:the_end"),
            (NbtValue::Int(-1), "minecraft:the_nether"),
        ] {
            let mut player = NbtMap::new();
            player.set_generic("Dimension", dimension.clone());
            convert_player(&mut player, 2536, 2537);
            assert_eq!(
                player.get_java_string("Dimension"),
                Some(&nbt::JavaString::from(expected)),
                "{dimension:?}"
            );
        }
    }

    /// WC-006: V4314 builds the respawn position from boxed spawn coordinates (`-0.5d` is 0).
    #[test]
    fn fractional_spawn_coordinates_truncate_toward_zero() {
        let mut player = NbtMap::new();
        player.set_f64("SpawnX", -0.5);
        player.set_i32("SpawnY", 64);
        player.set_f64("SpawnZ", -1.5);
        convert_player(&mut player, 4313, 4314);
        assert_eq!(
            player.get_map("respawn").and_then(|respawn| respawn.get("pos")),
            Some(&NbtValue::IntArray(vec![0, 64, -1]))
        );
    }

    #[test]
    fn unrepresentable_player_dimension_reports_loss_without_relocating_player() {
        let mut player = NbtMap::new();
        player.set_string("Dimension", "mod:moon");
        assert_eq!(reverse_player(&mut player, 2537, 2536).loss_count(), 1);
        assert_eq!(player.get_java_string("Dimension").and_then(nbt::JavaString::as_str), Some("mod:moon"));
    }

    #[test]
    fn player_effect_factor_data_uses_shared_conversion() {
        let mut factor = NbtMap::new();
        factor.set_i32("effect_changed_timestamp", 55);
        let mut effect = NbtMap::new();
        effect.set_i32("Duration", 20);
        effect.set_map("FactorCalculationData", factor);
        let mut player = NbtMap::new();
        player.set_list("ActiveEffects", vec![NbtValue::Compound(effect)]);
        let original = player.clone();
        convert_player(&mut player, 3321, 3322);
        let factor = player.get_list_unchecked("ActiveEffects").unwrap()[0]
            .as_compound_ref()
            .unwrap()
            .get_map("FactorCalculationData")
            .unwrap();
        assert_eq!(factor.get_int("ticks_active"), Some(35));
        assert!(reverse_player(&mut player, 3322, 3321).is_empty());
        assert_eq!(player, original);
    }

    #[test]
    fn player_active_effect_ids_and_hidden_effects_convert_recursively() {
        let mut hidden = NbtMap::new();
        hidden.set_byte("Id", 2);
        hidden.set_i32("Duration", 9);
        let mut effect = NbtMap::new();
        effect.set_byte("Id", 1);
        effect.set_map("HiddenEffect", hidden);
        let mut player = NbtMap::new();
        player.set_list("ActiveEffects", vec![NbtValue::Compound(effect)]);
        convert_player(&mut player, 3567, 3568);
        let effect = player.get_list_unchecked("active_effects").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(effect.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:speed"));
        assert_eq!(
            effect.get_map("hidden_effect").unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:slowness")
        );
        assert_eq!(
            effect.get_map("hidden_effect").unwrap().get_int("duration"),
            Some(9)
        );
    }

    #[test]
    fn player_attributes_share_all_attribute_renamers() {
        let mut attribute = NbtMap::new();
        attribute.set_string("Name", "minecraft:horse.jump_strength");
        attribute.set_f64("Base", 0.7);
        let mut player = NbtMap::new();
        player.set_list("Attributes", vec![NbtValue::Compound(attribute)]);
        convert_player(&mut player, 3813, 4055);
        let attribute = player.get_list_unchecked("attributes").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(attribute.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:jump_strength"));
        assert_eq!(attribute.get_double("base"), Some(0.7));
        assert!(reverse_player(&mut player, 4055, 3813).is_empty());
        let attribute = player.get_list_unchecked("Attributes").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            attribute.get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:horse.jump_strength")
        );
    }

    #[test]
    fn player_new_name_tag_distance_attribute_is_converted_both_directions() {
        let mut attribute = NbtMap::new();
        attribute.set_string("id", "minecraft:nameplate_distance");
        let mut player = NbtMap::new();
        player.set_list("attributes", vec![NbtValue::Compound(attribute)]);
        convert_player(&mut player, 4887, 4888);
        assert_eq!(
            player.get_list_unchecked("attributes").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:name_tag_distance")
        );
        assert!(reverse_player(&mut player, 4888, 4887).is_empty());
        assert_eq!(
            player.get_list_unchecked("attributes").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:nameplate_distance")
        );
    }

    #[test]
    fn player_inventory_equipment_moves_signed_slots_and_retains_regular_items() {
        let mut player = NbtMap::new();
        player.set_list(
            "Inventory",
            vec![
                item("minecraft:stone", 0),
                item("minecraft:diamond_boots", 100),
                item("minecraft:shield", -106),
            ],
        );
        convert_player(&mut player, 4311, 4312);
        assert_eq!(player.get_list_unchecked("Inventory").unwrap().len(), 1);
        let equipment = player.get_map("equipment").unwrap();
        assert_eq!(
            equipment.get_map("feet").unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:diamond_boots")
        );
        assert!(!equipment.get_map("feet").unwrap().has_key("Slot"));
        assert_eq!(
            equipment.get_map("offhand").unwrap().get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:shield")
        );
        assert!(reverse_player(&mut player, 4312, 4311).is_empty());
        assert!(!player.has_key("equipment"));
        let inventory = player.get_list_unchecked("Inventory").unwrap();
        assert_eq!(inventory.len(), 3);
        assert!(
            inventory
                .iter()
                .any(|item| item.as_compound_ref().unwrap().get_int("Slot") == Some(-106))
        );
    }

    #[test]
    fn player_equipment_children_convert_after_move_and_before_reverse_move() {
        let mut player = NbtMap::new();
        player.set_list(
            "Inventory",
            vec![item("minecraft:pottery_shard_archer", 100)],
        );
        convert_player(&mut player, 3437, 4312);
        let equipment = player.get_map("equipment").unwrap();
        let boots = equipment.get_map("feet").unwrap();
        assert_eq!(
            boots.get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:archer_pottery_sherd")
        );
        assert!(boots.has_key("count"));
        assert!(!boots.has_key("Count"));
        reverse_player(&mut player, 4312, 3437);
        assert!(!player.has_key("ArmorItems"));
        assert!(!player.has_key("HandItems"));
        assert_eq!(player.get_list_unchecked("Inventory").unwrap().len(), 1);
        let boots = player.get_list_unchecked("Inventory").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            boots.get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:pottery_shard_archer")
        );
        assert_eq!(boots.get_int("Slot"), Some(100));
        assert!(boots.has_key("Count"));
    }

    #[test]
    fn player_extra_equipment_slots_report_loss_on_downgrade() {
        let mut player = NbtMap::new();
        let mut equipment = NbtMap::new();
        equipment.set_map("body", entity("minecraft:elytra"));
        player.set_map("equipment", equipment);
        assert_eq!(reverse_player(&mut player, 4312, 4311).loss_count(), 1);
    }

    #[test]
    fn player_sleep_respawn_and_nether_positions_round_trip() {
        let mut player = NbtMap::new();
        for (key, value) in [
            ("SpawnX", 7),
            ("SpawnY", 64),
            ("SpawnZ", -9),
            ("SleepingX", 8),
            ("SleepingY", 65),
            ("SleepingZ", -10),
        ] {
            player.set_i32(key, value);
        }
        player.set_f32("SpawnAngle", 23.0);
        player.set_string("SpawnDimension", "minecraft:the_end");
        player.set_bool("SpawnForced", true);
        let mut nether = NbtMap::new();
        for (key, value) in [("x", -2.5), ("y", 67.0), ("z", 9.25)] {
            nether.set_f64(key, value);
        }
        player.set_map("enteredNetherPosition", nether);
        let original = player.clone();
        convert_player(&mut player, 4313, 4314);
        assert_eq!(
            player.get("sleeping_pos"),
            Some(&NbtValue::IntArray(vec![8, 65, -10]))
        );
        assert_eq!(
            player.get_map("respawn").unwrap().get("pos"),
            Some(&NbtValue::IntArray(vec![7, 64, -9]))
        );
        assert_eq!(
            player.get_map("respawn").unwrap().get_java_string("dimension").and_then(nbt::JavaString::as_str),
            Some("minecraft:the_end")
        );
        assert_eq!(
            player.get_list_unchecked("entered_nether_pos").unwrap(),
            &[
                NbtValue::Double(-2.5),
                NbtValue::Double(67.0),
                NbtValue::Double(9.25)
            ]
        );
        assert!(reverse_player(&mut player, 4314, 4313).is_empty());
        assert_eq!(player, original);
    }

    #[test]
    fn incomplete_legacy_respawn_position_is_not_removed() {
        let mut player = NbtMap::new();
        player.set_i32("SpawnX", 12);
        player.set_i32("SpawnZ", 13);
        convert_player(&mut player, 4313, 4314);
        assert!(!player.has_key("respawn"));
        assert_eq!(player.get_int("SpawnX"), Some(12));
    }

    #[test]
    fn player_respawn_rotation_and_default_dimension_follow_reference() {
        let mut player = NbtMap::new();
        let mut respawn = NbtMap::new();
        respawn.set_f32("angle", 55.0);
        player.set_map("respawn", respawn);
        convert_player(&mut player, 4547, 4548);
        let respawn = player.get_map("respawn").unwrap();
        assert_eq!(respawn.get_java_string("dimension").and_then(nbt::JavaString::as_str), Some("minecraft:overworld"));
        assert_eq!(respawn.get_double("yaw"), Some(55.0));
        assert_eq!(respawn.get_double("pitch"), Some(0.0));
        assert!(!respawn.has_key("angle"));
        assert!(reverse_player(&mut player, 4548, 4547).is_empty());
        assert_eq!(
            player.get_map("respawn").unwrap().get_double("angle"),
            Some(55.0)
        );
    }

    #[test]
    fn respawn_pitch_loss_is_visible() {
        let mut player = NbtMap::new();
        let mut respawn = NbtMap::new();
        respawn.set_f32("yaw", 55.0);
        respawn.set_f32("pitch", 11.0);
        player.set_map("respawn", respawn);
        assert_eq!(reverse_player(&mut player, 4548, 4547).loss_count(), 1);
    }

    #[test]
    fn player_locator_style_is_shared_and_reports_nondefault_downgrades() {
        let mut player = NbtMap::new();
        player.set_map("locator_bar_icon", NbtMap::new());
        convert_player(&mut player, 4423, 4424);
        assert_eq!(
            player
                .get_map("locator_bar_icon")
                .unwrap()
                .get_java_string("style").and_then(nbt::JavaString::as_str),
            Some("minecraft:default")
        );
        player
            .get_map_mut("locator_bar_icon")
            .unwrap()
            .set_string("style", "mod:custom");
        assert_eq!(reverse_player(&mut player, 4424, 4423).loss_count(), 1);
    }

    #[test]
    fn creative_hotbar_walks_items_and_purges_unusable_slots_before_component_split() {
        let mut hotbar = NbtMap::new();
        let mut air = NbtMap::new();
        air.set_string("id", "minecraft:air");
        air.set_byte("Count", 5);
        hotbar.set_list(
            "0",
            vec![
                item("minecraft:pottery_shard_archer", 0),
                NbtValue::Compound(air),
            ],
        );
        convert_hotbar(&mut hotbar, 3437, 3818);
        let items = hotbar.get_list_unchecked("0").unwrap();
        let first = items[0].as_compound_ref().unwrap();
        assert_eq!(
            first.get_java_string("id").and_then(nbt::JavaString::as_str),
            Some("minecraft:archer_pottery_sherd")
        );
        assert_eq!(first.get_int("count"), Some(1));
        assert!(items[1].as_compound_ref().unwrap().is_empty());
    }

    #[test]
    fn player_fall_distance_uses_java_float_narrowing_before_double_storage() {
        let mut player = NbtMap::new();
        player.set_f64("FallDistance", 1.0000000000000002);
        convert_player(&mut player, 4302, 4303);
        assert_eq!(player.get_double("fall_distance"), Some(1.0));
        assert!(!player.has_key("FallDistance"));
    }
    #[test]
    fn player_recipe_book_walks_known_and_pending_recipes() {
        let mut player = NbtMap::new();
        let mut book = NbtMap::new();
        for path in ["recipes", "toBeDisplayed"] {
            book.set_list(path, vec![NbtValue::String("minecraft:sugar".into())]);
        }
        player.set_map("recipeBook", book);
        convert_player(&mut player, 2099, 2100);
        let book = player.get_map("recipeBook").unwrap();
        for path in ["recipes", "toBeDisplayed"] {
            assert_eq!(
                book.get_list_unchecked(path).unwrap()[0].as_string(),
                Some("minecraft:sugar_from_sugar_cane")
            );
        }
    }

    #[test]
    fn effect_timestamps_follow_java_wrapping_arithmetic() {
        let mut factor = NbtMap::new();
        factor.set_i32("effect_changed_timestamp", i32::MIN);
        let mut effect = NbtMap::new();
        effect.set_i32("Duration", 1);
        effect.set_map("FactorCalculationData", factor);
        let mut player = NbtMap::new();
        player.set_list("ActiveEffects", vec![NbtValue::Compound(effect)]);
        let original = player.clone();
        convert_player(&mut player, 3321, 3322);
        let factor = player.get_list_unchecked("ActiveEffects").unwrap()[0]
            .as_compound_ref()
            .unwrap()
            .get_map("FactorCalculationData")
            .unwrap();
        assert_eq!(factor.get_int("ticks_active"), Some(i32::MAX));
        assert!(reverse_player(&mut player, 3322, 3321).is_empty());
        assert_eq!(player, original);
    }
    #[test]
    fn player_legacy_attribute_camelcase_names_share_old_attribute_renamer() {
        let mut attribute = NbtMap::new();
        attribute.set_string("Name", "generic.maxHealth");
        let mut player = NbtMap::new();
        player.set_list("Attributes", vec![NbtValue::Compound(attribute)]);
        convert_player(&mut player, 2522, 2523);
        assert_eq!(
            player.get_list_unchecked("Attributes").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:generic.max_health")
        );
        let losses = reverse_player(&mut player, 2523, 2522);
        assert_eq!(losses.len(), 1); // Canonical preimage selected from old aliases.
        assert_eq!(
            player.get_list_unchecked("Attributes").unwrap()[0]
                .as_compound_ref()
                .unwrap()
                .get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("generic.maxHealth")
        );
    }
}
