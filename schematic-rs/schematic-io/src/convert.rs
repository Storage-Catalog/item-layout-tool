//! A schematic's content converted between data versions through the DataConverter: the palette (one conversion
//! per DISTINCT state, never per cell), every block entity and every entity.
//!
//! Forward (old → new) is the game's own upgrade and lossless. Reverse (new → old, saving for an older version)
//! may approximate; it returns every loss it took. A block entity's `id`/`Id` is
//! replaced by the record's id for the walk and taken out again after (so its NBT no longer carries one); bed block
//! entities are removed when the conversion crosses 4885.
//!
//! An entity is converted as ONE complete vanilla record ([`EntityRecord`]): its raw id and `Pos` over its opaque
//! NBT, exactly as the game saves it, so a converter that replaces the whole root (V135 nests a rider under its
//! vehicle) leaves no stale typed field behind. The record is split back into [`Entity`] by the same key table,
//! [`ENTITY_RECORD_KEYS`]. A container's placement of the record (a structure's `pos`/`blockPos`) is applied only
//! after conversion ([`StructurePlacement::apply_record_anchor`]), as the game upgrades a structure file before it
//! places its entities.

use crate::dataconverter::{self, loss, registry, LossReport, CANONICAL_DATA_VERSION};
use crate::dataconverter::types::MapExt;
use crate::model::{BlockState, Entity, Schematic};
use crate::nbt::{NbtMap, NbtValue};

/// The shape the converter walks a block state in: the state record at `version`'s schema.
fn state_map(state: &BlockState, version: i32) -> NbtMap {
    crate::formats::BlockStateSchema::at(version).write(state)
}

/// Back from the walked shape, read under the schema of the version the walk ended at; properties sorted by key.
/// A walk that leaves no name under that schema keeps the state's name and no properties.
fn state_from_map(state: &mut BlockState, map: &NbtMap, version: i32) {
    match crate::formats::BlockStateSchema::at(version).read(map) {
        Some(read) => *state = read,
        None => state.properties.clear(),
    }
}

/// The keys of an entity record owned by [`Entity`]'s typed fields (`id`, `pos`). The opaque NBT never holds
/// them (`Entity::assert_disjoint_ownership`).
pub const ENTITY_RECORD_KEYS: [&str; 2] = ["id", "Pos"];

/// One complete vanilla entity record, `{id, Pos, ...}`: the shape the game saves, the format readers produce and
/// the converter walks.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityRecord(pub NbtMap);

impl EntityRecord {
    /// The whole record of `entity`: its raw id and position over its opaque NBT (the typed fields win).
    pub fn encode(entity: &Entity) -> EntityRecord {
        let mut map = NbtMap::with_capacity(entity.nbt.len() + ENTITY_RECORD_KEYS.len());
        map.push_unique("id".into(), NbtValue::String(entity.id.as_str().into()));
        map.push_unique("Pos".into(), crate::formats::doubles(entity.pos));
        for (key, value) in entity.nbt.iter() {
            if !ENTITY_RECORD_KEYS.iter().any(|owned| key == *owned) {
                map.push_unique(key.clone(), value.clone());
            }
        }
        EntityRecord(map)
    }

    /// Split the record by [`ENTITY_RECORD_KEYS`]: the raw id (unchanged, never namespaced here) and `Pos` become
    /// the typed fields, every other key the opaque NBT. `Pos` is read as the game reads it (`Entity.load` over
    /// `Vec3.CODEC`, three numbers of any numeric tag: `[1, 64, 2]` as ints is the position `(1, 64, 2)`). `None`
    /// without a string id or a position that codec refuses, which the game could not load either.
    pub fn decode(self, placement: Option<StructurePlacement>) -> Option<Entity> {
        let EntityRecord(mut nbt) = self;
        let id = match nbt.get("id")? {
            NbtValue::String(id) => id.as_str()?.to_owned(),
            _ => return None,
        };
        let pos = crate::codec::fixed_doubles::<3>(nbt.get("Pos")?)?;
        nbt.remove("id");
        nbt.remove("Pos");
        Some(Entity { id, pos, nbt, placement })
    }
}

/// A structure's own placement of one entity record (`StructureTemplate.StructureEntityInfo`'s `pos` and
/// `blockPos`, relative to the template). The game upgrades the structure file first (`TemplateSource`), then
/// `StructureTemplate.placeEntities` writes the record's `pos` over the entity's saved `Pos`, drops its `UUID`, and
/// writes the record's `blockPos` over a saved `block_pos`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructurePlacement {
    pub pos: [f64; 3],
    pub block_pos: [i32; 3],
}

impl StructurePlacement {
    /// Apply the placement to a converted entity (`placeEntities`). A record still older than V4314 holds its
    /// attachment block as `TileX`/`TileY`/`TileZ`, which take the anchor the same way.
    pub fn apply_record_anchor(self, entity: &mut Entity) {
        entity.pos = self.pos;
        entity.nbt.remove("UUID");
        if entity.nbt.contains_key("block_pos") {
            entity.nbt.set_generic("block_pos", NbtValue::IntArray(self.block_pos.to_vec()));
        } else if ["TileX", "TileY", "TileZ"].iter().all(|key| entity.nbt.contains_key(key)) {
            for (key, value) in ["TileX", "TileY", "TileZ"].into_iter().zip(self.block_pos) {
                entity.nbt.set_i32(key, value);
            }
        }
    }
}

