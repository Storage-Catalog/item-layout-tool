//! World structure-feature conversions omitted from the original schematic-only port.
//!
//! Registration order and schemas follow V1451, V1466, V1488, V1492, V1920,
//! V2211 and V2701. Feature fingerprints cannot be expanded to their original
//! configured-feature graphs; reverse conversion reports that information loss.

use std::sync::Arc;

use super::flattening::{flat_to_numeric, flatten_nbt, get_nbt_for_id};
use super::helpers::correct_namespace;
use super::loss::{LossKind, Severity, report_loss};
use super::registry::RegistryBuilder;
use super::types::{MapExt, ObjectType, ValueExt};
use super::walker::{convert, convert_value};
use crate::nbt::NbtMap;

const END_CITY_TEMPLATES: &[(&str, &str)] = &[
    ("second_floor", "second_floor_1"),
    ("third_floor", "third_floor_1"),
    ("third_floor_c", "third_floor_2"),
];
const MANSION_TEMPLATES: &[(&str, &str)] = &[
    ("carpet_south", "carpet_south_1"),
    ("carpet_west", "carpet_west_1"),
    ("indoors_door", "indoors_door_1"),
    ("indoors_wall", "indoors_wall_1"),
];
const IGLOO_TEMPLATES: &[(&str, &str)] = &[
    ("minecraft:igloo/igloo_bottom", "minecraft:igloo/bottom"),
    ("minecraft:igloo/igloo_middle", "minecraft:igloo/middle"),
    ("minecraft:igloo/igloo_top", "minecraft:igloo/top"),
];
const OCEAN_RUIN_TEMPLATES: &[(&str, &str)] = &[
    (
        "minecraft:ruin/big_ruin1_brick",
        "minecraft:underwater_ruin/big_brick_1",
    ),
    (
        "minecraft:ruin/big_ruin2_brick",
        "minecraft:underwater_ruin/big_brick_2",
    ),
    (
        "minecraft:ruin/big_ruin3_brick",
        "minecraft:underwater_ruin/big_brick_3",
    ),
    (
        "minecraft:ruin/big_ruin8_brick",
        "minecraft:underwater_ruin/big_brick_8",
    ),
    (
        "minecraft:ruin/big_ruin1_cracked",
        "minecraft:underwater_ruin/big_cracked_1",
    ),
    (
        "minecraft:ruin/big_ruin2_cracked",
        "minecraft:underwater_ruin/big_cracked_2",
    ),
    (
        "minecraft:ruin/big_ruin3_cracked",
        "minecraft:underwater_ruin/big_cracked_3",
    ),
    (
        "minecraft:ruin/big_ruin8_cracked",
        "minecraft:underwater_ruin/big_cracked_8",
    ),
    (
        "minecraft:ruin/big_ruin1_mossy",
        "minecraft:underwater_ruin/big_mossy_1",
    ),
    (
        "minecraft:ruin/big_ruin2_mossy",
        "minecraft:underwater_ruin/big_mossy_2",
    ),
    (
        "minecraft:ruin/big_ruin3_mossy",
        "minecraft:underwater_ruin/big_mossy_3",
    ),
    (
        "minecraft:ruin/big_ruin8_mossy",
        "minecraft:underwater_ruin/big_mossy_8",
    ),
    (
        "minecraft:ruin/big_ruin_warm4",
        "minecraft:underwater_ruin/big_warm_4",
    ),
    (
        "minecraft:ruin/big_ruin_warm5",
        "minecraft:underwater_ruin/big_warm_5",
    ),
    (
        "minecraft:ruin/big_ruin_warm6",
        "minecraft:underwater_ruin/big_warm_6",
    ),
    (
        "minecraft:ruin/big_ruin_warm7",
        "minecraft:underwater_ruin/big_warm_7",
    ),
    (
        "minecraft:ruin/ruin1_brick",
        "minecraft:underwater_ruin/brick_1",
    ),
    (
        "minecraft:ruin/ruin2_brick",
        "minecraft:underwater_ruin/brick_2",
    ),
    (
        "minecraft:ruin/ruin3_brick",
        "minecraft:underwater_ruin/brick_3",
    ),
    (
        "minecraft:ruin/ruin4_brick",
        "minecraft:underwater_ruin/brick_4",
    ),
    (
        "minecraft:ruin/ruin5_brick",
        "minecraft:underwater_ruin/brick_5",
    ),
    (
        "minecraft:ruin/ruin6_brick",
        "minecraft:underwater_ruin/brick_6",
    ),
    (
        "minecraft:ruin/ruin7_brick",
        "minecraft:underwater_ruin/brick_7",
    ),
    (
        "minecraft:ruin/ruin8_brick",
        "minecraft:underwater_ruin/brick_8",
    ),
    (
        "minecraft:ruin/ruin1_cracked",
        "minecraft:underwater_ruin/cracked_1",
    ),
    (
        "minecraft:ruin/ruin2_cracked",
        "minecraft:underwater_ruin/cracked_2",
    ),
    (
        "minecraft:ruin/ruin3_cracked",
        "minecraft:underwater_ruin/cracked_3",
    ),
    (
        "minecraft:ruin/ruin4_cracked",
        "minecraft:underwater_ruin/cracked_4",
    ),
    (
        "minecraft:ruin/ruin5_cracked",
        "minecraft:underwater_ruin/cracked_5",
    ),
    (
        "minecraft:ruin/ruin6_cracked",
        "minecraft:underwater_ruin/cracked_6",
    ),
    (
        "minecraft:ruin/ruin7_cracked",
        "minecraft:underwater_ruin/cracked_7",
    ),
    (
        "minecraft:ruin/ruin8_cracked",
        "minecraft:underwater_ruin/cracked_8",
    ),
    (
        "minecraft:ruin/ruin1_mossy",
        "minecraft:underwater_ruin/mossy_1",
    ),
    (
        "minecraft:ruin/ruin2_mossy",
        "minecraft:underwater_ruin/mossy_2",
    ),
    (
        "minecraft:ruin/ruin3_mossy",
        "minecraft:underwater_ruin/mossy_3",
    ),
    (
        "minecraft:ruin/ruin4_mossy",
        "minecraft:underwater_ruin/mossy_4",
    ),
    (
        "minecraft:ruin/ruin5_mossy",
        "minecraft:underwater_ruin/mossy_5",
    ),
    (
        "minecraft:ruin/ruin6_mossy",
        "minecraft:underwater_ruin/mossy_6",
    ),
    (
        "minecraft:ruin/ruin7_mossy",
        "minecraft:underwater_ruin/mossy_7",
    ),
    (
        "minecraft:ruin/ruin8_mossy",
        "minecraft:underwater_ruin/mossy_8",
    ),
    (
        "minecraft:ruin/ruin_warm1",
        "minecraft:underwater_ruin/warm_1",
    ),
    (
        "minecraft:ruin/ruin_warm2",
        "minecraft:underwater_ruin/warm_2",
    ),
    (
        "minecraft:ruin/ruin_warm3",
        "minecraft:underwater_ruin/warm_3",
    ),
    (
        "minecraft:ruin/ruin_warm4",
        "minecraft:underwater_ruin/warm_4",
    ),
    (
        "minecraft:ruin/ruin_warm5",
        "minecraft:underwater_ruin/warm_5",
    ),
    (
        "minecraft:ruin/ruin_warm6",
        "minecraft:underwater_ruin/warm_6",
    ),
    (
        "minecraft:ruin/ruin_warm7",
        "minecraft:underwater_ruin/warm_7",
    ),
    (
        "minecraft:ruin/ruin_warm8",
        "minecraft:underwater_ruin/warm_8",
    ),
    (
        "minecraft:ruin/big_brick_1",
        "minecraft:underwater_ruin/big_brick_1",
    ),
    (
        "minecraft:ruin/big_brick_2",
        "minecraft:underwater_ruin/big_brick_2",
    ),
    (
        "minecraft:ruin/big_brick_3",
        "minecraft:underwater_ruin/big_brick_3",
    ),
    (
        "minecraft:ruin/big_brick_8",
        "minecraft:underwater_ruin/big_brick_8",
    ),
    (
        "minecraft:ruin/big_mossy_1",
        "minecraft:underwater_ruin/big_mossy_1",
    ),
    (
        "minecraft:ruin/big_mossy_2",
        "minecraft:underwater_ruin/big_mossy_2",
    ),
    (
        "minecraft:ruin/big_mossy_3",
        "minecraft:underwater_ruin/big_mossy_3",
    ),
    (
        "minecraft:ruin/big_mossy_8",
        "minecraft:underwater_ruin/big_mossy_8",
    ),
    (
        "minecraft:ruin/big_cracked_1",
        "minecraft:underwater_ruin/big_cracked_1",
    ),
    (
        "minecraft:ruin/big_cracked_2",
        "minecraft:underwater_ruin/big_cracked_2",
    ),
    (
        "minecraft:ruin/big_cracked_3",
        "minecraft:underwater_ruin/big_cracked_3",
    ),
    (
        "minecraft:ruin/big_cracked_8",
        "minecraft:underwater_ruin/big_cracked_8",
    ),
    (
        "minecraft:ruin/big_warm_4",
        "minecraft:underwater_ruin/big_warm_4",
    ),
    (
        "minecraft:ruin/big_warm_5",
        "minecraft:underwater_ruin/big_warm_5",
    ),
    (
        "minecraft:ruin/big_warm_6",
        "minecraft:underwater_ruin/big_warm_6",
    ),
    (
        "minecraft:ruin/big_warm_7",
        "minecraft:underwater_ruin/big_warm_7",
    ),
];

