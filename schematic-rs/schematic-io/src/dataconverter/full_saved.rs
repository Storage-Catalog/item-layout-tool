//! Saved-world records omitted by the original schematic-only registry.
//!
//! Each converter touches its own record; no world/region scan is required.
//! Sources are DataConverter's V99–V4657 and the POI converter helpers.

use std::sync::Arc;

use crate::nbt::{NbtMap, NbtValue};
use nbt::JavaString;

use super::engine::{DataType, Hook};
use super::helpers::{
    convert_block_position, correct_namespace, create_plain_text_component, flatten_block_pos,
    identifier_parts,
};
use super::loss::{self, LossKind, Severity};
use super::registry::{Registry, RegistryBuilder};
use super::types::{MapExt, ObjectType, ValueExt};
use super::version::EncodedVersion;
use super::walker::{convert, convert_list, convert_list_path};

fn issue(version: i32, detail: impl Into<String>) {
    loss::report_loss(version, LossKind::Other, Severity::Loss, detail);
}

fn fields(data: &mut NbtMap, pairs: &[(&str, &str)], reverse: bool) {
    for &(old, new) in pairs {
        if reverse {
            data.rename_key(new, old);
        } else {
            data.rename_key(old, new);
        }
    }
}

/// Apply `apply` to the compounds of the list at `path`. `typed` is `getList(path, MAP)`, which skips a list of
/// anything but compounds whole; otherwise `getListUnchecked(path)` with each `getMap(i, null)`.
fn maps_in(data: &mut NbtMap, path: &str, typed: bool, mut apply: impl FnMut(&mut NbtMap)) {
    let list = if typed {
        data.get_list_of_mut(path, ObjectType::Map)
    } else {
        data.get_list_unchecked_mut(path)
    };
    for value in list.into_iter().flatten() {
        if let Some(map) = value.as_compound_mut() {
            apply(map);
        }
    }
}

/// `getList(path, MAP)` then each `getMap(i)`.
fn maps_in_list_of(data: &mut NbtMap, path: &str, apply: impl FnMut(&mut NbtMap)) {
    maps_in(data, path, true, apply);
}

/// `getListUnchecked(path)` then each `getMap(i, null)`.
fn maps_in_list(data: &mut NbtMap, path: &str, apply: impl FnMut(&mut NbtMap)) {
    maps_in(data, path, false, apply);
}

fn flatten_position(data: &mut NbtMap, path: &str, reverse: bool) {
    if reverse {
        if let Some(NbtValue::IntArray(values)) = data.get(path) {
            if let [x, y, z] = values.as_slice() {
                let mut position = NbtMap::new();
                position.set_i32("X", *x);
                position.set_i32("Y", *y);
                position.set_i32("Z", *z);
                data.set_map(path, position);
            }
        }
    } else {
        flatten_block_pos(data, path);
    }
}

/// Objective defaults and per-score overrides share the NumberFormat codec.
/// Only its fixed variant owns a text component; styled/custom formats must not
/// have arbitrary fields interpreted as text.
fn walk_number_format(reg: &Registry, data: &mut NbtMap, from: EncodedVersion, to: EncodedVersion) {
    if let Some(format) = data.get_map_mut("format") {
        if format
            .get_java_string("type").and_then(nbt::JavaString::as_str)
            .is_some_and(|kind| correct_namespace(kind) == "minecraft:fixed")
        {
            convert(reg, &reg.text_component, format, "value", from, to);
        }
    }
}

fn register_baseline(reg: &mut RegistryBuilder) {
    reg.saved_data_map_data.add_structure_walker(
        99,
        0,
        Arc::new(|reg, root, from, to| {
            convert_list_path(reg, &reg.text_component, root, "banners", "Name", from, to);
            if let Some(data) = root.get_map_mut("data") {
                convert_list_path(reg, &reg.text_component, data, "banners", "Name", from, to);
            }
        }),
    );
    reg.saved_data_scoreboard.add_structure_walker(
        99,
        0,
        Arc::new(|reg, root, from, to| {
            if let Some(data) = root.get_map_mut("data") {
                convert_list(reg, &reg.objective, data, "Objectives", from, to);
                convert_list(reg, &reg.team, data, "Teams", from, to);
                maps_in_list(data, "PlayerScores", |score| {
                    convert(reg, &reg.text_component, score, "display", from, to);
                    walk_number_format(reg, score, from, to);
                });
            }
        }),
    );
    reg.saved_data_structure_feature_indices
        .add_structure_walker(
            99,
            0,
            Arc::new(|reg, root, from, to| {
                if let Some(features) = root
                    .get_map_mut("data")
                    .and_then(|d| d.get_map_mut("Features"))
                {
                    for (_, value) in features.iter_mut() {
                        if let Some(feature) = value.as_compound_mut() {
                            reg.structure_feature.convert(reg, feature, from, to);
                        }
                    }
                }
            }),
        );
    reg.team.add_structure_walker(
        99,
        0,
        Arc::new(|reg, root, from, to| {
            for path in ["MemberNamePrefix", "MemberNameSuffix", "DisplayName"] {
                convert(reg, &reg.text_component, root, path, from, to);
            }
        }),
    );
}

fn unpack_identifier(value: &str) -> Option<String> {
    let (namespace, path) = value.split_once('.').unwrap_or(("minecraft", value));
    if namespace
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'))
        && path.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b'/')
        })
    {
        Some(format!("{namespace}:{path}"))
    } else {
        None
    }
}

/// `V1451.packWithDot`: a valid identifier becomes `namespace.path` (`stone` is `minecraft.stone`); anything
/// else, including non-scalar Java text, is kept as it is.
fn pack_with_dot(value: &JavaString) -> JavaString {
    match value.as_str().and_then(identifier_parts) {
        Some((namespace, path)) => format!("{namespace}.{path}").into(),
        None => value.clone(),
    }
}

fn special_criterion(value: &str) -> bool {
    matches!(
        value,
        "dummy"
            | "trigger"
            | "deathCount"
            | "playerKillCount"
            | "totalKillCount"
            | "health"
            | "food"
            | "air"
            | "armor"
            | "xp"
            | "level"
    ) || value
        .strip_prefix("killedByTeam.")
        .or_else(|| value.strip_prefix("teamkill."))
        .is_some_and(|color| {
            matches!(
                color,
                "aqua"
                    | "black"
                    | "blue"
                    | "dark_aqua"
                    | "dark_blue"
                    | "dark_gray"
                    | "dark_green"
                    | "dark_purple"
                    | "dark_red"
                    | "gold"
                    | "gray"
                    | "green"
                    | "light_purple"
                    | "red"
                    | "white"
                    | "yellow"
            )
        })
}

