//! The container formats: detection, and the readers and writers over the columnar [`Schematic`].
//!
//! A file is inflated ONCE and parsed ONCE; the format is then told apart by its root's keys, in the order
//! Litematic, Sponge, classic MCEdit and vanilla structure roots are detected from the same decoded compound.
//! Files are accepted gzip-, zlib- or un-framed, with Java's big-endian NBT.

pub mod classic;
pub mod litematic;
pub mod sponge;
pub mod structure;

use crate::model::{BlockEntity, BlockState, Entity, Schematic};
use crate::dataconverter::types::{MapExt, ValueExt};
use crate::nbt::{binary, NbtMap, NbtValue};

/// A file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Litematic,
    Sponge,
    Classic,
    Structure,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Litematic => "litematic",
            Format::Sponge => "schematic",
            Format::Classic => "classic_schematic",
            Format::Structure => "structure",
        }
    }
}

/// Why a file could not be read or written.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatError(pub String);

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

impl From<String> for FormatError {
    fn from(s: String) -> FormatError {
        FormatError(s)
    }
}

impl From<crate::dataconverter::loss::ConversionError> for FormatError {
    fn from(error: crate::dataconverter::loss::ConversionError) -> FormatError {
        FormatError(error.to_string())
    }
}

impl From<&str> for FormatError {
    fn from(s: &str) -> FormatError {
        FormatError(s.to_owned())
    }
}

impl From<crate::nbt::NbtError> for FormatError {
    fn from(e: crate::nbt::NbtError) -> FormatError {
        FormatError(e.to_string())
    }
}

impl From<binary::EncodeError> for FormatError {
    fn from(e: binary::EncodeError) -> FormatError {
        FormatError(e.to_string())
    }
}

pub type FormatResult<T> = Result<T, FormatError>;

/// Which Java format a root compound is, if any.
fn java_format(root: &NbtMap) -> Option<Format> {
    if litematic::detect(root) {
        return Some(Format::Litematic);
    }
    if sponge::detect(root) {
        return Some(Format::Sponge);
    }
    if classic::detect(root) {
        return Some(Format::Classic);
    }
    if structure::detect(root) {
        return Some(Format::Structure);
    }
    None
}

/// The most memory a schematic's decoded tag tree may hold, charged as it is built
/// (`binary::read_compound_projected_bounded`): a list of one-byte tags inflates to far more owned memory than
/// its wire bytes, so the inflated-size limit alone does not bound the tree.
pub const MAX_SCHEMATIC_NBT_HEAP_BYTES: usize = 512 << 20;

/// Detect and read a schematic file. The tree is admitted against [`MAX_SCHEMATIC_NBT_HEAP_BYTES`] while it is
/// decoded, and every reader's positions against the scene domain ([`crate::admission::admit_scene`]).
pub fn read(bytes: &[u8]) -> FormatResult<(Format, Schematic)> {
    read_bounded(bytes, MAX_SCHEMATIC_NBT_HEAP_BYTES)
}

/// [`read`] under an explicit tag-tree budget.
pub fn read_bounded(bytes: &[u8], heap_bytes: usize) -> FormatResult<(Format, Schematic)> {
    let inflated = crate::compress::inflate_any(bytes).map_err(|e| FormatError(format!("Schematic parsing error: {e}")))?;
    let root = match binary::read_compound_bounded(&inflated, binary::Endian::Big, heap_bytes) {
        Ok((_, root)) => root,
        Err(e) => return Err(FormatError(format!("Schematic parsing error: Unknown or unsupported schematic format ({e})"))),
    };
    drop(inflated);
    let Some(format) = java_format(&root) else {
        return Err(FormatError("Schematic parsing error: Unknown or unsupported schematic format".into()));
    };
    let schematic = match format {
        Format::Litematic => litematic::read(&root)?,
        Format::Sponge => sponge::read(&root)?,
        Format::Classic => classic::read(&root)?,
        Format::Structure => structure::read(&root)?,
    };
    crate::admission::admit_scene(&schematic)?;
    Ok((format, schematic))
}

// --- shared NBT record readers ------------------------------------------------------------------------------

/// The data version whose `BlockStateFieldNamesFix` renamed a state's `Name`/`Properties` to `id`/`properties`.
pub(crate) const BLOCK_STATE_FIELD_NAMES_VERSION: i32 = 5006;