/// Convert every entity as its complete record; the container placement follows the conversion.
fn convert_entities(entities: &mut Vec<Entity>, mut convert: impl FnMut(usize, &str, &mut NbtMap)) {
    let converted = std::mem::take(entities)
        .into_iter()
        .enumerate()
        .filter_map(|(i, entity)| {
            let placement = entity.placement;
            let EntityRecord(mut record) = EntityRecord::encode(&entity);
            convert(i, &entity.id, &mut record);
            EntityRecord(record).decode(placement)
        })
        .collect();
    *entities = converted;
}

/// The block-entity record shape: `{id, ...nbt}` with any stale `id`/`Id` removed.
fn record_map(nbt: &NbtMap, id: &str) -> NbtMap {
    let mut map = nbt.clone();
    map.remove("id");
    map.remove("Id");
    map.set_string("id", id);
    map
}

fn take_id(map: &mut NbtMap, id: &mut String) {
    if let Some(new_id) = map.get_java_string("id").and_then(nbt::JavaString::as_str) {
        *id = new_id.to_owned();
    }
    map.remove("id");
}

fn forward(schematic: &mut Schematic, blocks_from: i32, from: i32, to: i32) {
    if blocks_from != to {
        for state in &mut schematic.palette {
            let mut map = state_map(state, blocks_from);
            dataconverter::convert_block_state(&mut map, blocks_from, to);
            state_from_map(state, &map, to);
        }
    }
    if from == to {
        return;
    }
    let mut kept = Vec::with_capacity(schematic.block_entities.len());
    for mut be in std::mem::take(&mut schematic.block_entities) {
        let mut map = record_map(&be.nbt, &be.id);
        dataconverter::convert_block_entity(&mut map, from, to);
        take_id(&mut map, &mut be.id);
        be.nbt = map;
        // The game removes bed NBT from its chunk; a positioned record goes with it.
        if dataconverter::versions_removes_block_entity(&be.id, from, to) {
            continue;
        }
        kept.push(be);
    }
    schematic.block_entities = kept;
    convert_entities(&mut schematic.entities, |_, _, record| {
        dataconverter::convert_entity(record, from, to);
    });
}

fn reverse(schematic: &mut Schematic, blocks_from: i32, from: i32, to: i32) -> LossReport {
    let reg = registry();
    let (_, report) = loss::run_reverse(|| {
        for (i, state) in schematic.palette.iter_mut().enumerate() {
            if blocks_from <= to {
                continue;
            }
            let _scope = loss::path_scope(format!("palette[{i}] {}", state.name));
            let mut map = state_map(state, blocks_from);
            dataconverter::registry::convert_reverse_under_session(&reg.block_state, &mut map, blocks_from, to);
            state_from_map(state, &map, to);
        }
        for be in &mut schematic.block_entities {
            let _scope = loss::path_scope(format!("block_entity {} @ ({}, {}, {})", be.id, be.pos[0], be.pos[1], be.pos[2]));
            let mut map = record_map(&be.nbt, &be.id);
            dataconverter::registry::convert_reverse_under_session(&reg.tile_entity, &mut map, from, to);
            take_id(&mut map, &mut be.id);
            be.nbt = map;
        }
        convert_entities(&mut schematic.entities, |i, id, record| {
            let _scope = loss::path_scope(format!("entity[{i}] {id}"));
            dataconverter::registry::convert_reverse_under_session(&reg.entity, record, from, to);
        });
    });
    report
}

/// THE checked schematic conversion boundary: convert `schematic` to `target`, from its own data version
/// (canonical when it names none) and its blocks' own. The endpoints are admitted once, before anything is
/// converted: a source newer than the audited converters (a structure claiming `DataVersion = i32::MAX`) holds
/// semantics this port cannot know and is refused, as is a target outside the converters' range; the walk itself
/// then collects any converter-reported invalidity ([`loss::run_checked`]). Afterwards the data version IS
/// `target`. Returns the losses (always empty forward).
pub fn convert_to(schematic: &mut Schematic, target: i32) -> Result<LossReport, loss::ConversionError> {
    let from = schematic.meta.data_version.unwrap_or(CANONICAL_DATA_VERSION);
    let blocks_from = schematic.block_data_version.unwrap_or(from);
    let unsupported = |detail: String| loss::ConversionError::Invalid { path: String::new(), detail };
    for (what, version) in [("content", from), ("block states", blocks_from)] {
        if version > dataconverter::DATACONVERTER_FORWARD_MAX {
            return Err(unsupported(format!("The schematic's {what} are at data version {version}, newer than this application supports ({})", dataconverter::DATACONVERTER_FORWARD_MAX)));
        }
    }
    if !(dataconverter::version::V99..=dataconverter::DATACONVERTER_FORWARD_MAX).contains(&target) {
        return Err(unsupported(format!("Unsupported target data version {target}")));
    }
    loss::run_checked(|| {
        let report = if target >= from && target >= blocks_from {
            forward(schematic, blocks_from, from, target);
            LossReport::default()
        } else {
            reverse(schematic, blocks_from, from, target)
        };
        for entity in &mut schematic.entities {
            if let Some(placement) = entity.placement.take() {
                placement.apply_record_anchor(entity);
            }
        }
        schematic.meta.data_version = Some(target);
        schematic.block_data_version = None;
        report
    })
}
