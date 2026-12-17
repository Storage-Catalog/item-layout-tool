//! The complete Minecraft data-family registry and breakpoint-segmented conversion API.
//! Names and registrations mirror `datatypes/MCTypeRegistry.java`; import/export callers
//! use the same engine for world data, schematics, players, and saved auxiliary data.

use std::sync::LazyLock;

use crate::nbt::NbtMap;

use super::engine::{
    DataType, MCValueType, encode_endpoints, walk_with_breakpoints, walk_with_breakpoints_reverse,
};
use super::loss::{self, LossReport};
use super::version::{EncodedVersion, MAX_STEP, encode_versions};
use super::versions;

/// Every upstream data family, including dynamically shaped text, particles, and commands.
macro_rules! registry_types {
    (compound { $( $compound_kind:ident => $compound:ident => $compound_name:literal, )* }
     value { $( $value_kind:ident => $value:ident => $value_name:literal, )* }) => {
        /// Type identity shared by dispatch and entry points. The string is only an external name.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ConversionType { $($compound_kind,)* $($value_kind,)* }
        impl ConversionType {
            pub const ALL: &'static [Self] = &[$(Self::$compound_kind,)* $(Self::$value_kind,)*];
            pub const fn name(self) -> &'static str {
                match self { $(Self::$compound_kind => $compound_name,)* $(Self::$value_kind => $value_name,)* }
            }
            fn apply(self, reg: &Registry, data: &mut crate::nbt::NbtValue, from: EncodedVersion, to: EncodedVersion) {
                match self {
                    $(Self::$compound_kind => reg.$compound.convert_value(reg, data, from, to),)*
                    $(Self::$value_kind => reg.$value.convert(data, from, to),)*
                }
            }
        }
        pub struct Registry {
            $(pub $compound: DataType,)*
            $(pub $value: MCValueType,)*
            pub breakpoints: Vec<EncodedVersion>,
        }
        impl Registry {
            fn empty() -> Self {
                Self {
                    $($compound: DataType::new($compound_name),)*
                    $($value: MCValueType::new($value_name),)*
                    breakpoints: Vec::new(),
                }
            }
            fn finalize(&mut self) {
                $(self.$compound.finalize();)*
                $(self.$value.finalize();)*
                self.breakpoints.sort_unstable();
                self.breakpoints.dedup();
            }
            /// Stable type names used by source-coverage tooling and the generic conversion API.
            pub fn data_type(&self, name: &str) -> Option<&DataType> {
                match name { $($compound_name => Some(&self.$compound),)* _ => None }
            }
            pub fn value_type(&self, name: &str) -> Option<&MCValueType> {
                match name { $($value_name => Some(&self.$value),)* _ => None }
            }
        }
    };
}
registry_types! {
    compound {
        Level => level => "Level",
        LightweightLevel => lightweight_level => "LightweightLevel",
        Player => player => "Player",
        Chunk => chunk => "Chunk",
        Hotbar => hotbar => "CreativeHotbar",
        Options => options => "Options",
        Structure => structure => "Structure",
        Stats => stats => "Stats",
        Advancements => advancements => "Advancements",
        PoiChunk => poi_chunk => "PoiChunk",
        EntityChunk => entity_chunk => "EntityChunk",
        TileEntity => tile_entity => "TileEntity",
        ItemStack => item_stack => "ItemStack",
        BlockState => block_state => "BlockState",
        DataComponents => data_components => "DataComponents",
        VillagerTrade => villager_trade => "VillagerTrade",
        Particle => particle => "Particle",
        Entity => entity => "Entity",
        UntaggedSpawner => untagged_spawner => "Spawner",
        StructureFeature => structure_feature => "StructureFeature",
        Objective => objective => "Objective",
        Team => team => "Team",
        WorldGenSettings => world_gen_settings => "WorldGenSettings",
        TextComponent => text_component => "TextComponent",
        EntityEquipment => entity_equipment => "EntityEquipment",
        SavedDataRandomSequences => saved_data_random_sequences => "SavedData/RandomSequences",
        SavedDataScoreboard => saved_data_scoreboard => "SavedData/Scoreboard",
        SavedDataStructureFeatureIndices => saved_data_structure_feature_indices => "SavedData/StructureFeatureIndices",
        SavedDataMapData => saved_data_map_data => "SavedData/MapData",
        SavedDataRaids => saved_data_raids => "SavedData/Raids",
        SavedDataCommandStorage => saved_data_command_storage => "SavedData/CommandStorage",
        SavedDataMapIndex => saved_data_map_index => "SavedData/IdCounts",
        SavedDataTickets => saved_data_tickets => "SavedData/Tickets",
        SavedDataWorldBorder => saved_data_world_border => "SavedData/WorldBorder",
        // The game's `debug_profile` (the client's debug-overlay profile file). Upstream DataConverter skips it
        // ("We don't do DEBUG_PROFILE"); the game fixes it at 4650, 4763 and 5001.
        DebugProfile => debug_profile => "DebugProfile",
        DataconverterCustomTypeCommand => dataconverter_custom_type_command => "DC_Custom/Command",
    }
    value {
        FlatBlockState => flat_block_state => "FlatBlockState",
        EntityName => entity_name => "EntityName",
        BlockName => block_name => "BlockName",
        ItemName => item_name => "ItemName",
        Recipe => recipe => "RecipeName",
        Biome => biome => "Biome",
        GameEventName => game_event_name => "GameEventName",
        // The game's `fluid_name` (V5123): a scheduled fluid tick's fluid, renamed when 26.4 merged the flowing fluids.
        FluidName => fluid_name => "FluidName",
        MultiNoiseBiomeSourceParameterList => multi_noise_biome_source_parameter_list => "MultiNoiseBiomeSourceParameterList",
    }
}