/// The block-state record's schema at one data version (`NbtUtils.readBlockState`/`writeBlockState` and the
/// versioned packing helper): `{Name, Properties}` before [`BLOCK_STATE_FIELD_NAMES_VERSION`], `{id, properties}`
/// from it. The DataVersion selects which keys are structural; a key of the other spelling is an unrecognized
/// extension the game ignores, never an alternative source of the state (`{id:"stone", Name:"air"}` at 5006 is
/// stone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockStateSchema {
    pub name_key: &'static str,
    pub properties_key: &'static str,
}

impl BlockStateSchema {
    pub const fn at(data_version: i32) -> BlockStateSchema {
        if data_version >= BLOCK_STATE_FIELD_NAMES_VERSION {
            BlockStateSchema { name_key: "id", properties_key: "properties" }
        } else {
            BlockStateSchema { name_key: "Name", properties_key: "Properties" }
        }
    }

    /// The state a record holds under this schema, properties sorted by key (string-valued ones; the game's
    /// property codec reads strings); `None` without a string name.
    pub fn read(self, compound: &NbtMap) -> Option<BlockState> {
        let name = compound.get(self.name_key)?.as_string()?.to_owned();
        let mut properties = Vec::new();
        if let Some(NbtValue::Compound(props)) = compound.get(self.properties_key) {
            for (k, v) in props.iter() {
                if let (Some(key), NbtValue::String(s)) = (k.as_str(), v) {
                    if let Some(value) = s.as_str() {
                        properties.push((key.to_owned(), value.to_owned()));
                    }
                }
            }
        }
        properties.sort_by(|a, b| a.0.cmp(&b.0));
        Some(BlockState { name, properties })
    }

    /// The record of `state` under this schema (properties as stored, omitted when there are none).
    pub fn write(self, state: &BlockState) -> NbtMap {
        let mut map = NbtMap::with_capacity(2);
        map.insert(self.name_key.into(), NbtValue::String(state.name.clone().into()));
        if !state.properties.is_empty() {
            let mut props = NbtMap::with_capacity(state.properties.len());
            for (k, v) in &state.properties {
                props.insert(k.clone().into(), NbtValue::String(v.clone().into()));
            }
            map.insert(self.properties_key.into(), NbtValue::Compound(props));
        }
        map
    }
}

/// A block-state record saved at `data_version` → a block state ([`BlockStateSchema::read`]).
pub(crate) fn block_state_from_nbt(compound: &NbtMap, data_version: i32) -> Option<BlockState> {
    BlockStateSchema::at(data_version).read(compound)
}

/// A state as written at `data_version` ([`BlockStateSchema::write`]).
pub(crate) fn block_state_to_nbt(state: &BlockState, data_version: i32) -> NbtValue {
    NbtValue::Compound(BlockStateSchema::at(data_version).write(state))
}

/// The container schema a block-entity record is saved under. The schema decides which keys are the record's
/// type and position; every other key is the block entity's data, kept opaque. Keys of another container's
/// spelling are never authority: a world chest with an extra `Pos` or `Id` is still the chest at its `x`/`y`/`z`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockEntityEnvelope {
    /// The game's own record (`BlockEntity.saveWithId`/`loadStatic`): the type is `id`, the position the integers
    /// `x`/`y`/`z` read by the compound getters (`getPosFromTag`'s `getIntOr(…, 0)`). World chunks, structure and
    /// Litematica tile entities and classic MCEdit tile entities use it.
    Vanilla,
    /// The Sponge schematic record: the type is `Id`, the position the int array `Pos`; the block's data is the
    /// rest (a v3 record's `Data` is flattened over it by the reader). A vanilla `id`/`x`/`y`/`z` left inside the
    /// data is the vanilla record's own type and position, not data.
    Sponge,
}

