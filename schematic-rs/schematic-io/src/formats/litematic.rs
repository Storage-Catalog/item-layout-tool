//! Litematica's `.litematic`: gzip'd NBT `{Version, SubVersion?, MinecraftDataVersion, Metadata, Regions}`; each
//! region an origin `Position` plus a SIGNED `Size`, a `BlockStatePalette` and the cells bit-packed in a long array
//! (`BlockStates`, a continuous little-endian bit stream: an entry may span two longs), x fastest, then z, then y.
//!
//! Positions (Litematica's `PositionUtils.getMinCorner`): cells and TILE ENTITIES are relative to the region's MIN
//! corner, which is not `Position` when a `Size` component is negative; ENTITIES are relative to `Position` itself
//! (Litematica saves `entityPos - box.getPos1()`).

use super::{block_entity_from_nbt, entity_from_nbt, entity_to_nbt, int_at, int_xyz, long_at, string_at, xyz_compound, BlockEntityEnvelope, BlockStateSchema, FormatError, FormatResult};
use crate::model::{BlockState, Cells, Metadata, PaletteBuilder, Schematic};
use crate::nbt::{binary, NbtList, NbtMap, NbtValue};

/// The data version a litematic with none is written for (26.1.2).
pub const DEFAULT_DATA_VERSION: i32 = 4790;

/// Litematica's palette entry (malilib `DataTypeUtils`, the mod's own record, not the game's versioned codec):
/// written `{Name, Properties}` at every data version, and read with `id`/`properties` taking precedence where
/// present, so a palette in either spelling loads. Litematica for 26.3 (data version 5023) still writes `Name`.
pub const PALETTE_SCHEMA: BlockStateSchema = BlockStateSchema { name_key: "Name", properties_key: "Properties" };

/// A palette entry's state as Litematica reads it ([`PALETTE_SCHEMA`]); `None` without a string name.
pub fn palette_state(compound: &NbtMap) -> Option<BlockState> {
    let name_key = if compound.contains_key("id") { "id" } else { PALETTE_SCHEMA.name_key };
    let properties_key = if compound.contains_key("properties") { "properties" } else { PALETTE_SCHEMA.properties_key };
    BlockStateSchema { name_key, properties_key }.read(compound)
}

pub fn detect(root: &NbtMap) -> bool {
    int_at(root, "Version").is_some() && matches!(root.get("Metadata"), Some(NbtValue::Compound(_))) && matches!(root.get("Regions"), Some(NbtValue::Compound(_)))
}

/// The box of a region from its origin and signed size (`BoundingBox::from_position_and_size`): the far corner
/// is `position + size - 1` toward the size's sign. Computed wide and admitted, so a corrupt `Position` or `Size`
/// is refused before any cell is visited ([`crate::admission::SpatialBox`]).
pub fn region_box(position: [i32; 3], size: [i32; 3]) -> FormatResult<crate::admission::SpatialBox> {
    let p = position.map(i64::from);
    let far: [i64; 3] = std::array::from_fn(|a| p[a] + i64::from(size[a]) - i64::from(size[a].signum()));
    Ok(crate::admission::SpatialBox::from_corners("Litematica region", p, far)?)
}

/// Bits per entry for a palette of `len` states: at least 2.
pub fn bits_for(len: usize) -> u32 {
    if len <= 1 { 2 } else { (usize::BITS - (len - 1).leading_zeros()).max(2) }
}

