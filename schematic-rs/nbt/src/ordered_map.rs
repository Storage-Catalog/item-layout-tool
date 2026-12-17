//! Insertion-ordered maps and sets with O(1) removal: a JS `Map`/`Set`'s semantics (plan §5.5) at a JS `Map`'s
//! cost. Our own code (it replaced the `indexmap` crate).
//!
//! `IndexMap::shift_remove` keeps the order but moves every later entry down, so removing from a large map (the
//! block entities of a 500k-block build, the entity tick list) was O(n) per removal. Here an entry lives in a slot
//! of an append-only vector and a removal leaves a hole; the holes are squeezed out (in order) once they are
//! half the vector, so every operation is amortized O(1) and iteration costs O(live + holes) ≤ O(2·live).
//!
//! Semantics, as a JS `Map`: `insert` of a present key replaces its value IN PLACE (the key keeps its position);
//! `remove` then `insert` of the same key moves it to the END; iteration is in insertion order. Keys hash with
//! FxHash (iteration order never depends on the hash).

use crate::hash::FxHashMap;
use std::borrow::Borrow;
use std::hash::Hash;

pub struct OrderedMap<K, V> {
    slots: Vec<Option<(K, V)>>,
    index: FxHashMap<K, u32>,
}

impl<K, V> Default for OrderedMap<K, V> {
    fn default() -> Self {
        OrderedMap { slots: Vec::new(), index: FxHashMap::default() }
    }
}

impl<K: Clone, V: Clone> Clone for OrderedMap<K, V> {
    fn clone(&self) -> Self {
        OrderedMap { slots: self.slots.clone(), index: self.index.clone() }
    }
}

impl<K: std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug for OrderedMap<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.slots.iter().flatten().map(|(k, v)| (k, v))).finish()
    }
}

/// Below this many slots a map is never compacted (the holes cost less than the rebuild).
const COMPACT_MIN: usize = 32;

impl<K: Hash + Eq + Clone, V> OrderedMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(n: usize) -> Self {
        let mut index = FxHashMap::default();
        index.reserve(n);
        OrderedMap { slots: Vec::with_capacity(n), index }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Entries that fit in both backing stores without growth.
    pub fn capacity(&self) -> usize {
        self.slots.capacity().min(self.index.capacity())
    }

    /// Retire unused backing storage without changing insertion order or live key identity.
    pub fn shrink_to(&mut self, minimum: usize) {
        self.compact();
        self.slots.shrink_to(minimum);
        self.index.shrink_to(minimum);
    }

