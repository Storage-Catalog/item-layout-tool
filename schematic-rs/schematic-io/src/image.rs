//! THE IMPORT PRODUCT: a schematic as the world's own layout — the game's paletted containers, one per 16³ section
//! that holds a block, the same columns as the WorldImage's `STATES`/`SECTIONS`/`SectionPalette`/`SectionWords`
//! (plans/FLUX2_WORLD_IMAGE_DESIGN.md §3.2, §3.11) — so seeding a world from it is a copy. sim-wasm writes it out as
//! the ORIGIN image (`sim_core::image::origin`, `FXOI`) with the sections as they are packed here.
//!
//! What an import does to the decoded file:
//! - air (`air`/`cave_air`/`void_air`, after conversion) is not a block;
//! - everything is shifted so the lowest occupied cell is the origin (blocks only; entities, block entities and
//!   every semantic position their records hold move with them, [`crate::formats::FrameShift`]);
//! - a block entity is kept only on a block, the last record at a position winning;
//! - a later cell at a position replaces an earlier one, a later air cell erasing it ([`crate::model::Cells::final_rows`]).
//!
//! Section packing is the image rule: `bits = ceil(log2(paletteCount))` (0 for a single-value section, which has no
//! words), entries a little-endian bit stream over u32 words that may span two words, local index
//! `(y << 8) | (z << 4) | x`. Sections are sorted by `(sx, sy, sz)`.

use crate::dataconverter::LossReport;
use crate::model::{BlockEntity, BlockState, Entity, Schematic};

/// Cells in a section.
pub const SECTION_VOLUME: usize = 4096;
/// u32 words per bit of entry width (4096 / 32).
pub const WORDS_PER_BIT: usize = 128;

/// `ceil(log2(count))`, 0 for one state.
pub fn bits_for(count: usize) -> u32 {
    let mut bits = 0;
    while (1usize << bits) < count {
        bits += 1;
    }
    bits
}

/// One section's paletted container.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub key: [i32; 3],
    pub bits: u32,
    /// Indices into [`SchematicImage::states`] (0 = air).
    pub palette: Vec<u32>,
    pub words: Vec<u32>,
    pub non_air: u32,
}

impl Section {
    /// The palette entry at local index `li`.
    #[inline]
    pub fn entry(&self, li: usize) -> u32 {
        if self.bits == 0 {
            return 0;
        }
        let bit = li * self.bits as usize;
        let word = bit >> 5;
        let shift = bit & 31;
        let mask = (1u32 << self.bits) - 1;
        let low = self.words[word] >> shift;
        if shift + self.bits as usize <= 32 {
            low & mask
        } else {
            (low | (self.words[word + 1] << (32 - shift))) & mask
        }
    }

    /// The state index at local index `li`.
    #[inline]
    pub fn state(&self, li: usize) -> u32 {
        self.palette[self.entry(li) as usize]
    }
}

/// An imported schematic.
#[derive(Clone, Debug)]
pub struct SchematicImage {
    pub name: Option<nbt::JavaString>,
    /// The data version the content is at.
    pub data_version: i32,
    /// `max + 1` of the shifted blocks on each axis (at least 1).
    pub size: [i32; 3],
    /// Index 0 is air; every other state once.
    pub states: Vec<BlockState>,
    pub sections: Vec<Section>,
    /// On blocks only, sorted as the blocks are (y, then z, then x).
    pub block_entities: Vec<BlockEntity>,
    pub entities: Vec<Entity>,
    pub block_count: u32,
    pub losses: LossReport,
    /// The chunks' deferred upgrades in the image's frame, in the order init runs them; an inside cell the image
    /// holds no block at is left out (re-shaping air changes nothing, and nothing can fill it before its turn).
    pub upgrades: Vec<crate::model::ChunkUpgrade>,
}

