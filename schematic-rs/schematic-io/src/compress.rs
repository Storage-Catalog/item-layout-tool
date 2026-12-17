//! Compression framing: gzip (RFC 1952, every Java schematic) and zlib (RFC 1950) around raw DEFLATE, which
//! `miniz_oxide` does. The frames, the CRC-32 and the size limit are ours.

use miniz_oxide::inflate::{self, TINFLStatus};

/// The most a file may inflate to (the decoded NBT is held whole): 1 GiB. A gzip bomb fails here, not in the
/// allocator.
pub const MAX_INFLATED: usize = 1 << 30;

/// How a file is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    Gzip,
    Zlib,
    /// Uncompressed (raw NBT).
    None,
}

/// Recognise the framing by its magic bytes.
pub fn framing(bytes: &[u8]) -> Framing {
    match bytes {
        [0x1F, 0x8B, ..] => Framing::Gzip,
        [cmf, flg, ..] if is_zlib_header(*cmf, *flg) => Framing::Zlib,
        _ => Framing::None,
    }
}

/// An RFC 1950 header as `java.util.zip.Inflater` admits it: compression method 8 (DEFLATE), a window of at most
/// 32 KiB (`CINFO` 0..=7, so CMF `0x08`..`0x78` in steps of 16), and a valid `FCHECK`. A smaller-window stream from
/// a third-party exporter is as valid as the game's own `0x78`.
fn is_zlib_header(cmf: u8, flg: u8) -> bool {
    cmf & 0x0F == 8 && cmf >> 4 <= 7 && (u16::from(cmf) * 256 + u16::from(flg)) % 31 == 0
}

/// Inflate `data` into a fresh buffer (sized from `size_hint`, grown by doubling up to `limit`); returns the output
/// and the input bytes consumed. Output past `limit` is refused, however the stream ends.
fn inflate_into(data: &[u8], size_hint: usize, extra_flags: u32, limit: usize) -> Result<(Vec<u8>, usize), String> {
    use inflate::core::{decompress, inflate_flags, DecompressorOxide};
    let mut state = Box::<DecompressorOxide>::default();
    let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF | extra_flags;
    let ceiling = limit.max(1);
    let mut out = Vec::new();
    // DEFLATE cannot expand past ~1032:1, so a hint beyond that (a hostile ISIZE) is not believed.
    out.resize(size_hint.min(data.len().saturating_mul(1032)).clamp(1, ceiling), 0);
    let mut in_pos = 0;
    let mut out_pos = 0;
    loop {
        let more = if in_pos < data.len() { inflate_flags::TINFL_FLAG_HAS_MORE_INPUT } else { 0 };
        let (status, read, written) = decompress(&mut state, &data[in_pos..], &mut out, out_pos, flags | more);
        in_pos += read;
        out_pos += written;
        match status {
            TINFLStatus::Done => {
                if out_pos > limit {
                    return Err(format!("inflates past {limit} bytes"));
                }
                out.truncate(out_pos);
                return Ok((out, in_pos));
            }
            TINFLStatus::HasMoreOutput => {
                if out.len() >= limit {
                    return Err(format!("inflates past {limit} bytes"));
                }
                let grown = (out.len() * 2).max(4096).min(limit);
                out.resize(grown, 0);
            }
            TINFLStatus::NeedsMoreInput => return Err("truncated compressed stream".into()),
            other => return Err(format!("corrupt compressed stream ({other:?})")),
        }
    }
}

/// One gzip member's header as `GZIPInputStream.readHeader` reads it: magic, method 8, the optional extra, name and
/// comment fields, and the header CRC-16 when `FHCRC` is set. Returns where the DEFLATE body starts.
fn gzip_header(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < 10 || bytes[0] != 0x1F || bytes[1] != 0x8B || bytes[2] != 8 {
        return Err("not a gzip (deflate) stream".into());
    }
    let flags = bytes[3];
    let truncated = || "truncated gzip header".to_string();
    let mut at = 10;
    if flags & 0x04 != 0 {
        let xlen = bytes.get(at..at + 2).ok_or_else(truncated)?;
        at += 2 + u16::from_le_bytes([xlen[0], xlen[1]]) as usize;
    }
    for bit in [0x08u8, 0x10] {
        if flags & bit != 0 {
            let terminator = bytes.get(at..).and_then(|rest| rest.iter().position(|&b| b == 0)).ok_or_else(truncated)?;
            at += terminator + 1;
        }
    }
    if flags & 0x02 != 0 {
        let stored = bytes.get(at..at + 2).ok_or_else(truncated)?;
        if u16::from_le_bytes([stored[0], stored[1]]) != (crc32(&bytes[..at]) & 0xFFFF) as u16 {
            return Err("corrupt gzip header".into());
        }
        at += 2;
    }
    if at > bytes.len() {
        return Err(truncated());
    }
    Ok(at)
}

