//! The converter's family and registration census against the game's datafix schema (WC-015).
//!
//! Upstream DataConverter ends at data version 4892 and skips the game's `debug_profile` family, so a census of
//! upstream alone (scripts/schematic-io/data-converter-coverage.mjs) cannot show what the 26.3, 26.4 and 26.4.1 games
//! add.
//! This census lists every family the game declares and every fix it registers above 4892 (plus the debug-profile
//! fixes), each either ported (and then checked against the live registry) or recorded with the reason it is not.
//!
//! The tables follow the newest locked game (26.4.1, which adds one fix to 26.4 and edits none). 26.4's
//! `DataFixers` no longer registers `BlendingDataFix` at 4997 (it moved to 5122) nor
//! `OptionsForceDefaultGraphicsApiFix` at 4892 (moved to 5117), and names the 5008 removal `RemoveDataComponentFix`;
//! the port keeps the 26.3 registrations too, so a conversion ending in 26.3 stays the 26.3 game's.
//!
//! The game source is not checked in. When a checkout has it (`server/data/game-source/26.4.1`), the census also
//! reads the game's family and schema lists and fails on any family or fix the tables do not account for, so a
//! game update cannot add a family or a fix silently.
//!
//! Named gaps outside the tables (they are not one family or one fix):
//! - WC-014, target content admission: a downgrade keeps a block/item/entity id the target version does not have
//!   (a poplar plank written as 1.21.10) and reports nothing. Closing it needs a per-data-version content table
//!   projected from the game's registries, consulted once per export, not a converter registration.

use schematic_io::dataconverter::registry::{ConversionType, registry};

