//! The key table of a fastutil open-addressing map with `String` keys (`Object2ObjectOpenHashMap`,
//! `Object2IntOpenHashMap`, constructed with `(expected, f)`), slot for slot, so its iteration order is the game's
//! after any history of puts and removals. An iterator walks the slots from the top down; a spliterator (a
//! `stream()`) from the bottom up.
//!
//! Shared by every crate that reproduces a fastutil iteration order: the simulator's scoreboard tables and the data
//! converter's biome tallies (V2970). The table is stored by occupied slot, so its capacity (game state: it places
//! every key) costs nothing until keys arrive.

use std::collections::BTreeMap;

use crate::{JavaString, JavaText};

/// `String.hashCode`, over UTF-16 units.
pub fn java_string_hash(key: &(impl JavaText + ?Sized)) -> i32 {
    key.utf16().fold(0i32, |h, unit| h.wrapping_mul(31).wrapping_add(unit as i32))
}

/// `HashCommon.mix`.
pub fn mix(x: i32) -> i32 {
    let h = x.wrapping_mul(-1640531527);
    h ^ ((h as u32) >> 16) as i32
}

/// A key's home slot in a table of `n` slots (a power of two): `mix(hashCode) & (n - 1)`.
pub fn home_slot(key: &(impl JavaText + ?Sized), n: usize) -> usize {
    (mix(java_string_hash(key)) as u32 as usize) & (n - 1)
}

/// `HashCommon.arraySize(expected, f)`.
pub fn array_size(expected: usize, f: f32) -> usize {
    let needed = (expected as f64 / f as f64).ceil() as usize;
    needed.max(1).next_power_of_two().max(2)
}

/// `HashCommon.maxFill(n, f)`.
pub fn max_fill(n: usize, f: f32) -> usize {
    ((n as f64 * f as f64).ceil() as usize).min(n - 1)
}

/// `Hash.DEFAULT_INITIAL_SIZE` and `Hash.DEFAULT_LOAD_FACTOR`: the table a no-argument constructor builds.
pub const DEFAULT_EXPECTED: usize = 16;
pub const DEFAULT_LOAD_FACTOR: f32 = 0.75;

/// The key table: `n` slots, the occupied ones stored in slot order.
#[derive(Clone, Debug)]
pub struct OpenHashKeys {
    f: f32,
    min_n: usize,
    n: usize,
    max_fill: usize,
    keys: BTreeMap<usize, JavaString>,
}

impl OpenHashKeys {
    /// `new Object2…OpenHashMap<>(expected, f)`.
    pub fn new(expected: usize, f: f32) -> OpenHashKeys {
        let n = array_size(expected, f);
        OpenHashKeys { f, min_n: n, n, max_fill: max_fill(n, f), keys: BTreeMap::new() }
    }

    /// `new Object2…OpenHashMap<>()`.
    pub fn with_defaults() -> OpenHashKeys {
        OpenHashKeys::new(DEFAULT_EXPECTED, DEFAULT_LOAD_FACTOR)
    }

    /// A table of `(expected, f)` at capacity `n` holding `slots`, a saved table the caller has admitted (a power
    /// of two no smaller than the constructor's, under its fill limit, each key reachable from its home slot).
    pub fn from_slots(expected: usize, f: f32, n: usize, slots: impl IntoIterator<Item = (usize, JavaString)>) -> OpenHashKeys {
        let mut table = OpenHashKeys::new(expected, f);
        table.n = n;
        table.max_fill = max_fill(n, f);
        table.keys = slots.into_iter().collect();
        table
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The table's size (`n`).
    pub fn capacity(&self) -> usize {
        self.n
    }

    fn mask(&self) -> usize {
        self.n - 1
    }

    /// `find`: the key's slot, else the free slot it would take.
    fn find(&self, key: &(impl JavaText + ?Sized)) -> Result<usize, usize> {
        let mut pos = home_slot(key, self.n);
        loop {
            match self.keys.get(&pos) {
                None => return Err(pos),
                Some(current) if current.as_bytes() == key.as_wtf8() => return Ok(pos),
                Some(_) => pos = (pos + 1) & self.mask(),
            }
        }
    }

    pub fn contains(&self, key: &(impl JavaText + ?Sized)) -> bool {
        self.find(key).is_ok()
    }

    /// `put` (or `addTo`) of a key the table may hold: whether it was new. `insert` grows the table once the count
    /// before the insertion reached `maxFill`.
    pub fn add(&mut self, key: &(impl JavaText + ?Sized)) -> bool {
        let Err(pos) = self.find(key) else { return false };
        let before = self.len();
        self.keys.insert(pos, key.to_java_string());
        if before >= self.max_fill {
            self.rehash(array_size(self.len() + 1, self.f));
        }
        true
    }

    /// `remove`: whether the key was held. The table halves while it is over its constructor's size, more than 16
    /// slots and under a quarter of its fill limit.
    pub fn remove(&mut self, key: &(impl JavaText + ?Sized)) -> bool {
        let Ok(pos) = self.find(key) else { return false };
        self.shift_keys(pos);
        let n = self.n;
        if n > self.min_n && self.len() < self.max_fill / 4 && n > 16 {
            self.rehash(n / 2);
        }
        true
    }

    /// `clear`: every key gone, the table kept at its size.
    pub fn clear(&mut self) {
        self.keys.clear();
    }

    /// `shiftKeys(start)`: the slot `start` vacated, the keys after it in its run moved back over it.
    fn shift_keys(&mut self, start: usize) {
        let mask = self.mask();
        let mut pos = start;
        'outer: loop {
            let last = pos;
            pos = (pos + 1) & mask;
            while let Some(current) = self.keys.get(&pos) {
                let slot = home_slot(current, self.n);
                let moves = if last <= pos { last >= slot || slot > pos } else { last >= slot && slot > pos };
                if moves {
                    let moved = self.keys.remove(&pos).expect("an occupied slot");
                    self.keys.insert(last, moved);
                    continue 'outer;
                }
                pos = (pos + 1) & mask;
            }
            self.keys.remove(&last);
            return;
        }
    }