/// Inflate a gzip file: every member, concatenated, as `GZIPInputStream` reads the game's NBT files.
pub fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> { gunzip_bounded(bytes, MAX_INFLATED) }

/// Gzip with an explicit allocation ceiling at the file-admission boundary. The ceiling is cumulative over every
/// member. Each member's DEFLATE body, CRC-32 and size trailer are checked. After a member, further bytes start
/// another member when they hold a valid member header; otherwise they end the stream (`GZIPInputStream.readTrailer`
/// ignores trailing bytes that are not a header, such as zero padding).
pub fn gunzip_bounded(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if limit == 0 { return Err("zero decompression budget".into()); }
    let mut out: Vec<u8> = Vec::new();
    let mut at = 0;
    loop {
        let body = match gzip_header(&bytes[at..]) {
            Ok(body) => at + body,
            Err(error) if at == 0 => return Err(error),
            Err(_) => return Ok(out),
        };
        // The final ISIZE (the trailer's size mod 2^32) as the first member's guess at its output size.
        let hint = match (at, bytes.len().checked_sub(4)) {
            (0, Some(last)) => u32::from_le_bytes([bytes[last], bytes[last + 1], bytes[last + 2], bytes[last + 3]]) as usize,
            _ => 0,
        };
        let remaining = limit - out.len();
        let (member, used) = inflate_into(&bytes[body..], hint, 0, remaining)?;
        let trailer = body + used;
        let Some(fields) = bytes.get(trailer..trailer + 8) else { return Err("truncated gzip trailer".into()) };
        let crc = u32::from_le_bytes([fields[0], fields[1], fields[2], fields[3]]);
        let size = u32::from_le_bytes([fields[4], fields[5], fields[6], fields[7]]);
        if crc != crc32(&member) || size != member.len() as u32 {
            return Err("gzip checksum mismatch".into());
        }
        if out.is_empty() {
            out = member;
        } else {
            out.extend_from_slice(&member);
        }
        at = trailer + 8;
        if at == bytes.len() {
            return Ok(out);
        }
    }
}

/// Inflate a zlib stream (header and Adler-32 checked).
pub fn unzlib(bytes: &[u8]) -> Result<Vec<u8>, String> { unzlib_bounded(bytes, MAX_INFLATED) }

/// Zlib with an explicit allocation ceiling (`InflaterInputStream`, region compression 2): any admitted window
/// size; a preset dictionary is refused (`Inflater.needsDictionary`).
pub fn unzlib_bounded(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if limit == 0 { return Err("zero decompression budget".into()); }
    if bytes.len() < 6 || framing(bytes) != Framing::Zlib {
        return Err("not a zlib stream".into());
    }
    if bytes[1] & 0x20 != 0 {
        return Err("zlib preset dictionaries are not supported".into());
    }
    use inflate::core::inflate_flags::{TINFL_FLAG_COMPUTE_ADLER32, TINFL_FLAG_PARSE_ZLIB_HEADER};
    let (out, _) = inflate_into(bytes, bytes.len() * 4, TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_COMPUTE_ADLER32, limit)?;
    Ok(out)
}