/// Visit the compounds of `Children`. `typed` is `getList("Children", MAP)` (V1451 step 7's converter, V1466,
/// V1488, V1492, V2701), which skips a list holding anything but compounds; otherwise `getListUnchecked` with
/// each `getMap(i, null)` (V1451 step 7's walker).
fn feature_children(data: &mut NbtMap, typed: bool, mut visit: impl FnMut(&mut NbtMap)) {
    let children = if typed {
        data.get_list_of_mut("Children", ObjectType::Map)
    } else {
        data.get_list_unchecked_mut("Children")
    };
    for child in children.into_iter().flatten() {
        if let Some(child) = child.as_compound_mut() {
            visit(child);
        }
    }
}

fn farm_fields(id: Option<&str>) -> &'static [&'static str] {
    match id {
        Some("ViF") => &["CA", "CB"],
        Some("ViDF") => &["CA", "CB", "CC", "CD"],
        _ => &[],
    }
}

fn flatten_farms(data: &mut NbtMap) {
    feature_children(data, true, |child| {
        for key in farm_fields(child.get_java_string("id").and_then(nbt::JavaString::as_str)) {
            // `convertToBlockState`: the boxed `getNumber(path).intValue() << 4`.
            if let Some(id) = child.get_number(key) {
                child.set_map(*key, get_nbt_for_id(id.int_value().wrapping_shl(4)));
            }
        }
    });
}

