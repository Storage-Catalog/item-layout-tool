//! Binary NBT: big-endian and little-endian forms.
//!
//! The reader works over an in-memory slice (the inflated file): no `Read` trait, no per-value I/O call. Every
//! length is checked against the bytes that remain BEFORE allocating, and nesting is bounded by [`MAX_DEPTH`], so a
//! hostile or truncated file is refused with an offset rather than allocating or recursing without bound. A list of
//! element type End with a non-zero length is refused, as the game refuses it.

use super::{JavaString, JavaText, mutf8, tag, NbtError, NbtList, NbtMap, NbtValue, MAX_DEPTH};

/// Byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endian {
    /// Java.
    Big,
    /// Little-endian.
    Little,
}

/// A compound this large has its keys deduplicated through a hash set instead of a linear scan per key.
const SCAN_DEDUP_LIMIT: usize = 32;

struct Reader<'a, const BIG: bool> {
    bytes: &'a [u8],
    pos: usize,
    heap_remaining: usize,
}

type Res<T> = Result<T, NbtError>;

impl<'a, const BIG: bool> Reader<'a, BIG> {
    fn charge(&mut self,bytes:usize)->Res<()> {
        self.heap_remaining=self.heap_remaining.checked_sub(bytes).ok_or_else(||NbtError::at(self.pos,"NBT exceeds its decoded allocation budget"))?;Ok(())
    }
    #[inline]
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|&end| end <= self.bytes.len()).ok_or_else(|| NbtError::at(self.pos, format!("unexpected end of data (wanted {n} bytes)")))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    #[inline]
    fn u8(&mut self) -> Res<u8> {
        Ok(self.array::<1>()?[0])
    }

    #[inline]
    fn i16(&mut self) -> Res<i16> {
        let b = self.array::<2>()?;
        Ok(if BIG { i16::from_be_bytes(b) } else { i16::from_le_bytes(b) })
    }

    #[inline]
    fn u16(&mut self) -> Res<u16> {
        let b = self.array::<2>()?;
        Ok(if BIG { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    }

    #[inline]
    fn i32(&mut self) -> Res<i32> {
        let b = self.array::<4>()?;
        Ok(if BIG { i32::from_be_bytes(b) } else { i32::from_le_bytes(b) })
    }

    #[inline]
    fn i64(&mut self) -> Res<i64> {
        let b = self.array::<8>()?;
        Ok(if BIG { i64::from_be_bytes(b) } else { i64::from_le_bytes(b) })
    }

    /// A length prefix, refused when negative or when `count` elements of at least `min_size` bytes each cannot
    /// fit in what remains.
    fn length(&mut self, min_size: usize) -> Res<usize> {
        let at = self.pos;
        let n = self.i32()?;
        if n < 0 {
            return Err(NbtError::at(at, format!("negative length {n}")));
        }
        let n = n as usize;
        if n.saturating_mul(min_size) > self.bytes.len() - self.pos {
            return Err(NbtError::at(at, format!("length {n} exceeds the remaining {} bytes", self.bytes.len() - self.pos)));
        }
        Ok(n)
    }

    fn string(&mut self) -> Res<JavaString> {
        let len = self.u16()? as usize;
        let at = self.pos;
        let raw = self.take(len)?;
        mutf8::decode(raw).map_err(|e| NbtError::at(at, e))
    }

    fn payload(&mut self, id: u8, depth: usize) -> Res<NbtValue> {
        Ok(match id {
            tag::BYTE => NbtValue::Byte(self.u8()? as i8),
            tag::SHORT => NbtValue::Short(self.i16()?),
            tag::INT => NbtValue::Int(self.i32()?),
            tag::LONG => NbtValue::Long(self.i64()?),
            tag::FLOAT => {
                let b = self.array::<4>()?;
                NbtValue::Float(if BIG { f32::from_be_bytes(b) } else { f32::from_le_bytes(b) })
            }
            tag::DOUBLE => {
                let b = self.array::<8>()?;
                NbtValue::Double(if BIG { f64::from_be_bytes(b) } else { f64::from_le_bytes(b) })
            }
            tag::BYTE_ARRAY => {
                let n = self.length(1)?;
                self.charge(n)?;
                NbtValue::ByteArray(self.take(n)?.iter().map(|&b| b as i8).collect())
            }
            tag::STRING => { let s=self.string()?; self.charge(s.as_bytes().len())?; NbtValue::String(s) },
            tag::LIST => NbtValue::List(self.list(depth)?),
            tag::COMPOUND => NbtValue::Compound(self.compound(depth)?),
            tag::INT_ARRAY => {
                let n = self.length(4)?;
                self.charge(n*4)?;
                let raw = self.take(n * 4)?;
                NbtValue::IntArray(raw.chunks_exact(4).map(|c| {
                    let b = [c[0], c[1], c[2], c[3]];
                    if BIG { i32::from_be_bytes(b) } else { i32::from_le_bytes(b) }
                }).collect())
            }
            tag::LONG_ARRAY => {
                let n = self.length(8)?;
                self.charge(n*8)?;
                let raw = self.take(n * 8)?;
                NbtValue::LongArray(raw.chunks_exact(8).map(|c| {
                    let b = [c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]];
                    if BIG { i64::from_be_bytes(b) } else { i64::from_le_bytes(b) }
                }).collect())
            }
            other => return Err(NbtError::at(self.pos.saturating_sub(1), format!("unknown tag id {other}"))),
        })
    }

    fn enter(&self, depth: usize) -> Res<usize> {
        if depth >= MAX_DEPTH {
            return Err(NbtError::at(self.pos, format!("nesting deeper than {MAX_DEPTH}")));
        }
        Ok(depth + 1)
    }

    fn list(&mut self, depth: usize) -> Res<NbtList> {
        let depth = self.enter(depth)?;
        let at = self.pos;
        let element = self.u8()?;
        let min_size = match element {
            tag::END | tag::BYTE => 1,
            tag::SHORT | tag::STRING => 2,
            tag::INT | tag::FLOAT | tag::BYTE_ARRAY | tag::INT_ARRAY | tag::LONG_ARRAY | tag::LIST => 4,
            tag::LONG | tag::DOUBLE => 8,
            _ => 1,
        };
        let n = self.length(min_size)?;
        if element == tag::END && n > 0 {
            return Err(NbtError::at(at, "a list of End with elements"));
        }
        self.charge(n.saturating_mul(std::mem::size_of::<NbtValue>()))?;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(unwrap_list_value(self.payload(element, depth)?));
        }
        // An empty list keeps no element type: it writes End again, as the game's `ListTag` does.
        Ok(NbtList { items })
    }

    fn compound(&mut self, depth: usize) -> Res<NbtMap> {
        let depth = self.enter(depth)?;
        let mut map = NbtMap::new();
        // Hashes of the keys seen, once the compound outgrows a linear duplicate scan.
        let mut seen: Option<crate::hash::FxHashSet<u64>> = None;
        loop {
            let id = self.u8()?;
            if id == tag::END {
                return Ok(map);
            }
            let key = self.string()?;
            let value = self.payload(id, depth)?;
            // The game reads into a hash map, so a repeated key keeps its LAST value.
            if map.len() < SCAN_DEDUP_LIMIT {
                map.insert(key, value);
            } else {
                let set = seen.get_or_insert_with(|| map.key_iter().map(|k| crate::hash::hash_str(k)).collect());
                if set.insert(crate::hash::hash_str(&key)) {
                    map.push_unique(key, value);
                } else {
                    map.insert(key, value);
                }
            }
        }
    }

    /// Skip a validated payload without constructing its arrays, strings or value tree.
    fn skip(&mut self, id: u8, depth: usize) -> Res<()> {
        match id {
            tag::BYTE => { self.take(1)?; }
            tag::SHORT => { self.take(2)?; }
            tag::INT | tag::FLOAT => { self.take(4)?; }
            tag::LONG | tag::DOUBLE => { self.take(8)?; }
            tag::STRING => { let n = self.u16()? as usize; self.take(n)?; }
            tag::BYTE_ARRAY | tag::INT_ARRAY | tag::LONG_ARRAY => {
                let width = match id { tag::INT_ARRAY => 4, tag::LONG_ARRAY => 8, _ => 1 };
                let n = self.length(width)?; self.take(n * width)?;
            }
            tag::COMPOUND => {
                let depth = self.enter(depth)?;
                loop {
                    let id = self.u8()?;
                    if id == tag::END { break; }
                    let n = self.u16()? as usize; self.take(n)?;
                    self.skip(id, depth)?;
                }
            }
            tag::LIST => {
                let depth = self.enter(depth)?;
                let id = self.u8()?;
                let n = self.length(1)?;
                if id == tag::END && n != 0 { return Err(NbtError::at(self.pos, "a list of End with elements")); }
                if id > tag::LONG_ARRAY { return Err(NbtError::at(self.pos, "unknown list element type")); }
                for _ in 0..n { self.skip(id, depth)?; }
            }
            _ => return Err(NbtError::at(self.pos, "unknown tag type")),
        }
        Ok(())
    }

    fn projected(&mut self, id: u8, depth: usize, path: &mut Vec<JavaString>, keep: &impl Fn(&[JavaString]) -> bool, list_element: bool) -> Res<NbtValue> {
        match id {
            tag::COMPOUND => {
                let depth = self.enter(depth)?;
                let mut map = NbtMap::new();
                let mut wrapper_candidate = true;
                loop {
                    let id = self.u8()?;
                    if id == tag::END { break; }
                    path.push(self.string()?);
                    if path.last().unwrap()!=""{wrapper_candidate=false;}
                    if keep(path) {
                        self.charge(2*std::mem::size_of::<(JavaString,NbtValue)>()+path.last().unwrap().as_bytes().len())?;
                        let value = self.projected(id, depth, path, keep, false)?;
                        map.insert(path.last().unwrap().clone(), value);
                    } else { self.skip(id, depth)?; }
                    path.pop();
                }
                let value = NbtValue::Compound(map);
                Ok(if list_element && wrapper_candidate { unwrap_list_value(value) } else { value })
            }
            tag::LIST => {
                let depth = self.enter(depth)?;
                let id = self.u8()?;
                let n = self.length(1)?;
                if (id == tag::END && n != 0) || id > tag::LONG_ARRAY { return Err(NbtError::at(self.pos, "invalid list element type")); }
                self.charge(n.saturating_mul(std::mem::size_of::<NbtValue>()))?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n { items.push(self.projected(id, depth, path, keep, true)?); }
                Ok(NbtValue::List(NbtList { items }))
            }
            _ => self.payload(id, depth),
        }
    }
}

