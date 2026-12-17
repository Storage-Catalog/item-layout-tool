//! Sponge `.schem` v2 and v3 (and v3 under a `Schematic` root): a string-keyed palette (`name[k=v,..]` → index),
//! the cells as VarInts (x fastest, then z, then y), block entities with a `Pos` relative to the schematic's own
//! origin, and entities whose v3 form wraps the vanilla NBT in `Data` with `Id`/`Pos` hoisted.
//!
//! Dimensions are the unsigned shorts the spec defines. A missing `BlockEntities` list is empty; an unreadable
//! entity or a palette index past `PaletteMax` is skipped. Declared sizes (`PaletteMax`, the volume) are admitted
//! against the bytes the file holds before anything is allocated from them (`crate::admission`). A schematic without a `Metadata.Name` leaves the app
//! free to use its file name.

use super::{entity_from_nbt, entity_to_nbt, int_at, BlockEntityEnvelope, FormatError, FormatResult};
use crate::model::{BlockState, Cells, Metadata, PaletteBuilder, Schematic};
use crate::nbt::{binary, NbtMap, NbtValue};

fn schematic_root(root: &NbtMap) -> &NbtMap {
    match root.get("Schematic") {
        Some(NbtValue::Compound(inner)) => inner,
        _ => root,
    }
}

fn short(map: &NbtMap, key: &str) -> Option<i16> {
    match map.get(key) {
        Some(NbtValue::Short(v)) => Some(*v),
        _ => None,
    }
}

pub fn detect(root: &NbtMap) -> bool {
    let root = schematic_root(root);
    let blocks = matches!(root.get("Blocks"), Some(NbtValue::Compound(_)));
    match int_at(root, "Version") {
        None | Some(3) => blocks,
        Some(_) => {
            int_at(root, "DataVersion").is_some()
                && short(root, "Width").is_some()
                && short(root, "Height").is_some()
                && short(root, "Length").is_some()
                && matches!(root.get("BlockData"), Some(NbtValue::ByteArray(_)))
        }
    }
}

/// `name[k=v,...]` → a state (properties trimmed, in the string's order; a pair without `=` dropped).
pub fn parse_block_string(input: &str) -> BlockState {
    match input.split_once('[') {
        Some((name, rest)) => BlockState {
            name: name.to_owned(),
            properties: rest
                .trim_end_matches(']')
                .split(',')
                .filter_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    Some((k.trim().to_owned(), v.trim().to_owned()))
                })
                .collect(),
        },
        None => BlockState::new(input),
    }
}