impl BlockEntityEnvelope {
    /// The keys that are the record's, never the block entity's data.
    pub fn record_keys(self) -> &'static [&'static str] {
        match self {
            BlockEntityEnvelope::Vanilla => &["id", "x", "y", "z"],
            BlockEntityEnvelope::Sponge => &["Id", "Pos", "id", "x", "y", "z"],
        }
    }

    /// The record's type id, `None` without one.
    pub fn id(self, compound: &NbtMap) -> Option<&str> {
        match self {
            BlockEntityEnvelope::Vanilla => compound.get("id").and_then(NbtValue::as_string),
            BlockEntityEnvelope::Sponge => compound.get("Id").or_else(|| compound.get("id")).and_then(NbtValue::as_string),
        }
    }

    /// The record's position (the origin when the record holds none).
    pub fn position(self, compound: &NbtMap) -> [i32; 3] {
        match self {
            BlockEntityEnvelope::Vanilla => ["x", "y", "z"].map(|key| compound.get_int(key).unwrap_or(0)),
            BlockEntityEnvelope::Sponge => match compound.get("Pos") {
                Some(NbtValue::IntArray(v)) if v.len() >= 3 => [v[0], v[1], v[2]],
                _ => [0; 3],
            },
        }
    }

    /// Split a record into a block entity: the type (`unknown` without one), the position, and the data with the
    /// record's keys removed, so file-relative positions never leak into later exports.
    pub fn decode(self, mut compound: NbtMap) -> BlockEntity {
        let id = self.id(&compound).map(str::to_owned).unwrap_or_else(|| "unknown".to_owned());
        let pos = self.position(&compound);
        let keys = self.record_keys();
        compound.retain(|k, _| !k.as_str().is_some_and(|key| keys.contains(&key)));
        BlockEntity { pos, id, nbt: compound }
    }

    /// The record of `be` at `pos` (the container's frame) under this schema: the record's keys, then the data's
    /// own keys.
    pub fn encode(self, be: &BlockEntity, pos: [i32; 3]) -> NbtMap {
        let mut map = NbtMap::with_capacity(be.nbt.len() + 4);
        match self {
            BlockEntityEnvelope::Vanilla => {
                map.insert("id".into(), NbtValue::String(be.id.clone().into()));
                for (key, value) in ["x", "y", "z"].into_iter().zip(pos) {
                    map.insert(key.into(), NbtValue::Int(value));
                }
            }
            BlockEntityEnvelope::Sponge => {
                map.insert("Id".into(), NbtValue::String(be.id.clone().into()));
                map.insert("Pos".into(), NbtValue::IntArray(pos.to_vec()));
            }
        }
        for (k, v) in be.nbt.iter() {
            map.insert(k.clone(), v.clone());
        }
        map
    }
}

/// A game block-entity record (world chunk, structure, Litematica, classic) → a block entity.
pub(crate) fn block_entity_from_nbt(compound: NbtMap) -> BlockEntity {
    BlockEntityEnvelope::Vanilla.decode(compound)
}

/// A world record's position, borrowed: preservation filters need no inventory clone.
pub fn block_entity_position(compound: &NbtMap) -> [i32; 3] {
    BlockEntityEnvelope::Vanilla.position(compound)
}

/// An entity from a vanilla entity record (`{id, Pos, ...}`), taken as it is: the id stays raw until versioned
/// conversion (a 1.10 `Pig` reaches V705 as `Pig`; `example:vehicle` keeps its namespace), and every key but the
/// record's own ([`crate::convert::ENTITY_RECORD_KEYS`]) is the opaque NBT. `None` without a string id or a
/// three-double `Pos`. A container's own spellings around the record are its reader's to map first.
pub fn entity_from_nbt(compound: &NbtMap) -> Option<Entity> {
    crate::convert::EntityRecord(compound.clone()).decode(None)
}

/// An entity as its vanilla record: `id` exactly as held (never re-namespaced), `Pos`, then its own keys.
pub(crate) fn entity_to_nbt(entity: &Entity) -> NbtMap {
    crate::convert::EntityRecord::encode(entity).0
}

pub(crate) fn doubles(v: [f64; 3]) -> NbtValue {
    NbtValue::list(vec![NbtValue::Double(v[0]), NbtValue::Double(v[1]), NbtValue::Double(v[2])])
}

pub(crate) fn int_xyz(map: &NbtMap, key: &str) -> FormatResult<[i32; 3]> {
    let inner = match map.get(key) {
        Some(NbtValue::Compound(c)) => c,
        _ => return Err(format!("missing compound {key}").into()),
    };
    let get = |k: &str| match inner.get(k) {
        Some(NbtValue::Int(v)) => Ok(*v),
        _ => Err(FormatError(format!("missing {key}.{k}"))),
    };
    Ok([get("x")?, get("y")?, get("z")?])
}