    #[inline]
    pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.index.contains_key(key)
    }

    #[inline]
    pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        let &at = self.index.get(key)?;
        self.slots[at as usize].as_ref().map(|(_, v)| v)
    }

    #[inline]
    pub fn get_key_value<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
    {
        let &at = self.index.get(key)?;
        self.slots[at as usize].as_ref().map(|(k, v)| (k, v))
    }

    #[inline]
    pub fn get_mut<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        let &at = self.index.get(key)?;
        self.slots[at as usize].as_mut().map(|(_, v)| v)
    }

    /// `Map.set`: replaces a present key's value where it stands (returning the old one), else appends.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(&at) = self.index.get(&key) {
            let slot = self.slots[at as usize].as_mut().expect("indexed slot is occupied");
            return Some(std::mem::replace(&mut slot.1, value));
        }
        self.push_new(key, value);
        None
    }

    fn push_new(&mut self, key: K, value: V) -> usize {
        let at = self.slots.len();
        self.index.insert(key.clone(), u32::try_from(at).expect("OrderedMap: more than 2^32 slots"));
        self.slots.push(Some((key, value)));
        at
    }

    /// `Map.delete`: O(1) amortized; the remaining entries keep their order.
    pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
    {
        let at = self.index.remove(key)?;
        let (_, value) = self.slots[at as usize].take().expect("indexed slot is occupied");
        self.after_remove();
        Some(value)
    }

    fn after_remove(&mut self) {
        let retire = crate::live_capacity::retirement_target(
            self.index.len(), self.slots.capacity().max(self.index.capacity()),
            crate::live_capacity::LIVE_SET_FLOOR,
        ).is_some();
        if self.index.is_empty() {
            self.slots.clear();
        } else if retire || (self.slots.len() >= COMPACT_MIN && self.index.len() * 2 < self.slots.len()) {
            self.compact();
        }
        if retire {
            crate::live_capacity::retire_vec(&mut self.slots);
            crate::live_capacity::retire_map(&mut self.index);
        }
    }

    /// Squeeze the holes out, keeping the order, and re-point the index.
    fn compact(&mut self) {
        self.slots.retain(Option::is_some);
        for (at, slot) in self.slots.iter().enumerate() {
            let (k, _) = slot.as_ref().expect("retained slots are occupied");
            *self.index.get_mut(k).expect("every live key is indexed") = at as u32;
        }
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.after_remove();
    }

    /// `Map.get(k) ?? Map.set(k, …)`, as `IndexMap::entry`.
    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        match self.index.get(&key) {
            Some(&at) => Entry { map: self, at: Ok(at as usize) },
            None => Entry { map: self, at: Err(key) },
        }
    }

    /// Keep the entries `keep` accepts, in order.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        for slot in self.slots.iter_mut() {
            if let Some((k, v)) = slot {
                if !keep(k, v) {
                    self.index.remove(k);
                    *slot = None;
                }
            }
        }
        self.after_remove();
    }

    /// Reorder the entries (a stable sort), as `IndexMap::sort_by`.
    pub fn sort_by(&mut self, mut cmp: impl FnMut(&K, &V, &K, &V) -> std::cmp::Ordering) {
        self.slots.retain(Option::is_some);
        self.slots.sort_by(|a, b| {
            let (ka, va) = a.as_ref().expect("retained");
            let (kb, vb) = b.as_ref().expect("retained");
            cmp(ka, va, kb, vb)
        });
        self.compact();
    }

    /// The entry at position `i` in iteration order (O(i) when the map has holes).
    pub fn get_index(&self, i: usize) -> Option<(&K, &V)> {
        if self.slots.len() == self.index.len() {
            return self.slots.get(i).and_then(|s| s.as_ref()).map(|(k, v)| (k, v));
        }
        self.iter().nth(i)
    }

    pub fn first(&self) -> Option<(&K, &V)> {
        self.iter().next()
    }

    pub fn last(&self) -> Option<(&K, &V)> {
        self.slots.iter().rev().flatten().map(|(k, v)| (k, v)).next()
    }

    /// Entries in insertion order.
    #[inline]
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.slots.iter().filter_map(|s| s.as_ref().map(|(k, v)| (k, v)))
    }

    #[inline]
    pub fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = (&K, &mut V)> {
        self.slots.iter_mut().filter_map(|s| s.as_mut().map(|(k, v)| (&*k, v)))
    }

    #[inline]
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.slots.iter().filter_map(|s| s.as_ref().map(|(k, _)| k))
    }

    #[inline]
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.slots.iter().filter_map(|s| s.as_ref().map(|(_, v)| v))
    }

    #[inline]
    pub fn values_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut V> {
        self.slots.iter_mut().filter_map(|s| s.as_mut().map(|(_, v)| v))
    }

    pub fn into_values(self) -> impl DoubleEndedIterator<Item = V> {
        self.slots.into_iter().flatten().map(|(_, v)| v)
    }

    pub fn into_keys(self) -> impl DoubleEndedIterator<Item = K> {
        self.slots.into_iter().flatten().map(|(k, _)| k)
    }
}

impl<K: Hash + Eq + Clone + Borrow<Q>, Q: Hash + Eq + ?Sized, V> std::ops::Index<&Q> for OrderedMap<K, V> {
    type Output = V;
    /// `map[key]`: panics when the key is absent (as `IndexMap` and `serde_json::Map` did).
    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("OrderedMap: no entry for the key")
    }
}

