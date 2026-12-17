//! Bounded import projection. One typed conversion owns every selected chunk;
//! cells remain native columns and unselected source files are never decoded.
use super::{
    chunk::{Chunk, ConversionContext},
    constants::*,
};
use crate::{
    dataconverter::{
        CANONICAL_DATA_VERSION,
        registry::{ConversionType, convert_data},
        types::{MapExt, ValueExt},
    },
    formats,
    image::SchematicImage,
    model::{ChunkUpgrade, PaletteBuilder, Schematic},
    nbt::{NbtMap, NbtValue},
};
#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: [i32; 3],
    pub max: [i32; 3],
}
impl Bounds {
    pub fn contains(&self, p: [i32; 3]) -> bool {
        (0..3).all(|a| p[a] >= self.min[a] && p[a] <= self.max[a])
    }
    pub fn contains_entity(&self, p: [f64; 3]) -> bool {
        (0..3).all(|a| {
            p[a].is_finite() && p[a] >= self.min[a] as f64 && p[a] < (self.max[a] as f64 + 1.0)
        })
    }
    pub fn validate(&self) -> Result<(), String> {
        if (0..3).any(|a| self.max[a] < self.min[a])
            || self.max[1] as i64 - self.min[1] as i64 >= 384
            || [0, 2]
                .into_iter()
                .any(|a| self.max[a] as i64 - self.min[a] as i64 >= 131072)
        {
            return Err("selection exceeds simulator coordinate or height limits".into());
        }
        let chunks = (self.max[0].div_euclid(16) as i64 - self.min[0].div_euclid(16) as i64 + 1)
            * (self.max[2].div_euclid(16) as i64 - self.min[2].div_euclid(16) as i64 + 1);
        if chunks > MAX_SELECTED_CHUNKS as i64 {
            return Err("selection exceeds chunk budget".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct SavedTick {
    pub pos: [i32; 3],
    pub id: String,
    pub delay: i32,
    pub priority: i32,
    pub fluid: bool,
}
/// Where a selected entity's source record is saved: the chunk, the list holding it (the chunk's own `Entities`
/// before 1.17's separate entity storage, or the separate entity container), and its index in that list. A world
/// copy's ownership names records by location, never by saved UUID alone: two records saved with one UUID are two
/// records, and only the one the import admitted is the simulation's to rewrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntityLocation {
    pub chunk: [i32; 2],
    pub separate: bool,
    pub index: usize,
}
impl EntityLocation {
    /// The storage path spelling the association's signatures use: `entities/<x>/<z>` or `region/<x>/<z>`.
    pub fn path(&self) -> String {
        let kind = if self.separate { "entities" } else { "region" };
        format!("{kind}/{}/{}", self.chunk[0], self.chunk[1])
    }
    /// The inverse of [`Self::path`], with the record's index.
    pub fn parse(path: &str, index: usize) -> Option<Self> {
        let mut parts = path.split('/');
        let separate = match parts.next()? {
            "entities" => true,
            "region" => false,
            _ => return None,
        };
        let x = parts.next()?.parse().ok()?;
        let z = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { chunk: [x, z], separate, index })
    }
}
pub struct Selection {
    pub image: SchematicImage,
    /// Each of `image.entities`' source location, in the same order.
    pub entity_sources: Vec<EntityLocation>,
    pub ticks: Vec<SavedTick>,
}
pub fn import(
    name: &str,
    bounds: Bounds,
    context: ConversionContext<'_>,
    chunks: impl IntoIterator<Item = Result<(Chunk, Option<NbtMap>), String>>,
) -> Result<Selection, String> {
    bounds.validate()?;
    let mut scene = Schematic::default();
    scene.meta.name = Some(name.into());
    scene.meta.data_version = Some(CANONICAL_DATA_VERSION);
    let mut palette = PaletteBuilder::default();
    let mut ticks = Vec::new();
    let mut entity_count = 0;
    let mut entity_sources = Vec::new();
    let mut losses = crate::dataconverter::LossReport::default();
    for chunk in chunks {
        let (chunk, entities) = chunk?;
        if chunk.version > crate::dataconverter::DATACONVERTER_FORWARD_MAX {
            return Err("world chunk is newer than this application's audited converters".into());
        }
        if !chunk.fully_generated() {
            return Err("selection contains an unfinished generation chunk; finish generating it in Minecraft first".into());
        }
        let source_version = chunk.version;
        let chunk = chunk.into_converted(context)?;
        let mut part = Schematic::default();
        part.meta.data_version = Some(CANONICAL_DATA_VERSION);
        for section in chunk.sections.values() {
            let first = part.palette.len() as u32;
            part.palette.extend(section.palette.iter().cloned());
            for (li, &index) in section.entries.iter().enumerate() {
                let state = &section.palette[index as usize];
                if state.is_air() {
                    continue;
                }
                let p = [
                    chunk.x * 16 + (li & 15) as i32,
                    section.y * 16 + (li >> 8) as i32,
                    chunk.z * 16 + ((li >> 4) & 15) as i32,
                ];
                if bounds.contains(p) {
                    part.cells.push(p[0], p[1], p[2], first + index as u32);
                }
            }
        }
        if let Some(upgrade) = chunk_upgrade(&chunk, &bounds) {
            scene.upgrades.push(upgrade);
        }
        for raw in chunk
            .data()
            .get_list_unchecked("block_entities")
            .or_else(|| chunk.data().get_list_unchecked("TileEntities"))
            .unwrap_or(&[])
        {
            let be = formats::block_entity_from_nbt(
                raw.as_compound_ref().ok_or("invalid block entity")?.clone(),
            );
            if bounds.contains(be.pos) {
                part.block_entities.push(be);
            }
        }
        // Saved ticks are relative delays. A selected origin's timeline starts at zero.
        for (key, old, fluid) in [
            ("block_ticks", "TileTicks", false),
            ("fluid_ticks", "LiquidTicks", true),
        ] {
            for raw in chunk
                .data()
                .get_list_unchecked(key)
                .or_else(|| chunk.data().get_list_unchecked(old))
                .unwrap_or(&[])
            {
                // `SavedTick.codec` under the list codec's partial result: `x`/`y`/`z`/`t`/`p` are `Codec.INT`
                // (any number's `intValue()`, so `-0.1f` is 0 and `-3.5` is -3), and a record the codec refuses is
                // dropped, never the selection.
                let Some(raw) = raw.as_compound_ref() else { continue };
                let int = |key: &str| raw.get(key).and_then(crate::codec::int);
                let (Some(x), Some(y), Some(z), Some(delay), Some(priority)) = (int("x"), int("y"), int("z"), int("t"), int("p")) else {
                    continue;
                };
                let pos = [x, y, z];
                if !bounds.contains(pos) {
                    continue;
                }
                // The saved tick's type reads as an identifier (`Identifier.tryParse`): a bare or `:`-prefixed
                // path takes the default namespace.
                let Some(id) = raw.get_java_string("i").and_then(nbt::JavaString::as_str) else { continue };
                let id = crate::dataconverter::helpers::correct_namespace(id);
                // Pre-flattening worlds schedule fluids as block ticks in
                // the shared TileTicks list. The modern simulator has separate
                // schedulers, so classify them from their converted identity.
                let fluid = fluid
                    || (source_version < MIN_PALETTED_DATA_VERSION
                        && matches!(
                            id.as_str(),
                            "minecraft:water"
                                | "minecraft:flowing_water"
                                | "minecraft:lava"
                                | "minecraft:flowing_lava"
                        ));
                ticks.push(SavedTick {
                    pos: std::array::from_fn(|a| pos[a] - bounds.min[a]),
                    id,
                    delay,
                    // `TickPriority.byValue`: a value past either end is that end.
                    priority: priority.clamp(-3, 3),
                    fluid,
                });
            }
        }
        let mapped: Vec<_> = part
            .palette
            .into_iter()
            .map(|s| palette.intern(s))
            .collect();
        for i in 0..part.cells.len() {
            scene.cells.push(
                part.cells.x[i],
                part.cells.y[i],
                part.cells.z[i],
                mapped[part.cells.state[i] as usize],
            );
        }
        scene.block_entities.extend(part.block_entities);
        for (index, raw) in chunk
            .data()
            .get_list_unchecked("entities")
            .or_else(|| chunk.data().get_list_unchecked("Entities"))
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let location = EntityLocation { chunk: [chunk.x, chunk.z], separate: false, index };
            if add_entity(
                raw,
                chunk.version,
                &bounds,
                &mut scene,
                &mut losses,
                &mut entity_count,
            )? {
                entity_sources.push(location);
            }
        }
        if let Some(mut entities) = entities {
            // `EntityStorage` reads an unversioned container at the default -1 (`upgradeChunkTag`).
            let version = super::source_version(&entities, super::UNVERSIONED_DATA_VERSION, "entity chunk")?;
            losses.entries.extend(
                convert_data(
                    ConversionType::EntityChunk,
                    &mut entities,
                    version,
                    CANONICAL_DATA_VERSION,
                )?
                .entries,
            );
            for (index, raw) in entities.get_list_unchecked("Entities").unwrap_or(&[]).iter().enumerate() {
                let location = EntityLocation { chunk: [chunk.x, chunk.z], separate: true, index };
                if add_entity(
                    raw,
                    CANONICAL_DATA_VERSION,
                    &bounds,
                    &mut scene,
                    &mut losses,
                    &mut entity_count,
                )? {
                    entity_sources.push(location);
                }
            }
        }
        if scene.cells.len() > MAX_SELECTED_BLOCKS || scene.entities.len() > MAX_SELECTED_ENTITIES {
            return Err("selected content exceeds simulator budget; select a smaller area".into());
        }
    }
    scene.palette = palette.states;
    // The image moves every record, with each semantic position it holds, into the selection's frame.
    let mut image =
        SchematicImage::from_schematic_at(scene, CANONICAL_DATA_VERSION, losses, Some(bounds.min));
    image.size = std::array::from_fn(|a| bounds.max[a] - bounds.min[a] + 1);
    Ok(Selection { image, entity_sources, ticks })
}
/// The chunk's deferred neighbor repair (`UpgradeData`, which an old chunk's conversion leaves for the loaded chunk),
/// read as `new UpgradeData(tag, level)` reads it: `Indices` a compound of int arrays keyed by `String.valueOf` of
/// the section index (another tag type or spelling is no index), each entry a section-local cell
/// `(y << 8) | (z << 4) | x`; `Sides` `getIntOr(0)`, one bit per `Direction8` ordinal. The section index counts from
/// the level's minimum section, which the chunk saves as `yPos`. Inside cells outside the selection are left out:
/// the simulated world holds nothing there, and re-shaping nothing changes nothing.
fn chunk_upgrade(chunk: &Chunk, bounds: &Bounds) -> Option<ChunkUpgrade> {
    let upgrade = chunk.data().get_map("UpgradeData")?;
    let min_section = chunk.data().get_int("yPos").unwrap_or(0);
    let mut sections: Vec<(i32, &[i32])> = Vec::new();
    if let Some(indices) = upgrade.get_map("Indices") {
        for (key, value) in indices.iter() {
            let (Some(key), NbtValue::IntArray(cells)) = (key.as_str(), value) else { continue };
            let Ok(index) = key.parse::<i32>() else { continue };
            if index >= 0 && index.to_string() == key {
                sections.push((index, cells.as_slice()));
            }
        }
    }
    // `upgradeInside`: sections by ascending index, each in its recorded order.
    sections.sort_by_key(|&(index, _)| index);
    let (base_x, base_z) = (chunk.x.wrapping_mul(16), chunk.z.wrapping_mul(16));
    let mut cells = Vec::new();
    for (index, recorded) in sections {
        let bottom = min_section.wrapping_add(index).wrapping_mul(16);
        for &cell in recorded {
            let p = [base_x.wrapping_add(cell & 15), bottom.wrapping_add((cell >> 8) & 15), base_z.wrapping_add((cell >> 4) & 15)];
            if bounds.contains(p) {
                cells.push(p);
            }
        }
    }
    let sides = (upgrade.get_int("Sides").unwrap_or(0) & 0xFF) as u8;
    (sides != 0 || !cells.is_empty()).then_some(ChunkUpgrade { corner: [base_x, base_z], sides, cells })
}

/// Select one source record; whether it joined the selection (inside the bounds, with a valid game UUID).
fn add_entity(
    raw: &NbtValue,
    version: i32,
    bounds: &Bounds,
    scene: &mut Schematic,
    losses: &mut crate::dataconverter::LossReport,
    entity_count: &mut usize,
) -> Result<bool, String> {
    let map = raw.as_compound_ref().ok_or("invalid entity")?;
    let Some(entity) = formats::entity_from_nbt(map) else {
        return Err("entity has no type/position".into());
    };
    if !bounds.contains_entity(entity.pos) {
        return Ok(false);
    }
    count_entity_tree(map, entity_count)?;
    let id = super::write::uuid_key(&entity.nbt);
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        losses.entries.push(crate::dataconverter::loss::LossEntry{version,kind:crate::dataconverter::loss::LossKind::Other,severity:crate::dataconverter::loss::Severity::Loss,path:"entity.UUID".into(),detail:"Entity with a missing/invalid game UUID is not simulated; its source-world record remains untouched on copy export".into()});
        return Ok(false);
    }
    scene.entities.push(entity);
    Ok(true)
}