/// ListTag.addAndUnwrap: only an exact single empty-key compound is an encoded mixed-list wrapper.
fn unwrap_list_value(value:NbtValue)->NbtValue{
    match value {NbtValue::Compound(mut map) if map.len()==1 && map.contains_key("")=>map.remove("").unwrap(),other=>other}
}

/// A selective Java-file read. Returning false skips the entire named subtree without allocation.
/// List members keep the list's path. Bounds and nesting are checked even for skipped content.
pub fn read_compound_projected(bytes: &[u8], keep: impl Fn(&[JavaString]) -> bool) -> Res<(JavaString, NbtMap)> {
    read_compound_projected_bounded(bytes,keep,usize::MAX)
}

/// Selective reads can budget the owned tag tree independently of the compressed/input bytes.
pub fn read_compound_projected_bounded(bytes:&[u8],keep:impl Fn(&[JavaString])->bool,heap_bytes:usize)->Res<(JavaString,NbtMap)>{
    let mut reader = Reader::<true> { bytes, pos: 0, heap_remaining: heap_bytes };
    if reader.u8()? != tag::COMPOUND { return Err(NbtError::at(0, "the root tag is not a compound")); }
    let name = reader.string()?;
    let NbtValue::Compound(map) = reader.projected(tag::COMPOUND, 0, &mut Vec::new(), &keep, false)? else { unreachable!() };
    if reader.pos != bytes.len() { return Err(NbtError::at(reader.pos, "trailing NBT bytes")); }
    Ok((name, map))
}