fn unflatten_farms(data: &mut NbtMap) {
    feature_children(data, true, |child| {
        for key in farm_fields(child.get_java_string("id").and_then(nbt::JavaString::as_str)) {
            let Some(state) = child.get_map(key) else {
                continue;
            };
            // The reverse block-state walker may already have unflattened this
            // node. Resolve either schema through the same canonical table.
            let numeric = flat_to_numeric(state)
                .or_else(|| flatten_nbt(state).and_then(|flat| flat_to_numeric(&flat)));
            if let Some(numeric) = numeric {
                child.set_i32(*key, numeric >> 4);
                if numeric & 15 != 0 {
                    report_loss(
                        1451,
                        LossKind::FlatteningAmbiguous,
                        Severity::Loss,
                        format!(
                            "structure farm {key} block metadata cannot be represented by a legacy block id"
                        ),
                    );
                }
            } else {
                report_loss(
                    1451,
                    LossKind::FlatteningUnknownBlock,
                    Severity::Loss,
                    format!("structure farm {key} has no legacy block id"),
                );
            }
        }
    });
}

fn template_table(
    id: Option<&str>,
) -> Option<(&'static str, &'static [(&'static str, &'static str)])> {
    match id {
        Some("EndCity") => Some(("ECP", END_CITY_TEMPLATES)),
        Some("Mansion") => Some(("WMP", MANSION_TEMPLATES)),
        Some("Igloo") => Some(("Iglu", IGLOO_TEMPLATES)),
        Some("Ocean_Ruin") => Some(("ORP", OCEAN_RUIN_TEMPLATES)),
        _ => None,
    }
}