// The simulator instantiates passengers too; a budget on only root records is not
// a bound on the entities admitted. Count the canonical tree before instantiation.
fn count_entity_tree(root: &NbtMap, count: &mut usize) -> Result<(), String> {
    let mut pending = vec![root];
    while let Some(map) = pending.pop() {
        *count += 1;
        if *count > MAX_SELECTED_ENTITIES {
            return Err("selected content exceeds entity budget, including passengers".into());
        }
        for passenger in map.get_list_unchecked("Passengers").unwrap_or(&[]) {
            let Some(map) = passenger.as_compound_ref() else {
                continue;
            };
            if *count + pending.len() >= MAX_SELECTED_ENTITIES {
                return Err("selected content exceeds entity budget, including passengers".into());
            }
            pending.push(map);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passenger_trees_share_the_selection_entity_budget() {
        let mut root = NbtMap::new();
        root.set_list("Passengers", vec![NbtValue::Compound(NbtMap::new())]);
        let mut count = MAX_SELECTED_ENTITIES - 2;
        count_entity_tree(&root, &mut count).unwrap();
        assert_eq!(count, MAX_SELECTED_ENTITIES);
        let mut count = MAX_SELECTED_ENTITIES - 1;
        assert!(count_entity_tree(&root, &mut count).is_err());
    }
    #[test]
    fn selected_chunk_converts_palette_ticks_and_entity_container_once() {
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        let mut state = NbtMap::new();
        state.set_string("Name", "minecraft:kelp_top");
        section.set_list("Palette", vec![NbtValue::Compound(state)]);
        // Before nested block_states, even a singleton section was written
        // with the legacy packed array. V2832 treats its absence as air.
        section.set_generic("BlockStates", NbtValue::LongArray(vec![0; 256]));
        let mut tick = NbtMap::new();
        tick.set_string("i", "minecraft:kelp_top");
        for key in ["x", "y", "z"] {
            tick.set_i32(key, 0);
        }
        tick.set_i32("t", 9);
        tick.set_i32("p", 0);
        // WC-021: `Codec.INT` truncates a floating coordinate and delay (`-0.1f` is 0, `-3.5` is -3); a record
        // without its required priority is dropped by the list codec, not the selection.
        let mut fractional = tick.clone();
        fractional.set_generic("x", NbtValue::Float(-0.1));
        fractional.set_generic("t", NbtValue::Double(-3.5));
        let mut incomplete = tick.clone();
        incomplete.remove("p");
        let mut level = NbtMap::new();
        level.set_i32("xPos", 0);
        level.set_i32("zPos", 0);
        level.set_string("Status", "postprocessed");
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        level.set_list("TileTicks", vec![NbtValue::Compound(tick), NbtValue::Compound(fractional), NbtValue::Compound(incomplete)]);
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", 1487);
        root.set_map("Level", level);
        let mut fish = NbtMap::new();
        fish.set_string("id", "minecraft:salmon_mob");
        fish.set_list(
            "Pos",
            vec![
                NbtValue::Double(0.5),
                NbtValue::Double(0.5),
                NbtValue::Double(0.5),
            ],
        );
        fish.set_i64("UUIDMost", 1);
        fish.set_i64("UUIDLeast", 2);
        let mut entities = NbtMap::new();
        entities.set_i32("DataVersion", 1485);
        entities.set_list("Entities", vec![NbtValue::Compound(fish)]);
        // WM-004: an entity container without a DataVersion loads at `EntityStorage`'s default, not refused.
        let mut unversioned = entities.clone();
        unversioned.remove("DataVersion");
        let context = ConversionContext {
            dimension: "minecraft:the_nether",
            generator: "minecraft:noise",
        };
        let bounds = Bounds { min: [0, 0, 0], max: [15, 15, 15] };
        let defaulted = import("unversioned", bounds, context, [Ok((Chunk::from_root(root.clone()).unwrap(), Some(unversioned)))])
            .expect("an unversioned entity container is loadable");
        assert_eq!(defaulted.image.entities[0].id, "minecraft:salmon");
        let selection = import(
            "converted",
            bounds,
            context,
            [Ok((Chunk::from_root(root).unwrap(), Some(entities)))],
        )
        .unwrap();
        assert_eq!(selection.ticks.len(), 2);
        assert_eq!(selection.ticks[0].id, "minecraft:kelp");
        assert_eq!(selection.ticks[0].delay, 9);
        assert_eq!((selection.ticks[1].pos, selection.ticks[1].delay), ([0, 0, 0], -3));
        assert!(
            selection
                .image
                .states
                .iter()
                .any(|state| state.name == "minecraft:kelp")
        );
        assert!(
            !selection
                .image
                .states
                .iter()
                .any(|state| state.name == "minecraft:kelp_plant")
        );
        assert_eq!(selection.image.entities.len(), 1);
        assert_eq!(selection.image.entities[0].id, "minecraft:salmon");
    }
    /// WC-025: a converted pre-flattening chunk keeps its deferred neighbor repair. The Flattening records the
    /// fences it cannot shape yet (the inside ones as cells, the one on the chunk's east edge as the east band) and
    /// V2832 renumbers the sections for the 1.18 height; the selection carries them in the game's order, at the
    /// level positions the saved `yPos` gives.
    #[test]
    fn a_numeric_chunk_keeps_its_deferred_upgrade() {
        let mut block_ids = vec![0i8; 4096];
        for x in [4usize, 5, 15] {
            block_ids[(4 << 4) | x] = 85; // oak fences at (x, 0, 4)
        }
        let mut section = NbtMap::new();
        section.set_byte("Y", 0);
        section.set_generic("Blocks", NbtValue::ByteArray(block_ids));
        section.set_generic("Data", NbtValue::ByteArray(vec![0; 2048]));
        let mut level = NbtMap::new();
        level.set_i32("xPos", 0);
        level.set_i32("zPos", 0);
        level.set_bool("TerrainPopulated", true);
        level.set_list("Sections", vec![NbtValue::Compound(section)]);
        let mut root = NbtMap::new();
        root.set_i32("DataVersion", 1343);
        root.set_map("Level", level);
        let context = ConversionContext { dimension: "minecraft:overworld", generator: "minecraft:noise" };
        let bounds = Bounds { min: [0, 0, 0], max: [15, 15, 15] };
        let selection = import("fences", bounds, context, [Ok((Chunk::from_root(root).unwrap(), None))]).unwrap();
        assert_eq!(
            selection.image.upgrades,
            vec![ChunkUpgrade { corner: [0, 0], sides: 4, cells: vec![[4, 0, 4], [5, 0, 4]] }],
            "Direction8 EAST is ordinal 2"
        );
    }

    /// `new UpgradeData(tag, level)`: an index is the int array under `String.valueOf(i)` (no other spelling or tag
    /// type), sections run in ascending index from the chunk's `yPos`, and `Sides` is `getIntOr` (a float floors).
    #[test]
    fn upgrade_indices_read_as_the_game_reads_them() {
        let mut indices = NbtMap::new();
        indices.set_generic("5", NbtValue::IntArray(vec![0x123]));
        indices.set_generic("05", NbtValue::IntArray(vec![1]));
        indices.set_generic("-1", NbtValue::IntArray(vec![2]));
        indices.set_generic("x", NbtValue::IntArray(vec![3]));
        indices.set_generic("3", NbtValue::list(vec![NbtValue::Int(4)]));
        indices.set_generic("2", NbtValue::IntArray(vec![0xFFF, 0]));
        let mut upgrade = NbtMap::new();
        upgrade.set_map("Indices", indices);
        upgrade.set_generic("Sides", NbtValue::Float(4.7));
        let mut root = NbtMap::new();
        root.set_byte("yPos", -4);
        root.set_map("UpgradeData", upgrade);
        let chunk = Chunk { root, version: CANONICAL_DATA_VERSION, x: 1, z: -1, sections: Default::default() };
        // Cell 0 of section 2 ([16, -32, -16]) lies outside the selection, so the simulated world holds nothing there.
        let bounds = Bounds { min: [16, -31, -16], max: [31, 100, -1] };
        assert_eq!(
            chunk_upgrade(&chunk, &bounds),
            Some(ChunkUpgrade { corner: [16, -16], sides: 4, cells: vec![[31, -17, -1], [19, 17, -14]] })
        );
    }
}