pub fn read(root: &NbtMap) -> FormatResult<Schematic> {
    let metadata = match root.get("Metadata") {
        Some(NbtValue::Compound(m)) => m,
        _ => return Err("missing Metadata".into()),
    };
    let data_version = int_at(root, "MinecraftDataVersion");
    let meta = Metadata {
        name: string_at(metadata, "Name"),
        author: string_at(metadata, "Author"),
        description: string_at(metadata, "Description"),
        created: long_at(metadata, "TimeCreated"),
        modified: long_at(metadata, "TimeModified"),
        data_version,
    };
    let regions = match root.get("Regions") {
        Some(NbtValue::Compound(r)) => r,
        _ => return Err("missing Regions".into()),
    };
    let mut palette = PaletteBuilder::default();
    let air_state = palette.intern(BlockState::new("minecraft:air"));
    let mut cells = Cells::default();
    let mut block_entities = Vec::new();
    let mut entities = Vec::new();
    // The boxes of the regions placed so far: a later region's air erases an earlier region's block only there.
    let mut placed: Vec<crate::admission::SpatialBox> = Vec::new();
    for (_name, region) in regions.iter() {
        let NbtValue::Compound(region) = region else { continue };
        let position = int_xyz(region, "Position")?;
        let size = int_xyz(region, "Size")?;
        let bounds = region_box(position, size)?;
        // The region's palette keeps every slot: an entry without a name is air (`NbtUtils.readBlockState`), so
        // the indices after it, and the bit width from the palette's length, stay the file's.
        let local: Vec<u32> = match region.get("BlockStatePalette") {
            Some(NbtValue::List(list)) => list
                .iter()
                .map(|tag| tag.as_compound().and_then(|c| palette_state(c)).map_or(air_state, |s| palette.intern(s)))
                .collect(),
            _ => return Err("missing BlockStatePalette".into()),
        };
        let air: Vec<bool> = local.iter().map(|&i| palette.states[i as usize].is_air()).collect();
        let packed = match region.get("BlockStates") {
            Some(NbtValue::LongArray(v)) => v,
            _ => return Err("missing BlockStates".into()),
        };
        let overlaps = |p: [i32; 3]| placed.iter().any(|b| (0..3).all(|a| p[a] >= b.min[a] && p[a] - b.min[a] < b.size[a]));
        unpack_cells(packed, local.len(), bounds, |p, entry| {
            let entry = entry as usize;
            // An index past the palette (a damaged file) is no block.
            if entry < local.len() && (!air[entry] || overlaps(p)) {
                cells.push(p[0], p[1], p[2], local[entry]);
            }
        })?;
        placed.push(bounds);
        if let Some(NbtValue::List(list)) = region.get("Entities") {
            for tag in list.iter() {
                // Relative to `Position`: the whole record moves into the file's frame, passengers included.
                if let Some(mut e) = tag.as_compound().and_then(entity_from_nbt) {
                    super::FrameShift(position).entity(&mut e);
                    entities.push(e);
                }
            }
        }
        if let Some(NbtValue::List(list)) = region.get("TileEntities") {
            let bits = bits_for(local.len()) as usize;
            for tag in list.iter() {
                if let NbtValue::Compound(c) = tag {
                    let mut be = block_entity_from_nbt(c.clone());
                    // Litematica files can omit every tile entity's id. Conversion dispatches its
                    // inventory walkers by type, so recover it from THIS region's block before
                    // conversion or frame-dependent field handling. No world-sized lookup table.
                    if BlockEntityEnvelope::Vanilla.id(c).is_none() && (0..3).all(|a| be.pos[a] >= 0 && be.pos[a] < bounds.size[a]) {
                        let [x, y, z] = be.pos.map(|v| v as usize);
                        let [w, _, l] = bounds.size.map(|v| v as usize);
                        let index = (y * l + z) * w + x;
                        if let Some(&state) = local.get(packed_entry(packed, index * bits, bits) as usize) {
                            if let Some(id) = crate::game_facts::block_entity_type_for_block(&palette.states[state as usize].name) {
                                be.id = id;
                            }
                        }
                    }
                    // Relative to the region's min corner; one that cannot lie in the domain is on no block.
                    let Ok(pos) = bounds.cell("Litematica tile entity", be.pos) else { continue };
                    be.pos = pos;
                    super::FrameShift(bounds.min).block_entity_fields(&be.id, &mut be.nbt);
                    block_entities.push(be);
                }
            }
        }
    }
    Ok(Schematic { meta, block_data_version: None, palette: palette.states, cells, block_entities, entities, upgrades: Vec::new() })
}

/// One continuous Litematica palette entry, including entries straddling two longs.
#[inline]
fn packed_entry(packed: &[i64], bit: usize, bits: usize) -> u64 {
    let word = bit >> 6;
    let offset = bit & 63;
    let mut value = (packed[word] as u64) >> offset;
    if offset + bits > 64 {
        value |= (packed[word + 1] as u64) << (64 - offset);
    }
    value & ((1u64 << bits) - 1)
}

