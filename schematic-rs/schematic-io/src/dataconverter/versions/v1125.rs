//! V1125 (17w15a) — schematic-relevant subset of
//! `DataConverterJava/.../versions/V1125.java`.
//!
//! Kept:
//!   * ITEM_STACK `minecraft:bed` converter: legacy beds had no color, so a bed
//!     item with `Damage == 0` is reinterpreted as red (`Damage = 14`)
//!     (V1125.java:75-84).
//!   * BIOME namespaced-id enforcement hook (V1125.java:97).
//!
//! Skipped (non-schematic): the CHUNK structure converter that scans block
//! sections to synthesize bed block-entities (V1125.java:19-73) and the
//! ADVANCEMENTS structure walker (V1125.java:87-94).

use super::super::helpers::enforce_namespaced_value_hook;
use super::super::loss::{report_loss, LossKind, Severity};
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 1125;

pub fn register(reg: &mut RegistryBuilder) {
    // Legacy beds were colorless; a bed item with Damage==0 becomes red (14).
    // Java reads getShort("Damage") which defaults to 0 when absent, so an
    // unset Damage is treated as 0 and rewritten to 14.
    reg.item_stack.add_converter_for_id(
        "minecraft:bed",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // getShort narrows the tag first: Damage:65536 reads as 0 and also becomes red.
            if data.get_short("Damage").unwrap_or(0) == 0 {
                data.set_short("Damage", 14); // Red
            }
        }),
    );

    // Inverse of the bed colorization. The forward rewrote the colorless
    // legacy default (Damage 0, absent treated as 0) to red (Damage 14). The
    // bed item id is unchanged (still "minecraft:bed"; the per-color ids only
    // appear at the Flattening), so the reverse keys on "minecraft:bed".
    //
    // Lossy (rule 11): a modern bed with Damage==14 is ambiguous — it may be an
    // original colorless bed the forward rewrote to 14, or a genuine red bed
    // that already carried Damage 14. Pre-1125 beds had no color concept, so we
    // undo the forward by mapping 14 back to the colorless 0 and report it as
    // Approximated (the forward's only effect was 0->14, so this is the usual
    // correct preimage). All other Damage values were untouched by the forward
    // and are left alone.
    reg.item_stack.add_reverse_converter_for_id(
        "minecraft:bed",
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            if data.get_short("Damage").unwrap_or(0) == 14 {
                data.set_short("Damage", 0); // colorless legacy default
                report_loss(
                    VERSION,
                    LossKind::FingerprintCollapse,
                    Severity::Approximated,
                    "minecraft:bed Damage==14 is ambiguous (original 0 vs 14); reverted to colorless 0",
                );
            }
        }),
    );

    // Enforce namespacing for biome ids.
    reg.biome.add_structure_hook(VERSION, 0, enforce_namespaced_value_hook());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_item_stack;
    use crate::nbt::NbtMap;

    fn bed(damage: i32) -> NbtMap {
        let mut item = NbtMap::new();
        item.set_string("id", "minecraft:bed");
        item.set_byte("Count", 1);
        item.set_i32("Damage", damage);
        item
    }

    #[test]
    fn bed_damage_reads_with_get_short() {
        // getShort narrows 65536 to 0, so the colourless bed becomes red.
        let mut item = bed(65_536);
        convert_item_stack(&mut item, 1124, VERSION);
        assert_eq!(item.get_short("Damage"), Some(14));

        let mut control = bed(3);
        convert_item_stack(&mut control, 1124, VERSION);
        assert_eq!(control.get_int("Damage"), Some(3));
    }
}