fn rename_templates(data: &mut NbtMap, reverse: bool) {
    let Some((piece_id, table)) = template_table(data.get_java_string("id").and_then(nbt::JavaString::as_str)) else {
        return;
    };
    feature_children(data, true, |child| {
        if child.get_java_string("id").and_then(nbt::JavaString::as_str) != Some(piece_id) {
            return;
        }
        let Some(template) = child.get_java_string("Template").and_then(nbt::JavaString::as_str) else {
            // A missing/non-scalar authored Java string is preserved verbatim;
            // only an absent field receives Java's empty-string default.
            if child.get("Template").is_none() {
                child.set_string("Template", "");
            }
            return;
        };
        let mut matches = table
            .iter()
            .filter(|(old, new)| template == if reverse { *new } else { *old });
        if let Some((old, new)) = matches.next() {
            if reverse && matches.next().is_some() {
                report_loss(
                    1492,
                    LossKind::RenameAmbiguous,
                    Severity::Approximated,
                    format!("structure template {template} has multiple legacy names; using {old}"),
                );
            }
            child.set_string("Template", if reverse { *old } else { *new });
        }
    });
}

fn clean_igloo(data: &mut NbtMap) {
    // V1488: `getList("Children", MAP)`; an all-igloo (or empty) list collapses into an `Igloo` start.
    let all_igloo = data.get_list_of("Children", ObjectType::Map).is_some_and(|children| {
        children.iter().all(|child| {
            child
                .as_compound_ref()
                .is_some_and(|child| child.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("Iglu"))
        })
    });
    if all_igloo {
        data.take("Children");
        data.set_string("id", "Igloo");
    } else if let Some(children) = data.get_list_of_mut("Children", ObjectType::Map) {
        children.retain(|child| {
            !child
                .as_compound_ref()
                .is_some_and(|child| child.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("Iglu"))
        });
    }
}

