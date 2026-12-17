//! Encoded version arithmetic, ported from
//! `DataConverterJava/.../converters/DataConverter.java:39-53`.
//!
//! A "version" in the engine is a single 64-bit value packing the integer data
//! version in the high 32 bits and a sub-step in the low 32 bits, so that
//! `encode(v, step) < encode(v, step+1) < encode(v+1, 0)` — a total order over
//! (version, step). The walk in [`crate::dataconverter::engine`] iterates this
//! order ascending (forward) or descending (reverse).

/// An encoded (version, step) pair. High 32 bits = data version, low 32 = step.
pub type EncodedVersion = u64;

/// `encodeVersions(version, step)` — DataConverter.java:39-41.
#[inline]
pub const fn encode_versions(version: i32, step: i32) -> EncodedVersion {
    ((version as i64 as u64) << 32) | ((step as u32) as u64)
}

/// Decode the data version (high 32 bits) — DataConverter.java:43-45.
#[inline]
pub const fn get_version(encoded: EncodedVersion) -> i32 {
    (encoded >> 32) as i32
}

/// Decode the sub-step (low 32 bits) — DataConverter.java:47-49.
#[inline]
pub const fn get_step(encoded: EncodedVersion) -> i32 {
    encoded as u32 as i32
}

/// Human-readable `version.step` — DataConverter.java:51-53.
pub fn encoded_to_string(encoded: EncodedVersion) -> String {
    format!("{}.{}", get_version(encoded), get_step(encoded))
}

/// The step value used for the endpoints of a top-level conversion request:
/// `Integer.MAX_VALUE`, so the source endpoint sits past every sub-step of its
/// version and the target endpoint includes every sub-step of the target
/// (MCDataConverter.java:43-49).
pub const MAX_STEP: i32 = i32::MAX;

/// `V99.VERSION` — the legacy/pre-converter sentinel. Data with no `DataVersion`
/// tag (1.7.10 and earlier) is clamped up to this before conversion
/// (MCDataConverter.java:46).
pub const V99: i32 = 99;

/// Inline world clocks precede the physical metadata-file split.
pub const WORLD_CLOCK_VERSION: i32 = 4766;
/// Weather/generation preparation and the structure-generation flag rename.
pub const SAVED_DATA_PREPARATION_VERSION: i32 = 4771;

/// Legacy world weather fields and their prepared/split-file representation.
pub(crate) const WEATHER_FIELDS: &[(&str, &str, bool)] = &[
    ("clearWeatherTime", "clear_weather_time", false),
    ("rainTime", "rain_time", false),
    ("thunderTime", "thunder_time", false),
    ("raining", "raining", true),
    ("thundering", "thundering", true),
];

/// Chunk biome arrays changed from 256 columns to 1024 quart-volume samples.
pub const CHUNK_VOLUME_BIOMES_VERSION: i32 = 2202;
/// Packed chunk palettes and heightmaps stopped spanning long boundaries.
pub const CHUNK_PADDED_STORAGE_VERSION: i32 = 2527;
/// Fluid tick storage was renamed before chunks dropped their Level wrapper.
pub const CHUNK_FLUID_TICKS_VERSION: i32 = 2841;
/// 26.4 (`MoveNoiseBiomesFix`, V5116): a chunk's `Status`/`below_zero_retrogen` are `status`/`retrogen`, and a
/// section's 4×4×4 `biomes` became `noise_biomes` beside the per-block `biomes`.
pub const CHUNK_NOISE_BIOMES_VERSION: i32 = 5116;
/// 26.4 (V5123): a fluid tick names a FLUID_NAME, and the flowing fluids merged into their still fluids.
pub const FLUID_NAME_VERSION: i32 = 5123;
/// 26.4.1 (`ClearLevelChunkHeightmapsFix`, V5138): a chunk saved before it may hold wrong final heightmaps (26.4's
/// `LevelChunk` kept an empty one wherever its proto chunk had none), so the fix drops them and the game primes them
/// again on load. From here a chunk's final heightmaps are the game's.
pub const CLEARED_HEIGHTMAPS_VERSION: i32 = 5138;
