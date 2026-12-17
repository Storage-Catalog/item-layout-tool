//! The decoded schematic, columnar: one palette of block states and the cells as parallel columns (x, y, z, palette
//! index), with block entities and entities as records carrying their NBT. Readers emit air rows only where they
//! may erase an earlier write ([`Cells::final_rows`] resolves them).
//!
//! No reader keeps a dense grid past its own loop: a 13M-cell `.litematic` region with 534k blocks becomes 534k
//! rows (16 bytes each), with no per-cell JavaScript object or retained dense array.

use crate::hash::FxHashMap;
use crate::nbt::NbtMap;

/// A block state: a name and its properties, kept sorted by key when the source sorts them (`from_nbt` readers);
/// a Sponge palette string's order is kept as written.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlockState {
    pub name: String,
    pub properties: Vec<(String, String)>,
}

/// The names that are air: a cell in one of these states is not a block.
pub const AIR_NAMES: [&str; 3] = ["minecraft:air", "minecraft:cave_air", "minecraft:void_air"];

impl BlockState {
    pub fn new(name: impl Into<String>) -> BlockState {
        BlockState { name: name.into(), properties: Vec::new() }
    }

    pub fn is_air(&self) -> bool {
        AIR_NAMES.contains(&self.name.as_str())
    }

    pub fn property(&self, key: &str) -> Option<&str> {
        self.properties.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn set_property(&mut self, key: &str, value: &str) {
        match self.properties.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.to_owned(),
            None => self.properties.push((key.to_owned(), value.to_owned())),
        }
    }

    pub fn sort_properties(&mut self) {
        self.properties.sort_by(|a, b| a.0.cmp(&b.0));
    }

    /// `name[k=v,...]` (properties in their stored order) — the Sponge palette key.
    pub fn to_block_string(&self) -> String {
        if self.properties.is_empty() {
            return self.name.clone();
        }
        let mut s = String::with_capacity(self.name.len() + 16 * self.properties.len());
        s.push_str(&self.name);
        s.push('[');
        for (i, (k, v)) in self.properties.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(k);
            s.push('=');
            s.push_str(v);
        }
        s.push(']');
        s
    }
}

/// A block entity at a block position: its type id and its inner NBT, without the file record's id/position keys.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockEntity {
    pub pos: [i32; 3],
    pub id: String,
    pub nbt: NbtMap,
}

/// A mobile entity: its type id (raw as the file wrote it until versioned conversion; the canonical image holds
/// the parsed identifier), its position and its NBT. The typed fields own the record keys
/// [`crate::convert::ENTITY_RECORD_KEYS`]; the NBT holds every other key.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub id: String,
    pub pos: [f64; 3],
    pub nbt: NbtMap,
    /// A structure container's placement of the record, applied after versioned conversion and then cleared.
    pub placement: Option<crate::convert::StructurePlacement>,
}

impl Entity {
    /// The record-ownership invariant: no key owned by a typed field also lives in the opaque NBT.
    pub fn assert_disjoint_ownership(&self) {
        debug_assert!(
            crate::convert::ENTITY_RECORD_KEYS
                .iter()
                .all(|key| !self.nbt.contains_key(key)),
            "entity {} holds a typed record key in its opaque NBT",
            self.id
        );
    }
}

/// What a file says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub name: Option<nbt::JavaString>,
    pub author: Option<nbt::JavaString>,
    pub description: Option<nbt::JavaString>,
    /// Milliseconds since the epoch.
    pub created: Option<i64>,
    pub modified: Option<i64>,
    /// The Minecraft data version the content is written for (the conversion's source).
    pub data_version: Option<i32>,
}

/// The cells, as columns: row `i` is the block at `(x[i], y[i], z[i])` in palette state `state[i]`. Rows are in
/// file order; a later row at the same position replaces an earlier one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cells {
    pub x: Vec<i32>,
    pub y: Vec<i32>,
    pub z: Vec<i32>,
    pub state: Vec<u32>,
}

impl Cells {
    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }

    #[inline]
    pub fn push(&mut self, x: i32, y: i32, z: i32, state: u32) {
        self.x.push(x);
        self.y.push(y);
        self.z.push(z);
        self.state.push(state);
    }

    pub fn reserve(&mut self, n: usize) {
        self.x.reserve(n);
        self.y.reserve(n);
        self.z.reserve(n);
        self.state.reserve(n);
    }

    /// THE canonical cell owner: the rows that hold the final block at their position, sorted by position
    /// `(x, y, z)`. The last write at a position owns it, an air write included, and only afterwards are air
    /// owners dropped, so stone followed by air at one cell leaves no block. `air[state]` says which palette
    /// states are air. Every consumer (the import image, an export region) resolves writes here.
    pub fn final_rows(&self, air: &[bool]) -> Vec<u32> {
        let mut rows: Vec<u32> = (0..self.len() as u32).collect();
        // Stable: rows at one position keep file order, so the last of each run is the last write.
        rows.sort_by_key(|&i| {
            let i = i as usize;
            (self.x[i], self.y[i], self.z[i])
        });
        let same = |a: u32, b: u32| {
            let (a, b) = (a as usize, b as usize);
            self.x[a] == self.x[b] && self.y[a] == self.y[b] && self.z[a] == self.z[b]
        };
        let mut out = Vec::with_capacity(rows.len());
        for (k, &row) in rows.iter().enumerate() {
            if rows.get(k + 1).is_some_and(|&next| same(row, next)) {
                continue;
            }
            if !air[self.state[row as usize] as usize] {
                out.push(row);
            }
        }
        out
    }
}

/// One chunk's deferred block upgrade, as the game's `UpgradeData` holds it after an old chunk's conversion: the
/// Flattening records the cells whose shape depends on neighbors it cannot see yet (a fence, a wire, a stair, a chest
/// pair) instead of fixing them, and the loaded chunk re-shapes them once (`UpgradeData.upgrade`). `corner` is the
/// chunk's minimum block (x, z); `sides` its `Direction8` edge-band bitmask (`UpgradeData.Sides`, bit = ordinal);
/// `cells` the inside positions in the game's order (section index ascending, then each section's recorded order).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChunkUpgrade {
    pub corner: [i32; 2],
    pub sides: u8,
    pub cells: Vec<[i32; 3]>,
}

/// A decoded schematic.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schematic {
    pub meta: Metadata,
    /// The data version the BLOCK STATES are at when it differs from `meta.data_version` (a classic schematic's
    /// blocks come out of the Flattening table at 1450 while its records are 1.12.2's).
    pub block_data_version: Option<i32>,
    pub palette: Vec<BlockState>,
    pub cells: Cells,
    pub block_entities: Vec<BlockEntity>,
    pub entities: Vec<Entity>,
    /// The chunks' deferred upgrades, in the order they run (empty unless the cells came out of a numeric chunk).
    pub upgrades: Vec<ChunkUpgrade>,
}

/// Builds a deduplicated palette while a reader runs: a state's index is assigned on first sight.
#[derive(Default)]
pub struct PaletteBuilder {
    pub states: Vec<BlockState>,
    index: FxHashMap<BlockState, u32>,
}

impl PaletteBuilder {
    pub fn intern(&mut self, state: BlockState) -> u32 {
        if let Some(&i) = self.index.get(&state) {
            return i;
        }
        let i = self.states.len() as u32;
        self.index.insert(state.clone(), i);
        self.states.push(state);
        i
    }
}
