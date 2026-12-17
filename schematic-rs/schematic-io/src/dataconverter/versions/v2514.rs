//! V2514 (20w11a + 1) — content and player conversions of `V2514.java`.
//!
//! The big entity/tile-entity/item UUID migration from `*Most`/`*Least` longs (or
//! `M`/`L` compounds, or UUID strings) to the modern int-array form
//! (V2514.java:296-588).
//!
//! Ported (schematic-relevant):
//!   * ENTITY structure converter: `UUID` least/most -> int-array `UUID`.
//!   * per-id converters over the abstract-horse / tameable / animal / mob /
//!     living / projectile sets, plus the special cases (bee, zombified_piglin,
//!     fox, item, shulker_bullet, area_effect_cloud, zombie_villager,
//!     evoker_fangs, piglin).
//!   * TILE_ENTITY `conduit` (target_uuid -> Target) and `skull` (Owner -> SkullOwner).
//!   * ITEM_STACK: AttributeModifiers UUIDs + player_head SkullOwner Id.
//!
//! PLAYER converts its own UUID, attributes and RootVehicle.Attach here. LEVEL
//! and SAVED_DATA_RAIDS use the same UUID helpers in their family modules.
//!
//! The `replace_uuid_least_most` / `replace_uuid_ml_tag` / `create_uuid_from_longs`
//! helpers use Java's `||` (either half non-zero) rule, distinct from V2511's `&&`.
//! Shared format helpers live in full_uuid; each data family owns its traversal.
//!
//! VERSION = MCVersions.V20W11A (2513) + 1 = 2514.

use crate::nbt::{NbtMap, NbtValue};

use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType, ValueExt};

const VERSION: i32 = 2514;

const ABSTRACT_HORSES: &[&str] = &[
    "minecraft:donkey",
    "minecraft:horse",
    "minecraft:llama",
    "minecraft:mule",
    "minecraft:skeleton_horse",
    "minecraft:trader_llama",
    "minecraft:zombie_horse",
];

const TAMEABLE_ANIMALS: &[&str] = &["minecraft:cat", "minecraft:parrot", "minecraft:wolf"];

const ANIMALS: &[&str] = &[
    "minecraft:bee",
    "minecraft:chicken",
    "minecraft:cow",
    "minecraft:fox",
    "minecraft:mooshroom",
    "minecraft:ocelot",
    "minecraft:panda",
    "minecraft:pig",
    "minecraft:polar_bear",
    "minecraft:rabbit",
    "minecraft:sheep",
    "minecraft:turtle",
    "minecraft:hoglin",
];

const MOBS: &[&str] = &[
    "minecraft:bat",
    "minecraft:blaze",
    "minecraft:cave_spider",
    "minecraft:cod",
    "minecraft:creeper",
    "minecraft:dolphin",
    "minecraft:drowned",
    "minecraft:elder_guardian",
    "minecraft:ender_dragon",
    "minecraft:enderman",
    "minecraft:endermite",
    "minecraft:evoker",
    "minecraft:ghast",
    "minecraft:giant",
    "minecraft:guardian",
    "minecraft:husk",
    "minecraft:illusioner",
    "minecraft:magma_cube",
    "minecraft:pufferfish",
    "minecraft:zombified_piglin",
    "minecraft:salmon",
    "minecraft:shulker",
    "minecraft:silverfish",
    "minecraft:skeleton",
    "minecraft:slime",
    "minecraft:snow_golem",
    "minecraft:spider",
    "minecraft:squid",
    "minecraft:stray",
    "minecraft:tropical_fish",
    "minecraft:vex",
    "minecraft:villager",
    "minecraft:iron_golem",
    "minecraft:vindicator",
    "minecraft:pillager",
    "minecraft:wandering_trader",
    "minecraft:witch",
    "minecraft:wither",
    "minecraft:wither_skeleton",
    "minecraft:zombie",
    "minecraft:zombie_villager",
    "minecraft:phantom",
    "minecraft:ravager",
    "minecraft:piglin",
];

const LIVING_ENTITIES: &[&str] = &["minecraft:armor_stand"];

const PROJECTILES: &[&str] = &[
    "minecraft:arrow",
    "minecraft:dragon_fireball",
    "minecraft:firework_rocket",
    "minecraft:fireball",
    "minecraft:llama_spit",
    "minecraft:small_fireball",
    "minecraft:snowball",
    "minecraft:spectral_arrow",
    "minecraft:egg",
    "minecraft:ender_pearl",
    "minecraft:experience_bottle",
    "minecraft:potion",
    "minecraft:trident",
    "minecraft:wither_skull",
];

