//! V3833 (1.20.5-pre4 + 1) — schematic-relevant subset of `V3833.java`.
//!
//! Drops a `brushable_block`'s `item` field when it holds nothing
//! (`minecraft:air` or a non-positive count) (V3833.java:14-24).
//!
//! Nothing non-schematic exists in this version file.
//!
//! The id is compared after `NamespaceUtil.correctNamespace` (default `air` when
//! absent), the shared `helpers::correct_namespace`.
//!
//! VERSION = MCVersions.V1_20_5_PRE4 (3832) + 1 = 3833.

use crate::nbt::NbtMap;

use super::super::helpers::correct_namespace;
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 3833;

pub fn register(reg: &mut RegistryBuilder) {
    reg.tile_entity.add_converter_for_id(
        "minecraft:brushable_block",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let item = match data.get_map("item") {
                Some(i) => i,
                None => return,
            };
            // getString("id", "minecraft:air") — the default only when absent; a present id that is not a
            // parseable identifier (including non-scalar Java text) is kept as written, so it is not air.
            let is_air = item.get_java_string("id").is_none_or(|id| {
                id.as_str()
                    .is_some_and(|id| correct_namespace(id) == "minecraft:air")
            });
            // getInt("count", 0) — default 0 when absent.
            let count = item.get_int("count").unwrap_or(0);

            // Fix DFU: use count <= 0 instead of count == 0.
            if is_air || count <= 0 {
                data.take("item");
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use crate::dataconverter::registry::{ConversionType, convert_data};
    use crate::dataconverter::types::MapExt;
    use crate::nbt::NbtMap;
    use nbt::JavaString;

    fn brushable(id: Option<JavaString>, count: i32) -> NbtMap {
        let mut item = NbtMap::new();
        if let Some(id) = id {
            item.set_string("id", id);
        }
        item.set_i32("count", count);
        let mut data = NbtMap::new();
        data.set_string("id", "minecraft:brushable_block");
        data.set_map("item", item);
        data
    }

    /// WC-007: the empty namespace `:air` is `minecraft:air` under `NamespaceUtil.correctNamespace`.
    #[test]
    fn empty_item_is_removed_for_every_air_spelling() {
        for id in [Some(":air"), Some("air"), Some("minecraft:air"), None] {
            let mut data = brushable(id.map(JavaString::from), 1);
            convert_data(ConversionType::TileEntity, &mut data, 3832, 3833).unwrap();
            assert!(!data.has_key("item"), "{id:?}");
        }
        let mut data = brushable(Some("minecraft:stone".into()), 0);
        convert_data(ConversionType::TileEntity, &mut data, 3832, 3833).unwrap();
        assert!(!data.has_key("item"));
        for id in [JavaString::from("minecraft:stone"), JavaString::from_utf16(&[0xd800])] {
            let mut data = brushable(Some(id.clone()), 1);
            convert_data(ConversionType::TileEntity, &mut data, 3832, 3833).unwrap();
            assert!(data.has_key("item"), "{id:?}");
        }
    }
}
