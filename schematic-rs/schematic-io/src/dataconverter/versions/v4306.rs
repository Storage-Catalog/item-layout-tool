//! V4306 (25w03a + 2) — schematic-relevant subset of `V4306.java`.
//!
//! ENTITY id-converter for `minecraft:potion`: the generic thrown-potion entity
//! is split by its held `Item`. If the item is (any spelling of) `minecraft:lingering_potion` the
//! entity becomes `minecraft:lingering_potion`, otherwise
//! `minecraft:splash_potion` (V4306.java:439-454).
//!
//! Plus `copyWalkers` to carry the `minecraft:potion` walkers onto both new ids,
//! and an explicit no-op walker on the now-vestigial `minecraft:potion`
//! (V4306.java:456-458).
//!
//! VERSION = V25W03A(4304) + 2. Entirely schematic-relevant (ENTITY).

use std::sync::Arc;

use super::super::helpers::identifier_parts;
use super::super::loss::{report_loss, LossKind, Severity};
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;
use crate::nbt::NbtMap;

const VERSION: i32 = 4306;

/// The thrown-potion discriminator: whether a held `Item` is a lingering potion. Its id is an identifier
/// (`ThrownPotionSplitFix` runs `NamespacedSchema.ensureNamespaced` on it), so `lingering_potion` and
/// `minecraft:lingering_potion` are one item.
fn holds_lingering(data: &NbtMap) -> Option<bool> {
    let id = data.get_map("Item")?.get_java_string("id").and_then(nbt::JavaString::as_str)?;
    Some(identifier_parts(id) == Some(("minecraft", "lingering_potion")))
}

/// The split and its inverse own the discriminator together. Before V4306 the entity's class came from its held
/// item; after it, from the entity id, and an omitted `Item` is the id's default item
/// (`ThrowableItemProjectile.getDefaultItem`). Down, the old discriminator is materialized from the modern id:
/// a lingering potion with no `Item` gets the default lingering item, and a held item that contradicts the
/// entity's class is replaced by that class's item, a reported loss.
fn reverse(data: &mut NbtMap, lingering: bool) {
    data.set_string("id", "minecraft:potion");
    let class_item = if lingering { "minecraft:lingering_potion" } else { "minecraft:splash_potion" };
    match holds_lingering(data) {
        None if lingering => {
            let mut item = NbtMap::new();
            item.set_string("id", class_item);
            item.set_i32("count", 1);
            data.set_map("Item", item);
        }
        // Without an item the old game reads a splash potion, as the modern default.
        None => {}
        Some(held) if held != lingering => {
            if let Some(item) = data.get_map_mut("Item") {
                item.set_string("id", class_item);
            }
            report_loss(
                VERSION,
                LossKind::Other,
                Severity::Loss,
                "a thrown potion holding the other potion item: the older game derives the entity from the item, so the item became the entity's own kind",
            );
        }
        Some(_) => {}
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_converter_for_id(
        "minecraft:potion",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            let is_lingering = holds_lingering(data) == Some(true);
            data.set_string(
                "id",
                if is_lingering {
                    "minecraft:lingering_potion"
                } else {
                    "minecraft:splash_potion"
                },
            );
        }),
    );

    reg.entity.add_reverse_converter_for_id(
        "minecraft:splash_potion",
        VERSION,
        0,
        Box::new(|data, _from, _to| reverse(data, false)),
    );
    reg.entity.add_reverse_converter_for_id(
        "minecraft:lingering_potion",
        VERSION,
        0,
        Box::new(|data, _from, _to| reverse(data, true)),
    );

    reg.entity.copy_walkers(VERSION, 0, "minecraft:potion", "minecraft:splash_potion");
    reg.entity.copy_walkers(VERSION, 0, "minecraft:potion", "minecraft:lingering_potion");
    reg.entity.add_walker(VERSION, 0, "minecraft:potion", Arc::new(|_reg, _data, _from, _to| {}));
}
