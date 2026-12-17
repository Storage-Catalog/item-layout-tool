//! The chunk half of the 1.13 Flattening (`ConverterFlattenChunk.java`).
//!
//! Numeric section storage and position-dependent tile/neighbor data are converted together.
//! Work and temporary storage are bounded by one chunk, not the world's size. Unlike a palette-only
//! conversion this retains colored beds/banners, potted plants, skulls, notes and both door halves.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::flattening::{self, FILTER_ME};
use super::full_chunks_legacy::{pack_dense, packed_bits, unpack_dense};
use super::loss::{JavaException, LossKind, Severity, report_java_throw, report_loss};
use super::types::{MapExt, ValueExt};
use crate::nbt::{NbtMap, NbtValue};

const SECTION_VOLUME: usize = 4096;
const SECTION_COUNT: usize = 16;
const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];
const SKULLS: [(&str, &str); 6] = [
    ("skeleton", "skull"),
    ("wither_skeleton", "skull"),
    ("zombie", "head"),
    ("player", "head"),
    ("creeper", "head"),
    ("dragon", "head"),
];
const POTS: [(&str, i32, &str); 21] = [
    ("minecraft:air", 0, "flower_pot"),
    ("minecraft:red_flower", 0, "potted_poppy"),
    ("minecraft:red_flower", 1, "potted_blue_orchid"),
    ("minecraft:red_flower", 2, "potted_allium"),
    ("minecraft:red_flower", 3, "potted_azure_bluet"),
    ("minecraft:red_flower", 4, "potted_red_tulip"),
    ("minecraft:red_flower", 5, "potted_orange_tulip"),
    ("minecraft:red_flower", 6, "potted_white_tulip"),
    ("minecraft:red_flower", 7, "potted_pink_tulip"),
    ("minecraft:red_flower", 8, "potted_oxeye_daisy"),
    ("minecraft:yellow_flower", 0, "potted_dandelion"),
    ("minecraft:sapling", 0, "potted_oak_sapling"),
    ("minecraft:sapling", 1, "potted_spruce_sapling"),
    ("minecraft:sapling", 2, "potted_birch_sapling"),
    ("minecraft:sapling", 3, "potted_jungle_sapling"),
    ("minecraft:sapling", 4, "potted_acacia_sapling"),
    ("minecraft:sapling", 5, "potted_dark_oak_sapling"),
    ("minecraft:red_mushroom", 0, "potted_red_mushroom"),
    ("minecraft:brown_mushroom", 0, "potted_brown_mushroom"),
    ("minecraft:deadbush", 0, "potted_dead_bush"),
    ("minecraft:tallgrass", 2, "potted_fern"),
];

static AIR: LazyLock<NbtMap> = LazyLock::new(|| flattening::get_nbt_for_id(0));

fn state(name: &str, props: &[(&str, &str)]) -> NbtMap {
    let mut result = NbtMap::new();
    result.set_string("Name", name);
    if !props.is_empty() {
        let mut properties = NbtMap::new();
        for &(key, value) in props {
            properties.set_string(key, value);
        }
        result.set_map("Properties", properties);
    }
    result
}
fn name(state: &NbtMap) -> &str {
    state.get_java_string("Name").and_then(nbt::JavaString::as_str).unwrap_or("")
}
fn property<'a>(state: &'a NbtMap, key: &str) -> &'a str {
    state
        .get_map("Properties")
        .and_then(|p| p.get_java_string(key).and_then(nbt::JavaString::as_str))
        .unwrap_or("")
}
fn set_property(state: &mut NbtMap, key: &str, value: &str) {
    if state.get_map("Properties").is_none() {
        state.set_map("Properties", NbtMap::new());
    }
    state
        .get_map_mut("Properties")
        .unwrap()
        .set_string(key, value);
}
fn byte_array<'a>(map: &'a NbtMap, key: &str) -> Option<&'a [i8]> {
    match map.get(key) {
        Some(NbtValue::ByteArray(bytes)) => Some(bytes),
        _ => None,
    }
}
fn nibble(bytes: Option<&[i8]>, index: usize) -> u16 {
    bytes
        .and_then(|data| data.get(index >> 1))
        .map_or(0, |v| ((*v as u8 >> ((index & 1) * 4)) & 15) as u16)
}
fn set_nibble(bytes: &mut [i8], index: usize, value: u16) {
    let shift = (index & 1) * 4;
    bytes[index >> 1] =
        (((bytes[index >> 1] as u8) & !(15 << shift)) | (((value & 15) as u8) << shift)) as i8;
}
fn needs_fix(id: u16) -> bool {
    matches!(
        id,
        2 | 3
            | 110
            | 140
            | 144
            | 25
            | 86
            | 26
            | 176
            | 177
            | 175
            | 64
            | 71
            | 193
            | 194
            | 195
            | 196
            | 197
    )
}
fn virtual_block(id: u16) -> bool {
    matches!(
        id,
        54 | 146
            | 25
            | 26
            | 51
            | 53
            | 67
            | 108
            | 109
            | 114
            | 128
            | 134
            | 135
            | 136
            | 156
            | 163
            | 164
            | 180
            | 203
            | 55
            | 85
            | 113
            | 188
            | 189
            | 190
            | 191
            | 192
            | 93
            | 94
            | 101
            | 102
            | 160
            | 106
            | 107
            | 183
            | 184
            | 185
            | 186
            | 187
            | 132
            | 139
            | 199
    )
}
fn side_mask(index: usize) -> u8 {
    let x = index & 15;
    let z = (index >> 4) & 15;
    if z == 0 {
        if x == 15 {
            2
        } else if x == 0 {
            128
        } else {
            1
        }
    } else if z == 15 {
        if x == 0 {
            32
        } else if x == 15 {
            8
        } else {
            16
        }
    } else if x == 15 {
        4
    } else if x == 0 {
        64
    } else {
        0
    }
}

