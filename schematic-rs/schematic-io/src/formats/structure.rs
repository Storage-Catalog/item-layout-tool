//! Vanilla Java structure `.nbt` (`StructureTemplate.save`/`load`), the file a structure block saves and loads: a
//! `palette` list of `{Name, Properties}` (`{id, properties}` from 26.3's data version 5006) (or `palettes`, a list of such lists, one chosen per placement), `blocks`
//! as `{pos: [x, y, z], state, nbt?}` records over it, `entities` as `{pos: [dx, dy, dz], blockPos, nbt}`, the
//! box's `size` and the `DataVersion`. Air in the box is written as air (placing it clears the cell); a cell the
//! box leaves out (a structure void, when the game saves) has no record.
//!
//! Reading follows the game's load and placement: a file without a `DataVersion` is 500 (as `TemplateSource`
//! reads it); of several palettes the first is used; an entity record without `nbt` is skipped, and its NBT's
//! `Pos`, `UUID` and attachment block (absolute in the world it was saved from) give way to the record's own
//! relative `pos` and `blockPos`, as `placeEntities` does — after versioned conversion, as the game upgrades the
//! file before placing it, so a V4313 `TileX`/`TileY`/`TileZ` becomes `block_pos` and then takes the anchor.

use super::{block_state_from_nbt, block_state_to_nbt, block_entity_from_nbt, doubles, entity_to_nbt, FormatResult};
use crate::dataconverter::types::ValueExt;
use crate::convert::{EntityRecord, StructurePlacement};
use crate::model::{BlockState, Cells, Metadata, PaletteBuilder, Schematic};
use crate::nbt::{binary, NbtList, NbtMap, NbtValue};

/// The data version `TemplateSource` assumes for a structure that names none.
pub const UNVERSIONED_DATA_VERSION: i32 = 500;

fn list<'a>(root: &'a NbtMap, key: &str) -> Option<&'a NbtList> {
    match root.get(key) {
        Some(NbtValue::List(list)) => Some(list),
        _ => None,
    }
}

/// Integer `i` of a list, 0 when absent or not a number (`ListTag.getIntOr(i, 0)`: any numeric tag's
/// `NumericTag.intValue()`).
fn int_of(list: Option<&NbtList>, i: usize) -> i32 {
    list.and_then(|l| l.get(i)).and_then(ValueExt::as_int).unwrap_or(0)
}

/// Double `i` of a list, 0 when absent or not a number (`ListTag.getDoubleOr(i, 0.0)`: any numeric tag's
/// `doubleValue()`).
fn double_of(list: Option<&NbtList>, i: usize) -> f64 {
    list.and_then(|l| l.get(i)).and_then(ValueExt::as_double).unwrap_or(0.0)
}

pub fn detect(root: &NbtMap) -> bool {
    let size = list(root, "size").is_some_and(|s| s.len() == 3 && s.iter().all(|v| v.as_number().is_some()));
    size && list(root, "blocks").is_some() && (list(root, "palette").is_some() || list(root, "palettes").is_some())
}