/// Read a whole binary NBT document: its root tag's name and value. The root may be any tag (the game has written
/// non-compound roots since 1.20.2's network form; files are compounds).
pub fn read(bytes: &[u8], endian: Endian) -> Result<(JavaString, NbtValue), NbtError> {
    match endian {
        Endian::Big => read_with::<true>(bytes),
        Endian::Little => read_with::<false>(bytes),
    }
}

fn read_with<const BIG: bool>(bytes: &[u8]) -> Result<(JavaString, NbtValue), NbtError> {
    read_with_budget::<BIG>(bytes, usize::MAX)
}

/// [`read_compound`] with the owned tag tree charged against `heap_bytes` as it is built: a document whose tree
/// would pass the budget is refused before the allocation that would pass it. Bytes after the root are ignored, as
/// `NbtIo.read` reads one tag.
pub fn read_compound_bounded(bytes: &[u8], endian: Endian, heap_bytes: usize) -> Result<(JavaString, NbtMap), NbtError> {
    let read = match endian {
        Endian::Big => read_with_budget::<true>(bytes, heap_bytes)?,
        Endian::Little => read_with_budget::<false>(bytes, heap_bytes)?,
    };
    match read {
        (name, NbtValue::Compound(map)) => Ok((name, map)),
        _ => Err(NbtError::at(0, "the root tag is not a compound")),
    }
}