use super::super::full_uuid::{
    create_uuid_from_longs, replace_uuid_least_most, replace_uuid_ml_tag, replace_uuid_string,
    restore_uuid_least_most, restore_uuid_ml_tag, restore_uuid_string,
};

// --- reverse per-entity update routines -------------------------------------

fn restore_entity_uuid(data: &mut NbtMap) {
    restore_uuid_least_most(data, "UUID", "UUID");
}

fn restore_living_entity(data: &mut NbtMap) {
    let attributes = match data.get_list_unchecked_mut("Attributes") {
        Some(a) => a,
        None => return,
    };
    for attr_el in attributes.iter_mut() {
        let attr = match attr_el.as_compound_mut() {
            Some(a) => a,
            None => continue,
        };
        let modifiers = match attr.get_list_unchecked_mut("Modifiers") {
            Some(m) => m,
            None => continue,
        };
        for mod_el in modifiers.iter_mut() {
            if let Some(modifier) = mod_el.as_compound_mut() {
                restore_uuid_least_most(modifier, "UUID", "UUID");
            }
        }
    }
}

fn restore_mob(data: &mut NbtMap) {
    restore_living_entity(data);
    if let Some(leash) = data.get_map_mut("Leash") {
        restore_uuid_least_most(leash, "UUID", "UUID");
    }
}

fn restore_animal(data: &mut NbtMap) {
    restore_mob(data);
    restore_uuid_least_most(data, "LoveCause", "LoveCause");
}

fn restore_animal_owner(data: &mut NbtMap) {
    restore_animal(data);
    restore_uuid_string(data, "OwnerUUID", "Owner");
}

fn restore_hurt_by(data: &mut NbtMap) {
    restore_uuid_string(data, "HurtBy", "HurtBy");
}

/// Inverse of `update_fox`: `Trusted` (list of int[4]) -> `TrustedUUIDs` (list of
/// `{M, L}` compounds). Exact; the forward dropped only all-zero entries, which
/// reverse cannot resurrect but those carried no information.
fn restore_fox(data: &mut NbtMap) {
    let pairs: Vec<(i64, i64)> = match data.get_list_unchecked("Trusted") {
        Some(list) => list
            .iter()
            .filter_map(|el| match el {
                NbtValue::IntArray(v) if v.len() == 4 => {
                    let most = ((v[0] as i64) << 32) | ((v[1] as i64) & 0xFFFF_FFFF);
                    let least = ((v[2] as i64) << 32) | ((v[3] as i64) & 0xFFFF_FFFF);
                    Some((most, least))
                }
                _ => None,
            })
            .collect(),
        None => return,
    };
    data.take("Trusted");
    let new_list: Vec<NbtValue> = pairs
        .into_iter()
        .map(|(most, least)| {
            let mut ml = NbtMap::new();
            ml.set_i64("M", most);
            ml.set_i64("L", least);
            NbtValue::Compound(ml)
        })
        .collect();
    data.set_list("TrustedUUIDs", new_list);
}

fn restore_item(data: &mut NbtMap) {
    restore_uuid_ml_tag(data, "Owner", "Owner");
    restore_uuid_ml_tag(data, "Thrower", "Thrower");
}

fn restore_shulker_bullet(data: &mut NbtMap) {
    restore_uuid_ml_tag(data, "Owner", "Owner");
    restore_uuid_ml_tag(data, "Target", "Target");
}

fn restore_area_effect_cloud(data: &mut NbtMap) {
    restore_uuid_least_most(data, "OwnerUUID", "Owner");
}

fn restore_zombie_villager(data: &mut NbtMap) {
    restore_uuid_least_most(data, "ConversionPlayer", "ConversionPlayer");
}

fn restore_evoker_fangs(data: &mut NbtMap) {
    restore_uuid_least_most(data, "OwnerUUID", "Owner");
}

fn restore_piglin(data: &mut NbtMap) {
    let brain = match data.get_map_mut("Brain") {
        Some(b) => b,
        None => return,
    };
    let memories = match brain.get_map_mut("memories") {
        Some(m) => m,
        None => return,
    };
    if let Some(angry_at) = memories.get_map_mut("minecraft:angry_at") {
        restore_uuid_string(angry_at, "value", "value");
    }
}

fn restore_projectile(data: &mut NbtMap) {
    if let Some(owner) = data.take("Owner") {
        data.set_generic("OwnerUUID", owner);
    }
}

// --- per-entity update routines (V2514.java:180-294) ------------------------

fn update_entity_uuid(data: &mut NbtMap) {
    replace_uuid_least_most(data, "UUID", "UUID");
}