/// `OrderedMap::entry`'s answer.
pub struct Entry<'a, K, V> {
    map: &'a mut OrderedMap<K, V>,
    /// The present entry's slot, or the absent key.
    at: Result<usize, K>,
}

impl<'a, K: Hash + Eq + Clone, V> Entry<'a, K, V> {
    pub fn or_insert_with(self, make: impl FnOnce() -> V) -> &'a mut V {
        let at = match self.at {
            Ok(at) => at,
            Err(key) => self.map.push_new(key, make()),
        };
        &mut self.map.slots[at].as_mut().expect("occupied").1
    }

    pub fn or_insert(self, value: V) -> &'a mut V {
        self.or_insert_with(|| value)
    }

    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }
}

impl<K: Hash + Eq + Clone, V> FromIterator<(K, V)> for OrderedMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut m = OrderedMap::new();
        m.extend(iter);
        m
    }
}

impl<K: Hash + Eq + Clone, V> Extend<(K, V)> for OrderedMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<K, V> IntoIterator for OrderedMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::iter::Flatten<std::vec::IntoIter<Option<(K, V)>>>;
    fn into_iter(self) -> Self::IntoIter {
        self.slots.into_iter().flatten()
    }
}

impl<'a, K: Hash + Eq + Clone, V> IntoIterator for &'a OrderedMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Box<dyn DoubleEndedIterator<Item = (&'a K, &'a V)> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

impl<K: Hash + Eq + Clone, V: PartialEq> PartialEq for OrderedMap<K, V> {
    /// Same entries in the same order (as `IndexMap`'s `==`, which ignores order, would not: nothing relies on it).
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().zip(other.iter()).all(|((ka, va), (kb, vb))| ka == kb && va == vb)
    }
}

/// An insertion-ordered set (a JS `Set`) over `OrderedMap`.
pub struct OrderedSet<K> {
    map: OrderedMap<K, ()>,
}

impl<K> Default for OrderedSet<K> {
    fn default() -> Self {
        OrderedSet { map: OrderedMap::default() }
    }
}

impl<K: Clone> Clone for OrderedSet<K> {
    fn clone(&self) -> Self {
        OrderedSet { map: self.map.clone() }
    }
}

impl<K: std::fmt::Debug> std::fmt::Debug for OrderedSet<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.map.slots.iter().flatten().map(|(k, _)| k)).finish()
    }
}

impl<K: Hash + Eq + Clone> OrderedSet<K> {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.map.capacity()
    }

    pub fn shrink_to(&mut self, minimum: usize) {
        self.map.shrink_to(minimum);
    }

    #[inline]
    pub fn contains<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.map.contains_key(key)
    }

    /// `Set.add`: true when the key was absent (a present key keeps its position).
    pub fn insert(&mut self, key: K) -> bool {
        if self.map.contains_key(&key) {
            return false;
        }
        self.map.push_new(key, ());
        true
    }

    /// `Set.delete`.
    pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.map.remove(key).is_some()
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|k, _| keep(k));
    }

    #[inline]
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.map.keys()
    }

    pub fn first(&self) -> Option<&K> {
        self.map.first().map(|(k, _)| k)
    }

    pub fn get_index(&self, i: usize) -> Option<&K> {
        self.map.get_index(i).map(|(k, _)| k)
    }
}

impl<K: Hash + Eq + Clone> FromIterator<K> for OrderedSet<K> {
    fn from_iter<I: IntoIterator<Item = K>>(iter: I) -> Self {
        let mut s = OrderedSet::new();
        s.extend(iter);
        s
    }
}

impl<K: Hash + Eq + Clone> Extend<K> for OrderedSet<K> {
    fn extend<I: IntoIterator<Item = K>>(&mut self, iter: I) {
        for k in iter {
            self.insert(k);
        }
    }
}