/// The upstream fingerprint recognizer deliberately checks only these fields;
/// unmatched/custom features remain as authored compounds, rather than being
/// replaced by a guessed configured-feature name.
fn feature_replacement(feature: &NbtMap) -> Option<&'static str> {
    // `getString("type", "")`: a present non-empty type decides alone; non-scalar text names no feature.
    let feature_type = match feature.get_java_string("type").filter(|s| !s.is_empty()) {
        Some(value) => value.as_str()?,
        None => match feature.get_java_string("name").and_then(nbt::JavaString::as_str) {
            Some("minecraft:normal_tree") => "minecraft:tree",
            Some(value) if !value.is_empty() => value,
            _ => return None,
        },
    };
    let config = feature.get_map("config");
    let provider = config.and_then(|config| config.get_map("state_provider"));
    let provider_type = provider
        .and_then(|provider| provider.get_java_string("type").and_then(nbt::JavaString::as_str))
        .unwrap_or("");
    let state_name = provider
        .and_then(|provider| provider.get_map("state"))
        .and_then(|state| state.get_java_string("Name").and_then(nbt::JavaString::as_str))
        .unwrap_or("");
    let entry_name = provider
        .and_then(|provider| provider.get_list_unchecked("entries"))
        .and_then(|entries| entries.first())
        .and_then(ValueExt::as_compound_ref)
        .and_then(|entry| entry.get_map("data"))
        .and_then(|state| state.get_java_string("Name").and_then(nbt::JavaString::as_str))
        .unwrap_or("");
    match feature_type {
        "minecraft:random_patch" => match provider_type {
            "minecraft:simple_state_provider" => match state_name {
                "minecraft:sweet_berry_bush" => Some("minecraft:patch_berry_bush"),
                "minecraft:cactus" => Some("minecraft:patch_cactus"),
                _ => None,
            },
            "minecraft:weighted_state_provider"
                if matches!(entry_name, "minecraft:grass" | "minecraft:fern") =>
            {
                Some("minecraft:patch_taiga_grass")
            }
            _ => None,
        },
        "minecraft:block_pile" => match provider_type {
            "minecraft:simple_state_provider" | "minecraft:rotated_block_provider" => {
                match state_name {
                    "minecraft:hay_block" => Some("minecraft:pile_hay"),
                    "minecraft:melon" => Some("minecraft:pile_melon"),
                    "minecraft:snow" => Some("minecraft:pile_snow"),
                    _ => None,
                }
            }
            "minecraft:weighted_state_provider" => match entry_name {
                "minecraft:packed_ice" | "minecraft:blue_ice" => Some("minecraft:pile_ice"),
                "minecraft:jack_o_lantern" | "minecraft:pumpkin" => Some("minecraft:pile_pumpkin"),
                _ => None,
            },
            _ => None,
        },
        "minecraft:flower" => Some("minecraft:flower_plain"),
        "minecraft:tree" => {
            let foliage = config
                .and_then(|config| config.get_map("foliage_placer"))
                .and_then(|foliage| foliage.get_java_string("type").and_then(nbt::JavaString::as_str))
                .unwrap_or("");
            match foliage {
                "minecraft:acacia_foliage_placer" => Some("minecraft:acacia"),
                "minecraft:pine_foliage_placer" => Some("minecraft:pine"),
                "minecraft:spruce_foliage_placer" => Some("minecraft:spruce"),
                "minecraft:blob_foliage_placer"
                    if config
                        .and_then(|config| config.get_map("leaves_provider"))
                        .and_then(|provider| provider.get_map("state"))
                        .and_then(|state| state.get_java_string("Name").and_then(nbt::JavaString::as_str))
                        == Some("minecraft:oak_leaves") =>
                {
                    Some("minecraft:oak")
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Saved pool pieces own the feature inside their pool_element compound.
/// The upstream port read a string discriminator and feature from the child
/// itself, so it never matched Minecraft's actual serialized structure pieces.
fn feature_pool(child: &mut NbtMap) -> Option<&mut NbtMap> {
    if !matches!(
        child.get_java_string("id").and_then(nbt::JavaString::as_str),
        Some(
            "minecraft:jigsaw"
                | "minecraft:nvi"
                | "minecraft:pcp"
                | "minecraft:bastionremnant"
                | "minecraft:runtime"
        )
    ) {
        return None;
    }
    child
        .get_map_mut("pool_element")
        .filter(|pool| pool.get_java_string("element_type").and_then(nbt::JavaString::as_str) == Some("minecraft:feature_pool_element"))
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    reg.structure_feature.add_structure_converter(
        1451,
        7,
        Box::new(|data, _, _| flatten_farms(data)),
    );
    reg.structure_feature.add_reverse_converter(
        1451,
        7,
        Box::new(|data, _, _| unflatten_farms(data)),
    );
    for version in [1451, 1466] {
        reg.structure_feature.add_structure_walker(
            version,
            if version == 1451 { 7 } else { 0 },
            Arc::new(move |reg, data, from, to| {
                feature_children(data, version >= 1466, |child| {
                    for key in ["CA", "CB", "CC", "CD"] {
                        convert(reg, &reg.block_state, child, key, from, to);
                    }
                });
                if version >= 1466 {
                    convert_value(&reg.biome, data, "biome", from, to);
                }
            }),
        );
    }
    reg.structure_feature.add_structure_converter(
        1488,
        0,
        Box::new(|data, _, _| clean_igloo(data)),
    );
    reg.structure_feature.add_reverse_converter(1488, 0, Box::new(|data, _, _| {
        if data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("Igloo") && data.get_list_unchecked("Children").is_none() {
            report_loss(1488, LossKind::FingerprintCollapse, Severity::Loss,
                "legacy igloo pieces were removed by V1488 and cannot be reconstructed from the structure start");
        }
    }));
    reg.structure_feature.add_structure_converter(
        1492,
        0,
        Box::new(|data, _, _| rename_templates(data, false)),
    );
    reg.structure_feature.add_reverse_converter(
        1492,
        0,
        Box::new(|data, _, _| rename_templates(data, true)),
    );
    reg.structure_feature.add_structure_converter(
        1920,
        0,
        Box::new(|data, _, _| {
            // V1920: `NamespaceUtil.correctNamespace(id)`, so `new_village` and `:new_village` also match.
            if data
                .get_java_string("id")
                .and_then(nbt::JavaString::as_str)
                .is_some_and(|id| correct_namespace(id) == "minecraft:new_village")
            {
                data.set_string("id", "minecraft:village");
            }
        }),
    );
    reg.structure_feature.add_reverse_converter(
        1920,
        0,
        Box::new(|data, _, _| {
            if data.get_java_string("id").and_then(nbt::JavaString::as_str) == Some("minecraft:village") {
                data.set_string("id", "minecraft:new_village");
            }
        }),
    );
    reg.structure_feature.add_structure_converter(
        2211,
        0,
        Box::new(|data, _, _| {
            if data
                .get_int("references")
                .is_some_and(|references| references <= 0)
            {
                data.set_i32("references", 1);
            }
        }),
    );
    reg.structure_feature.add_reverse_converter(2211, 0, Box::new(|data, _, _| {
        if data.get_int("references") == Some(1) {
            report_loss(2211, LossKind::Other, Severity::Approximated,
                "structure reference count 1 may have replaced a nonpositive count; retaining 1");
        }
    }));
    reg.structure_feature.add_structure_converter(
        2701,
        0,
        Box::new(|data, _, _| {
            feature_children(data, true, |child| {
                if let Some(pool) = feature_pool(child) {
                    if let Some(replacement) = pool.get_map("feature").and_then(feature_replacement)
                    {
                        pool.set_string("feature", replacement);
                    }
                }
            });
        }),
    );
    reg.structure_feature.add_reverse_converter(2701, 0, Box::new(|data, _, _| {
        feature_children(data, true, |child| {
            if feature_pool(child).is_some_and(|pool| pool.get_java_string("feature").is_some()) {
                report_loss(2701, LossKind::FingerprintCollapse, Severity::Loss,
                    "named structure feature does not retain the legacy configured-feature graph; retaining the feature name");
            }
        });
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataconverter::registry::{
        convert_structure_feature, convert_structure_feature_reverse,
    };
    use crate::nbt::NbtValue;

    fn with_children(id: &str, children: Vec<NbtMap>) -> NbtMap {
        let mut start = NbtMap::new();
        start.set_string("id", id);
        start.set_list(
            "Children",
            children
                .into_iter()
                .map(NbtValue::Compound)
                .collect::<Vec<_>>(),
        );
        start
    }

    fn child<'a>(start: &'a NbtMap, index: usize) -> &'a NbtMap {
        start.get_list_unchecked("Children").unwrap()[index]
            .as_compound_ref()
            .unwrap()
    }

    #[test]
    fn village_crop_ids_flatten_and_reverse_through_registered_walker() {
        let mut farm = NbtMap::new();
        farm.set_string("id", "ViDF");
        for (key, id) in [("CA", 59), ("CB", 141), ("CC", 142), ("CD", 1)] {
            farm.set_i32(key, id);
        }
        let mut start = with_children("Village", vec![farm]);
        convert_structure_feature(&mut start, 1450, 1451);
        assert_eq!(
            child(&start, 0).get_map("CA").unwrap().get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:wheat")
        );
        assert_eq!(
            child(&start, 0).get_map("CB").unwrap().get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:carrots")
        );
        let report = convert_structure_feature_reverse(&mut start, 1451, 1450);
        assert!(report.is_empty(), "{}", report.summary());
        for (key, id) in [("CA", 59), ("CB", 141), ("CC", 142), ("CD", 1)] {
            assert_eq!(child(&start, 0).get_int(key), Some(id));
        }
    }

    #[test]
    fn structure_fields_recurse_into_block_and_biome_renames() {
        let mut farm = NbtMap::new();
        farm.set_string("id", "ViF");
        let mut state = NbtMap::new();
        state.set_string("Name", "minecraft:melon_block");
        farm.set_map("CA", state);
        let mut start = with_children("Village", vec![farm]);
        convert_structure_feature(&mut start, 1489, 1490);
        assert_eq!(
            child(&start, 0).get_map("CA").unwrap().get_java_string("Name").and_then(nbt::JavaString::as_str),
            Some("minecraft:melon")
        );
    }

    #[test]
    fn igloo_cleanup_matches_empty_all_igloo_and_mixed_lists() {
        let mut igloo = NbtMap::new();
        igloo.set_string("id", "Iglu");
        let mut other = NbtMap::new();
        other.set_string("id", "ECP");
        let mut mixed = with_children("EndCity", vec![igloo.clone(), other]);
        convert_structure_feature(&mut mixed, 1487, 1488);
        assert_eq!(mixed.get_list_unchecked("Children").unwrap().len(), 1);
        assert_eq!(child(&mixed, 0).get_java_string("id").and_then(nbt::JavaString::as_str), Some("ECP"));
        for children in [vec![], vec![igloo]] {
            let mut start = with_children("Unknown", children);
            convert_structure_feature(&mut start, 1487, 1488);
            assert_eq!(start.get_java_string("id").and_then(nbt::JavaString::as_str), Some("Igloo"));
            assert!(start.get("Children").is_none());
            let report = convert_structure_feature_reverse(&mut start, 1488, 1487);
            assert_eq!(report.loss_count(), 1);
        }
    }

    #[test]
    fn all_template_renames_match_java_and_preserve_other_piece_types() {
        for (start_id, piece_id, table) in [
            ("EndCity", "ECP", END_CITY_TEMPLATES),
            ("Mansion", "WMP", MANSION_TEMPLATES),
            ("Igloo", "Iglu", IGLOO_TEMPLATES),
            ("Ocean_Ruin", "ORP", OCEAN_RUIN_TEMPLATES),
        ] {
            for (old, new) in table {
                let mut piece = NbtMap::new();
                piece.set_string("id", piece_id);
                piece.set_string("Template", *old);
                let mut other = piece.clone();
                other.set_string("id", "Unknown");
                let mut start = with_children(start_id, vec![piece, other]);
                convert_structure_feature(&mut start, 1491, 1492);
                assert_eq!(child(&start, 0).get_java_string("Template").and_then(nbt::JavaString::as_str), Some(*new));
                assert_eq!(child(&start, 1).get_java_string("Template").and_then(nbt::JavaString::as_str), Some(*old));
                let report = convert_structure_feature_reverse(&mut start, 1492, 1491);
                let canonical = table
                    .iter()
                    .find(|(_, candidate)| candidate == new)
                    .unwrap()
                    .0;
                assert_eq!(child(&start, 0).get_java_string("Template").and_then(nbt::JavaString::as_str), Some(canonical));
                assert_eq!(
                    report.len(),
                    usize::from(
                        table
                            .iter()
                            .filter(|(_, candidate)| candidate == new)
                            .count()
                            > 1
                    )
                );
            }
        }
    }

    #[test]
    fn village_rename_and_reference_clamp_respect_numeric_presence() {
        // WC-007: V1920 compares through `NamespaceUtil.correctNamespace`, so the empty-namespace alias renames too.
        for id in ["new_village", "minecraft:new_village", ":new_village"] {
            let mut start = NbtMap::new();
            start.set_string("id", id);
            convert_structure_feature(&mut start, 1919, 1920);
            assert_eq!(start.get_java_string("id").and_then(nbt::JavaString::as_str), Some("minecraft:village"));
        }
        for count in [-8, 0, 1, 17] {
            let mut start = NbtMap::new();
            start.set_i32("references", count);
            convert_structure_feature(&mut start, 2210, 2211);
            assert_eq!(start.get_int("references"), Some(count.max(1)));
        }
        let mut no_count = NbtMap::new();
        convert_structure_feature(&mut no_count, 2210, 2211);
        assert!(no_count.get("references").is_none());
    }

    fn configured_feature(kind: &str, provider_kind: &str, block: &str, weighted: bool) -> NbtMap {
        let mut state = NbtMap::new();
        state.set_string("Name", block);
        let mut provider = NbtMap::new();
        provider.set_string("type", provider_kind);
        if weighted {
            let mut entry = NbtMap::new();
            entry.set_map("data", state);
            provider.set_list("entries", vec![NbtValue::Compound(entry)]);
        } else {
            provider.set_map("state", state);
        }
        let mut config = NbtMap::new();
        config.set_map("state_provider", provider);
        let mut feature = NbtMap::new();
        feature.set_string("type", kind);
        feature.set_map("config", config);
        feature
    }

    #[test]
    fn structure_feature_fingerprints_cover_legacy_provider_shapes() {
        for (kind, provider, block, weighted, expected) in [
            (
                "random_patch",
                "simple_state_provider",
                "sweet_berry_bush",
                false,
                "patch_berry_bush",
            ),
            (
                "random_patch",
                "simple_state_provider",
                "cactus",
                false,
                "patch_cactus",
            ),
            (
                "random_patch",
                "weighted_state_provider",
                "fern",
                true,
                "patch_taiga_grass",
            ),
            (
                "block_pile",
                "simple_state_provider",
                "hay_block",
                false,
                "pile_hay",
            ),
            (
                "block_pile",
                "rotated_block_provider",
                "melon",
                false,
                "pile_melon",
            ),
            (
                "block_pile",
                "simple_state_provider",
                "snow",
                false,
                "pile_snow",
            ),
            (
                "block_pile",
                "weighted_state_provider",
                "blue_ice",
                true,
                "pile_ice",
            ),
            (
                "block_pile",
                "weighted_state_provider",
                "pumpkin",
                true,
                "pile_pumpkin",
            ),
        ] {
            let feature = configured_feature(
                &format!("minecraft:{kind}"),
                &format!("minecraft:{provider}"),
                &format!("minecraft:{block}"),
                weighted,
            );
            assert_eq!(
                feature_replacement(&feature),
                Some(format!("minecraft:{expected}").as_str())
            );
        }
        let mut flower = NbtMap::new();
        flower.set_string("type", "minecraft:flower");
        assert_eq!(feature_replacement(&flower), Some("minecraft:flower_plain"));
        let mut unknown = NbtMap::new();
        unknown.set_string("type", "custom:tree");
        assert_eq!(feature_replacement(&unknown), None);
    }

    #[test]
    fn feature_fingerprint_requires_matching_child_and_reports_reverse_loss() {
        let feature = configured_feature(
            "minecraft:random_patch",
            "minecraft:simple_state_provider",
            "minecraft:cactus",
            false,
        );
        let mut selected = NbtMap::new();
        selected.set_string("id", "minecraft:jigsaw");
        let mut pool = NbtMap::new();
        pool.set_string("element_type", "minecraft:feature_pool_element");
        pool.set_string("projection", "rigid");
        pool.set_map("feature", feature);
        selected.set_map("pool_element", pool);
        let mut unselected = selected.clone();
        unselected.set_string("id", "custom:jigsaw");
        let mut start = with_children("Village", vec![selected, unselected]);
        convert_structure_feature(&mut start, 2700, 2701);
        assert_eq!(
            child(&start, 0)
                .get_map("pool_element")
                .unwrap()
                .get_java_string("feature").and_then(nbt::JavaString::as_str),
            Some("minecraft:patch_cactus")
        );
        assert!(
            child(&start, 1)
                .get_map("pool_element")
                .unwrap()
                .get_map("feature")
                .is_some()
        );
        assert_eq!(
            child(&start, 0)
                .get_map("pool_element")
                .unwrap()
                .get_java_string("projection").and_then(nbt::JavaString::as_str),
            Some("rigid")
        );
        let report = convert_structure_feature_reverse(&mut start, 2701, 2700);
        assert_eq!(report.loss_count(), 1);
        assert_eq!(report.entries[0].kind, LossKind::FingerprintCollapse);
    }
    #[test]
    fn feature_tree_fingerprints_and_legacy_names_match_java() {
        for (foliage, leaves, expected) in [
            ("acacia", "oak", Some("minecraft:acacia")),
            ("pine", "spruce", Some("minecraft:pine")),
            ("spruce", "spruce", Some("minecraft:spruce")),
            ("blob", "oak", Some("minecraft:oak")),
            ("blob", "birch", None),
        ] {
            let mut foliage_data = NbtMap::new();
            foliage_data.set_string("type", format!("minecraft:{foliage}_foliage_placer"));
            let mut leaves_state = NbtMap::new();
            leaves_state.set_string("Name", format!("minecraft:{leaves}_leaves"));
            let mut leaves_provider = NbtMap::new();
            leaves_provider.set_map("state", leaves_state);
            let mut config = NbtMap::new();
            config.set_map("foliage_placer", foliage_data);
            config.set_map("leaves_provider", leaves_provider);
            let mut feature = NbtMap::new();
            feature.set_map("config", config);
            feature.set_string("name", "minecraft:normal_tree");
            assert_eq!(feature_replacement(&feature), expected);
            feature.set_string("type", "minecraft:tree");
            assert_eq!(feature_replacement(&feature), expected);
            feature.set_string("type", "custom:tree");
            assert_eq!(feature_replacement(&feature), None);
        }
    }

    #[test]
    fn unknown_template_preserves_java_code_units() {
        let authored = nbt::JavaString::from_utf16(&[0x41, 0xd800, 0x42]);
        let mut piece = NbtMap::new();
        piece.set_string("id", "ECP");
        piece.set_string("Template", &authored);
        let mut start = with_children("EndCity", vec![piece]);
        convert_structure_feature(&mut start, 1491, 1492);
        assert_eq!(
            child(&start, 0).get_java_string("Template"),
            Some(&authored)
        );
    }
}