fn read_with_budget<const BIG: bool>(bytes: &[u8], heap_bytes: usize) -> Result<(JavaString, NbtValue), NbtError> {
    let mut r = Reader::<BIG> { bytes, pos: 0, heap_remaining: heap_bytes };
    let id = r.u8()?;
    if id == tag::END {
        return Err(NbtError::at(0, "the root tag is End"));
    }
    let name = r.string()?;
    let value = r.payload(id, 0)?;
    Ok((name, value))
}

/// Read a document whose root must be a compound (every schematic format).
pub fn read_compound(bytes: &[u8], endian: Endian) -> Result<(JavaString, NbtMap), NbtError> {
    match read(bytes, endian)? {
        (name, NbtValue::Compound(map)) => Ok((name, map)),
        _ => Err(NbtError::at(0, "the root tag is not a compound")),
    }
}

/// Why an encode failed: the binary form cannot hold the value.
#[derive(Clone, Debug, PartialEq)]
pub struct EncodeError(pub String);

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NBT encode error: {}", self.0)
    }
}

impl std::error::Error for EncodeError {}

struct Writer<const BIG: bool> {
    out: Vec<u8>,
}

impl<const BIG: bool> Writer<BIG> {
    #[inline]
    fn i16(&mut self, v: i16) {
        self.out.extend_from_slice(&if BIG { v.to_be_bytes() } else { v.to_le_bytes() });
    }
    #[inline]
    fn i32(&mut self, v: i32) {
        self.out.extend_from_slice(&if BIG { v.to_be_bytes() } else { v.to_le_bytes() });
    }
    #[inline]
    fn i64(&mut self, v: i64) {
        self.out.extend_from_slice(&if BIG { v.to_be_bytes() } else { v.to_le_bytes() });
    }

    fn len(&mut self, n: usize) -> Result<(), EncodeError> {
        let n = i32::try_from(n).map_err(|_| EncodeError(format!("{n} elements exceed a 32-bit length")))?;
        self.i32(n);
        Ok(())
    }

