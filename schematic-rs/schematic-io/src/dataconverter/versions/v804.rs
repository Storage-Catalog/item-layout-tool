//! V804 (16w35a+1) — schematic-relevant subset.
//!
//! Port of DataConverterJava .../versions/V804.java. Migrates legacy banner
//! item stacks: when `tag.BlockEntityTag.Base` is a number, it becomes the item
//! `Damage` (low 4 bits), and the now-redundant `Base`/`BlockEntityTag`/`tag`
//! containers are pruned when they become empty. Skips the conversion entirely
//! (returning early, leaving the data untouched) when `tag.display.Lore` is the
//! single placeholder entry "(+NBT)", matching the Java updater.
//!
//! V804.java only touches ITEM_STACK, so nothing is skipped here.

use crate::nbt::NbtMap;

use super::super::registry::RegistryBuilder;
use super::super::types::{MapExt, ObjectType};

const VERSION: i32 = 804;

pub fn register(reg: &mut RegistryBuilder) {
    reg.item_stack.add_converter_for_id(
        "minecraft:banner",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // Java: final MapType tag = data.getMap("tag"); if null return.
            if data.get_map("tag").is_none() {
                return;
            }

            // Java: final MapType blockEntity = tag.getMap("BlockEntityTag"); if null return.
            {
                let tag = data.get_map("tag").unwrap();
                if tag.get_map("BlockEntityTag").is_none() {
                    return;
                }
                let block_entity = tag.get_map("BlockEntityTag").unwrap();

                // Java: hasKey("Base", NUMBER), then getShort("Base"): NumericTag.shortValue, which floors a
                // floating tag (Base:-0.5d reads as -1, so Damage 15).
                let Some(base) = block_entity.get_short("Base") else {
                    return;
                };
                data.set_short("Damage", base & 15);
            }

            // Java: if display.Lore is exactly the single STRING "(+NBT)", return (skip pruning).
            {
                let tag = data.get_map("tag").unwrap();
                if let Some(display) = tag.get_map("display") {
                    // Java: getList("Lore", STRING), then "(+NBT)".equals(lore.getString(0)).
                    if let Some(lore) = display.get_list_of("Lore", ObjectType::String) {
                        if lore.len() == 1
                            && lore[0].as_java_string().is_some_and(|line| line == "(+NBT)")
                        {
                            return;
                        }
                    }
                }
            }

            // Java: blockEntity.remove("Base"); if blockEntity.isEmpty() tag.remove("BlockEntityTag");
            {
                let tag = data.get_map_mut("tag").unwrap();
                let block_entity = tag.get_map_mut("BlockEntityTag").unwrap();
                block_entity.take("Base");
                if block_entity.is_empty() {
                    tag.take("BlockEntityTag");
                }
            }

            // Java: if tag.isEmpty() data.remove("tag");
            {
                let tag = data.get_map("tag").unwrap();
                if tag.is_empty() {
                    data.take("tag");
                }
            }
        }),
    );

    // Inverse of the banner migration. The forward moved the banner base color
    // out of `tag.BlockEntityTag.Base` into the item `Damage` (low 4 bits),
    // pruning the now-empty containers. A modern `minecraft:banner` carries its
    // base color exclusively in `Damage & 15`, which uniquely determines the
    // legacy `Base` value, so reconstructing `tag.BlockEntityTag.Base` is exact
    // (lossless, rule 11) — the pre-804 format always carried this tag for
    // colored banners. We rebuild the `tag` -> `BlockEntityTag` chain that the
    // forward may have pruned and write `Base` back from `Damage`.
    reg.item_stack.add_reverse_converter_for_id(
        "minecraft:banner",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            // Without a `Damage` value there is no base color to restore; the
            // forward only ran when it produced one.
            let Some(base) = data.get_short("Damage").map(|damage| damage & 15) else {
                return;
            };

            // Re-create the `tag` -> `BlockEntityTag` containers the forward
            // pruned (or reuse them if a modern stack still has them), then
            // restore `Base`.
            if data.get_map("tag").is_none() {
                data.set_map("tag", NbtMap::new());
            }
            let tag = data.get_map_mut("tag").unwrap();
            if tag.get_map("BlockEntityTag").is_none() {
                tag.set_map("BlockEntityTag", NbtMap::new());
            }
            let block_entity = tag.get_map_mut("BlockEntityTag").unwrap();
            block_entity.set_short("Base", base);
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_item_stack;

    fn banner(base: crate::nbt::NbtValue) -> NbtMap {
        let mut block_entity = NbtMap::new();
        block_entity.set_generic("Base", base);
        let mut tag = NbtMap::new();
        tag.set_map("BlockEntityTag", block_entity);
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:banner");
        item.set_byte("Count", 1);
        item.set_map("tag", tag);
        item
    }

    #[test]
    fn banner_base_reads_with_get_short_floor() {
        // getShort floors -0.5d to -1, and -1 & 15 is 15; the boxed getter would give 0.
        let mut item = banner(crate::nbt::NbtValue::Double(-0.5));
        convert_item_stack(&mut item, 803, VERSION);
        assert_eq!(item.get_short("Damage"), Some(15));
        assert!(!item.has_key("tag"));

        let mut control = banner(crate::nbt::NbtValue::Int(4));
        convert_item_stack(&mut control, 803, VERSION);
        assert_eq!(control.get_short("Damage"), Some(4));
    }
}