fn criterion_to_current(data: &mut NbtMap, path: &str) {
    let Some(name) = data.get_java_string(path).and_then(nbt::JavaString::as_str) else {
        return;
    };
    if special_criterion(name) {
        return;
    }
    let upgraded = super::full_misc::legacy_stat(name)
        .map(|(category, id)| {
            JavaString::concat(&[
                &pack_with_dot(&category.into()),
                &":",
                &pack_with_dot(&id.into()),
            ])
        });
    data.set_string(path, upgraded.unwrap_or_else(|| "dummy".into()));
}

fn criterion_to_legacy(data: &mut NbtMap, path: &str) {
    let Some(name) = data.get_java_string(path).and_then(nbt::JavaString::as_str) else {
        return;
    };
    if special_criterion(name) {
        return;
    }
    let upgraded = name
        .split_once(':')
        .and_then(|(category, id)| Some((unpack_identifier(category)?, unpack_identifier(id)?)))
        .and_then(|(category, id)| super::full_misc::reverse_stat(&category, &id));
    if let Some(old) = upgraded {
        data.set_string(path, old);
    } else {
        issue(
            1451,
            format!(
                "objective criterion {name} has no pre-flattening statistic equivalent; using dummy"
            ),
        );
        data.set_string(path, "dummy");
    }
}

fn unpack_criterion(data: &mut NbtMap) {
    let Some(name) = data.get_java_string("CriteriaName").cloned() else {
        return;
    };
    let parsed = name
        .as_str()
        .and_then(|s| s.split_once(':'))
        .and_then(|(category, id)| Some((unpack_identifier(category)?, unpack_identifier(id)?)));
    let mut criteria = NbtMap::new();
    if let Some((category, id)) = parsed {
        criteria.set_string("type", category);
        criteria.set_string("id", id);
    } else {
        criteria.set_string("type", "_special");
        criteria.set_string("id", name);
    }
    data.set_map("CriteriaType", criteria);
}

fn pack_criterion(data: &mut NbtMap) {
    let Some(criteria) = data.get_map("CriteriaType") else {
        return;
    };
    // V1451's post-hook: `type` and `id` must both be strings; `_special` keeps the id, anything else packs
    // both with `packWithDot`.
    let (Some(kind), Some(id)) = (criteria.get_java_string("type"), criteria.get_java_string("id")) else {
        return;
    };
    let name = if *kind == "_special" {
        id.clone()
    } else {
        JavaString::concat(&[&pack_with_dot(kind), &":", &pack_with_dot(id)])
    };
    data.take("CriteriaType");
    data.set_string("CriteriaName", name);
}

fn register_display_name(ty: &mut DataType) {
    ty.add_structure_converter(
        1514,
        0,
        Box::new(|data, _, _| {
            if let Some(text) = data.get_java_string("DisplayName") {
                let json = create_plain_text_component(text);
                data.set_string("DisplayName", json);
            }
        }),
    );
    ty.add_reverse_converter(1514,0,Box::new(|data,_,_| {
        let Some(text)=data.get_java_string("DisplayName") else{return};
        if let Ok(crate::json::Json::Object(object))=crate::json::parse_lenient(text) {
            if object.len()==1 {
                if let Some(crate::json::Json::String(text))=object.get("text") {data.set_string("DisplayName",text);return;}
            }
        }
        issue(1514,"formatted scoreboard display name cannot be represented as a plain legacy display name");
    }));
}

fn register_objectives(reg: &mut RegistryBuilder) {
    reg.objective.add_structure_hook(
        1451,
        6,
        Hook {
            pre: Some(Box::new(|data, _, _| unpack_criterion(data))),
            post: Some(Box::new(|data, _, _| pack_criterion(data))),
        },
    );
    reg.objective.add_structure_converter(
        1451,
        6,
        Box::new(|data, _, _| {
            criterion_to_current(data, "CriteriaName");
            if let Some(criteria) = data.get_map_mut("CriteriaType") {
                if criteria.get_java_string("type").and_then(nbt::JavaString::as_str) == Some("_special") {
                    criterion_to_current(criteria, "id");
                }
            }
        }),
    );
    reg.objective.add_reverse_converter(1451,6,Box::new(|data,_,_| {
        if let Some(criteria)=data.get_map_mut("CriteriaType") {
            if let (Some(category),Some(id))=(criteria.get_java_string("type").and_then(nbt::JavaString::as_str),criteria.get_java_string("id").and_then(nbt::JavaString::as_str)) {
                if category!="_special" {
                    if let Some(old)=super::full_misc::reverse_stat(category,id) {
                        criteria.set_string("type","_special");criteria.set_string("id",old);
                    } else {
                        issue(1451,format!("objective statistic {category}:{id} has no legacy representation"));
                        criteria.set_string("type","_special");criteria.set_string("id","dummy");
                    }
                }
            }
        } else {criterion_to_legacy(data,"CriteriaName");}
    }));
    reg.objective.add_structure_walker(
        1451,
        6,
        Arc::new(|reg, data, from, to| {
            convert(reg, &reg.text_component, data, "DisplayName", from, to);
            walk_number_format(reg, data, from, to);
            if let Some(criteria) = data.get_map_mut("CriteriaType") {
                let ty = match criteria.get_java_string("type").and_then(nbt::JavaString::as_str) {
                    Some("minecraft:mined") => Some(&reg.block_name),
                    Some(
                        "minecraft:crafted"
                        | "minecraft:used"
                        | "minecraft:broken"
                        | "minecraft:picked_up"
                        | "minecraft:dropped",
                    ) => Some(&reg.item_name),
                    Some("minecraft:killed" | "minecraft:killed_by") => Some(&reg.entity_name),
                    _ => None,
                };
                if let Some(ty) = ty {
                    super::walker::convert_value(ty, criteria, "id", from, to);
                }
            }
        }),
    );
    register_display_name(&mut reg.objective);
    register_display_name(&mut reg.team);
    reg.objective.add_structure_converter(
        1514,
        0,
        Box::new(|data, _, _| {
            // V1514: any present `RenderType` string is kept.
            if data.get_java_string("RenderType").is_none() {
                let render = if data.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str) == Some("health") {
                    "hearts"
                } else {
                    "integer"
                };
                data.set_string("RenderType", render);
            }
        }),
    );
    reg.objective.add_reverse_converter(
        1514,
        0,
        Box::new(|data, _, _| {
            if let Some(render) = data.get_java_string("RenderType") {
                let expected = if data.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str) == Some("health") {
                    "hearts"
                } else {
                    "integer"
                };
                if *render != expected {
                    issue(
                        1514,
                        "custom objective render type did not exist in the target version",
                    );
                }
                data.take("RenderType");
            }
        }),
    );
}

