//! The classic MCEdit / pre-1.13 WorldEdit `.schematic`: `Width`/`Height`/`Length` shorts, `Blocks` (low 8 bits of
//! each cell's numeric id) with an optional nibble-packed `AddBlocks` (the high 4), `Data` (the 4-bit metadata),
//! `Entities` and `TileEntities` with absolute `x`/`y`/`z`. Cell order is x fastest, then z, then y. Import only.
//!
//! THE GAME'S FLATTENING, not a hand table: the cells and their tile entities go through the game's own 1.13 chunk
//! upgrade (`ConverterFlattenChunk`, `dataconverter::flatten_numeric_column`), so a skull, a note block, a colored
//! bed or banner, a potted plant and a door's halves take the state the tile and neighbor context give them; the
//! content is then converted forward like any other old file — blocks from the flattening (1450), block entities
//! and entities from 1.12.2 (1343), so item ids and the later renames are fixed too. A record still in its
//! pre-1.11 shape is first brought to 1.12.2 through the converters' own identity tables ([`LEGACY_RECORDS_DATA_VERSION`]).
//!
//! THE DEFERRED NEIGHBOR REPAIR: the flattening leaves the cells whose shape depends on their neighbors (a fence, a
//! wire, a stair, a chest pair) at their table defaults and records them as the chunk's `UpgradeData`; the game
//! re-shapes them once when the chunk loads. Each column's record comes back as a [`ChunkUpgrade`] (its bands
//! merged: one column, one upgrade), which the origin carries to that load.

use super::{block_entity_from_nbt, entity_from_nbt, FormatResult};
use crate::dataconverter;
use crate::model::{Cells, ChunkUpgrade, Metadata, PaletteBuilder, Schematic};
use crate::nbt::{NbtMap, NbtValue};

/// The data version a classic schematic's block entities and entities are read as (1.12.2).
pub const RECORDS_DATA_VERSION: i32 = 1343;
/// The data version the flattened block states are at (the Flattening's block-state step).
pub const BLOCKS_DATA_VERSION: i32 = 1450;

pub fn detect(root: &NbtMap) -> bool {
    matches!(root.get("Blocks"), Some(NbtValue::ByteArray(_)))
        && matches!(root.get("Materials"), Some(NbtValue::String(_)))
        && !matches!(root.get("Version"), Some(NbtValue::Int(_)))
        && !matches!(root.get("DataVersion"), Some(NbtValue::Int(_)))
}

/// The data version a record still in its pre-1.11 shape is read as: the game's default for unversioned data.
/// A classic schematic names no version, and its records are either 1.11–1.12's (namespaced ids) or older
/// (`Trap`, `Pig`, `EntityHorse`); an older record's identity migrations — V703's horse split, V704's block-entity
/// and V705's entity renames — run once through the converters' own tables before it joins the 1.12.2 records.
pub const LEGACY_RECORDS_DATA_VERSION: i32 = 99;

/// Whether a record is still in its pre-1.11 shape: its id carries no namespace (V704/V705 namespaced every id).
fn legacy_shaped(record: &NbtMap) -> bool {
    record.get("id").and_then(NbtValue::as_string).is_some_and(|id| !id.contains(':'))
}

/// A tile-entity record in the 1.12.2 shape.
fn tile_record(mut record: NbtMap) -> NbtMap {
    if legacy_shaped(&record) {
        dataconverter::convert_block_entity(&mut record, LEGACY_RECORDS_DATA_VERSION, RECORDS_DATA_VERSION);
    }
    record
}

/// An entity record in the 1.12.2 shape.
fn entity_record(record: &NbtMap) -> NbtMap {
    let mut record = record.clone();
    if legacy_shaped(&record) {
        dataconverter::convert_entity(&mut record, LEGACY_RECORDS_DATA_VERSION, RECORDS_DATA_VERSION);
    }
    record
}

