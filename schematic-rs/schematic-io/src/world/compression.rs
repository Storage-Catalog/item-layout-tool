//! Minecraft region compression, including lz4-java's block stream (not the LZ4 frame format).
use super::constants::*;
use std::borrow::Cow;

pub fn decode(bytes: &[u8], kind: u8) -> Result<Cow<'_, [u8]>, String> {
    if bytes.len() > MAX_CHUNK_BYTES {
        return Err("chunk exceeds its compressed byte budget".into());
    }
    match kind {
        1 => Ok(Cow::Owned(crate::compress::gunzip_bounded(
            bytes,
            MAX_CHUNK_BYTES,
        )?)),
        2 => Ok(Cow::Owned(crate::compress::unzlib_bounded(
            bytes,
            MAX_CHUNK_BYTES,
        )?)),
        3 => Ok(Cow::Borrowed(bytes)),
        4 => Ok(Cow::Owned(lz4_stream(bytes)?)),
        _ => Err(format!("unsupported region compression id {kind}")),
    }
}
fn u32le(bytes: &[u8], at: usize) -> Result<u32, String> {
    let raw = bytes.get(at..at + 4).ok_or("truncated LZ4 header")?;
    Ok(u32::from_le_bytes(raw.try_into().unwrap()))
}
fn xxhash(bytes: &[u8]) -> u32 {
    let round = |v: u32, x: u32| {
        v.wrapping_add(x.wrapping_mul(XX_P2))
            .rotate_left(13)
            .wrapping_mul(XX_P1)
    };
    let mut at = 0;
    let mut hash;
    if bytes.len() >= 16 {
        let mut v = [
            LZ4_HASH_SEED.wrapping_add(XX_P1).wrapping_add(XX_P2),
            LZ4_HASH_SEED.wrapping_add(XX_P2),
            LZ4_HASH_SEED,
            LZ4_HASH_SEED.wrapping_sub(XX_P1),
        ];
        while at + 16 <= bytes.len() {
            for item in &mut v {
                *item = round(*item, u32le(bytes, at).unwrap());
                at += 4;
            }
        }
        hash = v[0]
            .rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18));
    } else {
        hash = LZ4_HASH_SEED.wrapping_add(XX_P5);
    }
    hash = hash.wrapping_add(bytes.len() as u32);
    while at + 4 <= bytes.len() {
        hash = hash
            .wrapping_add(u32le(bytes, at).unwrap().wrapping_mul(XX_P3))
            .rotate_left(17)
            .wrapping_mul(XX_P4);
        at += 4;
    }
    while at < bytes.len() {
        hash = hash
            .wrapping_add((bytes[at] as u32).wrapping_mul(XX_P5))
            .rotate_left(11)
            .wrapping_mul(XX_P1);
        at += 1;
    }
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(XX_P2);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(XX_P3);
    hash ^= hash >> 16;
    hash & 0x0fff_ffff
}
fn lz4_stream(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut at = 0;
    let mut out = Vec::new();
    loop {
        if bytes.get(at..at + 8) != Some(LZ4_MAGIC.as_slice()) {
            return Err("invalid LZ4 block magic".into());
        }
        let token = *bytes.get(at + 8).ok_or("truncated LZ4 token")?;
        let packed = u32le(bytes, at + 9)? as usize;
        let size = u32le(bytes, at + 13)? as usize;
        let checksum = u32le(bytes, at + 17)?;
        at += 21;
        if !matches!(token & 0xf0, 0x10 | 0x20) {
            return Err("invalid LZ4 method".into());
        }
        if size == 0 {
            if packed != 0 || checksum != 0 || at != bytes.len() {
                return Err("invalid LZ4 terminator".into());
            }
            return Ok(out);
        }
        if size > (1usize << (10 + (token & 15)))
            || out.len().saturating_add(size) > MAX_CHUNK_BYTES
            || packed == 0
        {
            return Err("LZ4 block exceeds its output budget".into());
        }
        let data = bytes
            .get(at..at.checked_add(packed).ok_or("LZ4 length overflow")?)
            .ok_or("truncated LZ4 block")?;
        at += packed;
        let start = out.len();
        out.reserve(size);
        if token & 0xf0 == 0x10 {
            if packed != size {
                return Err("LZ4 raw length mismatch".into());
            }
            out.extend_from_slice(data);
        } else {
            lz4_block(data, &mut out, start + size)?;
        }
        if out.len() != start + size || xxhash(&out[start..]) != checksum {
            return Err("LZ4 size/checksum mismatch".into());
        }
    }
}
fn length(data: &[u8], at: &mut usize, initial: usize) -> Result<usize, String> {
    let mut n = initial;
    if initial == 15 {
        loop {
            let b = *data.get(*at).ok_or("truncated LZ4 length")?;
            *at += 1;
            n = n.checked_add(b as usize).ok_or("LZ4 length overflow")?;
            if b != 255 {
                break;
            }
        }
    }
    Ok(n)
}
fn lz4_block(data: &[u8], out: &mut Vec<u8>, end: usize) -> Result<(), String> {
    let base = out.len();
    let mut at = 0;
    while at < data.len() {
        let token = data[at];
        at += 1;
        let literals = length(data, &mut at, (token >> 4) as usize)?;
        if literals > end - out.len() {
            return Err("LZ4 literal overflow".into());
        }
        let raw = data
            .get(at..at.checked_add(literals).ok_or("LZ4 overflow")?)
            .ok_or("truncated LZ4 literals")?;
        out.extend_from_slice(raw);
        at += literals;
        if at == data.len() {
            return Ok(());
        }
        let raw = data.get(at..at + 2).ok_or("truncated LZ4 match")?;
        let offset = u16::from_le_bytes(raw.try_into().unwrap()) as usize;
        at += 2;
        if offset == 0 || offset > out.len() - base {
            return Err("invalid LZ4 offset".into());
        }
        let count = length(data, &mut at, (token & 15) as usize)?
            .checked_add(4)
            .ok_or("LZ4 overflow")?;
        if count > end - out.len() {
            return Err("LZ4 match overflow".into());
        }
        for _ in 0..count {
            out.push(out[out.len() - offset]);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_actual_java_multiblock_stream() {
        // Produced by the game's lz4-java 1.10.1 LZ4BlockOutputStream, block size 65536.
        let bytes = include_bytes!("../../tests/world-samples/java-lz4-block-stream.bin");
        let decoded = decode(bytes, 4).unwrap();
        assert_eq!(decoded.len(), 150000);
        for (i, byte) in decoded.iter().enumerate() {
            assert_eq!(*byte, ((i / 97) % 251) as u8);
        }
        let mut corrupt = bytes.to_vec();
        corrupt[17] ^= 1;
        assert!(decode(&corrupt, 4).is_err());
    }
    #[test]
    fn java_raw_stream_and_checksum() {
        let data = b"hello world";
        let mut b = LZ4_MAGIC.to_vec();
        b.push(0x16);
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&xxhash(data).to_le_bytes());
        b.extend_from_slice(data);
        b.extend_from_slice(LZ4_MAGIC);
        b.push(0x16);
        b.extend_from_slice(&[0; 12]);
        assert_eq!(&*decode(&b, 4).unwrap(), data);
        b[17] ^= 1;
        assert!(decode(&b, 4).is_err());
    }
    #[test]
    fn overlapping_matches_do_not_read_previous_blocks() {
        let mut out = b"old".to_vec();
        lz4_block(&[0x14, b'a', 1, 0, 0], &mut out, 12).unwrap();
        assert_eq!(&out[3..], b"aaaaaaaaa");
        assert!(lz4_block(&[0, 1, 0], &mut Vec::new(), 4).is_err());
    }
}