fn register_maps(reg: &mut RegistryBuilder) {
    reg.saved_data_map_data.add_structure_converter(
        1925,
        0,
        Box::new(|root, _, _| {
            if root.get_map("data").is_none() {
                let data = std::mem::take(root);
                root.set_map("data", data);
            }
        }),
    );
    reg.saved_data_map_data.add_reverse_converter(
        1925,
        0,
        Box::new(|root, _, _| {
            if root.get_map("data").is_none() {
                return;
            }
            let Some(NbtValue::Compound(mut data)) = root.take("data") else {
                return;
            };
            for (key, value) in std::mem::take(root) {
                if data.has_key(&key) && key.as_str() != Some("DataVersion") {
                    issue(
                        1925,
                        format!("map-data wrapper field {key:?} conflicts with its legacy payload"),
                    );
                }
                data.set_generic(key, value);
            }
            *root = data;
        }),
    );
    reg.saved_data_map_data.add_structure_walker(
        1925,
        0,
        Arc::new(|reg, root, from, to| {
            if let Some(data) = root.get_map_mut("data") {
                convert_list_path(reg, &reg.text_component, data, "banners", "Name", from, to);
            }
        }),
    );
    reg.saved_data_map_data.add_structure_converter(
        2537,
        0,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                // `V2537.convertDimension`: the boxed `getNumber("dimension").intValue()`.
                if let Some(dimension) = data.get_number("dimension") {
                    data.set_string(
                        "dimension",
                        match dimension.int_value() {
                            -1 => "minecraft:the_nether",
                            1 => "minecraft:the_end",
                            _ => "minecraft:overworld",
                        },
                    );
                }
            }
        }),
    );
    reg.saved_data_map_data.add_reverse_converter(
        2537,
        0,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                match data.get_java_string("dimension").and_then(nbt::JavaString::as_str) {
                    Some("minecraft:overworld") => data.set_i32("dimension", 0),
                    Some("minecraft:the_nether") => data.set_i32("dimension", -1),
                    Some("minecraft:the_end") => data.set_i32("dimension", 1),
                    Some(_) => issue(
                        2537,
                        "custom map dimension has no legacy numeric dimension identifier",
                    ),
                    None => {}
                }
            }
        }),
    );
    reg.saved_data_map_data.add_structure_converter(
        3807,
        1,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                maps_in_list_of(data, "banners", |b| flatten_position(b, "Pos", false));
            }
        }),
    );
    reg.saved_data_map_data.add_reverse_converter(
        3807,
        1,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                maps_in_list(data, "banners", |b| flatten_position(b, "Pos", true));
            }
        }),
    );
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                // V3813 forward: `getList("frames", MAP)` and `getList("banners", MAP)`.
                maps_in(data, "frames", !reverse, |frame| {
                    if !reverse {
                        flatten_position(frame, "Pos", false);
                    }
                    fields(
                        frame,
                        &[
                            ("Pos", "pos"),
                            ("Rotation", "rotation"),
                            ("EntityId", "entity_id"),
                        ],
                        reverse,
                    );
                    if reverse {
                        flatten_position(frame, "Pos", true);
                    }
                });
                maps_in(data, "banners", !reverse, |banner| {
                    fields(
                        banner,
                        &[("Pos", "pos"), ("Color", "color"), ("Name", "name")],
                        reverse,
                    )
                });
            }
        });
        if reverse {
            reg.saved_data_map_data
                .add_reverse_converter(3813, 0, converter);
        } else {
            reg.saved_data_map_data
                .add_structure_converter(3813, 0, converter);
        }
    }
    reg.saved_data_map_data.add_structure_walker(
        3813,
        0,
        Arc::new(|reg, root, from, to| {
            if let Some(data) = root.get_map_mut("data") {
                convert_list_path(reg, &reg.text_component, data, "banners", "name", from, to);
            }
        }),
    );
}

fn poi_sections(data: &mut NbtMap, mut apply: impl FnMut(&mut NbtMap)) {
    if let Some(sections) = data.get_map_mut("Sections") {
        for (_, value) in sections.iter_mut() {
            if let Some(section) = value.as_compound_mut() {
                apply(section);
            }
        }
    }
}

fn register_poi(reg: &mut RegistryBuilder) {
    reg.poi_chunk.add_structure_converter(
        1946,
        0,
        Box::new(|data, _, _| {
            let mut sections = NbtMap::new();
            for y in 0..16 {
                let key = y.to_string();
                if let Some(records) = data.take(&key) {
                    let mut section = NbtMap::new();
                    section.set_generic("Records", records);
                    sections.set_map(key, section);
                }
            }
            data.set_map("Sections", sections);
        }),
    );
    reg.poi_chunk.add_reverse_converter(1946,0,Box::new(|data,_,_| {
        if data.get_map("Sections").is_none() {return;}
        if let Some(NbtValue::Compound(sections))=data.take("Sections") {
            for (key,value) in sections {
                let NbtValue::Compound(mut section)=value else {issue(1946,"non-compound POI section cannot be represented in the legacy POI layout");continue;};
                if let Some(records)=section.take("Records") {
                    if key.as_str().and_then(|s|s.parse::<i32>().ok()).is_some_and(|y|(0..16).contains(&y)) {data.set_generic(key,records);}
                    else {issue(1946,"POI records outside legacy sections 0–15 cannot be represented");}
                }
                section.take("Valid"); // Derived cache-validity flag did not exist before1946.
                if !section.is_empty() {issue(1946,"POI section metadata has no legacy section representation");}
            }
        }
    }));
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |data, _, _| {
            poi_sections(data, |section| {
                // `ConverterAbstractPOIRename`: `getList("Records", MAP)`.
                maps_in(section, "Records", !reverse, |record| {
                    let (old, new) = if reverse {
                        ("minecraft:beehive", "minecraft:bee_hive")
                    } else {
                        ("minecraft:bee_hive", "minecraft:beehive")
                    };
                    if record.get_java_string("type").and_then(nbt::JavaString::as_str) == Some(old) {
                        record.set_string("type", new);
                    }
                });
            })
        });
        if reverse {
            reg.poi_chunk.add_reverse_converter(2209, 0, converter);
        } else {
            reg.poi_chunk.add_structure_converter(2209, 0, converter);
        }
    }
    reg.poi_chunk.add_structure_converter(
        2218,
        0,
        Box::new(|data, _, _| {
            poi_sections(data, |section| {
                section.take("Valid");
            })
        }),
    );
    reg.poi_chunk.add_structure_converter(
        3097,
        0,
        Box::new(|data, _, _| {
            poi_sections(data, |section| {
                // `ConverterPoiDelete`: `getList("Records", MAP)`.
                if let Some(records) = section.get_list_of_mut("Records", ObjectType::Map) {
                    records.retain(|record| {
                        !matches!(
                            record.as_compound_ref().and_then(|m| m.get_java_string("type").and_then(nbt::JavaString::as_str)),
                            Some("minecraft:unemployed" | "minecraft:nitwit")
                        )
                    });
                }
            })
        }),
    );
}