/// Walk a region's packed cells, calling `visit(position, entry)` for each in index order (x fastest, then z,
/// then y). The array must hold every cell at the palette's width.
fn unpack_cells(packed: &[i64], palette_len: usize, bounds: crate::admission::SpatialBox, mut visit: impl FnMut([i32; 3], u64)) -> FormatResult<()> {
    let bits = bits_for(palette_len) as usize;
    let volume = bounds.volume();
    if (packed.len() as u128) * 64 < volume * bits as u128 {
        return Err(FormatError(format!("BlockStates holds {} longs, too few for {volume} cells at {bits} bits", packed.len())));
    }
    let [w, h, l] = bounds.size;
    let min = bounds.min;
    let mut bit: usize = 0;
    for dy in 0..h {
        for dz in 0..l {
            for dx in 0..w {
                // Inside the admitted box, so the sums cannot wrap.
                visit([min[0] + dx, min[1] + dy, min[2] + dz], packed_entry(packed, bit, bits));
                bit += bits;
            }
        }
    }
    Ok(())
}

/// Litematica's schematic `Version`/`SubVersion` for a data version: v4 (1.12) < 1631 ≤ v5 < 2860 ≤ v6 < 3837 ≤ v7;
/// `SubVersion` 1 from 1.19.2 (3120) within v6, and in v7.
pub fn schematic_version_for(data_version: i32) -> (i32, Option<i32>) {
    if data_version < 1631 {
        (4, None)
    } else if data_version < 2860 {
        (5, None)
    } else if data_version < 3837 {
        (6, if data_version >= 3120 { Some(1) } else { None })
    } else {
        (7, Some(1))
    }
}

