//! Java world-file data. Container indexing stays outside WASM; chunk interpretation has one owner here.
pub mod chunk;
pub mod compression;
pub mod constants;
pub mod metadata;
mod map_color;
pub mod rules;
pub mod selection;
pub mod write;

use crate::dataconverter::types::MapExt;

/// The default `EntityStorage`, region storage and player data pass to `NbtUtils.getDataVersion` for a root that
/// names no version (`SimpleRegionStorage.upgradeChunkTag`'s `-1`): the converters then start at their first
/// schema.
pub const UNVERSIONED_DATA_VERSION: i32 = -1;

/// THE source-version admission of a saved world root (terrain, separate entity container, player, level): the
/// root's `DataVersion` as `NbtUtils.getDataVersion(tag, default)` reads it (any numeric tag), else `default`;
/// refused when newer than the audited converters; a version below their first schema enters at it, as the
/// converters clamp. Each storage passes its own game default; no root's version is inferred from another's.
pub fn source_version(root: &crate::nbt::NbtMap, default: i32, what: &str) -> Result<i32, String> {
    let version = root.get_int("DataVersion").unwrap_or(default);
    if version > crate::dataconverter::DATACONVERTER_FORWARD_MAX {
        return Err(format!("{what} is newer than this application's audited converters"));
    }
    Ok(version.max(crate::dataconverter::version::V99))
}