const RAID_FIELDS: &[(&str, &str)] = &[
    ("Id", "id"),
    ("Started", "started"),
    ("Active", "active"),
    ("TicksActive", "ticks_active"),
    ("BadOmenLevel", "raid_omen_level"),
    ("GroupsSpawned", "groups_spawned"),
    ("PreRaidTicks", "cooldown_ticks"),
    ("PostRaidTicks", "post_raid_ticks"),
    ("TotalHealth", "total_health"),
    ("NumGroups", "group_count"),
    ("Status", "status"),
    ("HeroesOfTheVillage", "heroes_of_the_village"),
];

fn register_raids(reg: &mut RegistryBuilder) {
    reg.saved_data_raids.add_structure_converter(
        2514,
        0,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                // V2514: `getList("Raids", MAP)`, then each raid's `getList("HeroesOfTheVillage", MAP)`.
                maps_in_list_of(data, "Raids", |raid| {
                    if raid.get_list_of("HeroesOfTheVillage", ObjectType::Map).is_none() {
                        return;
                    }
                    if let Some(NbtValue::List(heroes)) = raid.take("HeroesOfTheVillage") {
                        let mut converted = Vec::with_capacity(heroes.len());
                        // Upstream accidentally indexes the outer raid index here. Each hero is independent.
                        for hero in heroes {
                            let Some(hero) = hero.as_compound_ref() else {
                                continue;
                            };
                            let most = hero.get_long("UUIDMost").unwrap_or(0);
                            let least = hero.get_long("UUIDLeast").unwrap_or(0);
                            if most != 0 || least != 0 {
                                converted.push(NbtValue::IntArray(vec![
                                    (most >> 32) as i32,
                                    most as i32,
                                    (least >> 32) as i32,
                                    least as i32,
                                ]));
                            }
                        }
                        raid.set_list("HeroesOfTheVillage", converted);
                    }
                });
            }
        }),
    );
    reg.saved_data_raids.add_reverse_converter(
        2514,
        0,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                maps_in_list(data, "Raids", |raid| {
                    if let Some(heroes) = raid.get_list_unchecked_mut("HeroesOfTheVillage") {
                        for hero in heroes {
                            if let NbtValue::IntArray(parts) = hero {
                                if let [a, b, c, d] = parts.as_slice() {
                                    let mut old = NbtMap::new();
                                    old.set_i64(
                                        "UUIDMost",
                                        ((*a as i64) << 32) | (*b as u32 as i64),
                                    );
                                    old.set_i64(
                                        "UUIDLeast",
                                        ((*c as i64) << 32) | (*d as u32 as i64),
                                    );
                                    *hero = NbtValue::Compound(old);
                                } else {
                                    issue(2514, "raid hero UUID is not a four-int UUID");
                                }
                            }
                        }
                    }
                });
            }
        }),
    );
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |root, _, _| {
            let Some(data) = root.get_map_mut("data") else {
                return;
            };
            if !reverse {
                fields(
                    data,
                    &[
                        ("Raids", "raids"),
                        ("Tick", "tick"),
                        ("NextAvailableID", "next_id"),
                    ],
                    false,
                );
            }
            maps_in_list(data, "raids", |raid| {
                if reverse {
                    if let Some(NbtValue::IntArray(center)) = raid.get("center") {
                        if let [x, y, z] = center.as_slice() {
                            let [x, y, z] = [*x, *y, *z];
                            raid.take("center");
                            raid.set_i32("CX", x);
                            raid.set_i32("CY", y);
                            raid.set_i32("CZ", z);
                        }
                    }
                } else {
                    convert_block_position(raid, "CX", "CY", "CZ", "center");
                }
                fields(raid, RAID_FIELDS, reverse);
            });
            if reverse {
                fields(
                    data,
                    &[
                        ("Raids", "raids"),
                        ("Tick", "tick"),
                        ("NextAvailableID", "next_id"),
                    ],
                    true,
                );
            }
        });
        if reverse {
            reg.saved_data_raids
                .add_reverse_converter(4309, 0, converter);
        } else {
            reg.saved_data_raids
                .add_structure_converter(4309, 0, converter);
        }
    }
}

