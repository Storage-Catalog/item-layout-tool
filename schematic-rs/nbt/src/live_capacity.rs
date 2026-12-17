//! Amortized retirement for authoritative live sets. Mutation owns occupancy, so deletion
//! can reclaim historical peak backing without a periodic census or per-delete full rebuild.
//! Below one-quarter occupancy, shrink toward twice the live count with a reusable small floor.
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash};

pub const LIVE_SET_FLOOR: usize = 32;
pub fn retirement_target(live: usize, capacity: usize, floor: usize) -> Option<usize> {
    (capacity > live.max(floor).saturating_mul(4)).then(|| live.saturating_mul(2).max(floor))
}
pub fn retire_map<K: Eq + Hash, V, S: BuildHasher>(values: &mut HashMap<K, V, S>) {
    if let Some(target) = retirement_target(values.len(), values.capacity(), LIVE_SET_FLOOR) {
        values.shrink_to(target);
    }
}
pub fn retire_set<K: Eq + Hash, S: BuildHasher>(values: &mut HashSet<K, S>) {
    if let Some(target) = retirement_target(values.len(), values.capacity(), LIVE_SET_FLOOR) {
        values.shrink_to(target);
    }
}
pub fn retire_vec<V>(values: &mut Vec<V>) {
    if let Some(target) = retirement_target(values.len(), values.capacity(), LIVE_SET_FLOOR) {
        values.shrink_to(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retirement_has_geometric_hysteresis_and_a_bounded_empty_floor() {
        assert_eq!(retirement_target(100, 400, 32), None);
        assert_eq!(retirement_target(99, 400, 32), Some(198));
        assert_eq!(retirement_target(0, 4096, 32), Some(32));
        assert_eq!(retirement_target(0, 128, 32), None);
        assert_eq!(retirement_target(usize::MAX, usize::MAX, 32), None);
    }
}