fn update_living_entity(data: &mut NbtMap) {
    let attributes = match data.get_list_of_mut("Attributes", ObjectType::Map) {
        Some(a) => a,
        None => return,
    };
    for attr_el in attributes.iter_mut() {
        let attr = match attr_el.as_compound_mut() {
            Some(a) => a,
            None => continue,
        };
        let modifiers = match attr.get_list_of_mut("Modifiers", ObjectType::Map) {
            Some(m) => m,
            None => continue,
        };
        for mod_el in modifiers.iter_mut() {
            if let Some(modifier) = mod_el.as_compound_mut() {
                replace_uuid_least_most(modifier, "UUID", "UUID");
            }
        }
    }
}

fn update_mob(data: &mut NbtMap) {
    update_living_entity(data);
    if let Some(leash) = data.get_map_mut("Leash") {
        replace_uuid_least_most(leash, "UUID", "UUID");
    }
}

fn update_animal(data: &mut NbtMap) {
    update_mob(data);
    replace_uuid_least_most(data, "LoveCause", "LoveCause");
}

fn update_animal_owner(data: &mut NbtMap) {
    update_animal(data);
    replace_uuid_string(data, "OwnerUUID", "Owner");
}

fn update_hurt_by(data: &mut NbtMap) {
    replace_uuid_string(data, "HurtBy", "HurtBy");
}

fn update_fox(data: &mut NbtMap) {
    // Collect the new int-arrays first (immutable reads), then rebuild Trusted.
    let trusted: Vec<Vec<i32>> = match data.get_list_of("TrustedUUIDs", ObjectType::Map) {
        Some(list) => list
            .iter()
            .filter_map(|el| el.as_compound_ref())
            .filter_map(|m| create_uuid_from_longs(m, "M", "L"))
            .collect(),
        None => return,
    };
    data.take("TrustedUUIDs");
    let new_list: Vec<NbtValue> = trusted.into_iter().map(NbtValue::IntArray).collect();
    data.set_list("Trusted", new_list);
}

fn update_item(data: &mut NbtMap) {
    replace_uuid_ml_tag(data, "Owner", "Owner");
    replace_uuid_ml_tag(data, "Thrower", "Thrower");
}

fn update_shulker_bullet(data: &mut NbtMap) {
    replace_uuid_ml_tag(data, "Owner", "Owner");
    replace_uuid_ml_tag(data, "Target", "Target");
}

fn update_area_effect_cloud(data: &mut NbtMap) {
    replace_uuid_least_most(data, "OwnerUUID", "Owner");
}

fn update_zombie_villager(data: &mut NbtMap) {
    replace_uuid_least_most(data, "ConversionPlayer", "ConversionPlayer");
}

fn update_evoker_fangs(data: &mut NbtMap) {
    replace_uuid_least_most(data, "OwnerUUID", "Owner");
}

fn update_piglin(data: &mut NbtMap) {
    let brain = match data.get_map_mut("Brain") {
        Some(b) => b,
        None => return,
    };
    let memories = match brain.get_map_mut("memories") {
        Some(m) => m,
        None => return,
    };
    // replaceUUIDString(angryAt, "value", "value") with angryAt possibly null.
    if let Some(angry_at) = memories.get_map_mut("minecraft:angry_at") {
        replace_uuid_string(angry_at, "value", "value");
    }
}