pub fn read(root: &NbtMap) -> FormatResult<Schematic> {
    let dim = |key: &str| match root.get(key) {
        Some(NbtValue::Short(v)) if *v > 0 => Ok(*v as usize),
        _ => Err(format!("Classic schematic has no valid {key}")),
    };
    let (w, h, l) = (dim("Width")?, dim("Height")?, dim("Length")?);
    let bytes = |key: &str| match root.get(key) {
        Some(NbtValue::ByteArray(v)) => Some(v),
        _ => None,
    };
    let blocks = bytes("Blocks").ok_or("Classic schematic 'Blocks' is not a byte array")?;
    let meta = bytes("Data").ok_or("Classic schematic 'Data' is not a byte array")?;
    let add = bytes("AddBlocks");
    let volume = w * h * l;
    if blocks.len() != volume || meta.len() != volume {
        return Err("Blocks/Data length does not match Width*Height*Length".into());
    }
    // The game's chunk flattening runs per chunk column with the tiles beside the numbers (skull type and
    // rotation, note pitch, bed and banner colors, potted plants, both door halves), so the cells are cut into
    // 16×256×16 columns at the schematic's own origin and flattened by the shared owner.
    let mut tiles: Vec<NbtMap> = Vec::new();
    if let Some(NbtValue::List(list)) = root.get("TileEntities") {
        for tag in list.iter() {
            if let NbtValue::Compound(c) = tag {
                tiles.push(tile_record(c.clone()));
            }
        }
    }
    let mut palette = PaletteBuilder::default();
    let mut cells = Cells::default();
    let mut flattened_tiles = Vec::with_capacity(tiles.len());
    // One upgrade per chunk column, in the order the columns are first flattened.
    let mut upgrades: Vec<ChunkUpgrade> = Vec::new();
    let mut upgrade_of: crate::hash::FxHashMap<[usize; 2], usize> = Default::default();
    let numeric = |x: usize, y: usize, z: usize| -> (u8, u8, u8) {
        let index = x + z * w + y * w * l;
        let high = add.and_then(|a| a.get(index / 2)).map_or(0u8, |&b| {
            let b = b as u8;
            if index % 2 == 0 { b & 0x0F } else { b >> 4 }
        });
        (blocks[index] as u8, meta[index] as u8 & 0x0F, high)
    };
    let tile_at = |tile: &NbtMap| -> Option<[i32; 3]> {
        Some([super::int_at(tile, "x")?, super::int_at(tile, "y")?, super::int_at(tile, "z")?])
    };
    let mut column_tiles: crate::hash::FxHashMap<[usize; 3], Vec<NbtMap>> = Default::default();
    for tile in tiles {
        let column = tile_at(&tile).and_then(|[x, y, z]| {
            let inside = (0..w as i32).contains(&x) && (0..h as i32).contains(&y) && (0..l as i32).contains(&z);
            inside.then(|| [x as usize / 16, y as usize / 256, z as usize / 16])
        });
        match column {
            Some(column) => column_tiles.entry(column).or_default().push(tile),
            // Outside the cells nothing is flattened; the record passes through.
            None => flattened_tiles.push(tile),
        }
    }
    for band in 0..h.div_ceil(256) {
        for cz in 0..l.div_ceil(16) {
            for cx in 0..w.div_ceil(16) {
                let mut sections = Vec::new();
                for sy in 0..16 {
                    let y0 = band * 256 + sy * 16;
                    if y0 >= h {
                        break;
                    }
                    let mut ids = vec![0i8; 4096];
                    let mut data = vec![0i8; 2048];
                    let mut high = vec![0i8; 2048];
                    let mut any = false;
                    for ly in 0..16.min(h - y0) {
                        for lz in 0..16.min(l - cz * 16) {
                            for lx in 0..16.min(w - cx * 16) {
                                let (id, value, add) = numeric(cx * 16 + lx, y0 + ly, cz * 16 + lz);
                                if id == 0 && add == 0 {
                                    continue;
                                }
                                any = true;
                                let cell = (ly << 8) | (lz << 4) | lx;
                                ids[cell] = id as i8;
                                let shift = (cell & 1) * 4;
                                data[cell >> 1] |= (value << shift) as i8;
                                high[cell >> 1] |= (add << shift) as i8;
                            }
                        }
                    }
                    if any {
                        let mut section = NbtMap::with_capacity(4);
                        section.insert("Y".into(), NbtValue::Byte(sy as i8));
                        section.insert("Blocks".into(), NbtValue::ByteArray(ids));
                        section.insert("Data".into(), NbtValue::ByteArray(data));
                        section.insert("Add".into(), NbtValue::ByteArray(high));
                        sections.push(section);
                    }
                }
                let mut local_tiles = column_tiles.remove(&[cx, band, cz]).unwrap_or_default();
                if sections.is_empty() {
                    flattened_tiles.append(&mut local_tiles);
                    continue;
                }
                // Each column is its own chunk at (cx, cz); its band's tiles move down into 0..256.
                for tile in &mut local_tiles {
                    let y = super::int_at(tile, "y").unwrap_or(0);
                    tile.insert("y".into(), NbtValue::Int(y - (band * 256) as i32));
                }
                let column = dataconverter::flatten_numeric_column(sections, local_tiles, cx as i32, cz as i32);
                let slot = *upgrade_of.entry([cx, cz]).or_insert_with(|| {
                    upgrades.push(ChunkUpgrade { corner: [(cx * 16) as i32, (cz * 16) as i32], sides: 0, cells: Vec::new() });
                    upgrades.len() - 1
                });
                let upgrade = &mut upgrades[slot];
                upgrade.sides |= column.sides;
                for section in &column.sections {
                    let y0 = (band * 256) as i32 + section.y * 16;
                    upgrade.cells.extend(section.updates.iter().map(|&index| [(cx * 16) as i32 + (index & 15), y0 + ((index >> 8) & 15), (cz * 16) as i32 + ((index >> 4) & 15)]));
                }
                for section in column.sections {
                    let slots: Vec<Option<u32>> = section
                        .palette
                        .iter()
                        .map(|state| super::block_state_from_nbt(state, BLOCKS_DATA_VERSION).filter(|state| !state.is_air()).map(|state| palette.intern(state)))
                        .collect();
                    for (cell, &entry) in section.indices.iter().enumerate() {
                        let Some(slot) = slots.get(entry as usize).copied().flatten() else { continue };
                        let (lx, lz, ly) = (cell & 15, (cell >> 4) & 15, cell >> 8);
                        let y = band * 256 + section.y as usize * 16 + ly;
                        cells.push((cx * 16 + lx) as i32, y as i32, (cz * 16 + lz) as i32, slot);
                    }
                }
                for mut tile in column.tiles {
                    let y = super::int_at(&tile, "y").unwrap_or(0);
                    tile.insert("y".into(), NbtValue::Int(y + (band * 256) as i32));
                    flattened_tiles.push(tile);
                }
            }
        }
    }
    let mut block_entities = Vec::new();
    for c in flattened_tiles {
        let positioned = ["x", "y", "z"].iter().all(|key| super::int_at(&c, key).is_some());
        if super::string_at(&c, "id").is_none() || !positioned {
            continue;
        }
        block_entities.push(block_entity_from_nbt(c));
    }
    let mut entities = Vec::new();
    if let Some(NbtValue::List(list)) = root.get("Entities") {
        entities.extend(list.iter().filter_map(|t| t.as_compound().and_then(|record| entity_from_nbt(&entity_record(record)))));
    }
    let name = super::string_at(root, "Name");
    Ok(Schematic {
        meta: Metadata { name, data_version: Some(RECORDS_DATA_VERSION), ..Metadata::default() },
        block_data_version: Some(BLOCKS_DATA_VERSION),
        palette: palette.states,
        cells,
        block_entities,
        entities,
        upgrades,
    })
}