/// Registry mutation is confined to registration, before the process-wide instance is published.
pub type RegistryBuilder = Registry;

/// The breakpoint list (MCVersionRegistry.java:330-355). Partitions the chain
/// into atomically-applied segments.
fn register_breakpoints(reg: &mut Registry) {
    let after = |v: i32, step: i32| encode_versions(v, step) + 1;
    let at = |v: i32, step: i32| encode_versions(v, step);
    reg.breakpoints.extend([
        at(1451, 0), // V17W47A — the Flattening
        after(1451, MAX_STEP),
        after(2730, MAX_STEP), // 1.17.1
        after(2975, MAX_STEP), // 1.18.2
        after(3337, MAX_STEP), // 1.19.4
        at(3818, 5),           // V24W07A+1 step 5 — the 1.20.5 component split
        after(3818, MAX_STEP),
        after(3839, MAX_STEP), // 1.20.6
        after(4290, 0),        // V4290 text-component sub-reads
        after(4671, MAX_STEP), // 1.21.11
    ]);
}

/// Build and finalize the full registry.
pub fn build() -> Registry {
    let mut reg = Registry::empty();
    register_breakpoints(&mut reg);
    versions::register_all(&mut reg);
    super::full_players::register(&mut reg);
    super::full_chunks_legacy::register(&mut reg);
    super::full_chunks_modern::register(&mut reg);
    super::full_level::register(&mut reg);
    super::full_saved::register(&mut reg);
    super::full_structure_features::register(&mut reg);
    super::full_worldgen::register(&mut reg);
    super::full_misc::register(&mut reg);
    super::full_content::register(&mut reg);

    reg.finalize();
    reg
}

/// The process-wide registry, built once on first use.
pub fn registry() -> &'static Registry {
    static REGISTRY: LazyLock<Registry> = LazyLock::new(build);
    &REGISTRY
}

// --- public top-level conversion entry points -------------------------------

macro_rules! define_convert {
    ($name:ident, $field:ident, $doc:literal) => {
        #[doc = $doc]
        pub fn $name(data: &mut NbtMap, from_data_version: i32, to_data_version: i32) {
            convert_with(|reg| &reg.$field, data, from_data_version, to_data_version)
        }
    };
}