struct Section {
    data: NbtMap,
    palette: Vec<NbtMap>,
    indices: Vec<u32>,
    fixes: Vec<(u16, Vec<usize>)>,
    updates: Vec<i32>,
    has_data: bool,
}
impl Section {
    fn read(data: NbtMap, sides: &mut u8) -> Self {
        let has_data = byte_array(&data, "Blocks").is_some();
        let mut out = Self {
            data,
            palette: vec![AIR.clone()],
            indices: vec![0; SECTION_VOLUME],
            fixes: Vec::new(),
            updates: Vec::new(),
            has_data,
        };
        if !has_data {
            return out;
        }
        let mut numeric_ids = vec![u32::MAX; SECTION_VOLUME];
        numeric_ids[0] = 0;
        let blocks = byte_array(&out.data, "Blocks").unwrap();
        let meta = byte_array(&out.data, "Data");
        let add = byte_array(&out.data, "Add");
        for index in 0..SECTION_VOLUME {
            let numeric = ((blocks.get(index).copied().unwrap_or(0) as u8 as u16) << 4)
                | nibble(meta, index)
                | (nibble(add, index) << 12);
            let block = numeric >> 4;
            if needs_fix(block) {
                if let Some((_, positions)) = out.fixes.iter_mut().find(|(id, _)| *id == block) {
                    positions.push(index);
                } else {
                    out.fixes.push((block, vec![index]));
                }
            }
            if virtual_block(block) {
                let mask = side_mask(index);
                if mask == 0 {
                    out.updates.push(index as i32);
                } else {
                    *sides |= mask;
                }
            }
            let key = if numeric < 4096 { numeric as usize } else { 0 };
            let palette_id = if numeric_ids[key] != u32::MAX {
                numeric_ids[key]
            } else {
                let id = out.palette.len() as u32;
                out.palette.push(flattening::get_nbt_for_id(numeric as i32));
                numeric_ids[key] = id;
                id
            };
            out.indices[index] = palette_id;
        }
        out
    }
    fn set(&mut self, index: usize, data: NbtMap) {
        let id = self
            .palette
            .iter()
            .position(|p| p == &data)
            .unwrap_or_else(|| {
                self.palette.push(data);
                self.palette.len() - 1
            });
        self.indices[index] = id as u32;
    }
    fn finish(mut self) -> NbtMap {
        if self.has_data {
            let bits = packed_bits(self.palette.len(), 4);
            self.data.set_list(
                "Palette",
                self.palette
                    .into_iter()
                    .map(|p| {
                        NbtValue::Compound(if name(&p) == FILTER_ME {
                            AIR.clone()
                        } else {
                            p
                        })
                    })
                    .collect::<Vec<_>>(),
            );
            self.data.set_generic(
                "BlockStates",
                NbtValue::LongArray(pack_dense(&self.indices, bits)),
            );
            for key in ["Blocks", "Data", "Add"] {
                self.data.take(key);
            }
        }
        self.data
    }
}