fn register_tickets(reg: &mut RegistryBuilder) {
    reg.saved_data_tickets.add_structure_converter(
        4297,
        0,
        Box::new(|root, _, _| {
            let Some(data) = root.get_map_mut("data") else {
                return;
            };
            if !matches!(data.get("Forced"), Some(NbtValue::LongArray(_))) {
                return;
            }
            let Some(NbtValue::LongArray(forced)) = data.take("Forced") else {
                return;
            };
            data.set_list(
                "tickets",
                forced
                    .into_iter()
                    .map(|coordinate| {
                        let mut ticket = NbtMap::new();
                        ticket.set_string("type", "minecraft:forced");
                        ticket.set_i32("level", 31);
                        ticket.set_i64("ticks_left", 0);
                        ticket.set_i64("chunk_pos", coordinate);
                        NbtValue::Compound(ticket)
                    })
                    .collect::<Vec<_>>(),
            );
        }),
    );
    reg.saved_data_tickets.add_reverse_converter(
        4297,
        0,
        Box::new(|root, _, _| {
            let Some(data) = root.get_map_mut("data") else {
                return;
            };
            if !matches!(data.get("tickets"), Some(NbtValue::List(_))) {
                return;
            }
            let Some(NbtValue::List(tickets)) = data.take("tickets") else {
                return;
            };
            let mut forced = Vec::with_capacity(tickets.len());
            for ticket in tickets {
                let Some(ticket) = ticket.as_compound_ref() else {
                    issue(
                        4297,
                        "non-compound chunk ticket has no legacy forced-chunk representation",
                    );
                    continue;
                };
                if ticket.get_java_string("type").and_then(nbt::JavaString::as_str) == Some("minecraft:forced") {
                    if let Some(position) = ticket.get_long("chunk_pos") {
                        forced.push(position);
                    } else {
                        issue(4297, "forced ticket has no packed chunk position");
                    }
                    if ticket.get_int("level").unwrap_or(31) != 31
                        || ticket.get_long("ticks_left").unwrap_or(0) != 0
                        || ticket.len() > 4
                    {
                        issue(
                            4297,
                            "forced ticket metadata cannot be stored in the legacy Forced list",
                        );
                    }
                } else {
                    issue(
                        4297,
                        "non-forced chunk ticket cannot be represented in the legacy Forced list",
                    );
                }
            }
            data.set_generic("Forced", NbtValue::LongArray(forced));
        }),
    );
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |root, _, _| {
            let Some(data) = root.get_map_mut("data") else {
                return;
            };
            maps_in_list(data, "tickets", |ticket| {
                if reverse {
                    if let Some(NbtValue::IntArray(parts)) = ticket.get("chunk_pos") {
                        if let [x, z] = parts.as_slice() {
                            ticket.set_i64("chunk_pos", (*x as u32 as i64) | ((*z as i64) << 32));
                        } else {
                            issue(4309, "chunk ticket position is not a two-int coordinate");
                        }
                    }
                } else if ticket.has_key("chunk_pos") {
                    let packed = ticket.get_long("chunk_pos").unwrap_or(0);
                    ticket.set_generic(
                        "chunk_pos",
                        NbtValue::IntArray(vec![packed as i32, (packed >> 32) as i32]),
                    );
                }
            });
        });
        if reverse {
            reg.saved_data_tickets
                .add_reverse_converter(4309, 0, converter);
        } else {
            reg.saved_data_tickets
                .add_structure_converter(4309, 0, converter);
        }
    }
}

fn register_misc_saved(reg: &mut RegistryBuilder) {
    reg.saved_data_random_sequences.add_structure_converter(
        3565,
        0,
        Box::new(|root, _, _| {
            if root.get_map("data").is_some() {
                let Some(data) = root.take("data") else {
                    return;
                };
                let mut wrapped = NbtMap::new();
                wrapped.set_generic("sequences", data);
                root.set_map("data", wrapped);
            }
        }),
    );
    reg.saved_data_random_sequences.add_reverse_converter(3565,0,Box::new(|root,_,_| {
        if let Some(data)=root.get_map_mut("data") {
            if data.get_map("sequences").is_none() {return;}
            if let Some(NbtValue::Compound(sequences))=data.take("sequences") {
                if !data.is_empty() {issue(3565,"random-sequence wrapper metadata cannot be represented in the legacy sequence map");}
                *data=sequences;
            }
        }
    }));
    for reverse in [false, true] {
        let converter: super::engine::Converter = Box::new(move |root, _, _| {
            let Some(slots) = root
                .get_map_mut("data")
                .and_then(|d| d.get_map_mut("DisplaySlots"))
            else {
                return;
            };
            const NAMES: &[&str] = &[
                "list",
                "sidebar",
                "below_name",
                "sidebar.team.black",
                "sidebar.team.dark_blue",
                "sidebar.team.dark_green",
                "sidebar.team.dark_aqua",
                "sidebar.team.dark_red",
                "sidebar.team.dark_purple",
                "sidebar.team.gold",
                "sidebar.team.gray",
                "sidebar.team.dark_gray",
                "sidebar.team.blue",
                "sidebar.team.green",
                "sidebar.team.aqua",
                "sidebar.team.red",
                "sidebar.team.light_purple",
                "sidebar.team.yellow",
                "sidebar.team.white",
            ];
            for (index, name) in NAMES.iter().enumerate() {
                let old = format!("slot_{index}");
                if reverse {
                    slots.rename_key(name, &old);
                } else {
                    slots.rename_key(&old, name);
                }
            }
        });
        if reverse {
            reg.saved_data_scoreboard
                .add_reverse_converter(3566, 0, converter);
        } else {
            reg.saved_data_scoreboard
                .add_structure_converter(3566, 0, converter);
        }
    }
    reg.saved_data_world_border.add_structure_converter(
        4657,
        0,
        Box::new(|root, _, _| {
            if let Some(data) = root.get_map_mut("data") {
                data.set_i32(
                    "warning_time",
                    data.get_int("warning_time").unwrap_or(15).wrapping_mul(20),
                );
            }
        }),
    );
    reg.saved_data_world_border.add_reverse_converter(4657,0,Box::new(|root,_,_| {
        if let Some(data)=root.get_map_mut("data") {
            if let Some(ticks)=data.get_int("warning_time") {
                if ticks%20!=0 {issue(4657,"world-border warning time has fractional seconds that the legacy format cannot retain");}
                data.set_i32("warning_time",ticks/20);
            }
        }
    }));
}

pub(super) fn register(reg: &mut RegistryBuilder) {
    register_baseline(reg);
    register_objectives(reg);
    register_maps(reg);
    register_poi(reg);
    register_raids(reg);
    register_tickets(reg);
    register_misc_saved(reg);
}

#[cfg(test)]
mod tests {
    use super::super::{
        engine::{encode_endpoints, walk_with_breakpoints, walk_with_breakpoints_reverse},
        registry::{Registry, registry},
    };
    use super::*;

    fn convert_type(
        root: &mut NbtMap,
        field: fn(&Registry) -> &DataType,
        from: i32,
        to: i32,
    ) -> loss::LossReport {
        let registry = registry();
        let ty = field(registry);
        let (a, b) = encode_endpoints(from, to);
        if from > to {
            loss::run_reverse(|| {
                walk_with_breakpoints_reverse(&registry.breakpoints, a, b, |a, b| {
                    ty.convert(registry, root, a, b)
                })
            })
            .1
        } else {
            walk_with_breakpoints(&registry.breakpoints, a, b, |a, b| {
                ty.convert(registry, root, a, b)
            });
            loss::LossReport::default()
        }
    }
    fn wrapped(data: NbtMap) -> NbtMap {
        let mut root = NbtMap::new();
        root.set_map("data", data);
        root
    }
    fn map_player_name(name: &str) -> NbtMap {
        let mut banner = NbtMap::new();
        banner.set_string("Name", name);
        banner
    }