/// How the port carries one of the game's datafix families.
#[derive(Clone, Copy, Debug)]
enum Family {
    /// Converted by the named registry family.
    Ported(&'static str),
    /// Carried inside another family's walkers; no family of its own is needed.
    Folded(&'static str, &'static str),
    /// The game declares the family as untyped remainder with no fixes, so conversion is the identity.
    Identity(&'static str),
    /// The game converts it and the port does not.
    Gap(&'static str),
}
use Family::*;

const REMAINDER: &str = "untyped remainder in the game's schema, no fix registered";

/// Every reference id the game declares (`References`), by the port's handling.
const GAME_FAMILIES: &[(&str, Family)] = &[
    ("level", Ported("Level")),
    ("lightweight_level", Ported("LightweightLevel")),
    ("player", Ported("Player")),
    ("chunk", Ported("Chunk")),
    ("hotbar", Ported("CreativeHotbar")),
    ("options", Ported("Options")),
    ("structure", Ported("Structure")),
    ("stats", Ported("Stats")),
    ("saved_data/command_storage", Ported("SavedData/CommandStorage")),
    ("saved_data/custom_boss_events", Identity(REMAINDER)),
    ("saved_data/ender_dragon_fight", Identity(REMAINDER)),
    ("saved_data/game_rules", Identity(REMAINDER)),
    ("saved_data/tickets", Ported("SavedData/Tickets")),
    ("saved_data/map_data", Ported("SavedData/MapData")),
    ("saved_data/idcounts", Ported("SavedData/IdCounts")),
    ("saved_data/raids", Ported("SavedData/Raids")),
    ("saved_data/random_sequences", Ported("SavedData/RandomSequences")),
    ("saved_data/scheduled_events", Identity(REMAINDER)),
    ("saved_data/scoreboard", Ported("SavedData/Scoreboard")),
    ("saved_data/stopwatches", Identity(REMAINDER)),
    ("saved_data/structure_feature_indices", Ported("SavedData/StructureFeatureIndices")),
    ("saved_data/wandering_trader", Identity(REMAINDER)),
    ("saved_data/weather", Identity(REMAINDER)),
    ("saved_data/world_border", Ported("SavedData/WorldBorder")),
    ("saved_data/world_clocks", Identity(REMAINDER)),
    (
        "saved_data/world_gen_settings",
        Gap("the saved file's `data` is world_gen_settings; no family wraps it, so a world_gen_settings.dat is not converted"),
    ),
    ("advancements", Ported("Advancements")),
    ("poi_chunk", Ported("PoiChunk")),
    ("entity_chunk", Ported("EntityChunk")),
    ("debug_profile", Ported("DebugProfile")),
    ("block_entity", Ported("TileEntity")),
    ("item_stack", Ported("ItemStack")),
    ("block_state", Ported("BlockState")),
    ("flat_block_state", Ported("FlatBlockState")),
    ("data_components", Ported("DataComponents")),
    ("villager_trade", Ported("VillagerTrade")),
    ("particle", Ported("Particle")),
    ("text_component", Ported("TextComponent")),
    ("entity_equipment", Ported("EntityEquipment")),
    ("entity_name", Ported("EntityName")),
    ("entity_tree", Folded("Entity", "a ridden entity's passengers are walked by the entity walkers")),
    ("entity", Ported("Entity")),
    ("block_name", Ported("BlockName")),
    ("item_name", Ported("ItemName")),
    ("game_event_name", Ported("GameEventName")),
    ("fluid_name", Ported("FluidName")),
    ("untagged_spawner", Ported("Spawner")),
    ("structure_feature", Ported("StructureFeature")),
    ("objective", Ported("Objective")),
    ("team", Ported("Team")),
    ("recipe", Ported("RecipeName")),
    ("biome", Ported("Biome")),
    ("multi_noise_biome_source_parameter_list", Ported("MultiNoiseBiomeSourceParameterList")),
    ("world_gen_settings", Ported("WorldGenSettings")),
];

/// Registry families the game has no reference id for.
const PORT_ONLY: &[(&str, &str)] = &[(
    "DC_Custom/Command",
    "upstream DataConverter's command-text family (commands inside signs, books and command blocks)",
)];

/// How the port carries one of the game's registered fixes.
#[derive(Clone, Copy, Debug)]
enum Fix {
    /// The named family has a forward registration (converter, walker or hook) at the fix's version and step.
    Registered(&'static str),
    /// The fix changes nothing the port stores, for the reason given.
    Identity(&'static str),
    /// The game applies it and the converter does not.
    Gap(&'static str),
}

/// The game's fixes above upstream's last version (4892), and the debug-profile fixes upstream skips:
/// `(version, step, fixer class, handling)`.
const GAME_FIXES: &[(i32, i32, &str, Fix)] = &[
    (4650, 0, "DebugProfileOverlayReferenceFix", Fix::Registered("DebugProfile")),
    (4763, 0, "DebugProfileLookingAtSplitFix", Fix::Registered("DebugProfile")),
    (
        4899,
        0,
        "ReenableSpectatorsGenerateChunksInHardcoreWorldsFileFix",
        Fix::Gap(
            "a whole-world file fix: in a hardcore world once loaded in singleplayer, game_rules.dat's \
             spectators_generate_chunks is set true; it spans level.dat and game_rules.dat, so it is the world \
             upgrader's to apply, not a typed family's",
        ),
    ),
    (4996, 0, "PotDecorationsComponentUnflatteningFix", Fix::Registered("DataComponents")),
    (4996, 1, "PotDecorationsBlockEntityUnflatteningFix", Fix::Registered("TileEntity")),
    (4997, 0, "AddNewChoices", Fix::Registered("Entity")),
    (5000, 0, "AddNewChoices", Fix::Identity("the cushion entity has no typed sub-data to walk")),
    (5001, 0, "DebugProfileRenameEntryFix", Fix::Registered("DebugProfile")),
    (5002, 0, "SignsOpFlagFix", Fix::Registered("TileEntity")),
    (5006, 0, "BlockStateFieldNamesFix", Fix::Registered("BlockState")),
    (5007, 0, "SwingAnimationComponentSplitFix", Fix::Registered("DataComponents")),
    (5008, 0, "ExplorerMapItemFix", Fix::Registered("ItemStack")),
    (5008, 0, "RemoveDataComponentFix", Fix::Registered("DataComponents")),
    (5009, 0, "BlendingDataNoValueHeightFix", Fix::Registered("Chunk")),
    (5012, 0, "ItemRenameFix", Fix::Registered("ItemName")),
    (5013, 0, "MergeTerrainChunkStatusFix", Fix::Registered("Chunk")),
    (5014, 0, "RemoveBlockTransformerComponentFix", Fix::Registered("DataComponents")),
    (5016, 0, "UnfilledBuriedTreasureMapFix", Fix::Registered("ItemStack")),
    (5116, 0, "MoveNoiseBiomesFix", Fix::Registered("Chunk")),
    (5117, 0, "OptionsForceDefaultGraphicsApiFix", Fix::Registered("Options")),
    (5121, 0, "AddNewChoices", Fix::Registered("Entity")),
    (5121, 0, "OptionsRenameFieldFix", Fix::Registered("Options")),
    (5122, 0, "BlendingDataFix", Fix::Registered("Chunk")),
    (5123, 0, "WriteAndReadFix", Fix::Registered("Chunk")),
    (5123, 0, "FluidRenameFix", Fix::Registered("FluidName")),
    (5125, 0, "DefaultComponentSoundRemainderFix", Fix::Registered("DataComponents")),
    (5138, 0, "ClearLevelChunkHeightmapsFix", Fix::Registered("Chunk")),
];

/// The last version upstream DataConverter covers; the game's fixes above it are all in [`GAME_FIXES`].
const UPSTREAM_LAST: i32 = 4892;

fn inventory(name: &str) -> Option<Vec<(i32, i32, &'static str, usize)>> {
    let registry = registry();
    registry
        .data_type(name)
        .map(|ty| ty.registration_inventory())
        .or_else(|| registry.value_type(name).map(|ty| ty.registration_inventory()))
}

#[test]
fn every_game_family_and_registry_family_is_accounted_for() {
    let mut ids: Vec<&str> = GAME_FAMILIES.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    let count = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), count, "a game family is listed twice");

    for (id, family) in GAME_FAMILIES {
        match family {
            Ported(name) => assert!(inventory(name).is_some(), "{id} maps to {name}, which the registry does not have"),
            Folded(name, why) => {
                assert!(inventory(name).is_some(), "{id} maps to {name}, which the registry does not have");
                assert!(!why.is_empty(), "{id} needs a reason");
            }
            Identity(why) | Gap(why) => assert!(!why.is_empty(), "{id} needs a reason"),
        }
    }

    // Every registry family is some game family's port, or listed as port-only.
    for ty in ConversionType::ALL {
        let name = ty.name();
        let ports = GAME_FAMILIES.iter().filter(|(_, f)| matches!(f, Ported(n) if *n == name)).count();
        let port_only = PORT_ONLY.iter().any(|(n, _)| *n == name);
        assert!(
            ports + usize::from(port_only) == 1,
            "registry family {name} is ported for {ports} game families and port-only {port_only}"
        );
        assert!(inventory(name).is_some(), "{name} does not resolve by its name");
    }
    for (name, why) in PORT_ONLY {
        assert!(ConversionType::ALL.iter().any(|ty| ty.name() == *name), "port-only {name} is not a family");
        assert!(!why.is_empty());
    }
}

#[test]
fn every_game_fix_past_upstream_is_registered_or_explained() {
    for &(version, step, fixer, fix) in GAME_FIXES {
        match fix {
            Fix::Registered(name) => {
                let rows = inventory(name).unwrap_or_else(|| panic!("{fixer}: no registry family {name}"));
                assert!(
                    rows.iter().any(|&(v, s, kind, count)| v == version && s == step && kind != "reverse_converter" && count > 0),
                    "{fixer} ({version}.{step}) has no forward registration on {name}: {rows:?}"
                );
            }
            Fix::Identity(why) | Fix::Gap(why) => assert!(!why.is_empty(), "{fixer} needs a reason"),
        }
    }
}

/// The 26.3 registrations 26.4 moved stay, so a conversion that ends in 26.3 is the 26.3 game's; the 26.4 ones
/// re-run after them for a conversion that reaches 26.4.
#[test]
fn registrations_26_4_moved_stay_for_26_3_targets() {
    for (name, kept, moved) in [("Chunk", 4997, 5122), ("Options", 4892, 5117)] {
        let rows = inventory(name).unwrap();
        for version in [kept, moved] {
            assert!(
                rows.iter().any(|&(v, s, kind, count)| v == version && s == 0 && kind == "forward_converter" && count > 0),
                "{name} has no forward converter at {version}: {rows:?}"
            );
        }
    }
}

/// The game's datafix sources, when this checkout has them.
fn game_datafix_source(file: &str) -> Option<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../server/data/game-source/26.4.1/net/minecraft/util/datafix");
    std::fs::read_to_string(root.join(file)).ok()
}

/// The quoted names passed to `reference("…")`.
fn declared_references(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("reference(\"") {
        rest = &rest[at + "reference(\"".len()..];
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].to_string());
            rest = &rest[end..];
        }
    }
    out
}

