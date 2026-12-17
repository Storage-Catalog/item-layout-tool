//! Schematic IO for the simulator: our NBT, the schematic container formats (`.litematic`, Sponge `.schem` v2/v3,
//! classic MCEdit `.schematic`, the vanilla structure `.nbt`) and the data-version converter, compiled into the sim's own
//! WASM module (`sim-wasm/src/schematic_ops.rs`).
//!
//! The format readers and writers use our shared NBT codec (`nbt`) and a columnar schematic (`model`):
//! no per-cell object, no dense region grid held past the reader, no wasm-bindgen object API.
//! The data-version converter is Crea's own addition, retained from the former schematic module.
//!
//! The two directions:
//! - [`import`]: file bytes → [`image::SchematicImage`] (the world's paletted sections, canonical data version);
//! - [`export`]: an editor schematic ([`input`] bytes) → file bytes for a format and data version.

pub mod admission;
pub mod codec;
pub mod compress;
pub mod convert;
pub mod dataconverter;
pub mod formats;
pub mod game_facts;
pub mod hash;
pub mod image;
pub mod input;
pub mod json;
pub mod model;
pub mod nbt;
pub mod world;

pub use dataconverter::{CANONICAL_DATA_VERSION, LossReport};
pub use formats::{Format, FormatError};
pub use image::SchematicImage;

/// Read a schematic file and bring it to the canonical data version.
pub fn import(bytes: &[u8]) -> Result<SchematicImage, FormatError> {
    let (_, mut schematic) = formats::read(bytes)?;
    let losses = convert::convert_to(&mut schematic, CANONICAL_DATA_VERSION)?;
    Ok(SchematicImage::from_schematic(
        schematic,
        CANONICAL_DATA_VERSION,
        losses,
    ))
}

/// An export target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Litematic,
    /// Sponge v3 (`.schem` / `.schematic`).
    Sponge,
    /// The vanilla structure `.nbt` a structure block loads.
    Structure,
}

/// Write `schematic` (at the canonical data version) as `format`, converted first to `target_data_version` unless
/// that is 0 ("as is"). Returns the bytes and the conversion's losses. `now_ms` stamps a litematic's creation time.
pub fn export(
    mut schematic: model::Schematic,
    format: ExportFormat,
    target_data_version: i32,
    now_ms: i64,
) -> Result<(Vec<u8>, LossReport), FormatError> {
    let losses = if target_data_version > 0 {
        convert::convert_to(&mut schematic, target_data_version)?
    } else {
        LossReport::default()
    };
    let bytes = match format {
        ExportFormat::Litematic => formats::litematic::write(&schematic, now_ms)?,
        ExportFormat::Sponge => {
            formats::sponge::write(&schematic, formats::sponge::SpongeVersion::V3)?
        }
        ExportFormat::Structure => formats::structure::write(&schematic)?,
    };
    Ok((bytes, losses))
}