pub fn read(root: &NbtMap) -> FormatResult<Schematic> {
    let schem = schematic_root(root);
    let version = int_at(schem, "Version").ok_or("missing Version")?;
    let metadata = match schem.get("Metadata") {
        Some(NbtValue::Compound(m)) => Some(m),
        _ => None,
    };
    let data_version = int_at(schem, "DataVersion");
    let meta = Metadata { name: metadata.and_then(|m| super::string_at(m, "Name")), data_version, ..Metadata::default() };
    let dim = |key: &str| short(schem, key).map(|v| v as u16 as usize).ok_or_else(|| FormatError(format!("missing {key}")));
    let (w, h, l) = (dim("Width")?, dim("Height")?, dim("Length")?);
    let container = if version == 2 {
        schem
    } else {
        match schem.get("Blocks") {
            Some(NbtValue::Compound(c)) => c,
            _ => return Err("missing Blocks".into()),
        }
    };
    let palette_tag = match container.get("Palette") {
        Some(NbtValue::Compound(p)) => p,
        _ => return Err("missing Palette".into()),
    };
    let data = match container.get("BlockData").or_else(|| container.get("Data")) {
        Some(NbtValue::ByteArray(d)) => d,
        _ => return Err("missing BlockData/Data".into()),
    };
    // Entries indexed past `PaletteMax` are not part of the palette. The id table is sized from the ids the
    // palette actually holds, admitted against what the file can use (its entries plus one per data byte), never
    // from the declared field alone.
    let palette_max = int_at(container, "PaletteMax").map_or(palette_tag.len() as u64, |v| v.max(0) as u64);
    let largest_id = palette_tag
        .iter()
        .filter_map(|(_, value)| match value {
            NbtValue::Int(id) if *id >= 0 && (*id as u64) <= palette_max => Some(*id as u64),
            _ => None,
        })
        .max();
    let table_len = crate::admission::admit(
        "Sponge palette",
        largest_id.map_or(0, |id| id + 1),
        palette_tag.len() as u64 + data.len() as u64,
    )?;
    let mut palette = PaletteBuilder::default();
    let air = palette.intern(BlockState::new("minecraft:air"));
    let mut local: Vec<Option<u32>> = vec![Some(air); table_len];
    for (key, value) in palette_tag.iter() {
        if let NbtValue::Int(id) = value {
            if let Some(slot) = usize::try_from(*id).ok().and_then(|id| local.get_mut(id)) {
                *slot = Some(palette.intern(parse_block_string(key.as_str().ok_or("invalid block state identifier")?)));
            }
        }
    }
    let is_air: Vec<bool> = local.iter().map(|s| s.map_or(true, |i| palette.states[i as usize].is_air())).collect();
    // Every cell is at least one VarInt byte, so the volume is admitted against the data actually present.
    let expected = crate::admission::admit(
        "Sponge volume",
        (w as u64) * (h as u64) * (l as u64),
        data.len() as u64,
    )?;
    let mut cells = Cells::default();
    let mut index = 0usize;
    let mut i = 0usize;
    'cells: while i < data.len() {
        let mut value = 0u32;
        let mut shift = 0u32;
        loop {
            // A VarInt cut off by the end of the array ends the stream.
            let Some(&byte) = data.get(i) else { break 'cells };
            i += 1;
            if shift < 32 {
                value |= ((byte as u8 & 0x7F) as u32) << shift;
            }
            if byte as u8 & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        if index < expected {
            let entry = value as usize;
            if entry < local.len() && !is_air[entry] {
                let x = (index % w) as i32;
                let z = ((index / w) % l) as i32;
                let y = (index / (w * l)) as i32;
                cells.push(x, y, z, local[entry].unwrap_or(air));
            }
        }
        index += 1;
    }
    if index != expected {
        return Err(FormatError(format!("Block data length mismatch: expected {expected}, got {index}")));
    }
    let mut block_entities = Vec::new();
    if let Some(NbtValue::List(list)) = container.get("BlockEntities") {
        for tag in list.iter() {
            let NbtValue::Compound(c) = tag else { continue };
            // v3 wraps the block's own data in `Data`: flatten it over the record's `Id`/`Pos`.
            let flat = match c.get("Data") {
                Some(NbtValue::Compound(data)) => {
                    let mut flat: NbtMap = c.iter().filter(|(k, _)| k.as_str() != Some("Data")).map(|(k, v)| (k.clone(), v.clone())).collect();
                    for (k, v) in data.iter() {
                        flat.insert(k.clone(), v.clone());
                    }
                    flat
                }
                _ => c.clone(),
            };
            block_entities.push(BlockEntityEnvelope::Sponge.decode(flat));
        }
    }
    let mut entities = Vec::new();
    if let Some(NbtValue::List(list)) = schem.get("Entities") {
        for tag in list.iter() {
            let NbtValue::Compound(c) = tag else { continue };
            // The container around the vanilla record: v3 nests the record in `Data` beside the wrapper's own
            // `Pos`; both versions name the type `Id`, which the record's own `id` outranks. Nothing inside the
            // record is interpreted here.
            let (mut record, wrapper_pos) = match c.get("Data") {
                Some(NbtValue::Compound(data)) => (data.clone(), c.get("Pos").cloned()),
                _ => (c.clone(), None),
            };
            let container_id = record.remove("Id").or_else(|| c.get("Id").cloned());
            if !record.contains_key("id") {
                if let Some(id @ NbtValue::String(_)) = container_id {
                    record.insert("id".into(), id);
                }
            }
            if let Some(pos @ NbtValue::List(_)) = wrapper_pos {
                record.insert("Pos".into(), pos);
            }
            entities.extend(entity_from_nbt(&record));
        }
    }
    Ok(Schematic { meta, block_data_version: None, palette: palette.states, cells, block_entities, entities, upgrades: Vec::new() })
}

/// Which Sponge version to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpongeVersion {
    V2,
    V3,
}

