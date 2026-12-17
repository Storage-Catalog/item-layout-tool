//! One interpretation of a saved terrain chunk for map reads, selected import and preservation-aware writes.
use super::constants::*;
use crate::{
    dataconverter::types::{MapExt, ValueExt},
    formats,
    model::{BlockState, Schematic},
    nbt::{NbtMap, NbtValue, binary},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMode {
    Surface,
    Below,
    Slice,
}
#[derive(Clone, Debug)]
pub struct Section {
    pub y: i32,
    pub palette: Vec<BlockState>,
    pub entries: Vec<u16>,
}
impl Section {
    fn index(&self, x: usize, y: usize, z: usize) -> usize {
        self.entries[(y << 8) | (z << 4) | x] as usize
    }
    pub fn state(&self, x: usize, y: usize, z: usize) -> &BlockState {
        &self.palette[self.index(x, y, z)]
    }
}
/// The chunk root's layout at one data version: before [`FLAT_CHUNK_DATA_VERSION`] the terrain is the root's
/// `Level` compound; from it the root IS the terrain (`SerializableChunkData.parse` reads `xPos` and `sections`
/// from the root), and a key named `Level` there is an opaque extension, never another schema's root. The block
/// states inside follow [`crate::formats::BlockStateSchema`] at the same version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkLayout {
    pub version: i32,
}

impl ChunkLayout {
    /// The layout every pre-1.13 chunk has.
    pub const LEGACY: ChunkLayout = ChunkLayout { version: MIN_WORLD_DATA_VERSION };

    pub const fn at(version: i32) -> ChunkLayout {
        ChunkLayout { version }
    }

    pub const fn level_wrapped(self) -> bool {
        self.version < FLAT_CHUNK_DATA_VERSION
    }

    /// The terrain compound of `root` (a wrapped root without its `Level` is read as the terrain itself).
    pub fn terrain(self, root: &NbtMap) -> &NbtMap {
        match root.get_map("Level") {
            Some(level) if self.level_wrapped() => level,
            _ => root,
        }
    }

    /// The terrain compound of `root`, mutably.
    pub fn terrain_mut(self, root: &mut NbtMap) -> &mut NbtMap {
        if self.level_wrapped() && root.get_map("Level").is_some() {
            return root.get_map_mut("Level").unwrap();
        }
        root
    }
}