    #[test]
    fn map_wrap_and_namespaced_dimension_round_trip_without_touching_pixels() {
        let mut data = NbtMap::new();
        data.set_byte("dimension", -1);
        data.set_generic("colors", NbtValue::ByteArray(vec![1, 2, 3]));
        let mut root = data.clone();
        convert_type(&mut root, |r| &r.saved_data_map_data, 1924, 2537);
        assert_eq!(
            root.get_map("data").unwrap().get_java_string("dimension").and_then(nbt::JavaString::as_str),
            Some("minecraft:the_nether")
        );
        let report = convert_type(&mut root, |r| &r.saved_data_map_data, 2537, 1924);
        assert!(report.is_empty());
        assert_eq!(root.get_int("dimension"), Some(-1));
        assert_eq!(root.get("colors"), data.get("colors"));
    }
    #[test]
    fn custom_map_dimension_is_reported_without_replacing_it_with_overworld() {
        let mut data = NbtMap::new();
        data.set_string("dimension", "example:moon");
        let mut root = wrapped(data);
        let report = convert_type(&mut root, |r| &r.saved_data_map_data, 2537, 2536);
        assert_eq!(report.loss_count(), 1);
        assert_eq!(
            root.get_map("data").unwrap().get_java_string("dimension").and_then(nbt::JavaString::as_str),
            Some("example:moon")
        );
    }
    #[test]
    fn map_frames_and_banners_rename_and_flatten_round_trip() {
        let mut position = NbtMap::new();
        position.set_i32("X", -3);
        position.set_i32("Y", 72);
        position.set_i32("Z", 123);
        let mut banner = map_player_name("{\"text\":\"Banner\"}");
        banner.set_map("Pos", position.clone());
        banner.set_i32("Color", 3);
        let mut frame = NbtMap::new();
        frame.set_map("Pos", position);
        frame.set_i32("Rotation", 6);
        frame.set_i32("EntityId", 81);
        let mut data = NbtMap::new();
        data.set_list("banners", vec![NbtValue::Compound(banner)]);
        data.set_list("frames", vec![NbtValue::Compound(frame)]);
        let mut root = wrapped(data);
        let old = root.clone();
        convert_type(&mut root, |r| &r.saved_data_map_data, 3806, 3813);
        let data = root.get_map("data").unwrap();
        let banner = data.get_list_unchecked("banners").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            banner.get("pos"),
            Some(&NbtValue::IntArray(vec![-3, 72, 123]))
        );
        assert_eq!(banner.get_int("color"), Some(3));
        assert!(banner.has_key("name"));
        let frame = data.get_list_unchecked("frames").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(frame.get_int("entity_id"), Some(81));
        assert!(convert_type(&mut root, |r| &r.saved_data_map_data, 3813, 3806).is_empty());
        assert_eq!(root, old);
    }
    #[test]
    fn map_missing_banners_does_not_panic() {
        let mut root = wrapped(NbtMap::new());
        convert_type(&mut root, |r| &r.saved_data_map_data, 3812, 3813);
        assert!(root.get_map("data").unwrap().is_empty());
    }
    #[test]
    fn scoreboard_fixed_number_formats_convert_text_at_both_owners() {
        for kind in ["fixed", ":fixed", "minecraft:fixed"] {
            let mut format = NbtMap::new();
            format.set_string("type", kind);
            format.set_string("value", "{\"text\":\"Points\"}");
            let mut entry = NbtMap::new();
            entry.set_map("format", format);
            let mut styled = NbtMap::new();
            styled.set_string("type", "minecraft:styled");
            styled.set_string("value", "{\"text\":\"Opaque\"}");
            let mut other = NbtMap::new();
            other.set_map("format", styled);
            let mut data = NbtMap::new();
            data.set_list("Objectives", vec![NbtValue::Compound(entry.clone())]);
            data.set_list(
                "PlayerScores",
                vec![NbtValue::Compound(entry), NbtValue::Compound(other.clone())],
            );
            let mut root = wrapped(data);
            let before = root.clone();
            convert_type(&mut root, |r| &r.saved_data_scoreboard, 4289, 4292);
            let data = root.get_map("data").unwrap();
            for path in ["Objectives", "PlayerScores"] {
                assert_eq!(
                    data.get_list_unchecked(path).unwrap()[0]
                        .as_compound_ref()
                        .unwrap()
                        .get_map("format")
                        .unwrap()
                        .get_map("value")
                        .unwrap()
                        .get_java_string("text").and_then(nbt::JavaString::as_str),
                    Some("Points"),
                );
            }
            assert_eq!(
                data.get_list_unchecked("PlayerScores").unwrap()[1],
                NbtValue::Compound(other)
            );
            assert!(convert_type(&mut root, |r| &r.saved_data_scoreboard, 4292, 4289).is_empty());
            assert_eq!(root, before);
        }
    }
    #[test]
    fn scoreboard_slot_renames_round_trip() {
        let mut slots = NbtMap::new();
        slots.set_string("slot_2", "health");
        slots.set_string("slot_18", "white");
        slots.set_string("modded:slot", "custom");
        let mut data = NbtMap::new();
        data.set_map("DisplaySlots", slots);
        let mut root = wrapped(data);
        let old = root.clone();
        convert_type(&mut root, |r| &r.saved_data_scoreboard, 3565, 3566);
        assert_eq!(
            root.get_map("data")
                .unwrap()
                .get_map("DisplaySlots")
                .unwrap()
                .get_java_string("below_name").and_then(nbt::JavaString::as_str),
            Some("health")
        );
        assert!(convert_type(&mut root, |r| &r.saved_data_scoreboard, 3566, 3565).is_empty());
        assert_eq!(root, old);
    }
    #[test]
    fn poi_layout_rename_and_invalidation_reach_all_sections() {
        let mut record = NbtMap::new();
        record.set_string("type", "minecraft:bee_hive");
        let mut root = NbtMap::new();
        root.set_list("0", vec![NbtValue::Compound(record.clone())]);
        root.set_list("15", vec![NbtValue::Compound(record)]);
        convert_type(&mut root, |r| &r.poi_chunk, 1945, 2209);
        assert!(!root.has_key("0"));
        let sections = root.get_map_mut("Sections").unwrap();
        for (_, section) in sections.iter_mut() {
            section.as_compound_mut().unwrap().set_bool("Valid", true);
        }
        convert_type(&mut root, |r| &r.poi_chunk, 2209, 2218);
        for (_, section) in root.get_map("Sections").unwrap() {
            let section = section.as_compound_ref().unwrap();
            assert!(!section.has_key("Valid"));
            assert_eq!(
                section.get_list_unchecked("Records").unwrap()[0]
                    .as_compound_ref()
                    .unwrap()
                    .get_java_string("type").and_then(nbt::JavaString::as_str),
                Some("minecraft:beehive")
            );
        }
        assert!(convert_type(&mut root, |r| &r.poi_chunk, 2218, 1945).is_empty());
        assert!(root.get_list_unchecked("0").is_some());
        assert!(root.get_list_unchecked("15").is_some());
    }
    #[test]
    fn poi_obsolete_professions_are_removed_but_workstations_retained() {
        let records = [
            "minecraft:unemployed",
            "minecraft:farmer",
            "minecraft:nitwit",
        ]
        .into_iter()
        .map(|name| {
            let mut r = NbtMap::new();
            r.set_string("type", name);
            NbtValue::Compound(r)
        })
        .collect::<Vec<_>>();
        let mut section = NbtMap::new();
        section.set_list("Records", records);
        let mut sections = NbtMap::new();
        sections.set_map("0", section);
        let mut root = NbtMap::new();
        root.set_map("Sections", sections);
        convert_type(&mut root, |r| &r.poi_chunk, 3096, 3097);
        let records = root
            .get_map("Sections")
            .unwrap()
            .get_map("0")
            .unwrap()
            .get_list_unchecked("Records")
            .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].as_compound_ref().unwrap().get_java_string("type").and_then(nbt::JavaString::as_str),
            Some("minecraft:farmer")
        );
    }
    #[test]
    fn raid_heroes_are_individually_converted_and_full_record_round_trips() {
        let heroes = [
            (0x1234567800000001i64, 0x2345678900000002i64),
            (-123456789, 0x5555555500000000),
        ]
        .into_iter()
        .map(|(most, least)| {
            let mut uuid = NbtMap::new();
            uuid.set_i64("UUIDMost", most);
            uuid.set_i64("UUIDLeast", least);
            NbtValue::Compound(uuid)
        })
        .collect::<Vec<_>>();
        let mut raid = NbtMap::new();
        raid.set_list("HeroesOfTheVillage", heroes);
        raid.set_i32("CX", -87);
        raid.set_i32("CY", 64);
        raid.set_i32("CZ", 22);
        raid.set_i32("Id", 1);
        raid.set_i32("BadOmenLevel", 3);
        let mut data = NbtMap::new();
        data.set_list("Raids", vec![NbtValue::Compound(raid)]);
        data.set_i32("NextAvailableID", 2);
        let mut root = wrapped(data);
        let old = root.clone();
        convert_type(&mut root, |r| &r.saved_data_raids, 2513, 4309);
        let raid = root.get_map("data").unwrap().get_list_unchecked("raids").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        let heroes = raid.get_list_unchecked("heroes_of_the_village").unwrap();
        assert_ne!(heroes[0], heroes[1]);
        assert_eq!(
            raid.get("center"),
            Some(&NbtValue::IntArray(vec![-87, 64, 22]))
        );
        assert_eq!(raid.get_int("raid_omen_level"), Some(3));
        assert!(convert_type(&mut root, |r| &r.saved_data_raids, 4309, 2513).is_empty());
        assert_eq!(root, old);
    }
    #[test]
    fn packed_forced_chunks_preserve_both_signed_coordinates() {
        let packed = [
            0i64,
            -1i64,
            ((-123i64) << 32) | (456u32 as i64),
            ((987i64) << 32) | (-654i32 as u32 as i64),
        ];
        let mut data = NbtMap::new();
        data.set_generic("Forced", NbtValue::LongArray(packed.to_vec()));
        let mut root = wrapped(data);
        let old = root.clone();
        convert_type(&mut root, |r| &r.saved_data_tickets, 4296, 4309);
        let ticket = root.get_map("data").unwrap().get_list_unchecked("tickets").unwrap()[2]
            .as_compound_ref()
            .unwrap();
        assert_eq!(
            ticket.get("chunk_pos"),
            Some(&NbtValue::IntArray(vec![456, -123]))
        );
        assert!(convert_type(&mut root, |r| &r.saved_data_tickets, 4309, 4296).is_empty());
        assert_eq!(root, old);
    }
    #[test]
    fn non_forced_ticket_downgrade_reports_loss() {
        let mut ticket = NbtMap::new();
        ticket.set_string("type", "minecraft:portal");
        ticket.set_i64("chunk_pos", 0);
        let mut data = NbtMap::new();
        data.set_list("tickets", vec![NbtValue::Compound(ticket)]);
        let mut root = wrapped(data);
        let report = convert_type(&mut root, |r| &r.saved_data_tickets, 4297, 4296);
        assert_eq!(report.loss_count(), 1);
        assert!(report.summary().contains("non-forced"));
    }
    #[test]
    fn random_sequence_map_wraps_without_cloning_payload() {
        let mut sequence = NbtMap::new();
        sequence.set_generic("seed", NbtValue::LongArray(vec![1, 2]));
        let mut data = NbtMap::new();
        data.set_map("minecraft:test", sequence);
        let mut root = wrapped(data);
        let old = root.clone();
        convert_type(&mut root, |r| &r.saved_data_random_sequences, 3564, 3565);
        assert!(root.get_map("data").unwrap().get_map("sequences").is_some());
        assert!(convert_type(&mut root, |r| &r.saved_data_random_sequences, 3565, 3564).is_empty());
        assert_eq!(root, old);
    }
    #[test]
    fn world_border_warning_unit_is_seconds_to_ticks_and_back() {
        let mut data = NbtMap::new();
        data.set_i32("warning_time", 17);
        let mut root = wrapped(data);
        convert_type(&mut root, |r| &r.saved_data_world_border, 4656, 4657);
        assert_eq!(
            root.get_map("data").unwrap().get_int("warning_time"),
            Some(340)
        );
        assert!(convert_type(&mut root, |r| &r.saved_data_world_border, 4657, 4656).is_empty());
        assert_eq!(
            root.get_map("data").unwrap().get_int("warning_time"),
            Some(17)
        );
        root.get_map_mut("data")
            .unwrap()
            .set_i32("warning_time", 21);
        assert_eq!(
            convert_type(&mut root, |r| &r.saved_data_world_border, 4657, 4656).loss_count(),
            1
        );
    }
    #[test]
    fn world_border_absent_warning_uses_vanilla_default() {
        let mut root = wrapped(NbtMap::new());
        convert_type(&mut root, |r| &r.saved_data_world_border, 4656, 4657);
        assert_eq!(
            root.get_map("data").unwrap().get_int("warning_time"),
            Some(300)
        );
    }
    #[test]
    fn objective_legacy_stat_and_item_rename_are_both_applied() {
        let mut root = NbtMap::new();
        root.set_string("CriteriaName", "stat.useItem.minecraft.melon");
        root.set_string("DisplayName", "Melon use");
        convert_type(&mut root, |r| &r.objective, 1450, 1514);
        assert_eq!(
            root.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str),
            Some("minecraft.used:minecraft.melon_slice")
        );
        assert_eq!(
            root.get_java_string("DisplayName").and_then(nbt::JavaString::as_str),
            Some("{\"text\":\"Melon use\"}")
        );
        assert!(!root.has_key("CriteriaType"));
        assert_eq!(root.get_java_string("RenderType").and_then(nbt::JavaString::as_str), Some("integer"));
    }
    #[test]
    fn custom_stat_objective_rename_and_reverse_share_stat_table() {
        let mut root = NbtMap::new();
        root.set_string("CriteriaName", "minecraft.custom:minecraft.swim_one_cm");
        convert_type(&mut root, |r| &r.objective, 1509, 1510);
        assert_eq!(
            root.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str),
            Some("minecraft.custom:minecraft.walk_on_water_one_cm")
        );
        assert!(convert_type(&mut root, |r| &r.objective, 1510, 1509).is_empty());
        assert_eq!(
            root.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str),
            Some("minecraft.custom:minecraft.swim_one_cm")
        );
    }
    #[test]
    fn objective_defaults_and_special_criteria_preserved() {
        for criterion in ["health", "teamkill.red", "killedByTeam.dark_aqua", "dummy"] {
            let mut root = NbtMap::new();
            root.set_string("CriteriaName", criterion);
            convert_type(&mut root, |r| &r.objective, 1450, 1514);
            assert_eq!(root.get_java_string("CriteriaName").and_then(nbt::JavaString::as_str), Some(criterion));
            assert_eq!(
                root.get_java_string("RenderType").and_then(nbt::JavaString::as_str),
                Some(if criterion == "health" {
                    "hearts"
                } else {
                    "integer"
                })
            );
        }
    }
    #[test]
    fn team_display_name_preserves_authored_java_text() {
        let text = nbt::JavaString::from_utf16(&[0x41, 0xd800, 0x42]);
        let mut root = NbtMap::new();
        root.set_string("DisplayName", &text);
        convert_type(&mut root, |r| &r.team, 1513, 1514);
        assert!(convert_type(&mut root, |r| &r.team, 1514, 1513).is_empty());
        assert_eq!(root.get_java_string("DisplayName"), Some(&text));
    }

    /// WC-006: V2537 map dimension and V4309 raid center read boxed numbers (`-0.5d` truncates to 0).
    #[test]
    fn boxed_numbers_truncate_map_dimension_and_raid_center() {
        let mut data = NbtMap::new();
        data.set_f64("dimension", -0.5);
        let mut root = wrapped(data);
        convert_type(&mut root, |r| &r.saved_data_map_data, 2536, 2537);
        assert_eq!(
            root.get_map("data").unwrap().get_java_string("dimension"),
            Some(&JavaString::from("minecraft:overworld"))
        );

        let mut raid = NbtMap::new();
        raid.set_f64("CX", -0.5);
        raid.set_i32("CY", 64);
        raid.set_f64("CZ", 2.9);
        let mut data = NbtMap::new();
        data.set_list("Raids", vec![NbtValue::Compound(raid)]);
        let mut root = wrapped(data);
        convert_type(&mut root, |r| &r.saved_data_raids, 4308, 4309);
        let raid = root.get_map("data").unwrap().get_list_unchecked("raids").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        assert_eq!(raid.get("center"), Some(&NbtValue::IntArray(vec![0, 64, 2])));
    }

    /// V3807 step 1 and V3813 use `getList(.., MAP)`: a banner list holding a non-compound is skipped whole.
    #[test]
    fn map_banner_positions_need_a_compound_list() {
        let mut position = NbtMap::new();
        position.set_f64("X", -0.5);
        position.set_i32("Y", 1);
        position.set_i32("Z", 2);
        let mut banner = NbtMap::new();
        banner.set_map("Pos", position);
        let mut data = NbtMap::new();
        data.set_list("banners", vec![NbtValue::Compound(banner.clone())]);
        let mut root = wrapped(data);
        convert_type(&mut root, |r| &r.saved_data_map_data, 3806, 3807);
        let banners = root.get_map("data").unwrap().get_list_unchecked("banners").unwrap();
        assert_eq!(
            banners[0].as_compound_ref().unwrap().get("Pos"),
            Some(&NbtValue::IntArray(vec![0, 1, 2]))
        );

        let mut data = NbtMap::new();
        data.set_list("banners", vec![NbtValue::Compound(banner.clone()), NbtValue::Int(1)]);
        let mut root = wrapped(data);
        convert_type(&mut root, |r| &r.saved_data_map_data, 3806, 3807);
        let banners = root.get_map("data").unwrap().get_list_unchecked("banners").unwrap();
        assert!(banners[0].as_compound_ref().unwrap().get_map("Pos").is_some());
    }

    /// V1451's post-hook packs both halves with `packWithDot` (`stone` is `minecraft.stone`) and V1514 keeps
    /// any present `RenderType`.
    #[test]
    fn objective_criteria_pack_with_dot_and_render_type_presence() {
        let mut root = NbtMap::new();
        let mut criteria = NbtMap::new();
        criteria.set_string("type", "minecraft:mined");
        criteria.set_string("id", "stone");
        root.set_map("CriteriaType", criteria);
        pack_criterion(&mut root);
        assert_eq!(
            root.get_java_string("CriteriaName"),
            Some(&JavaString::from("minecraft.mined:minecraft.stone"))
        );
        assert!(!root.has_key("CriteriaType"));

        let odd = JavaString::from_utf16(&[0xd800]);
        let mut root = NbtMap::new();
        root.set_string("RenderType", odd.clone());
        root.set_string("CriteriaName", "health");
        convert_type(&mut root, |r| &r.objective, 1513, 1514);
        assert_eq!(root.get_java_string("RenderType"), Some(&odd));
    }
}
