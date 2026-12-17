//! The export input JavaScript writes (`schematic-io/schematicCodec.ts` `encodeExportInput`): an editor schematic as
//! a palette and columns, so no per-block call crosses into WASM.
//!
//! ```text
//! "FXSE" u16 version u16 0 | u32 stateCount, cellCount, blockEntityCount, entityCount | str name
//! STATES  per state: str name, u32 propCount, (str key, str value)*
//! CELLS   i32 x[cellCount], y[cellCount], z[cellCount], u32 state[cellCount]
//! BLOCK_ENTITIES per record: i32 x, y, z, str id, str snbt
//! ENTITIES per record: (8-aligned) f64 x, y, z, str id, str nbtJson ("" = none)
//! ```
//! `str` is `u32 byteLength` + canonical WTF-8, padded to 4. Identifier fields admit only scalar UTF-8.

use crate::model::{BlockEntity, BlockState, Cells, Entity, Metadata, Schematic};
use crate::nbt::{entity_json, snbt};

pub const MAGIC: &[u8; 4] = b"FXSE";
#[path = "input_abi.generated.rs"]
mod abi;
pub use abi::VERSION;

struct In<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len()).ok_or_else(|| format!("export input truncated at {}", self.at))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn align(&mut self, to: usize) {
        self.at = self.at.div_ceil(to) * to;
    }
    fn str(&mut self) -> Result<&'a str, String> {
        let n = self.u32()? as usize;
        let at = self.at;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| format!("export input: invalid UTF-8 at {at}"))?;
        self.align(4);
        Ok(s)
    }
    fn text(&mut self) -> Result<nbt::JavaString, String> {
        let n = self.u32()? as usize;
        let text = nbt::JavaString::from_wtf8(self.take(n)?).map_err(str::to_owned)?;
        self.align(4);
        Ok(text)
    }
    fn count(&mut self, min_bytes: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n.saturating_mul(min_bytes) > self.b.len() - self.at.min(self.b.len()) {
            return Err(format!("export input: count {n} exceeds the input"));
        }
        Ok(n)
    }
}

/// Decode the export input into a schematic at the canonical data version. A block entity whose SNBT does not
/// parse, or an entity whose NBT JSON does not, is skipped; its block remains.
pub fn decode(bytes: &[u8]) -> Result<Schematic, String> {
    let mut r = In { b: bytes, at: 0 };
    if r.take(4)? != MAGIC {
        return Err("export input: bad magic".into());
    }
    let version = u16::from_le_bytes(r.take(2)?.try_into().unwrap());
    if version != VERSION {
        return Err(format!("export input: version {version}, expected {VERSION}"));
    }
    r.take(2)?;
    let state_count = r.count(8)?;
    let cell_count = r.count(16)?;
    let be_count = r.count(20)?;
    let entity_count = r.count(32)?;
    let name = r.text()?;
    let mut palette = Vec::with_capacity(state_count);
    for _ in 0..state_count {
        let name = r.str()?.to_owned();
        let n = r.count(8)?;
        let mut properties = Vec::with_capacity(n);
        for _ in 0..n {
            properties.push((r.str()?.to_owned(), r.str()?.to_owned()));
        }
        palette.push(BlockState { name, properties });
    }
    let column = |r: &mut In| -> Result<Vec<i32>, String> {
        let raw = r.take(cell_count * 4)?;
        Ok(raw.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    };
    let x = column(&mut r)?;
    let y = column(&mut r)?;
    let z = column(&mut r)?;
    let state: Vec<u32> = column(&mut r)?.into_iter().map(|v| v as u32).collect();
    if state.iter().any(|&s| s as usize >= palette.len()) {
        return Err("export input: a cell names a state past the palette".into());
    }
    let mut block_entities = Vec::with_capacity(be_count);
    for _ in 0..be_count {
        let pos = [r.i32()?, r.i32()?, r.i32()?];
        let id = crate::game_facts::block_entity_type(r.str()?);
        let text = r.text()?;
        if let Ok(nbt) = snbt::parse_compound(&text) {
            block_entities.push(BlockEntity { pos, id, nbt });
        }
    }
    let mut entities = Vec::with_capacity(entity_count);
    for _ in 0..entity_count {
        r.align(8);
        let pos = [r.f64()?, r.f64()?, r.f64()?];
        let id = r.str()?.to_owned();
        let json = r.text()?;
        let nbt = if json.is_empty() { Some(Default::default()) } else { entity_json::from_json(&json) };
        if let Some(nbt) = nbt {
            entities.push(Entity { id, pos, nbt, placement: None });
        }
    }
    Ok(Schematic {
        meta: Metadata { name: (!name.is_empty()).then_some(name), data_version: Some(crate::dataconverter::CANONICAL_DATA_VERSION), ..Metadata::default() },
        block_data_version: None,
        palette,
        cells: Cells { x, y, z, state },
        block_entities,
        entities,
        upgrades: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_java_text_input_requires_the_exact_current_version() {
        let mut bytes = Vec::from(MAGIC.as_slice());
        bytes.extend(VERSION.to_le_bytes());
        bytes.extend(0u16.to_le_bytes());
        bytes.extend([0u8; 16]);
        // One isolated high surrogate followed by an actual U+FFFD, not an escaped substitute.
        let name = [0xed, 0xa0, 0x80, 0xef, 0xbf, 0xbd];
        bytes.extend((name.len() as u32).to_le_bytes());
        bytes.extend(name);
        bytes.resize(bytes.len().div_ceil(4) * 4, 0);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.meta.name.unwrap().utf16().collect::<Vec<_>>(), [0xd800, 0xfffd]);
        for version in [VERSION - 1, VERSION + 1] {
            let mut stale = bytes.clone();
            stale[4..6].copy_from_slice(&version.to_le_bytes());
            let refusal = decode(&stale).err().expect("noncurrent inputs refuse");
            assert_eq!(refusal, format!("export input: version {version}, expected {VERSION}"));
        }
    }
}