/// External world metadata supplies the context Mojang's chunk fixes require.
/// It is injected only for conversion and is never part of the saved terrain.
#[derive(Clone, Copy)]
pub struct ConversionContext<'a> {
    pub dimension: &'a str,
    pub generator: &'a str,
}
pub struct Chunk {
    pub root: NbtMap,
    pub version: i32,
    pub x: i32,
    pub z: i32,
    pub sections: BTreeMap<i32, Section>,
}
impl Chunk {
    pub fn read(bytes: &[u8], compression: u8, preview: bool) -> Result<Self, String> {
        let bytes = super::compression::decode(bytes, compression)?;
        let (_, mut root) = binary::read_compound_projected_bounded(
            &bytes,
            |path| {
                if !preview {
                    return true;
                }
                !path.last().and_then(|s| s.as_str()).is_some_and(|s| {
                    matches!(
                        s,
                        "block_entities"
                            | "TileEntities"
                            | "entities"
                            | "Entities"
                            | "structures"
                            | "Structures"
                            | "BlockLight"
                            | "SkyLight"
                    )
                })
            },
            MAX_NBT_HEAP_BYTES,
        )
        .map_err(|e| e.to_string())?;
        if preview && root.get_int("DataVersion").unwrap_or(99) < MIN_PALETTED_DATA_VERSION {
            // Old numeric states depend on block-entity colors/skulls/pots.
            // Re-read only this historical schema with tile data included;
            // modern map tiles keep their lightweight palette-only projection.
            root = binary::read_compound_projected_bounded(
                &bytes,
                |path| {
                    !path.last().and_then(|s| s.as_str()).is_some_and(|s| {
                        matches!(
                            s,
                            "entities"
                                | "Entities"
                                | "structures"
                                | "Structures"
                                | "BlockLight"
                                | "SkyLight"
                        )
                    })
                },
                MAX_NBT_HEAP_BYTES,
            )
            .map_err(|e| e.to_string())?
            .1;
        }
        Self::from_root(root)
    }
    pub fn from_root(root: NbtMap) -> Result<Self, String> {
        let version = super::source_version(&root, super::UNVERSIONED_DATA_VERSION, "world chunk")?;
        // The retained root always stays in its source schema. Only numeric
        // chunks need a bounded palette projection in order to browse/edit.
        let mut projection;
        let (parsed, layout) = if version < MIN_PALETTED_DATA_VERSION {
            projection = root.clone();
            crate::dataconverter::registry::convert_data(
                crate::dataconverter::registry::ConversionType::Chunk,
                &mut projection,
                version,
                MIN_PALETTED_DATA_VERSION,
            )?;
            (&projection, ChunkLayout::at(MIN_PALETTED_DATA_VERSION))
        } else {
            (&root, ChunkLayout::at(version))
        };
        let data = layout.terrain(parsed);
        let x = data.get_int("xPos").ok_or("chunk has no xPos")?;
        let z = data.get_int("zPos").ok_or("chunk has no zPos")?;
        if x.abs_diff(0) > 1_875_000 || z.abs_diff(0) > 1_875_000 {
            return Err("chunk position exceeds the game border".into());
        }
        let mut sections = BTreeMap::new();
        for raw in data
            .get_list_unchecked("sections")
            .or_else(|| data.get_list_unchecked("Sections"))
            .unwrap_or(&[])
        {
            let raw = raw.as_compound_ref().ok_or("invalid chunk section")?;
            let y = raw.get_int("Y").ok_or("section has no Y")?;
            if i8::try_from(y).is_err() {
                return Err("section Y exceeds the supported game range".into());
            }
            let (palette, words) = if let Some(states) = raw.get_map("block_states") {
                (states.get_list_unchecked("palette"), states.get("data"))
            } else {
                (raw.get_list_unchecked("Palette"), raw.get("BlockStates"))
            };
            let Some(palette) = palette else {
                continue;
            }; // light-only section
            if version < NESTED_STATES_DATA_VERSION
                && !matches!(words, Some(NbtValue::LongArray(_)))
            {
                // Legacy section loading (and V2832) requires both fields,
                // including singleton palettes. Missing packed words are an
                // empty/light-only section, not 4096 copies of palette[0].
                continue;
            }
            if palette.is_empty() || palette.len() > 4096 {
                return Err("invalid section palette length".into());
            }
            let palette = palette
                .iter()
                .map(|v| match v {
                    NbtValue::String(id) => id
                        .as_str()
                        .map(BlockState::new)
                        .ok_or("invalid state identifier".into()),
                    NbtValue::Compound(map) => {
                        formats::block_state_from_nbt(map, version).ok_or("invalid block state".into())
                    }
                    _ => Err("invalid block-state palette entry".into()),
                })
                .collect::<Result<Vec<_>, String>>()?;
            let entries = PackedLayout::block_states(version.max(MIN_PALETTED_DATA_VERSION)).unpack(words, palette.len(), 4096)?;
            if sections
                .insert(
                    y,
                    Section {
                        y,
                        palette,
                        entries,
                    },
                )
                .is_some()
            {
                return Err("duplicate section Y".into());
            }
        }
        Ok(Self {
            root,
            version,
            x,
            z,
            sections,
        })
    }
    /// Consume the source projection before simulation admission. The full
    /// typed chunk walk owns palette, tile, entity, biome and tick conversion;
    /// callers must not apply those converters again to individual records.
    pub fn into_converted(mut self, context: ConversionContext<'_>) -> Result<Self, String> {
        use crate::dataconverter::{
            CANONICAL_DATA_VERSION,
            registry::{ConversionType, convert_data},
        };
        if self.version == CANONICAL_DATA_VERSION {
            return Ok(self);
        }
        let mut extra = NbtMap::new();
        extra.set_string("dimension", context.dimension);
        extra.set_string("generator", context.generator);
        self.root.set_map("__context", extra);
        convert_data(
            ConversionType::Chunk,
            &mut self.root,
            self.version,
            CANONICAL_DATA_VERSION,
        )?;
        self.root.take("__context");
        self.root.set_i32("DataVersion", CANONICAL_DATA_VERSION);
        Self::from_root(self.root)
    }
    pub fn palette_version(&self) -> i32 {
        self.version.max(MIN_PALETTED_DATA_VERSION)
    }
    pub fn fully_generated(&self) -> bool {
        if self.version >= crate::dataconverter::version::CHUNK_NOISE_BIOMES_VERSION {
            fn text(value: Option<&NbtValue>) -> Option<&str> {
                value.and_then(ValueExt::as_java_string).and_then(nbt::JavaString::as_str)
            }
            return match text(self.data().get("status")) {
                Some("full" | "minecraft:full") => true,
                // A chunk 26.4 upgraded (`MoveNoiseBiomesFix`) waits only to fill its per-block biomes: its terrain and
                // content are finished, and the older schemas the simulation reads have no per-block biomes.
                Some("noise_biomes" | "minecraft:noise_biomes") => self.data().get_map("retrogen").is_some_and(|retrogen| {
                    matches!(text(retrogen.get("target_status")), Some("full" | "minecraft:full"))
                        && retrogen.get_boolean("has_below_zero_retrogen") != Some(true)
                        && retrogen.get_list_unchecked("statuses_to_rerun").is_some_and(|rerun| {
                            rerun.iter().all(|status| matches!(text(Some(status)), Some("biomes" | "minecraft:biomes")))
                        })
                }),
                _ => false,
            };
        }
        match self.data().get_java_string("Status").and_then(nbt::JavaString::as_str) {
            Some("full" | "minecraft:full") => true,
            Some("fullchunk") => self.version < FULL_STATUS_VERSION,
            Some("postprocessed") => self.version < FULLCHUNK_STATUS_VERSION,
            // Before the 1.13 status field, population flags own completion.
            None if self.version < STATUS_CHUNK_DATA_VERSION => {
                self.data().get_boolean("TerrainPopulated") == Some(true)
            }
            _ => false,
        }
    }
    pub fn data(&self) -> &NbtMap {
        ChunkLayout::at(self.version).terrain(&self.root)
    }
    pub fn surface(
        &self,
        mode: MapMode,
        cap: i32,
        min_y: i32,
        max_y: i32,
    ) -> (Vec<BlockState>, Vec<u16>, Vec<i32>) {
        let air = BlockState::new("minecraft:air");
        let mut palette = vec![air.clone()];
        let mut index = crate::hash::FxHashMap::default();
        index.insert(air, 0u16);
        let mut normalized: BTreeMap<i32, Vec<(BlockState, bool)>> = BTreeMap::new();
        let mut pixels = vec![0; 256];
        let mut heights = vec![min_y.saturating_sub(1); 256];
        // WORLD_SURFACE starts the column walk below, read only where the game trusts it: 26.4.1 clears the final
        // heightmaps of every chunk saved before V5138 (26.4 saved empty ones), so an older chunk's map may be too low
        // and hide the surface. Without a map the section cursor starts at the top.
        let hint = (self.version >= crate::dataconverter::version::CLEARED_HEIGHTMAPS_VERSION)
            .then(|| self.data().get_map("Heightmaps").and_then(|m| m.get("WORLD_SURFACE")))
            .flatten()
            .and_then(|v| {
                PackedLayout { version: self.version, minimum_bits: 1 }
                    .unpack(Some(v), (max_y - min_y + 1).max(2) as usize, 256)
                    .ok()
            });
        for z in 0..16 {
            for x in 0..16 {
                let at = z * 16 + x;
                let top = if mode == MapMode::Surface {
                    hint.as_ref()
                        .map_or(max_y - 1, |h| (min_y + h[at] as i32 - 1).min(max_y - 1))
                } else {
                    cap.min(max_y - 1)
                };
                for (&sy, section) in self.sections.range(..=top.div_euclid(16)).rev() {
                    let high = top.min(sy * 16 + 15);
                    let low = min_y.max(sy * 16);
                    if high < low {
                        continue;
                    }
                    if mode == MapMode::Slice && cap.div_euclid(16) != sy {
                        break;
                    }
                    for y in (low..=high).rev() {
                        if mode == MapMode::Slice && y != cap {
                            break;
                        }
                        // Preview and import use the same versioned converter. Convert each visited section
                        // palette once, while the retained source palettes remain available for preservation.
                        let states = normalized.entry(sy).or_insert_with(|| {
                            let mut projection = Schematic::default();
                            projection.palette = section.palette.clone();
                            projection.meta.data_version = Some(self.palette_version());
                            // A palette the converters refuse is previewed as its source states.
                            let _ = crate::convert::convert_to(
                                &mut projection,
                                crate::dataconverter::CANONICAL_DATA_VERSION,
                            );
                            projection
                                .palette
                                .into_iter()
                                .map(|state| {
                                    let hidden = mode != MapMode::Slice
                                        && (state.is_air()
                                            || super::map_color::is_invisible(&state));
                                    (state, hidden)
                                })
                                .collect()
                        });
                        let (state, hidden) =
                            &states[section.index(x, y.rem_euclid(16) as usize, z)];
                        if *hidden {
                            continue;
                        }
                        let n = *index.entry(state.clone()).or_insert_with(|| {
                            palette.push(state.clone());
                            (palette.len() - 1) as u16
                        });
                        pixels[at] = n;
                        heights[at] = y;
                        break;
                    }
                    if pixels[at] != 0 || mode == MapMode::Slice {
                        break;
                    }
                }
            }
        }
        (palette, pixels, heights)
    }
}
/// A packed index array's layout at one data version (`BitStorage`/`SimpleBitStorage`): the entry width (the
/// palette's ceil-log2, at least `minimum_bits`), the word padding (from [`PADDED_WORD_DATA_VERSION`] an entry never
/// spans two longs) and the singleton representation — before [`NESTED_STATES_DATA_VERSION`] a section's
/// `BlockStates` is stored for a one-state palette too, at the minimum width (256 longs for 4 bits); from it a
/// one-state container stores no words. The reader, the writer and the preview consume this one owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedLayout {
    pub version: i32,
    pub minimum_bits: usize,
}