fn update_projectile(data: &mut NbtMap) {
    if let Some(owner_uuid) = data.take("OwnerUUID") {
        data.set_generic("Owner", owner_uuid);
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.player.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _, _| {
            update_living_entity(data);
            update_entity_uuid(data);
            if let Some(vehicle) = data.get_map_mut("RootVehicle") {
                replace_uuid_least_most(vehicle, "Attach", "Attach");
            }
        }),
    );
    reg.player.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data, _, _| {
            restore_living_entity(data);
            restore_entity_uuid(data);
            if let Some(vehicle) = data.get_map_mut("RootVehicle") {
                restore_uuid_least_most(vehicle, "Attach", "Attach");
            }
        }),
    );
    // ENTITY structure converter: UUID least/most -> int-array.
    reg.entity.add_structure_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_entity_uuid(data)),
    );
    // Reverse: int-array UUID -> UUIDMost/UUIDLeast (lossless).
    reg.entity.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_entity_uuid(data)),
    );

    for id in ABSTRACT_HORSES.iter().chain(TAMEABLE_ANIMALS.iter()) {
        reg.entity.add_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| update_animal_owner(data)),
        );
        // Reverse: int-array UUIDs -> least/most (LoveCause, Leash, Attributes) and Owner -> OwnerUUID string (lossless).
        reg.entity.add_reverse_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| restore_animal_owner(data)),
        );
    }
    for id in ANIMALS {
        reg.entity.add_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| update_animal(data)),
        );
        reg.entity.add_reverse_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| restore_animal(data)),
        );
    }
    for id in MOBS {
        reg.entity.add_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| update_mob(data)),
        );
        reg.entity.add_reverse_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| restore_mob(data)),
        );
    }
    for id in LIVING_ENTITIES {
        reg.entity.add_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| update_living_entity(data)),
        );
        reg.entity.add_reverse_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| restore_living_entity(data)),
        );
    }
    for id in PROJECTILES {
        reg.entity.add_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| update_projectile(data)),
        );
        // Reverse: rename generic Owner -> OwnerUUID (no format change; lossless).
        reg.entity.add_reverse_converter_for_id(
            *id,
            VERSION,
            0,
            Box::new(|data: &mut NbtMap, _from, _to| restore_projectile(data)),
        );
    }

    reg.entity.add_converter_for_id(
        "minecraft:bee",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_hurt_by(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:bee",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_hurt_by(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:zombified_piglin",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_hurt_by(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:zombified_piglin",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_hurt_by(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:fox",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_fox(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:fox",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_fox(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:item",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_item(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:item",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_item(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:shulker_bullet",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_shulker_bullet(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:shulker_bullet",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_shulker_bullet(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:area_effect_cloud",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_area_effect_cloud(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:area_effect_cloud",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_area_effect_cloud(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_zombie_villager(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:zombie_villager",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_zombie_villager(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:evoker_fangs",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_evoker_fangs(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:evoker_fangs",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_evoker_fangs(data)),
    );
    reg.entity.add_converter_for_id(
        "minecraft:piglin",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| update_piglin(data)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:piglin",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| restore_piglin(data)),
    );

    // TILE_ENTITY.
    reg.tile_entity.add_converter_for_id(
        "minecraft:conduit",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            replace_uuid_ml_tag(data, "target_uuid", "Target")
        }),
    );
    // Reverse: int-array Target -> {M, L} compound at target_uuid (lossless).
    reg.tile_entity.add_reverse_converter_for_id(
        "minecraft:conduit",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            restore_uuid_ml_tag(data, "target_uuid", "Target")
        }),
    );
    reg.tile_entity.add_converter_for_id(
        "minecraft:skull",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let mut owner = match data.take("Owner") {
                Some(NbtValue::Compound(m)) => m,
                _ => return,
            };
            replace_uuid_string(&mut owner, "Id", "Id");
            data.set_map("SkullOwner", owner);
        }),
    );
    // Reverse: move SkullOwner compound back to Owner, int-array Id -> UUID string (lossless).
    reg.tile_entity.add_reverse_converter_for_id(
        "minecraft:skull",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let mut owner = match data.take("SkullOwner") {
                Some(NbtValue::Compound(m)) => m,
                _ => return,
            };
            restore_uuid_string(&mut owner, "Id", "Id");
            data.set_map("Owner", owner);
        }),
    );

    // ITEM_STACK: tag.AttributeModifiers UUIDs + player_head SkullOwner Id.
    reg.item_stack.add_structure_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let is_player_head = data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:player_head");
            let tag = match data.get_map_mut("tag") {
                Some(t) => t,
                None => return,
            };

            // updateAttributeModifiers(tag).
            if let Some(attributes) = tag.get_list_of_mut("AttributeModifiers", ObjectType::Map) {
                for el in attributes.iter_mut() {
                    if let Some(attr) = el.as_compound_mut() {
                        replace_uuid_least_most(attr, "UUID", "UUID");
                    }
                }
            }

            // updateSkullOwner(tag): replaceUUIDString(tag.SkullOwner, "Id", "Id").
            if is_player_head {
                if let Some(skull_owner) = tag.get_map_mut("SkullOwner") {
                    replace_uuid_string(skull_owner, "Id", "Id");
                }
            }
        }),
    );
    // Reverse: int-array AttributeModifiers UUIDs -> UUIDMost/Least, and
    // player_head SkullOwner Id int-array -> UUID string (lossless).
    reg.item_stack.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let is_player_head = data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:player_head");
            let tag = match data.get_map_mut("tag") {
                Some(t) => t,
                None => return,
            };

            if let Some(attributes) = tag.get_list_unchecked_mut("AttributeModifiers") {
                for el in attributes.iter_mut() {
                    if let Some(attr) = el.as_compound_mut() {
                        restore_uuid_least_most(attr, "UUID", "UUID");
                    }
                }
            }

            if is_player_head {
                if let Some(skull_owner) = tag.get_map_mut("SkullOwner") {
                    restore_uuid_string(skull_owner, "Id", "Id");
                }
            }
        }),
    );
}
