//! V502 (16w20a+1) — schematic-relevant subset of
//! `DataConverterJava/.../versions/V502.java`.
//!
//! Ports both registrations from V502.java:
//!   * the `cooked_fished` -> `cooked_fish` item rename (ITEM_NAME), and
//!   * the `Zombie` entity converter that migrates the legacy `IsVillager`
//!     boolean to the `ZombieType` profession index (ENTITY).
//!
//! Nothing in this version targets a non-schematic type, so nothing is skipped.

use crate::nbt::NbtMap;

use super::super::helpers::{map_renamer, register_item_rename};
use super::super::loss::{report_loss, LossKind, Severity};
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 502;

pub fn register(reg: &mut RegistryBuilder) {
    // `cooked_fished` -> `cooked_fish` (V502.java:18-20). The Java side uses a
    // function rename, but it maps exactly one id, so a table renamer is
    // equivalent and trivially reversible.
    register_item_rename(
        reg,
        VERSION,
        map_renamer(&[("minecraft:cooked_fished", "minecraft:cooked_fish")]),
    );

    // Villager-zombie migration (V502.java:21-44). Only the legacy `Zombie`
    // entity id carried the `IsVillager` byte at this version.
    reg.entity.add_converter_for_id(
        "Zombie",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            if data.get_boolean("IsVillager") != Some(true) {
                return;
            }

            data.take("IsVillager");

            if data.has_key("ZombieType") {
                return;
            }

            // `EntityZombieVillagerTypeFix` as 26.4 edits it in place: deterministic. `VillagerProfession` (`asInt(0)`)
            // 0..=4 is `ZombieType` profession + 1, the villager type V702 splits back to that profession; any other
            // value is 0, a plain zombie. (26.3 drew a random profession for an invalid one and stored the profession
            // unshifted, so a farmer, 0, became a plain zombie.) Vanilla leaves `VillagerProfession` in place.
            let profession = data.get_int("VillagerProfession").unwrap_or(0);
            data.set_i32("ZombieType", if (0..=4).contains(&profession) { profession + 1 } else { 0 });
        }),
    );

    // Inverse of the villager-zombie migration. A modern `Zombie` with `ZombieType`
    // 1..=5 is a villager-zombie, so we restore the legacy encoding:
    // `IsVillager = true` and `VillagerProfession = ZombieType - 1` (the forward
    // stored the profession plus one), then drop `ZombieType`. That is exact.
    // `ZombieType = 0` is a plain zombie, or a villager-zombie whose profession
    // was out of range (which the forward also made 0): approximated.
    reg.entity.add_reverse_converter_for_id(
        "Zombie",
        VERSION,
        0,
        Box::new(|data: &mut NbtMap, _from, _to| {
            let Some(zombie_type) = data.get_int("ZombieType") else {
                return;
            };

            data.take("ZombieType");
            match zombie_type {
                1..=5 => {
                    data.set_bool("IsVillager", true);
                    data.set_i32("VillagerProfession", zombie_type - 1);
                }
                0 => {
                    data.set_bool("IsVillager", false);
                    report_loss(
                        VERSION,
                        LossKind::EntityMergeAmbiguous,
                        Severity::Approximated,
                        "ZombieType=0 could be a plain zombie or a villager zombie with an out-of-range profession; restoring plain zombie",
                    );
                }
                6 => {
                    data.set_bool("IsVillager", false);
                    report_loss(
                        VERSION,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        "Husk/ZombieType=6 has no pre-V502 representation; restoring plain zombie",
                    );
                }
                other => {
                    data.set_bool("IsVillager", false);
                    report_loss(
                        VERSION,
                        LossKind::UnsupportedInTarget,
                        Severity::Loss,
                        format!(
                            "ZombieType={other} has no pre-V502 villager-zombie representation; restoring plain zombie"
                        ),
                    );
                }
            }
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity_reverse;

    #[test]
    fn reverse_plain_zombie_type_zero_restores_plain_zombie() {
        let mut zombie = NbtMap::new();
        zombie.set_string("id", "Zombie");
        zombie.set_i32("ZombieType", 0);

        let report = convert_entity_reverse(&mut zombie, 502, 501);

        assert_eq!(zombie.get_boolean("IsVillager"), Some(false));
        assert!(!zombie.has_key("ZombieType"));
        assert_eq!(report.len(), 1);
        assert_eq!(report.loss_count(), 0);
    }

    /// 26.4's `EntityZombieVillagerTypeFix`: the profession is shifted by one, an absent one is 0 (a farmer), and an
    /// out-of-range one makes a plain zombie; never a random draw. The inverse undoes the shift exactly.
    #[test]
    fn villager_profession_is_shifted_deterministically_and_restored() {
        for (profession, zombie_type) in [(Some(0), 1), (Some(4), 5), (Some(5), 0), (Some(-1), 0), (None, 1)] {
            let mut zombie = NbtMap::new();
            zombie.set_string("id", "Zombie");
            zombie.set_bool("IsVillager", true);
            if let Some(profession) = profession {
                zombie.set_i32("VillagerProfession", profession);
            }
            crate::dataconverter::registry::convert_entity(&mut zombie, 501, 502);
            assert_eq!(zombie.get_int("ZombieType"), Some(zombie_type), "{profession:?}");
            assert!(!zombie.has_key("IsVillager"));
        }
        let mut villager = NbtMap::new();
        villager.set_string("id", "Zombie");
        villager.set_i32("ZombieType", 3);
        let report = convert_entity_reverse(&mut villager, 502, 501);
        assert!(report.entries.is_empty(), "{report:?}");
        assert_eq!(villager.get_boolean("IsVillager"), Some(true));
        assert_eq!(villager.get_int("VillagerProfession"), Some(2));
    }
}

