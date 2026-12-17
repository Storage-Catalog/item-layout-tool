//! V4303 (25w02a + 5) — content and player conversions of `V4303.java`.
//!
//! ENTITY structure converter: the legacy float `FallDistance` becomes a double
//! `fall_distance` (V4303.java:363-378). Java reads `getFloat("FallDistance",
//! 0.0f)` then widens to double.
//!
//! The same conversion and inverse are registered on PLAYER.
//!
//! VERSION = V25W02A(4298) + 5.

use super::super::loss::{LossKind, Severity, report_loss};
use super::super::registry::RegistryBuilder;
use super::super::types::MapExt;

const VERSION: i32 = 4303;

pub fn register(reg: &mut RegistryBuilder) {
    // The same schema applies to ENTITY and PLAYER.
    for ty in [&mut reg.entity, &mut reg.player] {
        ty.add_structure_converter(
            VERSION,
            0,
            Box::new(|data, _from, _to| {
                if !data.has_key("FallDistance") {
                    return;
                }
                // Java getFloat first narrows any numeric tag, then widens to double.
                let fall_distance = data.get_float("FallDistance").unwrap_or(0.0) as f64;
                data.take("FallDistance");
                data.set_f64("fall_distance", fall_distance);
            }),
        );

        // Reverse: lossless structural rename (bucket B). The double `fall_distance`
        // uniquely determines the legacy float `FallDistance`; narrowing back to f32
        // is the exact inverse of the forward widening (the value originated as a
        // float). Mirrors V4303.java:363-378.
        ty.add_reverse_converter(
        VERSION,
        0,
        Box::new(|data, _from, _to| {
            if !data.has_key("fall_distance") {
                return;
            }
            let fall_distance = data.get_double("fall_distance").unwrap_or(0.0);
            data.take("fall_distance");
            if (fall_distance as f32) as f64 != fall_distance {
                report_loss(
                    VERSION,
                    LossKind::FingerprintCollapse,
                    Severity::Approximated,
                    "fall_distance double cannot be represented exactly as legacy FallDistance float",
                );
            }
            data.set_f32("FallDistance", fall_distance as f32);
        }),
    );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::convert_entity_reverse;

    #[test]
    fn reverse_precise_double_fall_distance_reports_float_narrowing() {
        let mut data = crate::nbt::NbtMap::new();
        data.set_string("id", "minecraft:pig");
        data.set_f64("fall_distance", 1.0000000000000002);

        let report = convert_entity_reverse(&mut data, VERSION, VERSION - 1);

        assert_eq!(report.len(), 1);
        assert_eq!(report.entries[0].kind, LossKind::FingerprintCollapse);
        assert!(data.has_key("FallDistance"));
    }
}