/// `(version, step, fixer)` for every fixer added to a schema, in source order: each `addSchema(…)` sets the
/// current version (its integer arguments are the version and optional step), each `addFixer(new X(` or
/// `addFixer(X.create(` names a fixer for it.
fn registered_fixers(source: &str) -> Vec<(i32, i32, String)> {
    let mut events: Vec<(usize, bool)> = Vec::new();
    for (pattern, is_schema) in [("addSchema(", true), ("addFixer(", false)] {
        events.extend(source.match_indices(pattern).map(|(at, _)| (at + pattern.len(), is_schema)));
    }
    events.sort_unstable();
    let mut current = None;
    let mut out = Vec::new();
    for (at, is_schema) in events {
        let tail = &source[at..];
        if is_schema {
            let args = &tail[..tail.find(')').unwrap_or(tail.len())];
            let ints: Vec<i32> = args.split(',').filter_map(|a| a.trim().parse().ok()).collect();
            if let Some(&version) = ints.first() {
                current = Some((version, ints.get(1).copied().unwrap_or(0)));
            }
        } else if let Some((version, step)) = current {
            let tail = tail.trim_start();
            let tail = tail.strip_prefix("new").map_or(tail, str::trim_start);
            let name: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !name.is_empty() {
                out.push((version, step, name));
            }
        }
    }
    out
}