#[inline]
fn local_index(x: i32, y: i32, z: i32) -> usize {
    (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize
}

impl SchematicImage {
    /// Build from a decoded (and converted) schematic.
    pub fn from_schematic(schematic: Schematic, data_version: i32, losses: LossReport) -> SchematicImage {
        Self::from_schematic_at(schematic, data_version, losses, None)
    }

    /// An explicit source origin keeps cropped-world air margins and coordinate mappings stable.
    pub fn from_schematic_at(schematic: Schematic, data_version: i32, losses: LossReport, origin: Option<[i32; 3]>) -> SchematicImage {
        let Schematic { meta, palette, cells, block_entities, entities, upgrades, .. } = schematic;
        // The output palette: air at 0, every non-air state once (a conversion can make two states one).
        let mut states = vec![BlockState::new("minecraft:air")];
        let mut index = crate::hash::FxHashMap::<&BlockState, u32>::default();
        let remap: Vec<u32> = palette
            .iter()
            .map(|s| {
                if s.is_air() {
                    return 0;
                }
                *index.entry(s).or_insert_with(|| {
                    states.push(s.clone());
                    (states.len() - 1) as u32
                })
            })
            .collect();
        drop(index);
        // The final block at each position (a later write wins, a later air write erasing), then the origin
        // shift: the lowest occupied cell on each axis.
        let air: Vec<bool> = remap.iter().map(|&state| state == 0).collect();
        let mut rows = cells.final_rows(&air);
        let mut min = [i32::MAX; 3];
        for &i in &rows {
            let i = i as usize;
            min[0] = min[0].min(cells.x[i]);
            min[1] = min[1].min(cells.y[i]);
            min[2] = min[2].min(cells.z[i]);
        }
        if rows.is_empty() {
            min = [0; 3];
        }
        if let Some(origin) = origin { min = origin; }
        let frame = crate::formats::FrameShift(min.map(i32::wrapping_neg));
        let shift = |x: i32, y: i32, z: i32| frame.block_pos([x, y, z]);
        // Rows grouped by section (each position is one row now).
        let key_of = |i: usize| {
            let p = shift(cells.x[i], cells.y[i], cells.z[i]);
            [p[0] >> 4, p[1] >> 4, p[2] >> 4]
        };
        rows.sort_by_key(|&i| key_of(i as usize));
        let mut sections: Vec<Section> = Vec::new();
        let mut scratch = vec![0u32; SECTION_VOLUME];
        let mut local_of = vec![u32::MAX; states.len()];
        let mut size = [1i32; 3];
        let mut start = 0;
        while start < rows.len() {
            let key = key_of(rows[start] as usize);
            let mut end = start;
            scratch.fill(0);
            while end < rows.len() && key_of(rows[end] as usize) == key {
                let i = rows[end] as usize;
                let p = shift(cells.x[i], cells.y[i], cells.z[i]);
                for a in 0..3 {
                    size[a] = size[a].max(p[a] + 1);
                }
                scratch[local_index(p[0], p[1], p[2])] = remap[cells.state[i] as usize];
                end += 1;
            }
            sections.push(pack_section(key, &scratch, &mut local_of));
            start = end;
        }
        drop(rows);
        let block_count = sections.iter().map(|s| s.non_air).sum();
        // Block entities on blocks, the last record at a position winning, in block order.
        let section_at: crate::hash::FxHashMap<[i32; 3], usize> = sections.iter().enumerate().map(|(i, s)| (s.key, i)).collect();
        let solid = |p: [i32; 3]| {
            section_at.get(&[p[0] >> 4, p[1] >> 4, p[2] >> 4]).is_some_and(|&s| sections[s].state(local_index(p[0], p[1], p[2])) != 0)
        };
        let mut last = crate::hash::FxHashMap::<[i32; 3], usize>::default();
        for (i, be) in block_entities.iter().enumerate() {
            last.insert(be.pos, i);
        }
        let mut kept: Vec<BlockEntity> = block_entities
            .into_iter()
            .enumerate()
            .filter(|(i, be)| last.get(&be.pos) == Some(i))
            .map(|(_, mut be)| {
                frame.block_entity(&mut be);
                be
            })
            .filter(|be| solid(be.pos))
            .collect();
        kept.sort_by_key(|be| (be.pos[1], be.pos[2], be.pos[0]));
        let entities = entities
            .into_iter()
            .map(|mut e| {
                e.assert_disjoint_ownership();
                // The canonical boundary reads the type as the game does (`Identifier.tryParse`): a bare or
                // `:`-prefixed path takes the default namespace, any other namespace is kept.
                e.id = crate::dataconverter::helpers::correct_namespace(&e.id);
                frame.entity(&mut e);
                e
            })
            .collect();
        let upgrades = upgrades
            .into_iter()
            .map(|upgrade| {
                let corner = frame.block_pos([upgrade.corner[0], 0, upgrade.corner[1]]);
                let cells = upgrade.cells.into_iter().map(|p| frame.block_pos(p)).filter(|&p| solid(p)).collect();
                crate::model::ChunkUpgrade { corner: [corner[0], corner[2]], sides: upgrade.sides, cells }
            })
            .filter(|upgrade| upgrade.sides != 0 || !upgrade.cells.is_empty())
            .collect();
        SchematicImage { name: meta.name, data_version, size, states, sections, block_entities: kept, entities, block_count, losses, upgrades }
    }
}

/// Pack one dense section of state indices into its paletted container (`local_of` is scratch, all `u32::MAX`
/// on entry and on return).
fn pack_section(key: [i32; 3], dense: &[u32], local_of: &mut [u32]) -> Section {
    let mut palette: Vec<u32> = Vec::new();
    let mut entries = vec![0u32; SECTION_VOLUME];
    let mut non_air = 0;
    for (li, &state) in dense.iter().enumerate() {
        if state != 0 {
            non_air += 1;
        }
        let mut local = local_of[state as usize];
        if local == u32::MAX {
            local = palette.len() as u32;
            local_of[state as usize] = local;
            palette.push(state);
        }
        entries[li] = local;
    }
    for &state in &palette {
        local_of[state as usize] = u32::MAX;
    }
    let bits = bits_for(palette.len());
    let mut words = vec![0u32; bits as usize * WORDS_PER_BIT];
    if bits > 0 {
        for (li, &value) in entries.iter().enumerate() {
            let bit = li * bits as usize;
            let word = bit >> 5;
            let shift = bit & 31;
            words[word] |= value << shift;
            if shift + bits as usize > 32 {
                words[word + 1] |= value >> (32 - shift);
            }
        }
    }
    Section { key, bits, palette, words, non_air }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cells, Metadata};

    #[test]
    fn shifts_dedupes_and_packs() {
        let mut cells = Cells::default();
        cells.push(10, 64, -3, 1);
        cells.push(11, 64, -3, 2);
        cells.push(10, 64, -3, 2); // replaces the first
        cells.push(40, 70, 20, 0); // air
        let schematic = Schematic {
            meta: Metadata { name: Some("t".into()), ..Metadata::default() },
            block_data_version: None,
            palette: vec![BlockState::new("minecraft:air"), BlockState::new("minecraft:stone"), BlockState::new("minecraft:dirt")],
            cells,
            block_entities: vec![
                BlockEntity { pos: [11, 64, -3], id: "a".into(), nbt: Default::default() },
                BlockEntity { pos: [12, 64, -3], id: "on air".into(), nbt: Default::default() },
            ],
            entities: vec![Entity { id: "minecraft:pig".into(), pos: [10.5, 65.0, -2.5], nbt: Default::default(), placement: None }],
            upgrades: Vec::new(),
        };
        let image = SchematicImage::from_schematic(schematic, 4790, LossReport::default());
        assert_eq!(image.size, [2, 1, 1]);
        assert_eq!(image.block_count, 2);
        assert_eq!(image.sections.len(), 1);
        let s = &image.sections[0];
        assert_eq!(image.states[s.state(local_index(0, 0, 0)) as usize].name, "minecraft:dirt");
        assert_eq!(image.states[s.state(local_index(1, 0, 0)) as usize].name, "minecraft:dirt");
        assert_eq!(s.state(local_index(2, 0, 0)), 0);
        assert_eq!(image.block_entities.len(), 1);
        assert_eq!(image.block_entities[0].pos, [1, 0, 0]);
        assert_eq!(image.entities[0].pos, [0.5, 1.0, 0.5]);
    }
}
