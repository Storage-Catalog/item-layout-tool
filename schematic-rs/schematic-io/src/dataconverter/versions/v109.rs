//! V109 (15w32c + 5) — schematic-relevant subset of `V109.java`.
//!
//! VERSION = MCVersions.V15W32C (104) + 5 = 109.
//!
//! Ported: the ENTITY structure converter (V109.java:14-37) that normalizes mob
//! health and cleans up the legacy `HealF`/`Health` split. If a numeric `HealF`
//! field exists it is removed and its value becomes the new health; otherwise the
//! existing numeric `Health` value is used. If neither is present the converter is
//! a no-op (Java returns null without mutating). The resulting health is written
//! back to `Health` as a float.

use super::super::registry::RegistryBuilder;
use super::super::types::{JavaNumber, MapExt};

const VERSION: i32 = 109;

pub fn register(reg: &mut RegistryBuilder) {
    reg.entity.add_structure_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // getNumber("HealF") / getNumber("Health"), then the boxed floatValue(): a long converts to float
            // directly, never through double.
            let heal_f = data.get_number("HealF");

            let new_health: f32 = if let Some(heal_f) = heal_f {
                // healF != null: remove HealF, use its float value.
                data.take("HealF");
                heal_f.float_value()
            } else {
                match data.get_number("Health") {
                    Some(heal) => heal.float_value(),
                    // heal == null -> return null (no-op).
                    None => return,
                }
            };

            // data.setFloat("Health", newHealth);
            data.set_f32("Health", new_health);
        }),
    );

    // Reverse (new -> old): restore the pre-V109 two-field health schema.
    //
    // Before V109, vanilla mobs stored health in BOTH `HealF` (float, the precise
    // value) and `Health` (short, the integer health used by older code). The
    // forward converter collapsed these into a single float `Health`, dropping the
    // legacy `HealF`. To downgrade we reconstruct both fields from the surviving
    // float `Health`:
    //   - `HealF`  = the float value (carries the exact health, no loss),
    //   - `Health` = that value cast to a short (the canonical old integer form).
    //
    // This is the canonical preimage (rule 11): the old `Health` short was always
    // the integer representation of the same health, so the float in `HealF`
    // preserves the value precisely and `Health` is its conventional short cast.
    // No `report_loss` — the value is preserved exactly and the integer cast is the
    // documented old encoding, not unrecoverable user data.
    reg.entity.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            // Use whatever numeric health survives forward output (float `Health`).
            let health = match data.get_float("Health") {
                Some(h) => h,
                // No health at all -> nothing to split (mirrors the forward no-op).
                None => return,
            };

            // HealF = the precise float value.
            data.set_f32("HealF", health);
            // Health = the integer (short) cast, the old conventional form.
            data.set_short("Health", JavaNumber::Float(health).short_value());
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity;
    use crate::nbt::NbtMap;

    #[test]
    fn health_converts_long_tags_directly_to_float() {
        // 2^62 + 2^38 + 1: Java's direct long->float rounds up; long->double->float lands on the even neighbour.
        let value = (1i64 << 62) + (1i64 << 38) + 1;
        assert_ne!(value as f32, value as f64 as f32);
        for key in ["HealF", "Health"] {
            let mut mob = NbtMap::new();
            mob.set_string("id", "Zombie");
            mob.set_i64(key, value);
            convert_entity(&mut mob, 108, VERSION);
            assert_eq!(
                mob.get("Health"),
                Some(&crate::nbt::NbtValue::Float(value as f32)),
                "{key}"
            );
            assert!(!mob.has_key("HealF"));
        }
        let mut control = NbtMap::new();
        control.set_string("id", "Zombie");
        control.set_i64("Health", 17);
        convert_entity(&mut control, 108, VERSION);
        assert_eq!(control.get("Health"), Some(&crate::nbt::NbtValue::Float(17.0)));
    }
}