impl<K> IntoIterator for OrderedSet<K> {
    type Item = K;
    type IntoIter = std::iter::Map<std::iter::Flatten<std::vec::IntoIter<Option<(K, ())>>>, fn((K, ())) -> K>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter().map(|(k, ())| k)
    }
}

impl<'a, K: Hash + Eq + Clone> IntoIterator for &'a OrderedSet<K> {
    type Item = &'a K;
    type IntoIter = Box<dyn DoubleEndedIterator<Item = &'a K> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::{OrderedMap, OrderedSet};

    #[test]
    fn js_map_order() {
        let mut m = OrderedMap::new();
        for i in 0..100 {
            m.insert(i, i * 10);
        }
        // Replace in place keeps the position.
        assert_eq!(m.insert(5, 55), Some(50));
        // Removing most of them compacts; order of the rest is kept.
        for i in (0..100).filter(|i| i % 3 != 0) {
            assert!(m.remove(&i).is_some());
        }
        // Re-insert of a removed key goes to the end.
        m.insert(1, 1);
        let keys: Vec<i32> = m.keys().copied().collect();
        let mut expected: Vec<i32> = (0..100).filter(|i| i % 3 == 0).collect();
        expected.push(1);
        assert_eq!(keys, expected);
        assert_eq!(m.get(&99), Some(&990));
        assert_eq!(m.get(&2), None);
        assert_eq!(m.len(), expected.len());
        assert_eq!(m.get_index(1), Some((&3, &30)));
        *m.entry(7).or_insert(0) += 1;
        *m.entry(3).or_insert(0) += 1;
        assert_eq!(m.get(&3), Some(&31));
        assert_eq!(m.last(), Some((&7, &1)));
        m.retain(|k, _| k % 2 == 1);
        assert!(m.keys().all(|k| k % 2 == 1));
        for k in m.keys().copied().collect::<Vec<_>>() {
            m.remove(&k);
        }
        assert!(m.is_empty());
        m.insert(7, 7);
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![7]);
    }

    #[test]
    fn js_set_order() {
        let mut s: OrderedSet<String> = ["b", "a", "c"].iter().map(|s| s.to_string()).collect();
        assert!(!s.insert("b".into()));
        assert!(s.remove("b"));
        assert!(s.insert("b".into()));
        assert_eq!(s.iter().map(String::as_str).collect::<Vec<_>>(), vec!["a", "c", "b"]);
        assert!(s.contains("a"));
    }
}

#[cfg(test)]
mod live_capacity_tests {
    use super::*;
    #[test]
    fn burst_removal_retires_both_stores_without_changing_survivor_order_or_identity() {
        for population in [128,8192] {
            let mut map = OrderedMap::new();
            let survivor = std::rc::Rc::new(17);
            map.insert(0,survivor.clone());
            for key in 1..population { map.insert(key,std::rc::Rc::new(key)); }
            let retired = std::rc::Rc::downgrade(map.get(&1).unwrap());
            for key in 1..population { map.remove(&key); }
            assert!(retired.upgrade().is_none(),"backing retirement is independent of correct payload retirement");
            assert_eq!(map.keys().copied().collect::<Vec<_>>(),[0]);
            assert!(std::rc::Rc::ptr_eq(map.get(&0).unwrap(),&survivor));
            assert!(map.slots.capacity() <= 4 * crate::live_capacity::LIVE_SET_FLOOR);
            // Hashbrown's usable capacity is rounded to its bucket load factor.
            assert!(map.index.capacity() <= 8 * crate::live_capacity::LIVE_SET_FLOOR);
            map.insert(1,std::rc::Rc::new(1));
            assert_eq!(map.keys().copied().collect::<Vec<_>>(),[0,1]);
            map.clear();
            assert!(map.slots.capacity() <= 4 * crate::live_capacity::LIVE_SET_FLOOR);
        }
    }
}