pub fn read(root: &NbtMap) -> FormatResult<Schematic> {
    // `NbtUtils.getDataVersion(tag, 500)`: any numeric `DataVersion`.
    let data_version = root.get("DataVersion").and_then(ValueExt::as_int).unwrap_or(UNVERSIONED_DATA_VERSION);
    let palette_tag = match (list(root, "palettes"), list(root, "palette")) {
        (Some(palettes), _) => match palettes.get(0) {
            Some(NbtValue::List(first)) => Some(first),
            _ => None,
        },
        (None, palette) => palette,
    };
    let mut palette = PaletteBuilder::default();
    let air = palette.intern(BlockState::new("minecraft:air"));
    // An entry without a name, like an index past the palette, is air (`SimplePalette.stateFor`).
    let local: Vec<u32> = palette_tag
        .map(|entries| {
            entries
                .iter()
                .map(|entry| match entry {
                    NbtValue::Compound(c) => block_state_from_nbt(c, data_version).map_or(air, |state| palette.intern(state)),
                    _ => air,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut cells = Cells::default();
    let mut block_entities = Vec::new();
    // Placement writes the records in order, so an air record erases an earlier block at its cell; it is kept as
    // a row only there ([`Cells::final_rows`] resolves it), never for the box's ordinary air.
    let mut occupied = crate::hash::FxHashSet::<[i32; 3]>::default();
    for record in list(root, "blocks").into_iter().flat_map(|l| l.iter()) {
        let NbtValue::Compound(record) = record else { continue };
        let pos = list(record, "pos");
        let (x, y, z) = (int_of(pos, 0), int_of(pos, 1), int_of(pos, 2));
        // `palette.stateFor(getIntOr("state", 0))`: a missing index is entry 0, one past the palette air.
        let index = record.get("state").and_then(ValueExt::as_int).unwrap_or(0);
        let state = usize::try_from(index).ok().and_then(|i| local.get(i).copied()).unwrap_or(air);
        if !palette.states[state as usize].is_air() {
            occupied.insert([x, y, z]);
            cells.push(x, y, z, state);
        } else if occupied.contains(&[x, y, z]) {
            cells.push(x, y, z, state);
        }
        if let Some(NbtValue::Compound(nbt)) = record.get("nbt") {
            let mut be = block_entity_from_nbt(nbt.clone());
            be.pos = [x, y, z];
            block_entities.push(be);
        }
    }
    let mut entities = Vec::new();
    for record in list(root, "entities").into_iter().flat_map(|l| l.iter()) {
        let NbtValue::Compound(record) = record else { continue };
        let Some(NbtValue::Compound(nbt)) = record.get("nbt") else { continue };
        let (pos, block_pos) = (list(record, "pos"), list(record, "blockPos"));
        let placement = StructurePlacement {
            pos: [double_of(pos, 0), double_of(pos, 1), double_of(pos, 2)],
            block_pos: [int_of(block_pos, 0), int_of(block_pos, 1), int_of(block_pos, 2)],
        };
        // The saved entity stays as the source world wrote it (absolute `Pos`, `UUID`, `TileX`… or `block_pos`)
        // until conversion; the record's placement is applied after it (`convert::convert_to`). A record without
        // its own `Pos` takes the placement's, which the game writes over it anyway.
        let mut entity = nbt.clone();
        if entity.get("Pos").and_then(crate::codec::fixed_doubles::<3>).is_none() {
            entity.insert("Pos".into(), doubles(placement.pos));
        }
        entities.extend(EntityRecord(entity).decode(Some(placement)));
    }
    let meta = Metadata { data_version: Some(data_version), ..Metadata::default() };
    Ok(Schematic { meta, block_data_version: None, palette: palette.states, cells, block_entities, entities, upgrades: Vec::new() })
}

fn ints(v: [i32; 3]) -> NbtValue {
    NbtValue::list(vec![NbtValue::Int(v[0]), NbtValue::Int(v[1]), NbtValue::Int(v[2])])
}

/// The structure a structure block would save over the content's box: every cell (air included; a structure void
/// left out, as the game ignores it when saving) in the game's `y`, `x`, `z` order with the palette in first-use
/// order, block entities as the cell's `nbt` (with their `id`), entities with positions relative to the box.
pub fn write(schematic: &Schematic) -> FormatResult<Vec<u8>> {
    let region = super::ExportRegion::of(schematic, i32::MAX)?;
    let data_version = schematic.meta.data_version.unwrap_or(crate::dataconverter::CANONICAL_DATA_VERSION);
    let [w, h, l] = region.size.map(|v| v as usize);
    // Every record moves into the box's frame as a whole: root position, passengers and semantic fields.
    let frame = super::FrameShift(region.min.map(i32::wrapping_neg));
    let mut nbt_at = crate::hash::FxHashMap::<[i32; 3], NbtMap>::default();
    for be in region.block_entities(schematic) {
        let mut nbt = be.nbt.clone();
        frame.block_entity_fields(&be.id, &mut nbt);
        nbt.insert("id".into(), NbtValue::String(be.id.clone().into()));
        nbt_at.insert(frame.block_pos(be.pos), nbt);
    }
    let mut ids = vec![u32::MAX; region.palette.len()];
    let mut palette = Vec::new();
    let mut blocks = Vec::with_capacity(region.volume());
    for y in 0..h {
        for x in 0..w {
            for z in 0..l {
                let entry = region.cells[x + z * w + y * w * l] as usize;
                let state = &region.palette[entry];
                if state.name == "minecraft:structure_void" {
                    continue;
                }
                if ids[entry] == u32::MAX {
                    ids[entry] = palette.len() as u32;
                    palette.push(block_state_to_nbt(state, data_version));
                }
                let pos = [x as i32, y as i32, z as i32];
                let mut record = NbtMap::with_capacity(3);
                record.insert("pos".into(), ints(pos));
                record.insert("state".into(), NbtValue::Int(ids[entry] as i32));
                if let Some(nbt) = nbt_at.remove(&pos) {
                    record.insert("nbt".into(), NbtValue::Compound(nbt));
                }
                blocks.push(NbtValue::Compound(record));
            }
        }
    }
    let entities = schematic
        .entities
        .iter()
        .map(|e| {
            let mut e = e.clone();
            frame.entity(&mut e);
            let pos = e.pos;
            let nbt = entity_to_nbt(&e);
            // A hanging entity's block is its own (`Painting.getPos()`), every other entity's the one it is in.
            let block_pos = match nbt.get("block_pos").and_then(crate::codec::fixed_ints::<3>) {
                Some(block_pos) => block_pos,
                None => pos.map(|v| v.floor() as i32),
            };
            let mut record = NbtMap::with_capacity(3);
            record.insert("pos".into(), doubles(pos));
            record.insert("blockPos".into(), ints(block_pos));
            record.insert("nbt".into(), NbtValue::Compound(nbt));
            NbtValue::Compound(record)
        })
        .collect();
    let mut root = NbtMap::with_capacity(5);
    root.insert("blocks".into(), NbtValue::list(blocks));
    root.insert("palette".into(), NbtValue::list(palette));
    root.insert("entities".into(), NbtValue::list(entities));
    root.insert("size".into(), ints(region.size));
    root.insert("DataVersion".into(), NbtValue::Int(data_version));
    let nbt = binary::write_compound("", &root, binary::Endian::Big)?;
    Ok(crate::compress::gzip(&nbt, 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unversioned_structure_is_500_and_its_first_palette_is_used() {
        let state = |name: &str| {
            let mut c = NbtMap::new();
            c.insert("Name".into(), NbtValue::String(name.into()));
            NbtValue::Compound(c)
        };
        let mut block = NbtMap::new();
        block.insert("pos".into(), ints([1, 2, 3]));
        block.insert("state".into(), NbtValue::Int(0));
        let mut root = NbtMap::new();
        root.insert("size".into(), ints([2, 3, 4]));
        root.insert("blocks".into(), NbtValue::list(vec![NbtValue::Compound(block)]));
        root.insert("palettes".into(), NbtValue::list(vec![NbtValue::list(vec![state("minecraft:stone")]), NbtValue::list(vec![state("minecraft:dirt")])]));
        assert!(detect(&root));
        let s = read(&root).unwrap();
        assert_eq!(s.meta.data_version, Some(UNVERSIONED_DATA_VERSION));
        assert_eq!((s.cells.x[0], s.cells.y[0], s.cells.z[0]), (1, 2, 3));
        assert_eq!(s.palette[s.cells.state[0] as usize].name, "minecraft:stone");
    }
}