struct Chunk {
    sections: [Option<Section>; SECTION_COUNT],
    tiles: Vec<Option<NbtMap>>,
    tile_indices: HashMap<i32, usize>,
}
impl Chunk {
    fn get(&self, index: i32) -> &NbtMap {
        if !(0..65536).contains(&index) {
            return &AIR;
        }
        self.sections[(index >> 12) as usize]
            .as_ref()
            .map(|s| &s.palette[s.indices[(index & 4095) as usize] as usize])
            .unwrap_or(&AIR)
    }
    fn set(&mut self, index: i32, state: NbtMap) {
        if (0..65536).contains(&index) {
            if let Some(section) = &mut self.sections[(index >> 12) as usize] {
                section.set((index & 4095) as usize, state);
            }
        }
    }
    fn tile(&self, index: i32) -> Option<&NbtMap> {
        self.tile_indices
            .get(&index)
            .and_then(|i| self.tiles[*i].as_ref())
    }
    fn tile_mut(&mut self, index: i32) -> Option<&mut NbtMap> {
        let i = *self.tile_indices.get(&index)?;
        self.tiles[i].as_mut()
    }
    fn remove_tile(&mut self, index: i32) -> Option<NbtMap> {
        let i = self.tile_indices.remove(&index)?;
        self.tiles[i].take()
    }
    fn fix(&mut self, id: u16, index: i32, alpha: bool) {
        match id {
            2 | 3 | 110 => {
                let expected = match id {
                    2 => "minecraft:grass_block",
                    3 => "minecraft:podzol",
                    _ => "minecraft:mycelium",
                };
                if name(self.get(index)) == expected
                    && matches!(
                        name(self.get(above(index))),
                        "minecraft:snow" | "minecraft:snow_layer"
                    )
                {
                    self.set(index, state(expected, &[("snowy", "true")]));
                }
            }
            25 => {
                if let Some(tile) = self.remove_tile(index) {
                    let note = tile.get_int("note").unwrap_or(0).clamp(0, 24).to_string();
                    self.set(
                        index,
                        state(
                            "minecraft:note_block",
                            &[
                                (
                                    "powered",
                                    if tile.get_boolean("powered").unwrap_or(false) {
                                        "true"
                                    } else {
                                        "false"
                                    },
                                ),
                                ("note", &note),
                            ],
                        ),
                    );
                }
            }
            26 => {
                if let Some(color) = self.tile(index).and_then(|t| t.get_int("color")) {
                    let current = self.get(index);
                    if (0..16).contains(&color)
                        && color != 14
                        && (property(current, "occupied") == "false"
                            || property(current, "part") == "head")
                    {
                        let mut update = current.clone();
                        update.set_string(
                            "Name",
                            format!("minecraft:{}_bed", COLORS[color as usize]),
                        );
                        self.set(index, update);
                    }
                }
            }
            64 | 71 | 193 | 194 | 195 | 196 | 197 => {
                let lower = self.get(index);
                let upper = self.get(above(index));
                if name(lower).ends_with("_door")
                    && property(lower, "half") == "lower"
                    && name(upper) == name(lower)
                {
                    let hinge = if alpha {
                        "left"
                    } else {
                        property(upper, "hinge")
                    };
                    let powered = if alpha {
                        "false"
                    } else {
                        property(upper, "powered")
                    };
                    let props = [
                        ("facing", property(lower, "facing")),
                        ("half", "lower"),
                        ("hinge", hinge),
                        ("open", property(lower, "open")),
                        ("powered", powered),
                    ];
                    let lower_update = state(name(lower), &props);
                    let mut upper_update = lower_update.clone();
                    set_property(&mut upper_update, "half", "upper");
                    // Every valid old door pair maps to one of Java's explicit DOOR_MAP states.
                    self.set(index, lower_update);
                    self.set(above(index), upper_update);
                }
            }
            86 => {
                if name(self.get(index)) == "minecraft:carved_pumpkin"
                    && matches!(
                        name(self.get(below(index))),
                        "minecraft:grass_block" | "minecraft:dirt"
                    )
                {
                    self.set(index, state("minecraft:pumpkin", &[]));
                }
            }
            140 => {
                if let Some(tile) = self.remove_tile(index) {
                    let item = tile
                        .get_java_string("Item").and_then(nbt::JavaString::as_str)
                        .map(str::to_owned)
                        .or_else(|| {
                            tile.get_int("Item")
                                .and_then(flattening::get_name_from_id)
                                .map(str::to_owned)
                        })
                        .unwrap_or_default();
                    let damage = tile.get_int("Data").unwrap_or(0);
                    let output = POTS
                        .iter()
                        .find(|(id, data, _)| *id == item && *data == damage)
                        .map(|(_, _, name)| *name)
                        .or_else(|| {
                            (item == "minecraft:cactus" && damage == 0).then_some("potted_cactus")
                        })
                        .unwrap_or("flower_pot");
                    self.set(index, state(&format!("minecraft:{output}"), &[]));
                }
            }
            144 => {
                let facing = property(self.get(index), "facing").to_owned();
                if let Some(tile) = self.tile_mut(index) {
                    let ty = tile.get_int("SkullType").unwrap_or(0);
                    let rotation = tile.get_int("Rot").unwrap_or(0);
                    for key in ["SkullType", "facing", "Rot"] {
                        tile.take(key);
                    }
                    let wall = !matches!(facing.as_str(), "up" | "down");
                    let valid = SKULLS.get(ty as usize).filter(|_| {
                        if wall {
                            matches!(facing.as_str(), "north" | "east" | "south" | "west")
                        } else {
                            (0..16).contains(&rotation)
                        }
                    });
                    let skull = if let Some(&(species, kind)) = valid {
                        if wall {
                            state(
                                &format!("minecraft:{species}_wall_{kind}"),
                                &[("facing", &facing)],
                            )
                        } else {
                            state(
                                &format!("minecraft:{species}_{kind}"),
                                &[("rotation", &rotation.to_string())],
                            )
                        }
                    } else {
                        state("minecraft:skeleton_wall_skull", &[("facing", "north")])
                    };
                    self.set(index, skull);
                }
            }
            175 => {
                let current = self.get(index);
                let lower = name(self.get(below(index)));
                if property(current, "half") == "upper"
                    && matches!(
                        lower,
                        "minecraft:sunflower"
                            | "minecraft:lilac"
                            | "minecraft:tall_grass"
                            | "minecraft:large_fern"
                            | "minecraft:rose_bush"
                            | "minecraft:peony"
                    )
                {
                    self.set(index, state(lower, &[("half", "upper")]));
                }
            }
            176 | 177 => {
                if let Some(base) = self.tile(index).and_then(|t| t.get_int("Base")) {
                    if (0..16).contains(&base) && base != 15 {
                        let current = self.get(index);
                        let key = if id == 176 { "rotation" } else { "facing" };
                        let value = property(current, key);
                        if (id == 176 && value.parse::<u8>().is_ok_and(|v| v < 16))
                            || (id == 177 && matches!(value, "north" | "south" | "west" | "east"))
                        {
                            let mut update = current.clone();
                            update.set_string(
                                "Name",
                                format!(
                                    "minecraft:{}_{}banner",
                                    COLORS[(15 - base) as usize],
                                    if id == 177 { "wall_" } else { "" }
                                ),
                            );
                            self.set(index, update);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
fn above(index: i32) -> i32 {
    if index >> 8 < 255 { index + 256 } else { -1 }
}
fn below(index: i32) -> i32 {
    if index >> 8 > 0 { index - 256 } else { -1 }
}

/// Read numeric sections (`{Y, Blocks, Data?, Add?, ...}`, `Y` in 0..16) and their tile entities (absolute
/// `x`/`y`/`z` in the chunk at `x_pos`/`z_pos`), then apply every tile- and neighbor-dependent fix
/// (`ConverterFlattenChunk`): the shared owner of both the world chunk upgrade and the classic schematic import.
/// Returns the chunk and its `UpgradeData` side mask.
fn flatten_chunk(
    sections: impl IntoIterator<Item = NbtMap>,
    tiles: impl IntoIterator<Item = NbtMap>,
    x_pos: i32,
    z_pos: i32,
    alpha: bool,
) -> (Chunk, u8) {
    let mut chunk = Chunk {
        sections: std::array::from_fn(|_| None),
        tiles: Vec::new(),
        tile_indices: HashMap::new(),
    };
    for tile in tiles {
        let x = tile.get_int("x").unwrap_or(0).wrapping_sub(x_pos.wrapping_shl(4)) & 15;
        let z = tile.get_int("z").unwrap_or(0).wrapping_sub(z_pos.wrapping_shl(4)) & 15;
        let key = tile.get_int("y").unwrap_or(0).wrapping_shl(8) | (z << 4) | x;
        if let Some(&i) = chunk.tile_indices.get(&key) {
            chunk.tiles[i] = Some(tile);
        } else {
            chunk.tile_indices.insert(key, chunk.tiles.len());
            chunk.tiles.push(Some(tile));
        }
    }
    let mut sides = 0;
    for section in sections {
        let y = section.get_int("Y").unwrap_or(0);
        if (0..16).contains(&y) {
            chunk.sections[y as usize] = Some(Section::read(section, &mut sides));
        }
    }
    for y in 0..SECTION_COUNT {
        let Some(section) = &mut chunk.sections[y] else {
            continue;
        };
        let fixes = std::mem::take(&mut section.fixes);
        for (id, positions) in fixes {
            for position in positions {
                chunk.fix(id, ((y << 12) | position) as i32, alpha);
            }
        }
    }
    (chunk, sides)
}

/// One flattened 16³ section: the states it uses and each cell's index into them, cell `(y << 8) | (z << 4) | x`.
/// A skull placeholder no tile resolved is air, as the game's chunk upgrade drops it. `updates` are the cells the
/// flattening left for the loaded chunk to re-shape (`UpgradeData.Indices`), in recorded order.
pub(crate) struct FlatSection {
    pub y: i32,
    pub palette: Vec<NbtMap>,
    pub indices: Vec<u32>,
    pub updates: Vec<i32>,
}

/// A numeric chunk column after the flattening: its sections, its (possibly edited) tile entities, and the
/// `Direction8` edge bands the loaded chunk re-shapes (`UpgradeData.Sides`).
pub(crate) struct FlatColumn {
    pub sections: Vec<FlatSection>,
    pub tiles: Vec<NbtMap>,
    pub sides: u8,
}

/// The flattening of a numeric column outside a world chunk (a classic schematic's cells and tiles, partitioned
/// into chunk columns by its reader). The neighbor-shape repairs the flattening defers (`UpgradeData`'s inside
/// cells and edge bands) come back with the column, for the loaded world to run once (`model::ChunkUpgrade`).
pub(crate) fn flatten_numeric_column(
    sections: Vec<NbtMap>,
    tiles: Vec<NbtMap>,
    x_pos: i32,
    z_pos: i32,
) -> FlatColumn {
    let (chunk, sides) = flatten_chunk(sections, tiles, x_pos, z_pos, false);
    let sections = chunk
        .sections
        .into_iter()
        .enumerate()
        .filter_map(|(y, section)| {
            let section = section.filter(|section| section.has_data)?;
            let palette = section
                .palette
                .into_iter()
                .map(|state| if name(&state) == FILTER_ME { AIR.clone() } else { state })
                .collect();
            Some(FlatSection { y: y as i32, palette, indices: section.indices, updates: section.updates })
        })
        .collect();
    FlatColumn { sections, tiles: chunk.tiles.into_iter().flatten().collect(), sides }
}

/// Whether `ConverterFlattenChunk`'s `Section.upgrade` can read a section without throwing. A section outside
/// Y 0..16 or without `Blocks` is never upgraded. `DataLayer` refuses a `Data`/`Add` array that is not 2048 bytes
/// before `Blocks[index]` is read for every index below 4096.
fn upgradable_section(section: &NbtMap) -> Result<(), (JavaException, String)> {
    if !(0..SECTION_COUNT as i32).contains(&section.get_int("Y").unwrap_or(0)) {
        return Ok(());
    }
    let Some(blocks) = byte_array(section, "Blocks") else {
        return Ok(());
    };
    for key in ["Data", "Add"] {
        if let Some(layer) = byte_array(section, key).filter(|layer| layer.len() != SECTION_VOLUME / 2) {
            return Err((JavaException::IllegalArgument, format!("section {key} holds {} bytes, not 2048", layer.len())));
        }
    }
    if blocks.len() < SECTION_VOLUME {
        return Err((JavaException::ArrayIndexOutOfBounds, format!("section Blocks holds {} bytes, not 4096", blocks.len())));
    }
    Ok(())
}

/// `ConverterFlattenChunk.convert` over a pre-1.13 chunk's `Level`.
pub(super) fn flatten(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    if level.get_list_unchecked("Sections").is_none() {
        return;
    }
    let alpha = level.get_boolean("convertedFromAlphaFormat").unwrap_or(false);
    // `UpgradeChunk` reads `getList("TileEntities", MAP)` and `getList("Sections", MAP)`; NBT lists are uniform,
    // so a list's compounds are exactly what that admission yields. Both keys are rewritten afterwards.
    let compounds = |value: Option<NbtValue>| -> Vec<NbtMap> {
        match value {
            Some(NbtValue::List(items)) => items
                .into_iter()
                .filter_map(|item| match item {
                    NbtValue::Compound(map) => Some(map),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let tiles = compounds(level.take("TileEntities"));
    let sections = compounds(level.take("Sections"));
    if let Err((exception, detail)) = sections.iter().try_for_each(upgradable_section) {
        report_java_throw(1451, exception, detail);
        return;
    }
    let (x_pos, z_pos) = (level.get_int("xPos").unwrap_or(0), level.get_int("zPos").unwrap_or(0));
    let (chunk, sides) = flatten_chunk(sections, tiles, x_pos, z_pos, alpha);
    let tiles: Vec<_> = chunk
        .tiles
        .into_iter()
        .flatten()
        .map(NbtValue::Compound)
        .collect();
    if !tiles.is_empty() {
        level.set_list("TileEntities", tiles);
    }
    let mut sections = Vec::new();
    let mut indices = NbtMap::new();
    for (y, section) in chunk.sections.into_iter().enumerate() {
        if let Some(mut section) = section {
            indices.set_generic(
                y.to_string(),
                NbtValue::IntArray(std::mem::take(&mut section.updates)),
            );
            sections.push(NbtValue::Compound(section.finish()));
        }
    }
    level.set_list("Sections", sections);
    let mut upgrade = NbtMap::new();
    upgrade.set_byte("Sides", sides as i8);
    upgrade.set_map("Indices", indices);
    level.set_map("UpgradeData", upgrade);
}

/// The legacy encoding of a palette state, including data formerly stored in a tile entity.
struct LegacyState {
    numeric: u16,
    tile: Option<NbtMap>,
}
fn reverse_state(flat: &NbtMap) -> LegacyState {
    let mut normalized = flat.clone();
    let n = name(flat);
    if let Some(bare) = n.strip_prefix("minecraft:") {
        if let Some((color, _)) = COLORS
            .iter()
            .enumerate()
            .find(|(_, color)| bare == format!("{color}_bed"))
        {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:bed");
            data.set_i32("color", color as i32);
            let facing = match property(flat, "facing") {
                "west" => 1,
                "north" => 2,
                "east" => 3,
                _ => 0,
            };
            let occupied = if property(flat, "occupied") == "true" {
                4
            } else {
                0
            };
            let half = if property(flat, "part") == "head" {
                8
            } else {
                0
            };
            return LegacyState {
                numeric: (26 << 4) | facing | occupied | half,
                tile: Some(data),
            };
        } else if let Some((color, wall)) = COLORS.iter().enumerate().find_map(|(i, color)| {
            if bare == format!("{color}_banner") {
                Some((i, false))
            } else if bare == format!("{color}_wall_banner") {
                Some((i, true))
            } else {
                None
            }
        }) {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:banner");
            data.set_i32("Base", (15 - color) as i32);
            let numeric = if wall {
                (177 << 4) | wall_facing(flat)
            } else {
                (176 << 4) | property(flat, "rotation").parse::<u16>().unwrap_or(0) & 15
            };
            return LegacyState {
                numeric,
                tile: Some(data),
            };
        } else if bare == "note_block" {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:noteblock");
            data.set_byte("note", property(flat, "note").parse().unwrap_or(0));
            data.set_bool("powered", property(flat, "powered") == "true");
            return LegacyState {
                numeric: 25 << 4,
                tile: Some(data),
            };
        } else if let Some((item, damage, _)) = POTS.iter().find(|(_, _, p)| bare == *p) {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:flower_pot");
            data.set_string("Item", *item);
            data.set_i32("Data", *damage);
            return LegacyState {
                numeric: 140 << 4,
                tile: Some(data),
            };
        } else if bare == "potted_cactus" {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:flower_pot");
            data.set_string("Item", "minecraft:cactus");
            data.set_i32("Data", 0);
            return LegacyState {
                numeric: 140 << 4,
                tile: Some(data),
            };
        } else if let Some((ty, wall)) =
            SKULLS.iter().enumerate().find_map(|(i, (species, kind))| {
                if bare == format!("{species}_{kind}") {
                    Some((i, false))
                } else if bare == format!("{species}_wall_{kind}") {
                    Some((i, true))
                } else {
                    None
                }
            })
        {
            let mut data = NbtMap::new();
            data.set_string("id", "minecraft:skull");
            data.set_byte("SkullType", ty as i8);
            let facing = if wall {
                match property(flat, "facing") {
                    "north" => 2,
                    "south" => 3,
                    "west" => 4,
                    "east" => 5,
                    _ => 2,
                }
            } else {
                1
            };
            data.set_byte(
                "Rot",
                if wall {
                    0
                } else {
                    property(flat, "rotation").parse().unwrap_or(0)
                },
            );
            return LegacyState {
                numeric: (144 << 4) | facing,
                tile: Some(data),
            };
        } else if bare == "pumpkin" {
            normalized.set_string("Name", "minecraft:carved_pumpkin");
            set_property(&mut normalized, "facing", "north");
        } else if matches!(bare, "grass_block" | "podzol" | "mycelium") {
            // Snow is a neighboring block in old chunks, not part of the metadata nibble.
            return LegacyState {
                numeric: match bare {
                    "grass_block" => 2 << 4,
                    "podzol" => (3 << 4) | 2,
                    _ => 110 << 4,
                },
                tile: None,
            };
        } else if let Some(id) = match bare {
            "oak_door" => Some(64),
            "iron_door" => Some(71),
            "spruce_door" => Some(193),
            "birch_door" => Some(194),
            "jungle_door" => Some(195),
            "acacia_door" => Some(196),
            "dark_oak_door" => Some(197),
            _ => None,
        } {
            // Old doors split orientation/open onto the lower half and hinge/power onto upper.
            let metadata = if property(flat, "half") == "upper" {
                8 | u16::from(property(flat, "hinge") == "right")
                    | (u16::from(property(flat, "powered") == "true") << 1)
            } else {
                let facing = match property(flat, "facing") {
                    "south" => 1,
                    "west" => 2,
                    "north" => 3,
                    _ => 0,
                };
                facing | (u16::from(property(flat, "open") == "true") << 2)
            };
            return LegacyState {
                numeric: (id << 4) | metadata,
                tile: None,
            };
        } else if let Some(variant) = match bare {
            "sunflower" => Some(0),
            "lilac" => Some(1),
            "tall_grass" => Some(2),
            "large_fern" => Some(3),
            "rose_bush" => Some(4),
            "peony" => Some(5),
            _ => None,
        } {
            return LegacyState {
                numeric: (175 << 4)
                    | if property(flat, "half") == "upper" {
                        8
                    } else {
                        variant
                    },
                tile: None,
            };
        }
        normalize_derived_properties(&mut normalized, bare);
    }
    // A walker can already have restored the pre-flattening spelling; normalize it before lookup.
    let numeric = flattening::flat_to_numeric(&normalized).or_else(|| {
        flattening::flatten_nbt(&normalized).and_then(|s| flattening::flat_to_numeric(&s))
    });
    match numeric {
        Some(numeric) => LegacyState {
            numeric: numeric as u16,
            tile: None,
        },
        None => {
            report_loss(
                1451,
                LossKind::FlatteningUnknownBlock,
                Severity::Loss,
                format!(
                    "Chunk palette block {n} has no pre-1.13 numeric representation; replaced with air"
                ),
            );
            LegacyState {
                numeric: 0,
                tile: None,
            }
        }
    }
}

fn wall_facing(flat: &NbtMap) -> u16 {
    match property(flat, "facing") {
        "north" => 2,
        "south" => 3,
        "west" => 4,
        "east" => 5,
        _ => 2,
    }
}

/// Restore only properties that the pre-flattening game derives from neighbors. Metadata-backed
/// properties remain intact. UpgradeData will arrange the neighbor updates when Minecraft loads.
fn normalize_derived_properties(data: &mut NbtMap, bare: &str) {
    let Some(props) = data.get_map_mut("Properties") else {
        return;
    };
    if props.get_java_string("waterlogged").and_then(nbt::JavaString::as_str) == Some("true") {
        report_loss(
            1451,
            LossKind::UnsupportedInTarget,
            Severity::Loss,
            format!("Waterlogged {bare} cannot be represented in a pre-1.13 section"),
        );
    }
    props.take("waterlogged");
    if bare.ends_with("_stairs") {
        props.set_string("shape", "straight");
    }
    if matches!(bare, "chest" | "trapped_chest") {
        props.set_string("type", "single");
    }
    if bare.ends_with("_fence_gate") {
        props.set_string("in_wall", "false");
    }
    if bare == "vine" {
        props.set_string("up", "false");
    }
    let connections = bare.ends_with("_fence")
        || matches!(
            bare,
            "iron_bars" | "glass_pane" | "tripwire" | "cobblestone_wall" | "mossy_cobblestone_wall"
        )
        || bare.ends_with("_stained_glass_pane");
    if connections || matches!(bare, "fire" | "chorus_plant") {
        for key in ["east", "west", "north", "south"] {
            props.set_string(key, "false");
        }
    }
    if bare == "redstone_wire" {
        for key in ["east", "west", "north", "south"] {
            props.set_string(key, "none");
        }
    }
    if bare == "fire" {
        props.set_string("up", "false");
    }
    if bare == "chorus_plant" {
        props.set_string("up", "false");
        props.set_string("down", "false");
    }
    if matches!(bare, "cobblestone_wall" | "mossy_cobblestone_wall") {
        props.set_string("up", "true");
    }
}

pub(super) fn reverse(data: &mut NbtMap) {
    let Some(level) = data.get_map_mut("Level") else {
        return;
    };
    let x_base = level.get_int("xPos").unwrap_or(0).wrapping_shl(4);
    let z_base = level.get_int("zPos").unwrap_or(0).wrapping_shl(4);
    let mut tiles = match level.take("TileEntities") {
        Some(NbtValue::List(v)) => v.into_iter().collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut tile_indices: HashMap<(i32, i32, i32), usize> = tiles
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let t = v.as_compound_ref()?;
            Some(((t.get_int("x")?, t.get_int("y")?, t.get_int("z")?), i))
        })
        .collect();
    if let Some(sections) = level.get_list_unchecked_mut("Sections") {
        for value in sections {
            let Some(section) = value.as_compound_mut() else {
                continue;
            };
            let Some(palette) = section.get_list_unchecked("Palette") else {
                continue;
            };
            let states: Vec<_> = palette
                .iter()
                .map(|p| {
                    p.as_compound_ref()
                        .map(reverse_state)
                        .unwrap_or(LegacyState {
                            numeric: 0,
                            tile: None,
                        })
                })
                .collect();
            if states.is_empty() {
                continue;
            }
            let bits = packed_bits(states.len(), 4);
            let words = match section.get("BlockStates") {
                Some(NbtValue::LongArray(words)) => words.as_slice(),
                _ => &[],
            };
            let decoded = unpack_dense(words, SECTION_VOLUME, bits);
            let y_base = section.get_int("Y").unwrap_or(0).wrapping_shl(4);
            let mut blocks = vec![0i8; SECTION_VOLUME];
            let mut meta = vec![0i8; SECTION_VOLUME / 2];
            let mut add = vec![0i8; SECTION_VOLUME / 2];
            let mut has_add = false;
            for index in 0..SECTION_VOLUME {
                let palette_index = if words.is_empty() {
                    0
                } else {
                    decoded[index] as usize
                };
                let Some(state) = states.get(palette_index) else {
                    continue;
                };
                blocks[index] = (state.numeric >> 4) as i8;
                set_nibble(&mut meta, index, state.numeric);
                set_nibble(&mut add, index, state.numeric >> 12);
                has_add |= state.numeric >> 12 != 0;
                if let Some(template) = &state.tile {
                    let x = x_base.wrapping_add((index & 15) as i32);
                    let y = y_base.wrapping_add((index >> 8) as i32);
                    let z = z_base.wrapping_add(((index >> 4) & 15) as i32);
                    if let Some(&at) = tile_indices.get(&(x, y, z)) {
                        if let Some(existing) = tiles[at].as_compound_mut() {
                            for (key, value) in template.iter() {
                                if key.as_str() != Some("id") {
                                    existing.set_generic(key.clone(), value.clone());
                                }
                            }
                        }
                    } else {
                        let mut tile = template.clone();
                        tile.set_i32("x", x);
                        tile.set_i32("y", y);
                        tile.set_i32("z", z);
                        tile_indices.insert((x, y, z), tiles.len());
                        tiles.push(NbtValue::Compound(tile));
                    }
                }
            }
            section.take("Palette");
            section.take("BlockStates");
            section.set_generic("Blocks", NbtValue::ByteArray(blocks));
            section.set_generic("Data", NbtValue::ByteArray(meta));
            if has_add {
                section.set_generic("Add", NbtValue::ByteArray(add));
            } else {
                section.take("Add");
            }
        }
    }
    if !tiles.is_empty() {
        level.set_list("TileEntities", tiles);
    }
    level.take("UpgradeData");
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chunk(blocks: &[(usize, u16)], tiles: Vec<NbtMap>) -> NbtMap {
        let mut ids = vec![0i8; 4096];
        let mut meta = vec![0i8; 2048];
        for &(at, numeric) in blocks {
            ids[at] = (numeric >> 4) as i8;
            set_nibble(&mut meta, at, numeric);
        }
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_generic("Blocks", NbtValue::ByteArray(ids));
        section.set_generic("Data", NbtValue::ByteArray(meta));
        let mut level = NbtMap::new();
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        level.set_list(
            "TileEntities",
            tiles
                .into_iter()
                .map(NbtValue::Compound)
                .collect::<Vec<_>>(),
        );
        let mut root = NbtMap::new();
        root.set_map("Level", level);
        root
    }
    /// `ConverterFlattenChunk` throws for a nibble array that is not 2048 bytes and for `Blocks` shorter than 4096,
    /// so the chunk is refused; an out-of-range section is never upgraded and refuses nothing.
    #[test]
    fn sections_the_flattening_cannot_read_refuse_the_chunk() {
        use super::super::loss::{run_checked, ConversionError};
        for (key, bytes, exception) in [
            ("Data", 2047, JavaException::IllegalArgument),
            ("Add", 4096, JavaException::IllegalArgument),
            ("Blocks", 4095, JavaException::ArrayIndexOutOfBounds),
        ] {
            let mut root = chunk(&[], vec![]);
            let level = root.get_map_mut("Level").unwrap();
            let section = level.get_list_unchecked_mut("Sections").unwrap()[0].as_compound_mut().unwrap();
            section.set_generic(key, NbtValue::ByteArray(vec![0; bytes]));
            let refused = run_checked(|| flatten(&mut root));
            assert!(
                matches!(refused, Err(ConversionError::JavaThrows { version: 1451, exception: e, .. }) if e == exception),
                "{key}: {refused:?}"
            );
        }
        let mut root = chunk(&[], vec![]);
        let section = root.get_map_mut("Level").unwrap().get_list_unchecked_mut("Sections").unwrap()[0]
            .as_compound_mut()
            .unwrap();
        section.set_byte("Y", 16);
        section.set_generic("Blocks", NbtValue::ByteArray(vec![0; 1]));
        assert!(run_checked(|| flatten(&mut root)).is_ok());
    }
    fn read(root: &NbtMap, index: usize) -> NbtMap {
        let s = root.get_map("Level").unwrap().get_list_unchecked("Sections").unwrap()[0]
            .as_compound_ref()
            .unwrap();
        let palette = s.get_list_unchecked("Palette").unwrap();
        let Some(NbtValue::LongArray(words)) = s.get("BlockStates") else {
            panic!()
        };
        palette[unpack_dense(words, 4096, packed_bits(palette.len(), 4))[index] as usize]
            .as_compound_ref()
            .unwrap()
            .clone()
    }
    fn tile(index: usize, id: &str) -> NbtMap {
        let mut t = NbtMap::new();
        t.set_string("id", id);
        t.set_i32("x", (index & 15) as i32);
        t.set_i32("y", (index >> 8) as i32);
        t.set_i32("z", ((index >> 4) & 15) as i32);
        t
    }
    #[test]
    fn numeric_storage_and_virtual_boundary_updates() {
        let mut root = chunk(&[(0, 54 << 4), (17, 55 << 4), (100, 1 << 4)], vec![]);
        flatten(&mut root);
        assert_eq!(name(&read(&root, 100)), "minecraft:stone");
        let upgrade = root
            .get_map("Level")
            .unwrap()
            .get_map("UpgradeData")
            .unwrap();
        assert_eq!(upgrade.get_int("Sides"), Some(-128));
        assert_eq!(
            upgrade.get_map("Indices").unwrap().get("0"),
            Some(&NbtValue::IntArray(vec![17]))
        );
    }
    #[test]
    fn contextual_tiles_and_neighbors_flatten_together() {
        let mut note = tile(17, "minecraft:noteblock");
        note.set_i32("note", 30);
        note.set_bool("powered", true);
        let mut pot = tile(18, "minecraft:flower_pot");
        pot.set_i32("Item", 6);
        pot.set_i32("Data", 4);
        let mut skull = tile(19, "minecraft:skull");
        skull.set_i32("SkullType", 3);
        skull.set_i32("Rot", 11);
        let mut banner = tile(20, "minecraft:banner");
        banner.set_i32("Base", 1);
        let mut bed = tile(21, "minecraft:bed");
        bed.set_i32("color", 11);
        let mut root = chunk(
            &[
                (17, 25 << 4),
                (18, 140 << 4),
                (19, (144 << 4) | 1),
                (20, 176 << 4),
                (21, 26 << 4),
                (22, 2 << 4),
                (278, 78 << 4),
                (23, (64 << 4) | 4),
                (279, (64 << 4) | 11),
            ],
            vec![note, pot, skull, banner, bed],
        );
        flatten(&mut root);
        assert_eq!(property(&read(&root, 17), "note"), "24");
        assert_eq!(name(&read(&root, 18)), "minecraft:potted_acacia_sapling");
        assert_eq!(name(&read(&root, 19)), "minecraft:player_head");
        assert_eq!(property(&read(&root, 19), "rotation"), "11");
        assert_eq!(name(&read(&root, 20)), "minecraft:red_banner");
        assert_eq!(name(&read(&root, 21)), "minecraft:blue_bed");
        assert_eq!(property(&read(&root, 22), "snowy"), "true");
        for at in [23, 279] {
            let door = read(&root, at);
            assert_eq!(property(&door, "hinge"), "right");
            assert_eq!(property(&door, "powered"), "true");
            assert_eq!(property(&door, "open"), "true");
        }
        let tiles = root
            .get_map("Level")
            .unwrap()
            .get_list_unchecked("TileEntities")
            .unwrap();
        assert_eq!(tiles.len(), 3);
        let skull = tiles[0].as_compound_ref().unwrap();
        assert!(!skull.has_key("SkullType"));
        assert!(!skull.has_key("Rot"));
    }
    #[test]
    fn dense_storage_straddles_word_boundaries() {
        let indices: Vec<u32> = (0..4096).map(|i| (i % 31) as u32).collect();
        let words = pack_dense(&indices, 5);
        let decoded = unpack_dense(&words, 4096, 5);
        for (i, v) in indices.into_iter().enumerate() {
            assert_eq!(decoded[i], v);
        }
    }
    #[test]
    fn reverse_reconstitutes_removed_tiles() {
        let mut note = tile(17, "minecraft:noteblock");
        note.set_i32("note", 19);
        note.set_bool("powered", true);
        let mut pot = tile(18, "minecraft:flower_pot");
        pot.set_string("Item", "minecraft:cactus");
        pot.set_i32("Data", 0);
        let mut root = chunk(&[(17, 25 << 4), (18, 140 << 4)], vec![note, pot]);
        flatten(&mut root);
        reverse(&mut root);
        let level = root.get_map("Level").unwrap();
        let tiles = level.get_list_unchecked("TileEntities").unwrap();
        assert_eq!(tiles.len(), 2);
        assert_eq!(
            tiles[0].as_compound_ref().unwrap().get_int("note"),
            Some(19)
        );
        assert_eq!(
            tiles[1].as_compound_ref().unwrap().get_java_string("Item").and_then(nbt::JavaString::as_str),
            Some("minecraft:cactus")
        );
        flatten(&mut root);
        assert_eq!(property(&read(&root, 17), "note"), "19");
        assert_eq!(name(&read(&root, 18)), "minecraft:potted_cactus");
    }

    #[test]
    fn reverse_preserves_the_two_halves_of_doors_and_tall_flowers() {
        let mut root = chunk(
            &[
                (17, (64 << 4) | 4),
                (273, (64 << 4) | 11),
                (18, (175 << 4) | 1),
                (274, (175 << 4) | 8),
                (19, 2 << 4),
                (275, 78 << 4),
            ],
            vec![],
        );
        flatten(&mut root);
        let before: Vec<_> = [17, 273, 18, 274, 19, 275]
            .into_iter()
            .map(|index| read(&root, index))
            .collect();
        let (_, report) = super::super::loss::run_reverse(|| reverse(&mut root));
        assert!(report.is_empty(), "{}", report.summary());
        flatten(&mut root);
        for (index, expected) in [17, 273, 18, 274, 19, 275].into_iter().zip(before) {
            assert_eq!(read(&root, index), expected, "position {index}");
        }
    }

    #[test]
    fn colored_tiles_restore_original_metadata_without_losing_authored_fields() {
        let mut skull = tile(17, "minecraft:skull");
        skull.set_i32("SkullType", 4);
        skull.set_i32("Rot", 7);
        skull.set_string("CustomName", "authored");
        let mut bed = tile(18, "minecraft:bed");
        bed.set_i32("color", 5);
        let mut banner = tile(19, "minecraft:banner");
        banner.set_i32("Base", 4);
        banner.set_string("CustomName", "banner");
        let mut root = chunk(
            &[
                (17, (144 << 4) | 1),
                (18, (26 << 4) | 10),
                (19, (177 << 4) | 4),
            ],
            vec![skull, bed, banner],
        );
        flatten(&mut root);
        let before: Vec<_> = [17, 18, 19]
            .into_iter()
            .map(|index| read(&root, index))
            .collect();
        reverse(&mut root);
        let tiles = root
            .get_map("Level")
            .unwrap()
            .get_list_unchecked("TileEntities")
            .unwrap();
        assert_eq!(
            tiles[0].as_compound_ref().unwrap().get_java_string("CustomName").and_then(nbt::JavaString::as_str),
            Some("authored")
        );
        assert_eq!(
            tiles[2].as_compound_ref().unwrap().get_java_string("CustomName").and_then(nbt::JavaString::as_str),
            Some("banner")
        );
        flatten(&mut root);
        for (index, expected) in [17, 18, 19].into_iter().zip(before) {
            assert_eq!(read(&root, index), expected, "position {index}");
        }
    }

    #[test]
    fn invalid_skull_placeholder_is_not_written_as_a_block_identifier() {
        let mut root = chunk(&[(17, (144 << 4) | 1)], vec![]);
        flatten(&mut root);
        assert_eq!(name(&read(&root, 17)), "minecraft:air");
    }

    #[test]
    fn connection_properties_do_not_make_legacy_blocks_disappear_on_reverse() {
        for (name, props, block) in [
            (
                "minecraft:oak_fence",
                vec![
                    ("east", "true"),
                    ("west", "true"),
                    ("north", "false"),
                    ("south", "false"),
                ],
                85,
            ),
            (
                "minecraft:redstone_wire",
                vec![
                    ("east", "side"),
                    ("west", "up"),
                    ("north", "none"),
                    ("south", "none"),
                    ("power", "11"),
                ],
                55,
            ),
            (
                "minecraft:oak_stairs",
                vec![
                    ("facing", "east"),
                    ("half", "bottom"),
                    ("shape", "outer_left"),
                ],
                53,
            ),
        ] {
            let (_, report) = super::super::loss::run_reverse(|| {
                let legacy = reverse_state(&state(name, &props));
                assert_eq!(legacy.numeric >> 4, block, "{name}");
            });
            assert!(report.is_empty(), "{}", report.summary());
        }
    }
}