impl PackedLayout {
    /// A section's block states (at least 4 bits).
    pub const fn block_states(version: i32) -> PackedLayout {
        PackedLayout { version, minimum_bits: 4 }
    }

    fn padded(self) -> bool {
        self.version >= PADDED_WORD_DATA_VERSION
    }

    /// The entry width for `count` palette entries; 0 when the layout stores no words.
    pub fn bits(self, count: usize) -> usize {
        if count <= 1 && self.version >= NESTED_STATES_DATA_VERSION {
            return 0;
        }
        ((usize::BITS - count.saturating_sub(1).leading_zeros()) as usize).max(self.minimum_bits)
    }

    fn word_count(self, bits: usize, cells: usize) -> usize {
        if self.padded() { cells.div_ceil(64 / bits) } else { (cells * bits).div_ceil(64) }
    }

    /// The width a padded array of `len` words was actually stored at when it is wider than the palette needs —
    /// Lithium's chunks (`V2832.fixLithiumChunks`), which the game's own upgrade repairs before reading.
    fn stored_width(self, len: usize, bits: usize, cells: usize) -> Option<usize> {
        if !self.padded() || len == 0 {
            return None;
        }
        let per = cells.div_ceil(len);
        let stored = if (1..=64).contains(&per) { 64 / per } else { return None };
        (stored > bits && stored <= 32 && len == cells.div_ceil(64 / stored)).then_some(stored)
    }

