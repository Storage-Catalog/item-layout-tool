//! A fast non-cryptographic hasher (FxHash) for the engine's internal maps. Iteration order of these maps is never
//! observable — every map whose order IS observable is an `OrderedMap` (insertion order, as a JS `Map`).
//!
//! `hash_str` is also what the beta key is recognised by (`beta-access`): its output is committed there as digests, so
//! changing this hasher locks out every key until those are regenerated (`beta-access`'s fixture test fails first).

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(buf));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.add(i as u32 as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.add(i as u64);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

pub type FxBuild = BuildHasherDefault<FxHasher>;
pub type FxHashMap<K, V> = HashMap<K, V, FxBuild>;
pub type FxHashSet<K> = HashSet<K, FxBuild>;
/// Former names of the insertion-ordered map and set (now our own `crate::ordered_map`, Fx-hashed).
pub type FxIndexMap<K, V> = crate::ordered_map::OrderedMap<K, V>;
pub type FxIndexSet<K> = crate::ordered_map::OrderedSet<K>;

/// Fx hash of a string and its length, used by the binary compound reader.
pub fn hash_str(s: &(impl AsRef<[u8]> + ?Sized)) -> u64 {
    let bytes = s.as_ref();
    let mut hash = FxHasher::default();
    hash.write(bytes);
    hash.write_usize(bytes.len());
    hash.finish()
}
