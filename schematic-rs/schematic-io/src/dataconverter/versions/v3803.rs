//! V3803 (23w51b + 1) — schematic-relevant subset of `V3803.java`.
//!
//! A single enchantment id rename (`minecraft:sweeping` ->
//! `minecraft:sweeping_edge`) applied to ITEM_STACK via
//! `ConverterEnchantmentsRename` (V3803.java:16-21).
//!
//! `ConverterEnchantmentsRename` renames the `id` field of each map in the
//! `tag.Enchantments` and `tag.StoredEnchantments` lists. Critically, the input
//! id is first passed through `NamespaceUtil.correctNamespace` before the lookup,
//! so a legacy unnamespaced `sweeping` (or `:sweeping`) still matches; that is the
//! shared `helpers::correct_namespace`.
//!
//! VERSION = MCVersions.V23W51B (3802) + 1 = 3803.

use crate::nbt::NbtMap;

use super::super::helpers::correct_namespace;
use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ValueExt};

const VERSION: i32 = 3803;

/// `(old, new)` enchantment renames (V3803.java:16-18). Matched against the
/// namespace-corrected id.
const ENCHANTMENT_RENAMES: &[(&str, &str)] =
    &[("minecraft:sweeping", "minecraft:sweeping_edge")];

/// `renamer.apply(correctNamespace(input))` (ConverterEnchantmentsRename:19-22).
fn rename(id: &str) -> Option<&'static str> {
    let corrected = correct_namespace(id);
    ENCHANTMENT_RENAMES
        .iter()
        .find(|(old, _)| *old == corrected)
        .map(|(_, new)| *new)
}

/// Inverse of `rename`: map the new id back to the old id. The new id
/// (`minecraft:sweeping_edge`) uniquely encodes the old id, so this is exact.
fn rename_reverse(id: &str) -> Option<&'static str> {
    let corrected = correct_namespace(id);
    ENCHANTMENT_RENAMES
        .iter()
        .find(|(_, new)| *new == corrected)
        .map(|(old, _)| *old)
}

/// `RenameHelper.renameListMapItems(tag, listPath, "id", renamer)`.
fn rename_list_map_ids(tag: &mut NbtMap, list_path: &str) {
    if let Some(list) = tag.get_list_unchecked_mut(list_path) {
        for el in list.iter_mut() {
            if let Some(map) = el.as_compound_mut() {
                if let Some(id) = map.get_java_string("id").and_then(nbt::JavaString::as_str) {
                    if let Some(new) = rename(id) {
                        map.set_string("id", new);
                    }
                }
            }
        }
    }
}

/// Reverse of `rename_list_map_ids`: rename `id` fields back to their old ids.
fn rename_list_map_ids_reverse(tag: &mut NbtMap, list_path: &str) {
    if let Some(list) = tag.get_list_unchecked_mut(list_path) {
        for el in list.iter_mut() {
            if let Some(map) = el.as_compound_mut() {
                if let Some(id) = map.get_java_string("id").and_then(nbt::JavaString::as_str) {
                    if let Some(old) = rename_reverse(id) {
                        map.set_string("id", old);
                    }
                }
            }
        }
    }
}

pub fn register(reg: &mut RegistryBuilder) {
    reg.item_stack.add_structure_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let tag = match data.get_map_mut("tag") {
                Some(t) => t,
                None => return,
            };
            rename_list_map_ids(tag, "Enchantments");
            rename_list_map_ids(tag, "StoredEnchantments");
        }),
    );

    // Reverse: `minecraft:sweeping_edge` -> `minecraft:sweeping`. Lossless
    // rename — the new id uniquely encodes the old one (bucket A).
    reg.item_stack.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let tag = match data.get_map_mut("tag") {
                Some(t) => t,
                None => return,
            };
            rename_list_map_ids_reverse(tag, "Enchantments");
            rename_list_map_ids_reverse(tag, "StoredEnchantments");
        }),
    );
}

#[cfg(test)]
mod tests {
    use crate::dataconverter::registry::{ConversionType, convert_data};
    use crate::dataconverter::types::{MapExt, ValueExt};
    use crate::nbt::{NbtMap, NbtValue};

    fn enchanted(id: &str) -> NbtMap {
        let mut enchantment = NbtMap::new();
        enchantment.set_string("id", id);
        enchantment.set_short("lvl", 1);
        let mut tag = NbtMap::new();
        tag.set_list("Enchantments", vec![NbtValue::Compound(enchantment)]);
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:diamond_sword");
        item.set_byte("Count", 1);
        item.set_map("tag", tag);
        item
    }

    fn enchantment_id(item: &NbtMap) -> Option<&str> {
        item.get_map("tag")?
            .get_list_unchecked("Enchantments")?
            .first()?
            .as_compound_ref()?
            .get_java_string("id")?
            .as_str()
    }

    /// WC-007: `NamespaceUtil.correctNamespace(":sweeping")` is `minecraft:sweeping`.
    #[test]
    fn every_default_namespace_spelling_of_sweeping_is_renamed() {
        for id in [":sweeping", "sweeping", "minecraft:sweeping"] {
            let mut item = enchanted(id);
            convert_data(ConversionType::ItemStack, &mut item, 3802, 3803).unwrap();
            assert_eq!(enchantment_id(&item), Some("minecraft:sweeping_edge"), "{id}");
            convert_data(ConversionType::ItemStack, &mut item, 3803, 3802).unwrap();
            assert_eq!(enchantment_id(&item), Some("minecraft:sweeping"), "reverse {id}");
        }
        let mut item = enchanted("custom:sweeping");
        convert_data(ConversionType::ItemStack, &mut item, 3802, 3803).unwrap();
        assert_eq!(enchantment_id(&item), Some("custom:sweeping"));
    }
}