    /// `rehash(newN)`: the keys from the top slot down, each into its first free slot of the new table.
    fn rehash(&mut self, new_n: usize) {
        let mask = new_n - 1;
        let old = std::mem::take(&mut self.keys);
        for (_, key) in old.into_iter().rev() {
            let mut pos = home_slot(&key, new_n);
            while self.keys.contains_key(&pos) {
                pos = (pos + 1) & mask;
            }
            self.keys.insert(pos, key);
        }
        self.n = new_n;
        self.max_fill = max_fill(new_n, self.f);
    }

    /// The occupied slots ascending, as a saved table holds them.
    pub fn slots(&self) -> impl DoubleEndedIterator<Item = (usize, &JavaString)> {
        self.keys.iter().map(|(&slot, key)| (slot, key))
    }

    /// The iterator's order (`forEach`, `keySet()`, `object2IntEntrySet().fastIterator()`): the slots from the top
    /// down.
    pub fn iteration_order(&self) -> Vec<JavaString> {
        self.keys.values().rev().cloned().collect()
    }

    /// The spliterator's order (`stream()`): the slots from the bottom up.
    pub fn stream_order(&self) -> Vec<JavaString> {
        self.keys.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_sizing_follow_hash_common() {
        assert_eq!(array_size(DEFAULT_EXPECTED, DEFAULT_LOAD_FACTOR), 32);
        assert_eq!(max_fill(32, DEFAULT_LOAD_FACTOR), 24);
        assert_eq!(array_size(16, 0.5), 32);
        assert_eq!(java_string_hash("minecraft:plains"), "minecraft:plains".chars().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32)));
        assert_eq!(mix(0), 0);
    }

    /// Iteration walks the slots from the top down, so it follows the keys' mixed hashes, not insertion order; a
    /// growth rehash re-places every key from the top slot down.
    #[test]
    fn iteration_follows_slots_and_survives_growth() {
        let mut table = OpenHashKeys::new(2, 0.75);
        let keys: Vec<String> = (0..40).map(|i| format!("k{i}")).collect();
        for key in &keys {
            assert!(table.add(key.as_str()));
        }
        assert!(!table.add("k3"));
        assert_eq!(table.len(), 40);
        assert_eq!(table.capacity(), array_size(41, 0.75));
        let order = table.iteration_order();
        let slots: Vec<usize> = order.iter().map(|key| table.find(key).unwrap()).collect();
        assert!(slots.windows(2).all(|w| w[0] > w[1]), "iteration is the slots from the top down");
        assert_eq!(table.stream_order(), order.iter().rev().cloned().collect::<Vec<_>>());
        for key in &keys {
            assert!(table.remove(key.as_str()));
        }
        assert!(table.is_empty());
        assert!(table.capacity() >= table.min_n);
    }

    #[test]
    fn a_saved_table_restores_its_order() {
        let mut table = OpenHashKeys::with_defaults();
        for key in ["minecraft:desert", "minecraft:plains", "minecraft:taiga"] {
            table.add(key);
        }
        let restored = OpenHashKeys::from_slots(
            DEFAULT_EXPECTED,
            DEFAULT_LOAD_FACTOR,
            table.capacity(),
            table.slots().map(|(slot, key)| (slot, key.clone())),
        );
        assert_eq!(restored.iteration_order(), table.iteration_order());
    }
}