/// Inflate whatever the framing is (uncompressed bytes are returned as they are).
pub fn inflate_any(bytes: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>, String> {
    Ok(match framing(bytes) {
        Framing::Gzip => std::borrow::Cow::Owned(gunzip(bytes)?),
        Framing::Zlib => std::borrow::Cow::Owned(unzlib(bytes)?),
        Framing::None => std::borrow::Cow::Borrowed(bytes),
    })
}

/// Gzip `data` at `level` (0–10; the schematic writers use 3 for their speed/size balance).
pub fn gzip(data: &[u8], level: u8) -> Vec<u8> {
    let body = miniz_oxide::deflate::compress_to_vec(data, level);
    let mut out = Vec::with_capacity(body.len() + 18);
    // No name, no mtime (reproducible bytes), XFL 0, OS 255 (unknown).
    out.extend_from_slice(&[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF]);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// CRC-32 (IEEE 802.3, reflected), slicing-by-8 over a table built once.
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<Box<[[u32; 256]; 8]>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = Box::new([[0u32; 256]; 8]);
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            t[0][i as usize] = c;
        }
        for i in 0..256 {
            for k in 1..8 {
                let prev = t[k - 1][i];
                t[k][i] = (prev >> 8) ^ t[0][(prev & 0xFF) as usize];
            }
        }
        t
    });
    let mut crc = !0u32;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let lo = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = t[7][(lo & 0xFF) as usize]
            ^ t[6][((lo >> 8) & 0xFF) as usize]
            ^ t[5][((lo >> 16) & 0xFF) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xFF) as usize]
            ^ t[2][((hi >> 8) & 0xFF) as usize]
            ^ t[1][((hi >> 16) & 0xFF) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        crc = (crc >> 8) ^ t[0][((crc ^ b as u32) & 0xFF) as usize];
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn gzip_round_trip_and_damage() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let packed = gzip(&data, 3);
        assert_eq!(framing(&packed), Framing::Gzip);
        assert_eq!(gunzip(&packed).unwrap(), data);
        let mut bad = packed.clone();
        let n = bad.len();
        bad[n - 6] ^= 1;
        assert!(gunzip(&bad).is_err());
        assert!(gunzip(&packed[..packed.len() / 2]).is_err());
    }

    #[test]
    fn gzip_members_concatenate_under_one_budget() {
        // An NBT document split across two members (`[10, 0, 0]` + `[0]`, an empty compound) reads whole, as
        // `GZIPInputStream` joins members (WC-027).
        let joined = [gzip(&[10, 0, 0], 3), gzip(&[0], 3)].concat();
        assert_eq!(gunzip(&joined).unwrap(), vec![10, 0, 0, 0]);
        // Bytes after a member that are no member header end the stream; a damaged later member is an error.
        let padded = [gzip(&[10, 0, 0], 3), vec![0; 7]].concat();
        assert_eq!(gunzip(&padded).unwrap(), vec![10, 0, 0]);
        let mut damaged = joined.clone();
        let n = damaged.len();
        damaged[n - 6] ^= 1;
        assert!(gunzip(&damaged).is_err());
        // The budget is cumulative: each member fits alone, both together do not.
        let wide = [gzip(&[1; 600], 3), gzip(&[2; 600], 3)].concat();
        assert_eq!(gunzip_bounded(&wide, 1200).unwrap().len(), 1200);
        assert!(gunzip_bounded(&wide, 1000).is_err());
        // A header CRC-16 is checked (FHCRC).
        let mut flagged = gzip(b"hello", 3);
        flagged[3] = 0x02;
        let header_crc = (crc32(&flagged[..10]) & 0xFFFF) as u16;
        flagged.splice(10..10, header_crc.to_le_bytes()).for_each(drop);
        assert_eq!(gunzip(&flagged).unwrap(), b"hello");
        flagged[10] ^= 1;
        assert!(gunzip(&flagged).is_err());
    }

    #[test]
    fn every_admitted_zlib_window_size_inflates() {
        // Rewrite the CMF of a 32 KiB-window stream to each smaller window (CINFO 0..=6) with a fresh FCHECK: the
        // DEFLATE body of a short input never reaches back past 256 bytes, so every header is a valid stream for it,
        // which `InflaterInputStream` accepts (WC-028).
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(b"hello", 6);
        for cinfo in 0..=7u8 {
            let cmf = (cinfo << 4) | 8;
            let mut flg = packed[1] & 0xE0;
            flg += (31 - ((u16::from(cmf) * 256 + u16::from(flg)) % 31) as u8) % 31;
            let mut stream = packed.clone();
            stream[0] = cmf;
            stream[1] = flg;
            assert_eq!(framing(&stream), Framing::Zlib, "CMF {cmf:#04x}");
            assert_eq!(unzlib_bounded(&stream, 64).unwrap(), b"hello");
            assert_eq!(&*inflate_any(&stream).unwrap(), b"hello");
        }
        // A window past 32 KiB, another method, or a bad FCHECK is not zlib; raw NBT (a compound, tag 10) never is.
        for header in [[0x88, 0x1C], [0x79, 0x9C - 1], [0x78, 0x9D]] {
            assert_eq!(framing(&header), Framing::None, "{header:?}");
        }
        assert_eq!(framing(&[10, 0, 0]), Framing::None);
        let mut dictionary = packed.clone();
        dictionary[1] = 0x20;
        dictionary[1] += (31 - ((0x78u16 * 256 + 0x20) % 31) as u8) % 31;
        assert!(unzlib(&dictionary).unwrap_err().contains("dictionar"));
    }

    #[test]
    fn zlib_round_trip() {
        let data = b"hello hello hello hello".repeat(100);
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
        assert_eq!(framing(&packed), Framing::Zlib);
        assert_eq!(unzlib(&packed).unwrap(), data);
    }
}