    fn string(&mut self, s: &(impl JavaText + ?Sized)) -> Result<(), EncodeError> {
        let n = mutf8::encoded_len(s);
        if n > u16::MAX as usize {
            // `DataOutput.writeUTF`'s own refusal ("encoded string too long").
            return Err(EncodeError(format!("a string of {n} encoded bytes exceeds 65535")));
        }
        let n = n as u16;
        self.out.extend_from_slice(&if BIG { n.to_be_bytes() } else { n.to_le_bytes() });
        mutf8::encode_into(s, &mut self.out);
        Ok(())
    }

    fn payload(&mut self, value: &NbtValue) -> Result<(), EncodeError> {
        match value {
            NbtValue::Byte(v) => self.out.push(*v as u8),
            NbtValue::Short(v) => self.i16(*v),
            NbtValue::Int(v) => self.i32(*v),
            NbtValue::Long(v) => self.i64(*v),
            NbtValue::Float(v) => self.out.extend_from_slice(&if BIG { v.to_be_bytes() } else { v.to_le_bytes() }),
            NbtValue::Double(v) => self.out.extend_from_slice(&if BIG { v.to_be_bytes() } else { v.to_le_bytes() }),
            NbtValue::ByteArray(values) => {
                self.len(values.len())?;
                self.out.extend(values.iter().map(|&b| b as u8));
            }
            NbtValue::String(s) => self.string(s)?,
            NbtValue::List(list) => self.list(list)?,
            NbtValue::Compound(map) => self.compound(map)?,
            NbtValue::IntArray(values) => {
                self.len(values.len())?;
                self.out.reserve(values.len() * 4);
                for &v in values {
                    self.i32(v);
                }
            }
            NbtValue::LongArray(values) => {
                self.len(values.len())?;
                self.out.reserve(values.len() * 8);
                for &v in values {
                    self.i64(v);
                }
            }
        }
        Ok(())
    }

    /// `ListTag.write`: the raw element type is the shared type of a homogeneous list, else compound (a mixed
    /// list, which SNBT allows since 1.21.5). Every element then goes through ONE encoder, `ListTag.wrapIfNeeded`:
    /// in a compound-typed list, a non-compound element and a compound that itself looks like the wrapper (a sole
    /// empty-key field) are written under the empty key. The rule applies to homogeneous compound lists too, so
    /// the logical compound `{"": 1}` survives the reader's single unwrap whatever its siblings are.
    fn list(&mut self, list: &NbtList) -> Result<(), EncodeError> {
        let first = list.element_type();
        let element = if list.items.iter().all(|item| item.tag_id() == first) { first } else { tag::COMPOUND };
        self.out.push(element);
        self.len(list.items.len())?;
        for item in &list.items {
            match item {
                NbtValue::Compound(map) if element == tag::COMPOUND && !(map.len() == 1 && map.contains_key("")) => self.compound(map)?,
                other if element == tag::COMPOUND => {
                    self.out.push(other.tag_id());
                    self.string("")?;
                    self.payload(other)?;
                    self.out.push(tag::END);
                }
                other => self.payload(other)?,
            }
        }
        Ok(())
    }

    fn compound(&mut self, map: &NbtMap) -> Result<(), EncodeError> {
        for (key, value) in map {
            self.out.push(value.tag_id());
            self.string(key)?;
            self.payload(value)?;
        }
        self.out.push(tag::END);
        Ok(())
    }
}

/// Write a whole document: the root tag `value` named `name`.
pub fn write(name: &(impl JavaText + ?Sized), value: &NbtValue, endian: Endian) -> Result<Vec<u8>, EncodeError> {
    match endian {
        Endian::Big => write_with::<true>(name, value),
        Endian::Little => write_with::<false>(name, value),
    }
}