pub(crate) fn xyz_compound(v: [i32; 3]) -> NbtValue {
    let mut map = NbtMap::with_capacity(3);
    map.insert("x".into(), NbtValue::Int(v[0]));
    map.insert("y".into(), NbtValue::Int(v[1]));
    map.insert("z".into(), NbtValue::Int(v[2]));
    NbtValue::Compound(map)
}

pub(crate) fn string_at(map: &NbtMap, key: &str) -> Option<nbt::JavaString> {
    map.get(key).and_then(NbtValue::as_java_string).cloned()
}

pub(crate) fn int_at(map: &NbtMap, key: &str) -> Option<i32> {
    match map.get(key) {
        Some(NbtValue::Int(v)) => Some(*v),
        _ => None,
    }
}

pub(crate) fn long_at(map: &NbtMap, key: &str) -> Option<i64> {
    match map.get(key) {
        Some(NbtValue::Long(v)) => Some(*v),
        _ => None,
    }
}

/// The most cells an export may lay out densely (every format writes every cell of its box). A sparse scene whose
/// blocks lie far apart is refused with this reason instead of allocating its whole bounding volume.
pub const MAX_EXPORT_VOLUME: u64 = 1 << 27;

/// A schematic laid out for a writer: the content's tight box (cells, block entities and entity positions — an
/// entity outside the blocks would be dropped by Litematica on load), a palette with air at 0 and every used state
/// once, and the cells densely in index order (x fastest, then z, then y). The cells are resolved by the canonical
/// owner ([`crate::model::Cells::final_rows`]), so an erased block neither shows nor widens the box.
pub(crate) struct ExportRegion {
    pub min: [i32; 3],
    pub size: [i32; 3],
    pub palette: Vec<BlockState>,
    pub cells: Vec<u32>,
}

impl ExportRegion {
    /// Plan the box, admit it (each axis within `axis_limit`, the format's own limit, and the volume within
    /// [`MAX_EXPORT_VOLUME`]) and only then lay the cells out.
    pub fn of(schematic: &Schematic, axis_limit: i32) -> FormatResult<ExportRegion> {
        let c = &schematic.cells;
        let air: Vec<bool> = schematic.palette.iter().map(BlockState::is_air).collect();
        let rows = c.final_rows(&air);
        let mut lo = [i64::MAX; 3];
        let mut hi = [i64::MIN; 3];
        let mut grow = |p: [i64; 3]| {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        };
        for &i in &rows {
            let i = i as usize;
            grow([c.x[i], c.y[i], c.z[i]].map(i64::from));
        }
        for be in &schematic.block_entities {
            grow(be.pos.map(i64::from));
        }
        for e in &schematic.entities {
            if !e.pos.iter().all(|v| v.is_finite()) {
                return Err(FormatError(format!("entity {} has no finite position", e.id)));
            }
            // Clamped into i64 range; the admission below refuses anything outside the scene domain.
            grow(e.pos.map(|v| v.floor() as i64));
        }
        if lo[0] > hi[0] {
            return Ok(ExportRegion { min: [0; 3], size: [1; 3], palette: vec![BlockState::new("minecraft:air")], cells: vec![0] });
        }
        let bounds = crate::admission::SpatialBox::from_corners("export", lo, hi)?;
        for (axis, extent) in ["width", "height", "length"].into_iter().zip(bounds.size) {
            if extent > axis_limit {
                return Err(FormatError(format!("the export's {axis} {extent} exceeds the format's {axis_limit}")));
            }
        }
        let volume = crate::admission::admit("export volume", u64::try_from(bounds.volume()).unwrap_or(u64::MAX), MAX_EXPORT_VOLUME)?;
        let (min, size) = (bounds.min, bounds.size);
        let (w, l) = (size[0] as usize, size[2] as usize);
        let mut cells = vec![0u32; volume];
        let mut palette = vec![BlockState::new("minecraft:air")];
        // By value: a conversion can turn two palette states into one, and a writer keyed by the state's string
        // (Sponge) must not see it twice.
        let mut by_value = crate::hash::FxHashMap::<&BlockState, u32>::default();
        let mut remap = vec![u32::MAX; schematic.palette.len()];
        for &i in &rows {
            let i = i as usize;
            let s = c.state[i] as usize;
            if remap[s] == u32::MAX {
                let state = &schematic.palette[s];
                remap[s] = *by_value.entry(state).or_insert_with(|| {
                    palette.push(state.clone());
                    (palette.len() - 1) as u32
                });
            }
            let index = (c.x[i] - min[0]) as usize + (c.z[i] - min[2]) as usize * w + (c.y[i] - min[1]) as usize * w * l;
            cells[index] = remap[s];
        }
        Ok(ExportRegion { min, size, palette, cells })
    }