/// A v3 block-entity record: `Id`, `Pos` and, when it has any, its data in `Data`. Record keys are not duplicated
/// inside `Data`, and absent components stay absent.
fn v3_block_entity(be: &super::super::model::BlockEntity) -> NbtValue {
    let mut nbt = NbtMap::new();
    nbt.insert("Id".into(), NbtValue::String(be.id.clone().into()));
    nbt.insert("Pos".into(), NbtValue::IntArray(be.pos.to_vec()));
    if !be.nbt.is_empty() {
        nbt.insert("Data".into(), NbtValue::Compound(be.nbt.clone()));
    }
    NbtValue::Compound(nbt)
}

/// The vanilla record of an entity already in the schematic's frame, with `Motion`/`Rotation` filled in
/// (WorldEdit rejects entities without them).
fn vanilla_entity(e: &crate::model::Entity) -> NbtMap {
    let mut nbt = entity_to_nbt(e);
    if !nbt.contains_key("Motion") {
        nbt.insert("Motion".into(), super::doubles([0.0; 3]));
    }
    if !nbt.contains_key("Rotation") {
        nbt.insert("Rotation".into(), NbtValue::list(vec![NbtValue::Float(0.0), NbtValue::Float(0.0)]));
    }
    nbt
}

/// The container's `Id`: the Sponge format names a resource location, so the type goes through the shared
/// identifier parser (`stone` → `minecraft:stone`, an existing namespace kept, a legacy `Pig` left as it is).
fn namespaced(id: &str) -> String {
    crate::dataconverter::helpers::correct_namespace(id)
}