/// Write a `.litematic` (one region, "the content's tight box"). `now_ms` stamps `TimeCreated` when the schematic
/// carries no creation time.
pub fn write(schematic: &Schematic, now_ms: i64) -> FormatResult<Vec<u8>> {
    let data_version = schematic.meta.data_version.unwrap_or(DEFAULT_DATA_VERSION);
    let (version, sub_version) = schematic_version_for(data_version);
    let region = super::ExportRegion::of(schematic, i32::MAX)?;
    // Every record moves into the region's frame as a whole: root position, passengers and semantic fields.
    let frame = super::FrameShift(region.min.map(i32::wrapping_neg));
    let mut root = NbtMap::new();
    root.insert("Version".into(), NbtValue::Int(version));
    if let Some(sub) = sub_version {
        root.insert("SubVersion".into(), NbtValue::Int(sub));
    }
    root.insert("MinecraftDataVersion".into(), NbtValue::Int(data_version));

    let mut metadata = NbtMap::new();
    let meta = &schematic.meta;
    metadata.insert("Name".into(), NbtValue::String(meta.name.clone().unwrap_or_default()));
    metadata.insert("Description".into(), NbtValue::String(meta.description.clone().unwrap_or_default()));
    metadata.insert("Author".into(), NbtValue::String(meta.author.clone().unwrap_or_default()));
    let created = meta.created.unwrap_or(now_ms);
    metadata.insert("TimeCreated".into(), NbtValue::Long(created));
    metadata.insert("TimeModified".into(), NbtValue::Long(meta.modified.unwrap_or(created)));
    metadata.insert("EnclosingSize".into(), xyz_compound(region.size));
    let volume = region.volume();
    let blocks = region.block_count();
    // v4 (1.12) wrote these as Long; v5+ as Int.
    if version <= 4 {
        metadata.insert("TotalVolume".into(), NbtValue::Long(volume as i64));
        metadata.insert("TotalBlocks".into(), NbtValue::Long(blocks as i64));
    } else {
        metadata.insert("TotalVolume".into(), NbtValue::Int(volume as i32));
        metadata.insert("TotalBlocks".into(), NbtValue::Int(blocks as i32));
    }
    metadata.insert("RegionCount".into(), NbtValue::Int(1));
    metadata.insert("Software".into(), NbtValue::String("UniversalSchematic".into()));
    root.insert("Metadata".into(), NbtValue::Compound(metadata));

    let mut r = NbtMap::new();
    r.insert("Position".into(), xyz_compound(region.min));
    r.insert("Size".into(), xyz_compound(region.size));
    r.insert("BlockStatePalette".into(), NbtValue::list(region.palette.iter().map(|state| NbtValue::Compound(PALETTE_SCHEMA.write(state))).collect()));
    let bits = bits_for(region.palette.len()) as usize;
    let mut packed = vec![0u64; (region.cells.len() * bits).div_ceil(64)];
    let mut bit = 0usize;
    for &entry in &region.cells {
        let word = bit >> 6;
        let offset = bit & 63;
        packed[word] |= (entry as u64) << offset;
        if offset + bits > 64 {
            packed[word + 1] |= (entry as u64) >> (64 - offset);
        }
        bit += bits;
    }
    r.insert("BlockStates".into(), NbtValue::LongArray(packed.into_iter().map(|w| w as i64).collect()));
    let entities = schematic
        .entities
        .iter()
        .map(|e| {
            let mut e = e.clone();
            frame.entity(&mut e);
            NbtValue::Compound(entity_to_nbt(&e))
        })
        .collect();
    r.insert("Entities".into(), NbtValue::list(entities));
    let tile_entities = region
        .block_entities(schematic)
        .map(|be| {
            let mut local = be.clone();
            frame.block_entity(&mut local);
            NbtValue::Compound(BlockEntityEnvelope::Vanilla.encode(&local, local.pos))
        })
        .collect();
    r.insert("TileEntities".into(), NbtValue::list(tile_entities));
    // Pending ticks are not carried; written empty (fluids exist from v5 / 1.13).
    r.insert("PendingBlockTicks".into(), NbtValue::List(NbtList::new()));
    if version >= 5 {
        r.insert("PendingFluidTicks".into(), NbtValue::List(NbtList::new()));
    }
    let mut regions = NbtMap::new();
    regions.insert("Main".into(), NbtValue::Compound(r));
    root.insert("Regions".into(), NbtValue::Compound(regions));
    let nbt = binary::write_compound("", &root, binary::Endian::Big)?;
    Ok(crate::compress::gzip(&nbt, 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_box_handles_negative_sizes() {
        use crate::admission::SpatialBox;
        assert_eq!(region_box([0, 0, 0], [3, 2, 1]).unwrap(), SpatialBox { min: [0, 0, 0], size: [3, 2, 1] });
        // Litematica: origin 5 with size -3 covers 3..=5.
        assert_eq!(region_box([5, 0, 0], [-3, 1, 1]).unwrap(), SpatialBox { min: [3, 0, 0], size: [3, 1, 1] });
        // A corrupt origin at the edge of `int` is refused before arithmetic can wrap (WC-016).
        assert!(region_box([i32::MAX, 0, 0], [1, 1, 1]).is_err());
        assert!(region_box([i32::MIN, 0, 0], [-2, 1, 1]).is_err());
    }

    #[test]
    fn unpack_reads_entries_spanning_longs() {
        // 3 bits per entry: entries 0..=7 repeating across a long boundary (entry 21 spans bits 63..66).
        let values: Vec<u64> = (0..40).map(|i| i % 8).collect();
        let mut packed = vec![0u64; (values.len() * 3).div_ceil(64)];
        for (i, &v) in values.iter().enumerate() {
            let bit = i * 3;
            packed[bit / 64] |= v << (bit % 64);
            if bit % 64 + 3 > 64 {
                packed[bit / 64 + 1] |= v >> (64 - bit % 64);
            }
        }
        let packed: Vec<i64> = packed.into_iter().map(|w| w as i64).collect();
        let mut seen = Vec::new();
        let bounds = crate::admission::SpatialBox { min: [0, 0, 0], size: [40, 1, 1] };
        unpack_cells(&packed, 5, bounds, |_, e| seen.push(e)).unwrap();
        assert_eq!(seen, values);
        assert!(unpack_cells(&packed[..1], 5, bounds, |_, _| {}).is_err());
    }
}