    pub fn volume(&self) -> usize {
        self.cells.len()
    }

    pub fn block_count(&self) -> usize {
        self.cells.iter().filter(|&&e| e != 0).count()
    }

    /// The block entities to write (each position once; the last record at a position wins).
    pub fn block_entities<'a>(&self, schematic: &'a Schematic) -> impl Iterator<Item = &'a BlockEntity> {
        let mut last = crate::hash::FxHashMap::default();
        for (i, be) in schematic.block_entities.iter().enumerate() {
            last.insert(be.pos, i);
        }
        schematic.block_entities.iter().enumerate().filter(move |(i, be)| last.get(&be.pos) == Some(i)).map(|(_, be)| be)
    }
}

/// A move of records from one block frame to another: every SEMANTIC position a saved record holds moves by
/// `delta`, named by the game's schema, never inferred from an array's shape (a four-int UUID, a `leash` holding a
/// UUID, or an opaque triple stays as it is). The one visitor for import normalization, container-local placement,
/// schematic export and world export.
///
/// Entity fields (each passenger's too, with its `Pos`): `block_pos` (`BlockAttachedEntity`), `sleeping_pos`
/// (`LivingEntity`), `home_pos` (`Mob`, `Turtle`, `Creaking`), a block-knot `leash` (`Leashable.LeashData`'s
/// `BlockPos` alternative), `beam_target` (`EndCrystal`), `hive_pos`/`flower_pos` (`Bee`), `wander_target`,
/// `bound_pos` (`Vex`), `patrol_target`, `anchor_pos` (`Phantom`), the brain's position memories (`GlobalPos`
/// and `BlockPos` ones, `MemoryModuleType`), and the pre-1.21 triples `TileX`/`TileY`/`TileZ` and
/// `SleepingX`/`SleepingY`/`SleepingZ` an older target still writes. Block-entity fields: a beehive's
/// `flower_pos` and each occupant's entity data, an end gateway's `exit_portal`, a test instance block's
/// `errors[].pos`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameShift(pub [i32; 3]);

/// The entity fields that are one `BlockPos` (`BlockPos.CODEC`, an int stream of three).
const ENTITY_BLOCK_POS_FIELDS: [&str; 10] = [
    "block_pos", "sleeping_pos", "home_pos", "beam_target", "hive_pos", "flower_pos", "wander_target", "bound_pos",
    "patrol_target", "anchor_pos",
];
/// The brain memories holding one `GlobalPos` (`{dimension, pos}`) as their value.
const GLOBAL_POS_MEMORIES: [&str; 5] = ["minecraft:home", "minecraft:job_site", "minecraft:potential_job_site", "minecraft:meeting_point", "minecraft:liked_noteblock"];
/// The brain memories holding a list of `GlobalPos` as their value.
const GLOBAL_POS_LIST_MEMORIES: [&str; 3] = ["minecraft:visited_block_positions", "minecraft:unreachable_transport_block_positions", "minecraft:sniffer_explored_positions"];
/// The brain memories holding one `BlockPos` as their value.
const BLOCK_POS_MEMORIES: [&str; 1] = ["minecraft:breeze_jump_target"];

impl FrameShift {
    /// The shift that undoes this one.
    pub fn inverse(self) -> FrameShift {
        FrameShift(self.0.map(|v| v.wrapping_neg()))
    }

    fn block(self, p: [i32; 3]) -> Option<[i32; 3]> {
        Some([p[0].checked_add(self.0[0])?, p[1].checked_add(self.0[1])?, p[2].checked_add(self.0[2])?])
    }

    /// A block position: the typed field of a record.
    pub fn block_pos(self, p: [i32; 3]) -> [i32; 3] {
        self.block(p).unwrap_or(p)
    }

    /// An entity position.
    pub fn entity_pos(self, p: [f64; 3]) -> [f64; 3] {
        [p[0] + f64::from(self.0[0]), p[1] + f64::from(self.0[1]), p[2] + f64::from(self.0[2])]
    }