    /// Pack `entries` for a palette of `count` states.
    pub fn pack(self, entries: &[u16], count: usize) -> Vec<i64> {
        let bits = self.bits(count);
        if bits == 0 {
            return Vec::new();
        }
        let padded = self.padded();
        let per = 64 / bits;
        let mut words = vec![0u64; self.word_count(bits, entries.len())];
        for (i, &v) in entries.iter().enumerate() {
            let (w, s) = if padded { (i / per, (i % per) * bits) } else { (i * bits / 64, i * bits % 64) };
            words[w] |= (v as u64) << s;
            if !padded && s + bits > 64 {
                words[w + 1] |= (v as u64) >> (64 - s);
            }
        }
        words.into_iter().map(|v| v as i64).collect()
    }

    /// Unpack `cells` entries for a palette of `count` states. The word count must be the layout's for that
    /// width (a legacy one-state section's included), or a wider padded width the game's upgrade repairs.
    pub fn unpack(self, words: Option<&NbtValue>, count: usize, cells: usize) -> Result<Vec<u16>, String> {
        let bits = self.bits(count);
        if bits == 0 {
            return Ok(vec![0; cells]);
        }
        if bits > 16 {
            return Err("palette exceeds 16-bit indices".into());
        }
        let NbtValue::LongArray(words) = words.ok_or("missing packed palette words")? else {
            return Err("palette data is not a long array".into());
        };
        let expected = self.word_count(bits, cells);
        let bits = if words.len() == expected {
            bits
        } else {
            self.stored_width(words.len(), bits, cells).ok_or_else(|| format!("palette word count {} != {expected}", words.len()))?
        };
        let padded = self.padded();
        let per = 64 / bits;
        let mask = (1u64 << bits) - 1;
        let mut out = Vec::with_capacity(cells);
        for i in 0..cells {
            let (word, shift) = if padded { (i / per, (i % per) * bits) } else { (i * bits / 64, i * bits % 64) };
            let mut v = (words[word] as u64) >> shift;
            if !padded && shift + bits > 64 {
                v |= (words[word + 1] as u64) << (64 - shift);
            }
            let v = (v & mask) as usize;
            if v >= count {
                return Err("palette index outside palette".into());
            }
            out.push(v as u16);
        }
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_section_coordinates_that_cannot_round_trip_through_the_saved_byte() {
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", crate::dataconverter::CANONICAL_DATA_VERSION);
        root.set_i32("xPos", 0);
        root.set_i32("zPos", 0);
        let mut section = NbtMap::new();
        section.set_i32("Y", 128);
        root.set_list("sections", vec![NbtValue::Compound(section)]);
        assert!(Chunk::from_root(root).is_err());
    }
    #[test]
    fn preview_normalizes_old_palettes_without_mutating_retained_source() {
        let chunk = Chunk {
            root: NbtMap::new(),
            version: 2529,
            x: 0,
            z: 0,
            sections: BTreeMap::from([(
                0,
                Section {
                    y: 0,
                    palette: vec![BlockState::new("minecraft:grass_path")],
                    entries: vec![0; 4096],
                },
            )]),
        };
        let (palette, pixels, heights) = chunk.surface(MapMode::Surface, 15, 0, 16);
        assert_eq!(palette[pixels[0] as usize].name, "minecraft:dirt_path");
        assert_eq!(heights[0], 15);
        assert_eq!(chunk.sections[&0].palette[0].name, "minecraft:grass_path");
    }
    /// 26.4 could save a finished chunk with an empty WORLD_SURFACE map (every column at the bottom), which 26.4.1's
    /// V5138 fix drops. The preview reads the map only from chunks saved since V5138, so an older chunk's surface is
    /// found by the section cursor.
    #[test]
    fn preview_ignores_the_world_surface_map_of_chunks_saved_before_5138() {
        let chunk_at = |version: i32| {
            let mut heightmaps = NbtMap::new();
            heightmaps.set_generic(
                "WORLD_SURFACE",
                NbtValue::LongArray(PackedLayout { version, minimum_bits: 1 }.pack(&[0; 256], 17)),
            );
            let mut root = NbtMap::new();
            root.set_map("Heightmaps", heightmaps);
            let entries = (0..4096).map(|index| u16::from(index >> 8 <= 5)).collect();
            Chunk {
                root,
                version,
                x: 0,
                z: 0,
                sections: BTreeMap::from([(
                    0,
                    Section { y: 0, palette: vec![BlockState::new("minecraft:air"), BlockState::new("minecraft:stone")], entries },
                )]),
            }
        };
        let (palette, pixels, heights) = chunk_at(5136).surface(MapMode::Surface, 15, 0, 16);
        assert_eq!(palette[pixels[0] as usize].name, "minecraft:stone");
        assert_eq!(heights[0], 5);
        // From 26.4.1 the map is the game's own, and it is read.
        let (_, pixels, heights) = chunk_at(5141).surface(MapMode::Surface, 15, 0, 16);
        assert_eq!((pixels[0], heights[0]), (0, -1));
    }
    #[test]
    fn packed_widths_round_trip() {
        for version in [1451, 2529, 4790, 5006] {
            for n in [1, 2, 17, 33, 129, 4096] {
                let layout = PackedLayout::block_states(version);
                let entries: Vec<_> = (0..4096).map(|i| (i % n) as u16).collect();
                let words = NbtValue::LongArray(layout.pack(&entries, n));
                assert_eq!(layout.unpack(Some(&words), n, 4096).unwrap(), entries);
            }
        }
    }
    /// WM-002: from the flattened layout the root IS the terrain; an extension compound named `Level` there is
    /// opaque and never another schema's root.
    #[test]
    fn a_modern_chunks_level_key_is_an_opaque_extension() {
        let mut extension = NbtMap::new();
        extension.set_i32("xPos", 7);
        extension.set_i32("zPos", 7);
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", crate::dataconverter::CANONICAL_DATA_VERSION);
        root.set_i32("xPos", 1);
        root.set_i32("zPos", -2);
        root.set_map("Level", extension);
        let chunk = Chunk::from_root(root).unwrap();
        assert_eq!((chunk.x, chunk.z), (1, -2));
        assert_eq!(chunk.data().get_int("xPos"), Some(1));
        assert!(ChunkLayout::at(2841).level_wrapped() && !ChunkLayout::at(2842).level_wrapped());
    }
    #[test]
    fn invalid_palette_is_refused() {
        assert!(PackedLayout::block_states(4790).unpack(None, 2, 4096).is_err());
    }
    /// WM-001: before nested block states a one-state section is stored at the 4-bit minimum (256 longs); from
    /// them it stores no words. The reader holds a legacy singleton to that length too.
    #[test]
    fn a_singleton_section_is_stored_as_its_version_lays_it_out() {
        for version in [1451, 2586] {
            let layout = PackedLayout::block_states(version);
            assert_eq!(layout.pack(&[0; 4096], 1), vec![0; 256], "{version}");
            assert!(layout.unpack(Some(&NbtValue::LongArray(Vec::new())), 1, 4096).is_err(), "{version}");
        }
        assert!(PackedLayout::block_states(NESTED_STATES_DATA_VERSION).pack(&[0; 4096], 1).is_empty());
    }
    /// WM-003: a padded section stored wider than its palette needs (Lithium's 5 bits for two states, 342 longs)
    /// is read at its stored width, as the game's upgrade repairs it, instead of refusing the chunk.
    #[test]
    fn a_wider_padded_section_is_read_at_its_stored_width() {
        let wide = PackedLayout { version: 2730, minimum_bits: 5 };
        let entries: Vec<u16> = (0..4096).map(|i| (i % 2) as u16).collect();
        let words = wide.pack(&entries, 2);
        assert_eq!(words.len(), 342);
        assert_eq!(PackedLayout::block_states(2730).unpack(Some(&NbtValue::LongArray(words)), 2, 4096).unwrap(), entries);
    }
    #[test]
    fn numeric_world_preview_uses_tile_context_and_keeps_source_records() {
        let mut block_ids = vec![0; 4096];
        block_ids[0] = 140u8 as i8;
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_generic("Blocks", NbtValue::ByteArray(block_ids));
        section.set_generic("Data", NbtValue::ByteArray(vec![0; 2048]));
        let mut pot = NbtMap::new();
        pot.set_string("id", "minecraft:flower_pot");
        pot.set_string("Item", "minecraft:red_flower");
        pot.set_i32("Data", 4);
        for axis in ["x", "y", "z"] {
            pot.set_i32(axis, 0);
        }
        let mut level = NbtMap::new();
        level.set_i32("xPos", 0);
        level.set_i32("zPos", 0);
        level.set_bool("TerrainPopulated", true);
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        level.set_list("TileEntities", vec![NbtValue::Compound(pot)]);
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", 1343);
        root.set_map("Level", level);
        let bytes = binary::write_compound("", &root, binary::Endian::Big).unwrap();
        for preview in [false, true] {
            let chunk = Chunk::read(&bytes, 3, preview).unwrap();
            assert_eq!(chunk.version, 1343);
            assert_eq!(chunk.palette_version(), 1451);
            assert!(chunk.fully_generated());
            assert_eq!(
                chunk.sections[&0].state(0, 0, 0).name,
                "minecraft:potted_red_tulip"
            );
            assert!(chunk.data().get_list_unchecked("TileEntities").is_some());
            let canonical = chunk
                .into_converted(ConversionContext {
                    dimension: "minecraft:overworld",
                    generator: "minecraft:noise",
                })
                .unwrap();
            assert_eq!(
                canonical.version,
                crate::dataconverter::CANONICAL_DATA_VERSION
            );
            assert!(!canonical.root.has_key("__context"));
            assert_eq!(
                canonical.sections[&0].state(0, 0, 0).name,
                "minecraft:potted_red_tulip"
            );
        }
    }
    #[test]
    fn missing_legacy_singleton_words_match_chunk_conversion_air_semantics() {
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        let mut state = NbtMap::new();
        state.set_string("Name", "minecraft:stone");
        section.set_list("Palette", vec![NbtValue::Compound(state)]);
        let mut level = NbtMap::new();
        level.set_i32("xPos", 0);
        level.set_i32("zPos", 0);
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", 2529);
        root.set_map("Level", level);
        let chunk = Chunk::from_root(root).unwrap();
        assert!(chunk.sections.is_empty());
        let canonical = chunk
            .into_converted(ConversionContext {
                dimension: "minecraft:the_nether",
                generator: "minecraft:noise",
            })
            .unwrap();
        assert!(
            canonical
                .sections
                .values()
                .all(|section| section.palette.iter().all(BlockState::is_air))
        );
    }
}