fn write_with<const BIG: bool>(name: &(impl JavaText + ?Sized), value: &NbtValue) -> Result<Vec<u8>, EncodeError> {
    let mut w = Writer::<BIG> { out: Vec::with_capacity(4096) };
    w.out.push(value.tag_id());
    w.string(name)?;
    w.payload(value)?;
    Ok(w.out)
}

/// Write a compound root (every schematic format).
pub fn write_compound(name: &(impl JavaText + ?Sized), map: &NbtMap, endian: Endian) -> Result<Vec<u8>, EncodeError> {
    match endian {
        Endian::Big => {
            let mut w = Writer::<true> { out: Vec::with_capacity(4096) };
            w.out.push(tag::COMPOUND);
            w.string(name)?;
            w.compound(map)?;
            Ok(w.out)
        }
        Endian::Little => {
            let mut w = Writer::<false> { out: Vec::with_capacity(4096) };
            w.out.push(tag::COMPOUND);
            w.string(name)?;
            w.compound(map)?;
            Ok(w.out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NbtMap {
        let mut inner = NbtMap::new();
        inner.insert("name".into(), NbtValue::String("Bob\0😀".into()));
        let mut map = NbtMap::new();
        map.insert("b".into(), NbtValue::Byte(-1));
        map.insert("s".into(), NbtValue::Short(300));
        map.insert("i".into(), NbtValue::Int(-5));
        map.insert("l".into(), NbtValue::Long(9_007_199_254_740_993));
        map.insert("f".into(), NbtValue::Float(0.1));
        map.insert("d".into(), NbtValue::Double(-0.0));
        map.insert("ba".into(), NbtValue::ByteArray(vec![1, -2]));
        map.insert("ia".into(), NbtValue::IntArray(vec![i32::MIN, 7]));
        map.insert("la".into(), NbtValue::LongArray(vec![i64::MAX]));
        map.insert("empty".into(), NbtValue::List(NbtList::new()));
        map.insert("list".into(), NbtValue::list(vec![NbtValue::Compound(inner)]));
        map
    }

    #[test]
    fn round_trips_both_byte_orders_byte_for_byte() {
        for endian in [Endian::Big, Endian::Little] {
            let bytes = write_compound("root", &sample(), endian).unwrap();
            let (name, map) = read_compound(&bytes, endian).unwrap();
            assert_eq!(name, "root");
            assert_eq!(map, sample());
            assert_eq!(write_compound("root", &map, endian).unwrap(), bytes, "re-encoding is the identity");
            let keys: Vec<_> = map.key_iter().cloned().collect();
            assert_eq!(keys, ["b", "s", "i", "l", "f", "d", "ba", "ia", "la", "empty", "list"], "file order kept");
        }
    }

    #[test]
    fn an_empty_list_writes_end_as_the_game_does() {
        // `{e: []}` written as a list of compounds: read back, it writes its element type as End (`ListTag`).
        let doc = [tag::COMPOUND, 0, 0, tag::LIST, 0, 1, b'e', tag::COMPOUND, 0, 0, 0, 0, tag::END];
        let (_, map) = read_compound(&doc, Endian::Big).unwrap();
        let mut expected = doc;
        expected[7] = tag::END;
        assert_eq!(write_compound("", &map, Endian::Big).unwrap(), expected);
    }

    #[test]
    fn hostile_lengths_are_refused_without_allocating() {
        // A byte array claiming 2^31-1 elements in a 20-byte document.
        let mut doc = vec![tag::COMPOUND, 0, 0, tag::BYTE_ARRAY, 0, 1, b'a', 0x7F, 0xFF, 0xFF, 0xFF];
        doc.extend_from_slice(&[0; 8]);
        let err = read(&doc, Endian::Big).unwrap_err();
        assert!(err.message.contains("exceeds"), "{err}");
        let negative = [tag::COMPOUND, 0, 0, tag::INT_ARRAY, 0, 1, b'a', 0xFF, 0xFF, 0xFF, 0xFF];
        assert!(read(&negative, Endian::Big).unwrap_err().message.contains("negative"));
    }

    #[test]
    fn depth_is_bounded() {
        let mut doc = vec![tag::COMPOUND, 0, 0];
        for _ in 0..600 {
            doc.extend_from_slice(&[tag::COMPOUND, 0, 0]);
        }
        let err = read(&doc, Endian::Big).unwrap_err();
        assert!(err.message.contains("nesting"), "{err}");
    }

    #[test]
    fn end_list_with_elements_and_truncation_are_refused() {
        let doc = [tag::COMPOUND, 0, 0, tag::LIST, 0, 1, b'a', tag::END, 0, 0, 0, 1];
        assert!(read(&doc, Endian::Big).is_err());
        let truncated = write_compound("", &sample(), Endian::Big).unwrap();
        for cut in [1, 5, truncated.len() / 2, truncated.len() - 1] {
            assert!(read(&truncated[..cut], Endian::Big).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn repeated_keys_keep_the_last_value_in_large_compounds() {
        let mut map = NbtMap::new();
        for i in 0..40 {
            map.push_unique(format!("k{i}").into(), NbtValue::Int(i));
        }
        map.push_unique("k3".into(), NbtValue::Int(99));
        map.push_unique("k39".into(), NbtValue::Int(100));
        let bytes = write_compound("", &map, Endian::Big).unwrap();
        let (_, back) = read_compound(&bytes, Endian::Big).unwrap();
        assert_eq!(back.len(), 40);
        assert_eq!(back.get("k3"), Some(&NbtValue::Int(99)));
        assert_eq!(back.get("k39"), Some(&NbtValue::Int(100)));
    }

    #[test]
    fn mixed_lists_are_wrapped_as_the_game_writes_them() {
        let mut map = NbtMap::new();
        map.insert("m".into(), NbtValue::list(vec![NbtValue::Int(1), NbtValue::String("x".into())]));
        let bytes = write_compound("", &map, Endian::Big).unwrap();
        let (_, back) = read_compound(&bytes, Endian::Big).unwrap();
        match back.get("m") {
            Some(NbtValue::List(list)) => {
                assert_eq!(list[0], NbtValue::Int(1));
                assert_eq!(list[1], NbtValue::String("x".into()));
                assert_eq!(write_compound("", &back, Endian::Big).unwrap(), bytes);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn overlong_strings_are_refused() {
        let mut map = NbtMap::new();
        map.insert("s".into(), NbtValue::String("x".repeat(70_000).into()));
        assert!(write_compound("", &map, Endian::Big).is_err());
    }
}

#[cfg(test)]mod projected_tests{
 use super::*;
 #[test]fn skips_an_unneeded_tree_without_spending_its_value_budget(){
  let mut map=NbtMap::new();map.insert("Inventory".into(),NbtValue::list(vec![NbtValue::Byte(1);20000]));map.insert("DataVersion".into(),NbtValue::Int(5023));
  let bytes=write_compound("",&map,Endian::Big).unwrap();
  assert!(read_compound_projected_bounded(&bytes,|_|true,4096).is_err());
  let (_,kept)=read_compound_projected_bounded(&bytes,|path|path.last().unwrap()!="Inventory",4096).unwrap();assert_eq!(kept.len(),1);
 }
 #[test]fn projection_cannot_turn_an_ordinary_compound_into_a_mixed_list_wrapper(){
  let mut inner=NbtMap::new();inner.insert("".into(),NbtValue::String("value".into()));inner.insert("ignored".into(),NbtValue::Int(2));
  let mut root=NbtMap::new();root.insert("list".into(),NbtValue::list(vec![NbtValue::Compound(inner)]));let bytes=write_compound("",&root,Endian::Big).unwrap();
  let (_,projected)=read_compound_projected_bounded(&bytes,|path|path.last().unwrap()!="ignored",4096).unwrap();
  let NbtValue::List(list)=projected.get("list").unwrap()else{panic!()};assert!(matches!(list[0],NbtValue::Compound(_)));
 }
}