    /// One `BlockPos.CODEC` value (any int-stream spelling the codec reads), rewritten in its canonical int array.
    /// A value the codec would not read, or one the shift cannot represent, stays as it is.
    fn shift_block_value(self, value: &mut NbtValue) {
        if let Some(moved) = crate::codec::fixed_ints::<3>(value).and_then(|p| self.block(p)) {
            *value = NbtValue::IntArray(moved.to_vec());
        }
    }

    fn shift_block_field(self, map: &mut NbtMap, key: &str) {
        if let Some(value) = map.get_mut(key) {
            self.shift_block_value(value);
        }
    }

    fn shift_global_pos(self, value: &mut NbtValue) {
        if let Some(global) = value.as_compound_mut() {
            self.shift_block_field(global, "pos");
        }
    }

    /// An entity's whole record: its typed position and every semantic field.
    pub fn entity(self, entity: &mut Entity) {
        entity.pos = self.entity_pos(entity.pos);
        self.entity_fields(&mut entity.nbt);
    }

    /// The semantic fields of an entity record's data (everything but its own root `Pos`), passengers included
    /// with their `Pos`.
    pub fn entity_fields(self, map: &mut NbtMap) {
        for key in ENTITY_BLOCK_POS_FIELDS {
            self.shift_block_field(map, key);
        }
        // `leash` is `Codec.xor(UUID map, BlockPos)`: only the int-stream alternative is a position.
        if let Some(leash) = map.get_mut("leash") {
            if !matches!(leash, NbtValue::Compound(_)) {
                self.shift_block_value(leash);
            }
        }
        for keys in [["TileX", "TileY", "TileZ"], ["SleepingX", "SleepingY", "SleepingZ"]] {
            if let [Some(x), Some(y), Some(z)] = keys.map(|key| map.get_int(key)) {
                if let Some(moved) = self.block([x, y, z]) {
                    for (key, value) in keys.into_iter().zip(moved) {
                        map.set_i32(key, value);
                    }
                }
            }
        }
        if let Some(memories) = map.get_map_mut("Brain").and_then(|brain| brain.get_map_mut("memories")) {
            for (key, memory) in memories.iter_mut() {
                let Some(key) = key.as_str() else { continue };
                let Some(value) = memory.as_compound_mut().and_then(|m| m.get_mut("value")) else { continue };
                if GLOBAL_POS_MEMORIES.contains(&key) {
                    self.shift_global_pos(value);
                } else if GLOBAL_POS_LIST_MEMORIES.contains(&key) {
                    if let NbtValue::List(list) = value {
                        for item in list.iter_mut() {
                            self.shift_global_pos(item);
                        }
                    }
                } else if BLOCK_POS_MEMORIES.contains(&key) {
                    self.shift_block_value(value);
                }
            }
        }
        if let Some(passengers) = map.get_list_unchecked_mut("Passengers") {
            for passenger in passengers {
                if let Some(record) = passenger.as_compound_mut() {
                    if let Some(pos) = record.get_mut("Pos") {
                        if let Some(p) = crate::codec::fixed_doubles::<3>(pos) {
                            *pos = doubles(self.entity_pos(p));
                        }
                    }
                    self.entity_fields(record);
                }
            }
        }
    }

    /// A block entity's whole record: its typed position and its data's semantic fields.
    pub fn block_entity(self, be: &mut BlockEntity) {
        be.pos = self.block_pos(be.pos);
        self.block_entity_fields(&be.id, &mut be.nbt);
    }

    /// The semantic fields of a block entity's data, chosen by its type `id`.
    pub fn block_entity_fields(self, id: &str, map: &mut NbtMap) {
        match crate::dataconverter::helpers::correct_namespace(id).as_str() {
            "minecraft:beehive" | "minecraft:bee_nest" => {
                self.shift_block_field(map, "flower_pos");
                if let Some(bees) = map.get_list_unchecked_mut("bees") {
                    for bee in bees {
                        if let Some(data) = bee.as_compound_mut().and_then(|b| b.get_map_mut("entity_data")) {
                            self.entity_fields(data);
                        }
                    }
                }
            }
            "minecraft:end_gateway" => self.shift_block_field(map, "exit_portal"),
            "minecraft:test_instance_block" => {
                if let Some(errors) = map.get_list_unchecked_mut("errors") {
                    for error in errors {
                        if let Some(error) = error.as_compound_mut() {
                            self.shift_block_field(error, "pos");
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