fn convert_with(
    pick: impl Fn(&'static Registry) -> &'static DataType,
    data: &mut NbtMap,
    from_dv: i32,
    to_dv: i32,
) {
    let reg = registry();
    let ty = pick(reg);
    let (from, to) = encode_endpoints(from_dv, to_dv);
    walk_with_breakpoints(&reg.breakpoints, from, to, |seg_from, seg_to| {
        ty.convert(reg, data, seg_from, seg_to);
    });
}

define_convert!(
    convert_block_state,
    block_state,
    "Convert one palette BLOCK_STATE map."
);
define_convert!(
    convert_block_entity,
    tile_entity,
    "Convert one block-entity (TILE_ENTITY) map."
);
define_convert!(
    convert_item_stack,
    item_stack,
    "Convert one ITEM_STACK map."
);
define_convert!(convert_entity, entity, "Convert one ENTITY map.");
define_convert!(
    convert_structure,
    structure,
    "Convert a whole STRUCTURE root (entities/blocks/palette)."
);

// --- reverse (new -> old) entry points --------------------------------------

/// Reverse-convert `data` of `ty` from the newer `from_dv` down to the older
/// `to_dv`, returning the accumulated [`LossReport`]. Runs the *same* walker
/// topology in reverse: walker descent first, inverse converters in descending
/// version order, breakpoint segments traversed high -> low and applied
/// atomically. The thread-local direction (set by [`loss::run_reverse`]) makes
/// every nested `convert` call take the reverse path.
pub(crate) fn convert_reverse_under_session(
    ty: &'static DataType,
    data: &mut NbtMap,
    from_dv: i32,
    to_dv: i32,
) {
    let reg = registry();
    let (from, to) = encode_endpoints(from_dv, to_dv);
    walk_with_breakpoints_reverse(&reg.breakpoints, from, to, |seg_from, seg_to| {
        ty.convert(reg, data, seg_from, seg_to);
    });
}

macro_rules! define_convert_reverse {
    ($name:ident, $field:ident, $doc:literal) => {
        #[doc = $doc]
        pub fn $name(
            data: &mut NbtMap,
            from_data_version: i32,
            to_data_version: i32,
        ) -> LossReport {
            let reg = registry();
            let (_, report) = loss::run_reverse(|| {
                convert_reverse_under_session(&reg.$field, data, from_data_version, to_data_version)
            });
            report
        }
    };
}

define_convert_reverse!(
    convert_block_state_reverse,
    block_state,
    "Reverse-convert one palette BLOCK_STATE map (new -> old)."
);
define_convert_reverse!(
    convert_block_entity_reverse,
    tile_entity,
    "Reverse-convert one block-entity (TILE_ENTITY) map (new -> old)."
);
define_convert_reverse!(
    convert_item_stack_reverse,
    item_stack,
    "Reverse-convert one ITEM_STACK map (new -> old)."
);
define_convert_reverse!(
    convert_entity_reverse,
    entity,
    "Reverse-convert one ENTITY map (new -> old)."
);
define_convert_reverse!(
    convert_structure_reverse,
    structure,
    "Reverse-convert a whole STRUCTURE root (new -> old)."
);

/// A saved scheduler/biome identity uses the same leaf converters as the content walkers.
pub fn convert_world_identity(
    value: &mut crate::nbt::NbtValue,
    from_dv: i32,
    to_dv: i32,
    biome: bool,
) -> LossReport {
    let reg = registry();
    let ty = if biome { &reg.biome } else { &reg.block_name };
    let (from, to) = encode_endpoints(from_dv, to_dv);
    if from_dv > to_dv {
        let (_, report) = loss::run_reverse(|| {
            walk_with_breakpoints_reverse(&reg.breakpoints, from, to, |a, b| {
                ty.convert(value, a, b)
            })
        });
        report
    } else {
        walk_with_breakpoints(&reg.breakpoints, from, to, |a, b| ty.convert(value, a, b));
        LossReport::default()
    }
}

/// A saved fluid tick's fluid, through the FLUID_NAME leaf converters (the V5123 flowing-fluid merge). A downgrade
/// keeps the merged id: which of the older still/flowing fluids it was is the ticked block's, so the chunk walk and
/// the world writer resolve it from the block at the tick.
pub fn convert_fluid_identity(value: &mut crate::nbt::NbtValue, from_dv: i32, to_dv: i32) -> LossReport {
    let reg = registry();
    let (from, to) = encode_endpoints(from_dv, to_dv);
    if from_dv > to_dv {
        let (_, report) = loss::run_reverse(|| {
            walk_with_breakpoints_reverse(&reg.breakpoints, from, to, |a, b| reg.fluid_name.convert(value, a, b))
        });
        report
    } else {
        walk_with_breakpoints(&reg.breakpoints, from, to, |a, b| reg.fluid_name.convert(value, a, b));
        LossReport::default()
    }
}

/// Convert one complete typed value, including scalar/list text and particle data. This is the
/// checked import/export boundary; callers discard their owned input if the source is invalid.
pub fn convert_value(
    kind: ConversionType,
    data: &mut crate::nbt::NbtValue,
    from_dv: i32,
    to_dv: i32,
) -> Result<LossReport, loss::ConversionError> {
    if !(super::version::V99..=super::DATACONVERTER_FORWARD_MAX).contains(&to_dv)
        || from_dv > super::DATACONVERTER_FORWARD_MAX
    {
        return Err(loss::ConversionError::Invalid {
            path: String::new(),
            detail: format!("Unsupported data-version conversion: {from_dv} to {to_dv}"),
        });
    }
    loss::run_checked(|| {
        let reg = registry();
        let (from, to) = encode_endpoints(from_dv, to_dv);
        if from_dv > to_dv {
            let (_, report) = loss::run_reverse(|| {
                walk_with_breakpoints_reverse(&reg.breakpoints, from, to, |a, b| {
                    kind.apply(reg, data, a, b)
                });
            });
            report
        } else {
            walk_with_breakpoints(&reg.breakpoints, from, to, |a, b| {
                kind.apply(reg, data, a, b)
            });
            LossReport::default()
        }
    })
}

/// Compound convenience form; moves the root through the dynamic engine without cloning its heap.
pub fn convert_data(
    kind: ConversionType,
    data: &mut NbtMap,
    from: i32,
    to: i32,
) -> Result<LossReport, loss::ConversionError> {
    let mut value = crate::nbt::NbtValue::Compound(std::mem::take(data));
    let result = convert_value(kind, &mut value, from, to);
    if let crate::nbt::NbtValue::Compound(map) = value {
        *data = map;
    } else {
        return Err(loss::ConversionError::Invalid {
            path: String::new(),
            detail: format!("{} conversion did not produce a compound", kind.name()),
        });
    }
    result
}

define_convert!(convert_level, level, "Convert Level data.");
define_convert_reverse!(convert_level_reverse, level, "Downgrade Level data.");

define_convert!(
    convert_lightweight_level,
    lightweight_level,
    "Convert LightweightLevel data."
);
define_convert_reverse!(
    convert_lightweight_level_reverse,
    lightweight_level,
    "Downgrade LightweightLevel data."
);

define_convert!(convert_player, player, "Convert Player data.");
define_convert_reverse!(convert_player_reverse, player, "Downgrade Player data.");

define_convert!(convert_chunk, chunk, "Convert Chunk data.");
define_convert_reverse!(convert_chunk_reverse, chunk, "Downgrade Chunk data.");

define_convert!(convert_hotbar, hotbar, "Convert CreativeHotbar data.");
define_convert_reverse!(
    convert_hotbar_reverse,
    hotbar,
    "Downgrade CreativeHotbar data."
);

define_convert!(convert_options, options, "Convert Options data.");
define_convert_reverse!(convert_options_reverse, options, "Downgrade Options data.");

define_convert!(convert_stats, stats, "Convert Stats data.");
define_convert_reverse!(convert_stats_reverse, stats, "Downgrade Stats data.");

define_convert!(
    convert_advancements,
    advancements,
    "Convert Advancements data."
);
define_convert_reverse!(
    convert_advancements_reverse,
    advancements,
    "Downgrade Advancements data."
);

define_convert!(convert_poi_chunk, poi_chunk, "Convert PoiChunk data.");
define_convert_reverse!(
    convert_poi_chunk_reverse,
    poi_chunk,
    "Downgrade PoiChunk data."
);

define_convert!(
    convert_entity_chunk,
    entity_chunk,
    "Convert EntityChunk data."
);
define_convert_reverse!(
    convert_entity_chunk_reverse,
    entity_chunk,
    "Downgrade EntityChunk data."
);

define_convert!(
    convert_data_components,
    data_components,
    "Convert DataComponents data."
);
define_convert_reverse!(
    convert_data_components_reverse,
    data_components,
    "Downgrade DataComponents data."
);

define_convert!(
    convert_villager_trade,
    villager_trade,
    "Convert VillagerTrade data."
);
define_convert_reverse!(
    convert_villager_trade_reverse,
    villager_trade,
    "Downgrade VillagerTrade data."
);

define_convert!(convert_particle, particle, "Convert Particle data.");
define_convert_reverse!(
    convert_particle_reverse,
    particle,
    "Downgrade Particle data."
);

define_convert!(
    convert_untagged_spawner,
    untagged_spawner,
    "Convert Spawner data."
);
define_convert_reverse!(
    convert_untagged_spawner_reverse,
    untagged_spawner,
    "Downgrade Spawner data."
);

define_convert!(
    convert_structure_feature,
    structure_feature,
    "Convert StructureFeature data."
);
define_convert_reverse!(
    convert_structure_feature_reverse,
    structure_feature,
    "Downgrade StructureFeature data."
);

define_convert!(convert_objective, objective, "Convert Objective data.");
define_convert_reverse!(
    convert_objective_reverse,
    objective,
    "Downgrade Objective data."
);

define_convert!(convert_team, team, "Convert Team data.");
define_convert_reverse!(convert_team_reverse, team, "Downgrade Team data.");

define_convert!(
    convert_world_gen_settings,
    world_gen_settings,
    "Convert WorldGenSettings data."
);
define_convert_reverse!(
    convert_world_gen_settings_reverse,
    world_gen_settings,
    "Downgrade WorldGenSettings data."
);

define_convert!(
    convert_text_component,
    text_component,
    "Convert TextComponent data."
);
define_convert_reverse!(
    convert_text_component_reverse,
    text_component,
    "Downgrade TextComponent data."
);

define_convert!(
    convert_entity_equipment,
    entity_equipment,
    "Convert EntityEquipment data."
);
define_convert_reverse!(
    convert_entity_equipment_reverse,
    entity_equipment,
    "Downgrade EntityEquipment data."
);

define_convert!(
    convert_saved_data_random_sequences,
    saved_data_random_sequences,
    "Convert SavedData/RandomSequences data."
);
define_convert_reverse!(
    convert_saved_data_random_sequences_reverse,
    saved_data_random_sequences,
    "Downgrade SavedData/RandomSequences data."
);

define_convert!(
    convert_saved_data_scoreboard,
    saved_data_scoreboard,
    "Convert SavedData/Scoreboard data."
);
define_convert_reverse!(
    convert_saved_data_scoreboard_reverse,
    saved_data_scoreboard,
    "Downgrade SavedData/Scoreboard data."
);

define_convert!(
    convert_saved_data_structure_feature_indices,
    saved_data_structure_feature_indices,
    "Convert SavedData/StructureFeatureIndices data."
);
define_convert_reverse!(
    convert_saved_data_structure_feature_indices_reverse,
    saved_data_structure_feature_indices,
    "Downgrade SavedData/StructureFeatureIndices data."
);

define_convert!(
    convert_saved_data_map_data,
    saved_data_map_data,
    "Convert SavedData/MapData data."
);
define_convert_reverse!(
    convert_saved_data_map_data_reverse,
    saved_data_map_data,
    "Downgrade SavedData/MapData data."
);

define_convert!(
    convert_saved_data_raids,
    saved_data_raids,
    "Convert SavedData/Raids data."
);
define_convert_reverse!(
    convert_saved_data_raids_reverse,
    saved_data_raids,
    "Downgrade SavedData/Raids data."
);

define_convert!(
    convert_saved_data_command_storage,
    saved_data_command_storage,
    "Convert SavedData/CommandStorage data."
);
define_convert_reverse!(
    convert_saved_data_command_storage_reverse,
    saved_data_command_storage,
    "Downgrade SavedData/CommandStorage data."
);

define_convert!(
    convert_saved_data_map_index,
    saved_data_map_index,
    "Convert SavedData/IdCounts data."
);
define_convert_reverse!(
    convert_saved_data_map_index_reverse,
    saved_data_map_index,
    "Downgrade SavedData/IdCounts data."
);

define_convert!(
    convert_saved_data_tickets,
    saved_data_tickets,
    "Convert SavedData/Tickets data."
);
define_convert_reverse!(
    convert_saved_data_tickets_reverse,
    saved_data_tickets,
    "Downgrade SavedData/Tickets data."
);

define_convert!(
    convert_saved_data_world_border,
    saved_data_world_border,
    "Convert SavedData/WorldBorder data."
);
define_convert_reverse!(
    convert_saved_data_world_border_reverse,
    saved_data_world_border,
    "Downgrade SavedData/WorldBorder data."
);

define_convert!(
    convert_debug_profile,
    debug_profile,
    "Convert a DebugProfile (client debug-overlay profile) document."
);
define_convert_reverse!(
    convert_debug_profile_reverse,
    debug_profile,
    "Downgrade a DebugProfile document."
);

define_convert!(
    convert_dataconverter_custom_type_command,
    dataconverter_custom_type_command,
    "Convert DC_Custom/Command data."
);
define_convert_reverse!(
    convert_dataconverter_custom_type_command_reverse,
    dataconverter_custom_type_command,
    "Downgrade DC_Custom/Command data."
);