pub fn write(schematic: &Schematic, version: SpongeVersion) -> FormatResult<Vec<u8>> {
    let region = super::ExportRegion::of(schematic, i32::from(u16::MAX))?;
    let data_version = schematic.meta.data_version.unwrap_or(crate::dataconverter::CANONICAL_DATA_VERSION);
    let mut s = NbtMap::new();
    s.insert("Version".into(), NbtValue::Int(if version == SpongeVersion::V2 { 2 } else { 3 }));
    s.insert("DataVersion".into(), NbtValue::Int(data_version));
    // Each dimension is an unsigned short, admitted by the region before its cells were laid out.
    for (key, dim) in [("Width", region.size[0]), ("Height", region.size[1]), ("Length", region.size[2])] {
        s.insert(key.into(), NbtValue::Short(dim as u16 as i16));
    }
    if version == SpongeVersion::V2 {
        s.insert("Size".into(), NbtValue::IntArray(region.size.to_vec()));
    }
    s.insert("Offset".into(), NbtValue::IntArray(region.min.to_vec()));
    let mut palette = NbtMap::with_capacity(region.palette.len());
    for (i, state) in region.palette.iter().enumerate() {
        palette.push_unique(state.to_block_string().into(), NbtValue::Int(i as i32));
    }
    let mut varints = Vec::with_capacity(region.cells.len() + region.cells.len() / 4);
    for &entry in &region.cells {
        let mut v = entry;
        loop {
            let byte = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                varints.push(byte);
                break;
            }
            varints.push(byte | 0x80);
        }
    }
    let varints: Vec<i8> = varints.into_iter().map(|b| b as i8).collect();
    // Every record moves into the schematic's frame as a whole: root position, passengers and semantic fields.
    let frame = super::FrameShift(region.min.map(i32::wrapping_neg));
    let rel = |p: [i32; 3]| frame.block_pos(p);
    let local = |e: &crate::model::Entity| {
        let mut e = e.clone();
        frame.entity(&mut e);
        e
    };
    let local_block_entity = |be: &crate::model::BlockEntity| {
        let mut nbt = be.nbt.clone();
        frame.block_entity_fields(&be.id, &mut nbt);
        crate::model::BlockEntity { pos: rel(be.pos), id: be.id.clone(), nbt }
    };
    match version {
        SpongeVersion::V2 => {
            s.insert("Palette".into(), NbtValue::Compound(palette));
            s.insert("PaletteMax".into(), NbtValue::Int(region.palette.len() as i32));
            s.insert("BlockData".into(), NbtValue::ByteArray(varints));
            let bes = region
                .block_entities(schematic)
                .map(|be| {
                    let be = local_block_entity(be);
                    NbtValue::Compound(BlockEntityEnvelope::Sponge.encode(&be, be.pos))
                })
                .collect();
            s.insert("BlockEntities".into(), NbtValue::list(bes));
            let entities = schematic
                .entities
                .iter()
                .map(|e| {
                    let mut nbt = vanilla_entity(&local(e));
                    nbt.insert("Id".into(), NbtValue::String(namespaced(&e.id).into()));
                    NbtValue::Compound(nbt)
                })
                .collect();
            s.insert("Entities".into(), NbtValue::list(entities));
        }
        SpongeVersion::V3 => {
            let mut blocks = NbtMap::new();
            blocks.insert("Palette".into(), NbtValue::Compound(palette));
            blocks.insert("Data".into(), NbtValue::ByteArray(varints));
            let bes = region.block_entities(schematic).map(|be| v3_block_entity(&local_block_entity(be))).collect();
            blocks.insert("BlockEntities".into(), NbtValue::list(bes));
            s.insert("Blocks".into(), NbtValue::Compound(blocks));
            let entities = schematic
                .entities
                .iter()
                .map(|e| {
                    let e = local(e);
                    let mut wrapper = NbtMap::new();
                    wrapper.insert("Id".into(), NbtValue::String(namespaced(&e.id).into()));
                    wrapper.insert("Pos".into(), super::doubles(e.pos));
                    wrapper.insert("Data".into(), NbtValue::Compound(vanilla_entity(&e)));
                    NbtValue::Compound(wrapper)
                })
                .collect();
            s.insert("Entities".into(), NbtValue::list(entities));
        }
    }
    let mut metadata = NbtMap::new();
    let meta = &schematic.meta;
    if let Some(name) = &meta.name {
        metadata.insert("Name".into(), NbtValue::String(name.clone()));
    }
    if let Some(author) = &meta.author {
        metadata.insert("Author".into(), NbtValue::String(author.clone()));
    }
    if let Some(description) = &meta.description {
        metadata.insert("Description".into(), NbtValue::String(description.clone()));
    }
    if let Some(created) = meta.created {
        metadata.insert("TimeCreated".into(), NbtValue::Long(created));
    }
    if let Some(modified) = meta.modified {
        metadata.insert("TimeModified".into(), NbtValue::Long(modified));
    }
    s.insert("Metadata".into(), NbtValue::Compound(metadata));
    let mut root = NbtMap::new();
    root.insert("Schematic".into(), NbtValue::Compound(s));
    let nbt = binary::write_compound("", &root, binary::Endian::Big)?;
    Ok(crate::compress::gzip(&nbt, 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_strings() {
        let s = parse_block_string("minecraft:repeater[delay=2, facing=north]");
        assert_eq!(s.name, "minecraft:repeater");
        assert_eq!(s.properties, vec![("delay".into(), "2".into()), ("facing".into(), "north".into())]);
        assert_eq!(parse_block_string("minecraft:stone"), BlockState::new("minecraft:stone"));
    }
}