#[test]
fn the_tables_match_the_game_source_when_present() {
    let (Some(references), Some(fixers)) =
        (game_datafix_source("fixes/References.java"), game_datafix_source("DataFixers.java"))
    else {
        eprintln!("game datafix source absent; the tables alone are checked");
        return;
    };

    let declared = declared_references(&references);
    assert!(declared.len() > 40, "References parse found only {declared:?}");
    for id in &declared {
        assert!(GAME_FAMILIES.iter().any(|(listed, _)| listed == id), "game family {id} is not in the census");
    }
    for (listed, _) in GAME_FAMILIES {
        assert!(declared.iter().any(|id| id == listed), "census family {listed} is not declared by the game");
    }

    let registered = registered_fixers(&fixers);
    assert!(registered.len() > 100, "DataFixers parse found only {} fixers", registered.len());
    let in_scope = |version: i32, fixer: &str| version > UPSTREAM_LAST || fixer.starts_with("DebugProfile");
    for (version, step, fixer) in &registered {
        if in_scope(*version, fixer) {
            assert!(
                GAME_FIXES.iter().any(|(v, s, f, _)| v == version && s == step && f == fixer),
                "game fix {fixer} at {version}.{step} is not in the census"
            );
        }
    }
    for (version, step, fixer, _) in GAME_FIXES {
        let listed = registered.iter().filter(|(v, s, f)| v == version && s == step && f == fixer).count();
        let tabled = GAME_FIXES.iter().filter(|(v, s, f, _)| v == version && s == step && f == fixer).count();
        assert_eq!(listed, tabled, "census fix {fixer} at {version}.{step} does not match the game's registrations");
    }
}
