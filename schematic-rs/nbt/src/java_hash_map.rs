//! `java.util.HashMap` (and `HashSet`, a map whose values are unit), node for node, so its iteration order is the
//! game's after any history of puts, removals and table growth: the buckets in index order (`HashMap.hash(key)`,
//! the `hashCode` spread by `h ^ h >>> 16`, masked by the table length), each bin's `next` chain. A list bin keeps
//! insertion order; a bin of nine in a table of 64 or more is a red-black tree (`TreeNode`) whose chain the tree's
//! own operations reorder (its root is moved to the front after each insertion and removal); a resize splits each
//! bin keeping order, untreeifying a half of six or fewer; the table doubles past three quarters full, and below 64
//! buckets a bin reaching nine doubles it instead of becoming a tree. The table never shrinks; `clear` keeps it.
//!
//! The one owner every port that needs a Java hash map's or set's order goes through (an advancement's listener
//! maps, a data pack's tag builders and their dependency sort, an entity's tags and a team's members, the block
//! position sets of explosions and features, the custom boss bars). Copying a map into another (`new HashMap<>(m)`,
//! `putAll`, `forEach(other::put)`) is a fresh map filled in the first one's iteration order, which [`JavaHashMap::
//! transfer`] spells out.
//!
//! A tree orders two keys of different `hashCode`s by hash. Two distinct keys of one `hashCode` are ordered by the key
//! class's `compareTo` when it is comparable to itself (`Identifier`, `String`); otherwise the game falls back to
//! `tieBreakOrder` (`System.identityHashCode`), which differs from run to run and which no port can reproduce, so such
//! a key supplies a fixed stand-in order ([`JavaHashKey::tie_order`]) and says so.
//!
//! A snapshot ([`JavaHashMapParts`]) carries the table's length, the entries in iteration order and each tree bin's
//! links; [`JavaHashMap::from_parts`] admits only a state the game could hold.

use std::cmp::Ordering;

/// What a key of a [`JavaHashMap`] supplies.
pub trait JavaHashKey: Clone + Eq {
    /// `hashCode()`.
    fn java_hash_code(&self) -> i32;
    /// The tree order of two distinct keys of one `hashCode`: `compareTo` for a key class comparable to itself, else
    /// the key's fixed stand-in for `tieBreakOrder`. Never `Equal` for distinct keys.
    fn tie_order(&self, other: &Self) -> Ordering;
}

/// `HashMap.TREEIFY_THRESHOLD`, `UNTREEIFY_THRESHOLD`, `MIN_TREEIFY_CAPACITY`, `MAXIMUM_CAPACITY` and
/// `DEFAULT_INITIAL_CAPACITY`.
const TREEIFY_THRESHOLD: usize = 8;
const UNTREEIFY_THRESHOLD: usize = 6;
const MIN_TREEIFY_CAPACITY: usize = 64;
pub const MAXIMUM_CAPACITY: usize = 1 << 30;
pub const DEFAULT_INITIAL_CAPACITY: usize = 16;

/// No node.
const NIL: u32 = u32::MAX;

/// `HashMap.table`. Its length is game state; its storage is a bucket array while the length is near the entry count
/// (every table the map grows itself) and the occupied buckets alone, in index order, past that (a table a snapshot
/// restores long after its entries were removed), so an admitted length allocates nothing for its empty buckets.
#[derive(Clone, Debug)]
enum Table {
    Dense(Vec<u32>),
    Sparse { len: usize, heads: std::collections::BTreeMap<usize, u32> },
}

impl Table {
    /// A table of `len` empty buckets for about `entries` entries.
    fn with_len(len: usize, entries: usize) -> Table {
        if len <= MIN_TREEIFY_CAPACITY.max(entries.saturating_mul(4)) {
            Table::Dense(vec![NIL; len])
        } else {
            Table::Sparse { len, heads: std::collections::BTreeMap::new() }
        }
    }

    fn len(&self) -> usize {
        match self {
            Table::Dense(heads) => heads.len(),
            Table::Sparse { len, .. } => *len,
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The first node of bucket `i`, or `NIL`.
    fn head(&self, i: usize) -> u32 {
        match self {
            Table::Dense(heads) => heads[i],
            Table::Sparse { heads, .. } => heads.get(&i).copied().unwrap_or(NIL),
        }
    }

    /// Make `node` (`NIL` empties it) the first node of bucket `i`.
    fn set(&mut self, i: usize, node: u32) {
        match self {
            Table::Dense(heads) => heads[i] = node,
            Table::Sparse { heads, .. } => {
                if node == NIL {
                    heads.remove(&i);
                } else {
                    heads.insert(i, node);
                }
            }
        }
    }

    /// The occupied buckets ascending, with their first nodes.
    fn occupied(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        let (dense, sparse) = match self {
            Table::Dense(heads) => (Some(heads.iter().copied().enumerate().filter(|&(_, head)| head != NIL)), None),
            Table::Sparse { heads, .. } => (None, Some(heads.iter().map(|(&i, &head)| (i, head)))),
        };
        dense.into_iter().flatten().chain(sparse.into_iter().flatten())
    }

    /// Every bucket emptied, the length kept.
    fn clear(&mut self) {
        match self {
            Table::Dense(heads) => heads.iter_mut().for_each(|head| *head = NIL),
            Table::Sparse { heads, .. } => heads.clear(),
        }
    }
}

/// `HashMap.hash(key)`.
pub fn spread(hash_code: i32) -> i32 {
    hash_code ^ ((hash_code as u32) >> 16) as i32
}

/// `HashMap.tableSizeFor(cap)`: the least power of two at least `cap` (1 at least).
pub fn table_size_for(cap: usize) -> usize {
    cap.max(1).next_power_of_two().min(MAXIMUM_CAPACITY)
}

/// The longest table a map that never held more than `entries` keys can have: it doubles past three quarters full,
/// and below 64 buckets a long bin doubles it, and it never shrinks.
pub fn max_table_for(entries: usize) -> usize {
    MIN_TREEIFY_CAPACITY.max(entries.max(1).next_power_of_two() * 2).min(MAXIMUM_CAPACITY)
}

/// `threshold` at the default load factor once a table of `capacity` exists: `(int) (capacity * 0.75f)`.
fn threshold_of(capacity: usize) -> usize {
    if capacity >= MAXIMUM_CAPACITY { i32::MAX as usize } else { capacity * 3 / 4 }
}

/// A `HashMap.Node`, or a `TreeNode` (`tree`) with its red-black links, as indices into the map's nodes.
#[derive(Clone, Debug)]
struct Node<K, V> {
    key: K,
    value: V,
    /// `HashMap.hash(key)`.
    hash: i32,
    next: u32,
    tree: bool,
    parent: u32,
    left: u32,
    right: u32,
    prev: u32,
    red: bool,
}

/// One tree bin of a snapshot: the index (in the entries) of its first node, and each of its nodes' `left`, `right`
/// (offsets in the bin's chain, `None` for no child) and colour, in chain order. The root is the node no link reaches:
/// the first, unless an iterator's removal (which does not move the root to the front) left it further on.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeBinParts {
    pub first: usize,
    pub links: Vec<(Option<usize>, Option<usize>, bool)>,
}

/// A map as a snapshot holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct JavaHashMapParts<K, V> {
    /// The table's length (0 before the first put of a map made with no table yet).
    pub capacity: usize,
    pub entries: Vec<(K, V)>,
    pub trees: Vec<TreeBinParts>,
}

/// A `java.util.HashMap<K, V>` at the default load factor.
#[derive(Clone, Debug)]
pub struct JavaHashMap<K, V> {
    /// `HashMap.table`: empty until the first put.
    table: Table,
    /// The length the first table takes (`tableSizeFor(initialCapacity)`, 16 by default).
    initial: usize,
    nodes: Vec<Option<Node<K, V>>>,
    free: Vec<u32>,
    count: usize,
}

/// A `java.util.HashSet<K>`.
pub type JavaHashSet<K> = JavaHashMap<K, ()>;

impl<K: JavaHashKey, V> Default for JavaHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: JavaHashKey, V> JavaHashMap<K, V> {
    /// `new HashMap<>()`.
    pub fn new() -> Self {
        Self::with_initial_capacity(DEFAULT_INITIAL_CAPACITY)
    }

    /// `new HashMap<>(initialCapacity)`: the first table is `tableSizeFor(initialCapacity)` long.
    pub fn with_initial_capacity(initial_capacity: usize) -> Self {
        JavaHashMap { table: Table::Dense(Vec::new()), initial: table_size_for(initial_capacity), nodes: Vec::new(), free: Vec::new(), count: 0 }
    }

    /// A fresh `new HashMap<>()` filled from `entries` in order (`putAll` / `forEach(map::put)` of another map's
    /// iteration).
    pub fn transfer(entries: impl IntoIterator<Item = (K, V)>) -> Self {
        let mut map = Self::new();
        for (key, value) in entries {
            map.insert(key, value);
        }
        map
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The table's length (0 before the first put).
    pub fn capacity(&self) -> usize {
        self.table.len()
    }

    fn n(&self, i: u32) -> &Node<K, V> {
        self.nodes[i as usize].as_ref().expect("a live node of the map")
    }

    fn m(&mut self, i: u32) -> &mut Node<K, V> {
        self.nodes[i as usize].as_mut().expect("a live node of the map")
    }

    fn bin(&self, hash: i32) -> usize {
        (hash as u32 as usize) & (self.table.len() - 1)
    }

    fn threshold(&self) -> usize {
        threshold_of(self.table.len())
    }

    fn new_node(&mut self, hash: i32, key: K, value: V, next: u32, tree: bool) -> u32 {
        let node = Node { key, value, hash, next, tree, parent: NIL, left: NIL, right: NIL, prev: NIL, red: false };
        match self.free.pop() {
            Some(i) => {
                self.nodes[i as usize] = Some(node);
                i
            }
            None => {
                self.nodes.push(Some(node));
                (self.nodes.len() - 1) as u32
            }
        }
    }

    fn release(&mut self, i: u32) -> V {
        let node = self.nodes[i as usize].take().expect("a live node of the map");
        self.free.push(i);
        node.value
    }

    /// The tree direction of `key` (of spread hash `hash`) against `node`: -1 left, 1 right, 0 the same key.
    fn direction(&self, hash: i32, key: &K, node: u32) -> i32 {
        let node = self.n(node);
        if node.hash > hash {
            return -1;
        }
        if node.hash < hash {
            return 1;
        }
        if node.key == *key {
            return 0;
        }
        match key.tie_order(&node.key) {
            Ordering::Greater => 1,
            _ => -1,
        }
    }

    /// `getNode`: the key's node, or `NIL`.
    fn find(&self, key: &K) -> u32 {
        self.find_by(key.java_hash_code(), |held| held == key)
    }

    /// `getNode` of the key whose `hashCode` is `hash_code` and which `is` accepts, or `NIL`. The bin's chain holds
    /// every node of a tree bin too, so the chain is walked either way.
    fn find_by(&self, hash_code: i32, is: impl Fn(&K) -> bool) -> u32 {
        if self.table.is_empty() {
            return NIL;
        }
        let hash = spread(hash_code);
        let mut e = self.table.head(self.bin(hash));
        while e != NIL {
            let node = self.n(e);
            if node.hash == hash && is(&node.key) {
                return e;
            }
            e = node.next;
        }
        NIL
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.find(key) != NIL
    }

    /// `containsKey` by a borrowed form of the key: its `hashCode` and an equality test (no key is built).
    pub fn contains_by(&self, hash_code: i32, is: impl Fn(&K) -> bool) -> bool {
        self.find_by(hash_code, is) != NIL
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        let at = self.find(key);
        (at != NIL).then(|| &self.n(at).value)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        let at = self.find(key);
        if at == NIL {
            return None;
        }
        Some(&mut self.m(at).value)
    }

    /// `put` (`HashMap.putVal`): the value a present key held (the key keeps its place), else `None`.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let hash = spread(key.java_hash_code());
        if self.table.is_empty() {
            self.resize();
        }
        let i = self.bin(hash);
        let p = self.table.head(i);
        if p == NIL {
            let x = self.new_node(hash, key, value, NIL, false);
            self.table.set(i, x);
        } else if self.n(p).hash == hash && self.n(p).key == key {
            return Some(std::mem::replace(&mut self.m(p).value, value));
        } else if self.n(p).tree {
            let root = self.root_of(p);
            if let Err(existing) = self.put_tree_val(root, hash, key, value) {
                return Some(existing);
            }
        } else {
            let mut q = p;
            let mut bin_count = 0;
            loop {
                let e = self.n(q).next;
                if e == NIL {
                    let x = self.new_node(hash, key, value, NIL, false);
                    self.m(q).next = x;
                    if bin_count >= TREEIFY_THRESHOLD - 1 {
                        self.treeify_bin(hash);
                    }
                    break;
                }
                if self.n(e).hash == hash && self.n(e).key == key {
                    return Some(std::mem::replace(&mut self.m(e).value, value));
                }
                q = e;
                bin_count += 1;
            }
        }
        self.count += 1;
        if self.count > self.threshold() {
            self.resize();
        }
        None
    }

    /// `remove(key)` (`HashMap.removeNode`, movable): the value the key held.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        if self.table.is_empty() {
            return None;
        }
        let hash = spread(key.java_hash_code());
        let index = self.bin(hash);
        let mut p = self.table.head(index);
        if p == NIL {
            return None;
        }
        let mut node = NIL;
        if self.n(p).hash == hash && self.n(p).key == *key {
            node = p;
        } else if self.n(p).next != NIL {
            if self.n(p).tree {
                node = self.find(key);
            } else {
                let mut e = self.n(p).next;
                while e != NIL {
                    if self.n(e).hash == hash && self.n(e).key == *key {
                        node = e;
                        break;
                    }
                    p = e;
                    e = self.n(e).next;
                }
            }
        }
        if node == NIL {
            return None;
        }
        if self.n(node).tree {
            self.remove_tree_node(node, true);
        } else if node == p {
            self.table.set(index, self.n(node).next);
        } else {
            let next = self.n(node).next;
            self.m(p).next = next;
        }
        self.count -= 1;
        Some(self.release(node))
    }

    /// `iterator().next()` then `iterator.remove()` (`HashMap.removeNode`, not movable): the first entry in iteration
    /// order, taken out (a tree bin it leaves keeps its chain order and its shape class).
    pub fn poll_first(&mut self) -> Option<(K, V)> {
        let (index, node) = self.table.occupied().next()?;
        if self.n(node).tree {
            self.remove_tree_node(node, false);
        } else {
            self.table.set(index, self.n(node).next);
        }
        self.count -= 1;
        let taken = self.nodes[node as usize].take().expect("a live node of the map");
        self.free.push(node);
        Some((taken.key, taken.value))
    }

    /// `clear`: every entry gone, the table kept at its length.
    pub fn clear(&mut self) {
        if self.count == 0 {
            return;
        }
        self.count = 0;
        self.table.clear();
        self.nodes.clear();
        self.free.clear();
    }

    /// The entries in iteration order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.table.occupied().flat_map(move |(_, head)| {
            let mut e = head;
            std::iter::from_fn(move || {
                if e == NIL {
                    return None;
                }
                let node = self.n(e);
                e = node.next;
                Some((&node.key, &node.value))
            })
        })
    }

    /// Every value, in no particular order (a search by something other than the key).
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> + '_ {
        self.nodes.iter_mut().flatten().map(|node| &mut node.value)
    }

    /// The keys in iteration order.
    pub fn keys(&self) -> impl Iterator<Item = &K> + '_ {
        self.iter().map(|(key, _)| key)
    }

    // --- the table ---------------------------------------------------------------------------------------------------

    /// `resize`: the first table, or twice the buckets, each bin split in order.
    fn resize(&mut self) {
        let old_cap = self.table.len();
        if old_cap >= MAXIMUM_CAPACITY {
            return;
        }
        let new_cap = if old_cap == 0 { self.initial } else { old_cap * 2 };
        let old_tab = std::mem::replace(&mut self.table, Table::with_len(new_cap, self.count));
        for (j, head) in old_tab.occupied() {
            if self.n(head).next == NIL {
                let at = self.bin(self.n(head).hash);
                self.table.set(at, head);
            } else if self.n(head).tree {
                self.split(head, j, old_cap);
            } else {
                let (mut lo_head, mut lo_tail, mut hi_head, mut hi_tail) = (NIL, NIL, NIL, NIL);
                let mut e = head;
                while e != NIL {
                    let next = self.n(e).next;
                    if (self.n(e).hash as u32 as usize) & old_cap == 0 {
                        if lo_tail == NIL { lo_head = e } else { self.m(lo_tail).next = e }
                        lo_tail = e;
                    } else {
                        if hi_tail == NIL { hi_head = e } else { self.m(hi_tail).next = e }
                        hi_tail = e;
                    }
                    e = next;
                }
                if lo_tail != NIL {
                    self.m(lo_tail).next = NIL;
                    self.table.set(j, lo_head);
                }
                if hi_tail != NIL {
                    self.m(hi_tail).next = NIL;
                    self.table.set(j + old_cap, hi_head);
                }
            }
        }
    }

    /// `treeifyBin`: a table under 64 resizes instead. The chain's nodes become tree nodes in place, in order.
    fn treeify_bin(&mut self, hash: i32) {
        if self.table.len() < MIN_TREEIFY_CAPACITY {
            self.resize();
            return;
        }
        let index = self.bin(hash);
        let hd = self.table.head(index);
        let mut tl = NIL;
        let mut e = hd;
        while e != NIL {
            let node = self.m(e);
            node.tree = true;
            node.parent = NIL;
            node.left = NIL;
            node.right = NIL;
            node.red = false;
            node.prev = tl;
            tl = e;
            e = node.next;
        }
        if hd != NIL {
            self.treeify(hd);
        }
    }

    fn root_of(&self, mut node: u32) -> u32 {
        while self.n(node).parent != NIL {
            node = self.n(node).parent;
        }
        node
    }

    /// `TreeNode.treeify`: the chain from `head` made a tree, its root moved to the front.
    fn treeify(&mut self, head: u32) {
        let mut root = NIL;
        let mut x = head;
        while x != NIL {
            let next = self.n(x).next;
            self.m(x).left = NIL;
            self.m(x).right = NIL;
            if root == NIL {
                self.m(x).parent = NIL;
                self.m(x).red = false;
                root = x;
            } else {
                let mut p = root;
                loop {
                    let dir = {
                        let node = self.n(x);
                        self.direction(node.hash, &node.key, p)
                    };
                    let xp = p;
                    let child = if dir <= 0 { self.n(p).left } else { self.n(p).right };
                    if child == NIL {
                        self.m(x).parent = xp;
                        if dir <= 0 { self.m(xp).left = x } else { self.m(xp).right = x }
                        root = self.balance_insertion(root, x);
                        break;
                    }
                    p = child;
                }
            }
            x = next;
        }
        self.move_root_to_front(root);
    }

    /// `TreeNode.untreeify`: the chain from `head` as plain nodes, in place.
    fn untreeify(&mut self, head: u32) -> u32 {
        let mut q = head;
        while q != NIL {
            let node = self.m(q);
            node.tree = false;
            node.parent = NIL;
            node.left = NIL;
            node.right = NIL;
            node.prev = NIL;
            node.red = false;
            q = node.next;
        }
        head
    }

    /// `TreeNode.moveRootToFront`.
    fn move_root_to_front(&mut self, root: u32) {
        if root == NIL {
            return;
        }
        let index = self.bin(self.n(root).hash);
        let first = self.table.head(index);
        if root == first {
            return;
        }
        self.table.set(index, root);
        let rp = self.n(root).prev;
        let rn = self.n(root).next;
        if rn != NIL {
            self.m(rn).prev = rp;
        }
        if rp != NIL {
            self.m(rp).next = rn;
        }
        if first != NIL {
            self.m(first).prev = root;
        }
        self.m(root).next = first;
        self.m(root).prev = NIL;
    }

    /// `TreeNode.putTreeVal`: `Err` with the old value when the key is present (its value replaced).
    fn put_tree_val(&mut self, root: u32, hash: i32, key: K, value: V) -> Result<(), V> {
        let mut p = root;
        loop {
            let dir = self.direction(hash, &key, p);
            if dir == 0 {
                return Err(std::mem::replace(&mut self.m(p).value, value));
            }
            let xp = p;
            let child = if dir <= 0 { self.n(p).left } else { self.n(p).right };
            if child == NIL {
                let xpn = self.n(xp).next;
                let x = self.new_node(hash, key, value, xpn, true);
                if dir <= 0 { self.m(xp).left = x } else { self.m(xp).right = x }
                self.m(xp).next = x;
                self.m(x).parent = xp;
                self.m(x).prev = xp;
                if xpn != NIL {
                    self.m(xpn).prev = x;
                }
                let r = self.balance_insertion(root, x);
                self.move_root_to_front(r);
                return Ok(());
            }
            p = child;
        }
    }

    fn red(&self, n: u32) -> bool {
        n != NIL && self.n(n).red
    }

    fn parent(&self, n: u32) -> u32 {
        if n == NIL { NIL } else { self.n(n).parent }
    }

    fn rotate_left(&mut self, mut root: u32, p: u32) -> u32 {
        if p == NIL {
            return root;
        }
        let r = self.n(p).right;
        if r == NIL {
            return root;
        }
        let rl = self.n(r).left;
        self.m(p).right = rl;
        if rl != NIL {
            self.m(rl).parent = p;
        }
        let pp = self.n(p).parent;
        self.m(r).parent = pp;
        if pp == NIL {
            root = r;
            self.m(r).red = false;
        } else if self.n(pp).left == p {
            self.m(pp).left = r;
        } else {
            self.m(pp).right = r;
        }
        self.m(r).left = p;
        self.m(p).parent = r;
        root
    }

    fn rotate_right(&mut self, mut root: u32, p: u32) -> u32 {
        if p == NIL {
            return root;
        }
        let l = self.n(p).left;
        if l == NIL {
            return root;
        }
        let lr = self.n(l).right;
        self.m(p).left = lr;
        if lr != NIL {
            self.m(lr).parent = p;
        }
        let pp = self.n(p).parent;
        self.m(l).parent = pp;
        if pp == NIL {
            root = l;
            self.m(l).red = false;
        } else if self.n(pp).right == p {
            self.m(pp).right = l;
        } else {
            self.m(pp).left = l;
        }
        self.m(l).right = p;
        self.m(p).parent = l;
        root
    }

    /// `TreeNode.balanceInsertion`.
    fn balance_insertion(&mut self, mut root: u32, mut x: u32) -> u32 {
        self.m(x).red = true;
        loop {
            let mut xp = self.n(x).parent;
            if xp == NIL {
                self.m(x).red = false;
                return x;
            }
            let mut xpp = self.n(xp).parent;
            if !self.n(xp).red || xpp == NIL {
                return root;
            }
            let xppl = self.n(xpp).left;
            if xp == xppl {
                let xppr = self.n(xpp).right;
                if self.red(xppr) {
                    self.m(xppr).red = false;
                    self.m(xp).red = false;
                    self.m(xpp).red = true;
                    x = xpp;
                } else {
                    if x == self.n(xp).right {
                        x = xp;
                        root = self.rotate_left(root, x);
                        xp = self.n(x).parent;
                        xpp = self.parent(xp);
                    }
                    if xp != NIL {
                        self.m(xp).red = false;
                        if xpp != NIL {
                            self.m(xpp).red = true;
                            root = self.rotate_right(root, xpp);
                        }
                    }
                }
            } else if self.red(xppl) {
                self.m(xppl).red = false;
                self.m(xp).red = false;
                self.m(xpp).red = true;
                x = xpp;
            } else {
                if x == self.n(xp).left {
                    x = xp;
                    root = self.rotate_right(root, x);
                    xp = self.n(x).parent;
                    xpp = self.parent(xp);
                }
                if xp != NIL {
                    self.m(xp).red = false;
                    if xpp != NIL {
                        self.m(xpp).red = true;
                        root = self.rotate_left(root, xpp);
                    }
                }
            }
        }
    }

    /// `TreeNode.balanceDeletion`.
    fn balance_deletion(&mut self, mut root: u32, mut x: u32) -> u32 {
        loop {
            if x == NIL || x == root {
                return root;
            }
            let mut xp = self.n(x).parent;
            if xp == NIL {
                self.m(x).red = false;
                return x;
            }
            if self.n(x).red {
                self.m(x).red = false;
                return root;
            }
            let xpl = self.n(xp).left;
            if xpl == x {
                let mut xpr = self.n(xp).right;
                if self.red(xpr) {
                    self.m(xpr).red = false;
                    self.m(xp).red = true;
                    root = self.rotate_left(root, xp);
                    xp = self.n(x).parent;
                    xpr = if xp == NIL { NIL } else { self.n(xp).right };
                }
                if xpr == NIL {
                    x = xp;
                } else {
                    let sl = self.n(xpr).left;
                    let mut sr = self.n(xpr).right;
                    if !self.red(sr) && !self.red(sl) {
                        self.m(xpr).red = true;
                        x = xp;
                    } else {
                        if !self.red(sr) {
                            if sl != NIL {
                                self.m(sl).red = false;
                            }
                            self.m(xpr).red = true;
                            root = self.rotate_right(root, xpr);
                            xp = self.n(x).parent;
                            xpr = if xp == NIL { NIL } else { self.n(xp).right };
                        }
                        if xpr != NIL {
                            let colour = xp != NIL && self.n(xp).red;
                            self.m(xpr).red = colour;
                            sr = self.n(xpr).right;
                            if sr != NIL {
                                self.m(sr).red = false;
                            }
                        }
                        if xp != NIL {
                            self.m(xp).red = false;
                            root = self.rotate_left(root, xp);
                        }
                        x = root;
                    }
                }
            } else {
                let mut xpl = xpl;
                if self.red(xpl) {
                    self.m(xpl).red = false;
                    self.m(xp).red = true;
                    root = self.rotate_right(root, xp);
                    xp = self.n(x).parent;
                    xpl = if xp == NIL { NIL } else { self.n(xp).left };
                }
                if xpl == NIL {
                    x = xp;
                } else {
                    let mut sl = self.n(xpl).left;
                    let sr = self.n(xpl).right;
                    if !self.red(sl) && !self.red(sr) {
                        self.m(xpl).red = true;
                        x = xp;
                    } else {
                        if !self.red(sl) {
                            if sr != NIL {
                                self.m(sr).red = false;
                            }
                            self.m(xpl).red = true;
                            root = self.rotate_left(root, xpl);
                            xp = self.n(x).parent;
                            xpl = if xp == NIL { NIL } else { self.n(xp).left };
                        }
                        if xpl != NIL {
                            let colour = xp != NIL && self.n(xp).red;
                            self.m(xpl).red = colour;
                            sl = self.n(xpl).left;
                            if sl != NIL {
                                self.m(sl).red = false;
                            }
                        }
                        if xp != NIL {
                            self.m(xp).red = false;
                            root = self.rotate_right(root, xp);
                        }
                        x = root;
                    }
                }
            }
        }
    }

    /// `TreeNode.removeTreeNode(map, tab, movable)`: an iterator's removal (`movable` false) neither makes a small tree
    /// a list again nor moves the root to the front.
    fn remove_tree_node(&mut self, p: u32, movable: bool) {
        let index = self.bin(self.n(p).hash);
        let original = self.table.head(index);
        if original == NIL {
            return;
        }
        let mut first = original;
        let mut root = original;
        let succ = self.n(p).next;
        let pred = self.n(p).prev;
        if pred == NIL {
            first = succ;
            self.table.set(index, succ);
        } else {
            self.m(pred).next = succ;
        }
        if succ != NIL {
            self.m(succ).prev = pred;
        }
        if first == NIL {
            return;
        }
        root = self.root_of(root);
        let rl = self.n(root).left;
        if movable && (self.n(root).right == NIL || rl == NIL || self.n(rl).left == NIL) {
            // Too small: the bin becomes a list again.
            let head = self.untreeify(first);
            self.table.set(index, head);
            return;
        }
        let (pl, pr) = (self.n(p).left, self.n(p).right);
        let replacement;
        if pl != NIL && pr != NIL {
            // The successor takes the removed node's place in the tree (their colours swapped).
            let mut s = pr;
            while self.n(s).left != NIL {
                s = self.n(s).left;
            }
            let c = self.n(s).red;
            let p_red = self.n(p).red;
            self.m(s).red = p_red;
            self.m(p).red = c;
            let sr = self.n(s).right;
            let pp = self.n(p).parent;
            if s == pr {
                self.m(p).parent = s;
                self.m(s).right = p;
            } else {
                let sp = self.n(s).parent;
                self.m(p).parent = sp;
                if sp != NIL {
                    if s == self.n(sp).left { self.m(sp).left = p } else { self.m(sp).right = p }
                }
                self.m(s).right = pr;
                if pr != NIL {
                    self.m(pr).parent = s;
                }
            }
            self.m(p).left = NIL;
            self.m(p).right = sr;
            if sr != NIL {
                self.m(sr).parent = p;
            }
            self.m(s).left = pl;
            if pl != NIL {
                self.m(pl).parent = s;
            }
            self.m(s).parent = pp;
            if pp == NIL {
                root = s;
            } else if p == self.n(pp).left {
                self.m(pp).left = s;
            } else {
                self.m(pp).right = s;
            }
            replacement = if sr != NIL { sr } else { p };
        } else if pl != NIL {
            replacement = pl;
        } else if pr != NIL {
            replacement = pr;
        } else {
            replacement = p;
        }
        if replacement != p {
            let pp = self.n(p).parent;
            self.m(replacement).parent = pp;
            if pp == NIL {
                root = replacement;
                self.m(replacement).red = false;
            } else if p == self.n(pp).left {
                self.m(pp).left = replacement;
            } else {
                self.m(pp).right = replacement;
            }
            let node = self.m(p);
            node.left = NIL;
            node.right = NIL;
            node.parent = NIL;
        }
        let r = if self.n(p).red { root } else { self.balance_deletion(root, replacement) };
        if replacement == p {
            let pp = self.n(p).parent;
            self.m(p).parent = NIL;
            if pp != NIL {
                if p == self.n(pp).left {
                    self.m(pp).left = NIL;
                } else if p == self.n(pp).right {
                    self.m(pp).right = NIL;
                }
            }
        }
        if movable {
            self.move_root_to_front(r);
        }
    }

    /// `TreeNode.split`: a tree bin from `b` at `index` split over the doubled table by the `bit` of each hash.
    fn split(&mut self, b: u32, index: usize, bit: usize) {
        let (mut lo_head, mut lo_tail, mut hi_head, mut hi_tail) = (NIL, NIL, NIL, NIL);
        let (mut lc, mut hc) = (0, 0);
        let mut e = b;
        while e != NIL {
            let next = self.n(e).next;
            self.m(e).next = NIL;
            if (self.n(e).hash as u32 as usize) & bit == 0 {
                self.m(e).prev = lo_tail;
                if lo_tail == NIL { lo_head = e } else { self.m(lo_tail).next = e }
                lo_tail = e;
                lc += 1;
            } else {
                self.m(e).prev = hi_tail;
                if hi_tail == NIL { hi_head = e } else { self.m(hi_tail).next = e }
                hi_tail = e;
                hc += 1;
            }
            e = next;
        }
        if lo_head != NIL {
            if lc <= UNTREEIFY_THRESHOLD {
                let head = self.untreeify(lo_head);
                self.table.set(index, head);
            } else {
                self.table.set(index, lo_head);
                if hi_head != NIL {
                    self.treeify(lo_head);
                }
            }
        }
        if hi_head != NIL {
            if hc <= UNTREEIFY_THRESHOLD {
                let head = self.untreeify(hi_head);
                self.table.set(index + bit, head);
            } else {
                self.table.set(index + bit, hi_head);
                if lo_head != NIL {
                    self.treeify(hi_head);
                }
            }
        }
    }
}

// --- the snapshot ----------------------------------------------------------------------------------------------------

impl<K: JavaHashKey, V: Clone> JavaHashMap<K, V> {
    /// The map as a snapshot holds it.
    pub fn to_parts(&self) -> JavaHashMapParts<K, V> {
        let mut entries = Vec::with_capacity(self.count);
        let mut trees = Vec::new();
        for (_, head) in self.table.occupied() {
            let mut chain = Vec::new();
            let mut e = head;
            while e != NIL {
                chain.push(e);
                e = self.n(e).next;
            }
            if head != NIL && self.n(head).tree {
                let offset = |i: u32| (i != NIL).then(|| chain.iter().position(|&c| c == i)).flatten();
                let links = chain.iter().map(|&node| {
                    let n = self.n(node);
                    (offset(n.left), offset(n.right), n.red)
                });
                trees.push(TreeBinParts { first: entries.len(), links: links.collect() });
            }
            for node in chain {
                let n = self.n(node);
                entries.push((n.key.clone(), n.value.clone()));
            }
        }
        JavaHashMapParts { capacity: self.table.len(), entries, trees }
    }

    /// A snapshot's map, when it is one the game could hold with a table no longer than `max_capacity`: a power-of-two
    /// table at least the default 16 long (none only while empty) under three quarters full, distinct keys in bucket
    /// order, and each tree bin (only in a table of 64 or more) a whole bin whose links make one red-black search tree.
    /// A table far longer than its entries is stored by occupied bucket, so its length allocates nothing.
    pub fn from_parts(parts: &JavaHashMapParts<K, V>, max_capacity: usize) -> Option<Self> {
        let JavaHashMapParts { capacity, entries, trees } = parts;
        let capacity = *capacity;
        if capacity == 0 {
            return (entries.is_empty() && trees.is_empty()).then(Self::new);
        }
        if !capacity.is_power_of_two()
            || capacity < DEFAULT_INITIAL_CAPACITY
            || capacity > max_capacity.min(MAXIMUM_CAPACITY)
            || entries.len() > threshold_of(capacity)
        {
            return None;
        }
        let mut map = Self::new();
        map.table = Table::with_len(capacity, entries.len());
        let hashes: Vec<i32> = entries.iter().map(|(key, _)| spread(key.java_hash_code())).collect();
        let buckets: Vec<usize> = hashes.iter().map(|&hash| map.bin(hash)).collect();
        if buckets.windows(2).any(|pair| pair[1] < pair[0]) {
            return None;
        }
        let mut tree = 0;
        let mut i = 0;
        while i < entries.len() {
            let index = buckets[i];
            let mut end = i + 1;
            while end < entries.len() && buckets[end] == index {
                end += 1;
            }
            for a in i..end {
                if entries[a + 1..end].iter().any(|(key, _)| *key == entries[a].0) {
                    return None;
                }
            }
            let bin = trees.get(tree).filter(|bin| bin.first == i);
            if bin.is_some() && capacity < MIN_TREEIFY_CAPACITY {
                return None;
            }
            let chain: Vec<u32> = (i..end).map(|k| map.new_node(hashes[k], entries[k].0.clone(), entries[k].1.clone(), NIL, bin.is_some())).collect();
            for k in 0..chain.len() - 1 {
                map.m(chain[k]).next = chain[k + 1];
                if bin.is_some() {
                    map.m(chain[k + 1]).prev = chain[k];
                }
            }
            if let Some(bin) = bin {
                tree += 1;
                if bin.links.len() != chain.len() {
                    return None;
                }
                for (k, &(left, right, red)) in bin.links.iter().enumerate() {
                    map.m(chain[k]).red = red;
                    for (child, is_left) in [(left, true), (right, false)] {
                        let Some(child) = child else { continue };
                        let child = *chain.get(child)?;
                        if is_left { map.m(chain[k]).left = child } else { map.m(chain[k]).right = child }
                        map.m(child).parent = chain[k];
                    }
                }
                if !map.is_red_black_search_tree(&chain) {
                    return None;
                }
            }
            map.table.set(index, chain[0]);
            i = end;
        }
        if tree != trees.len() {
            return None;
        }
        map.count = entries.len();
        Some(map)
    }

    /// Whether `chain`'s links make one red-black binary search tree, rooted (black) at its one parentless node,
    /// reaching every node of the chain once.
    fn is_red_black_search_tree(&self, chain: &[u32]) -> bool {
        let Some(&root) = chain.iter().find(|&&node| self.n(node).parent == NIL) else { return false };
        if self.n(root).red {
            return false;
        }
        let place: std::collections::HashMap<u32, usize> = chain.iter().enumerate().map(|(at, &node)| (node, at)).collect();
        let mut reached = 0;
        let mut black_height: Option<usize> = None;
        // (node, lower bound, upper bound, black nodes above).
        let mut stack: Vec<(u32, u32, u32, usize)> = vec![(root, NIL, NIL, 0)];
        let mut seen = vec![false; chain.len()];
        while let Some((k, low, high, blacks)) = stack.pop() {
            let Some(&at) = place.get(&k) else { return false };
            if seen[at] {
                return false;
            }
            seen[at] = true;
            reached += 1;
            let node = self.n(k);
            let before = |a: u32, b: u32| self.direction(self.n(b).hash, &self.n(b).key, a) > 0;
            if (low != NIL && !before(low, k)) || (high != NIL && !before(k, high)) {
                return false;
            }
            if node.red && (self.red(node.left) || self.red(node.right)) {
                return false;
            }
            let blacks = blacks + usize::from(!node.red);
            for child in [node.left, node.right] {
                if child == NIL {
                    if *black_height.get_or_insert(blacks) != blacks {
                        return false;
                    }
                }
            }
            if node.left != NIL {
                stack.push((node.left, low, k, blacks));
            }
            if node.right != NIL {
                stack.push((node.right, k, high, blacks));
            }
        }
        reached == chain.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open_hash::java_string_hash;

    /// A key whose `hashCode` is chosen, ordered by its label when two share one (a stand-in tie order).
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Hashed(i32, u32);
    impl JavaHashKey for Hashed {
        fn java_hash_code(&self) -> i32 {
            self.0
        }
        fn tie_order(&self, other: &Self) -> Ordering {
            self.1.cmp(&other.1)
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Text(String);
    impl JavaHashKey for Text {
        fn java_hash_code(&self) -> i32 {
            java_string_hash(self.0.as_str())
        }
        fn tie_order(&self, other: &Self) -> Ordering {
            self.0.encode_utf16().cmp(other.0.encode_utf16())
        }
    }

    fn keys<V: Clone>(map: &JavaHashMap<Hashed, V>) -> Vec<u32> {
        map.keys().map(|key| key.1).collect()
    }

    #[test]
    fn list_bins_keep_insertion_order_and_the_table_grows_past_three_quarters() {
        let mut map = JavaHashSet::new();
        for (label, hash) in [(0, 17), (1, 1), (2, 33), (3, 2)] {
            map.insert(Hashed(hash, label), ());
        }
        assert_eq!(map.capacity(), 16);
        assert_eq!(keys(&map), vec![0, 1, 2, 3], "bucket 1 holds 17, 1, 33 in insertion order, then bucket 2");
        for label in 4..13 {
            map.insert(Hashed(100 + label as i32, label), ());
        }
        assert_eq!(map.capacity(), 32, "the thirteenth key passes 12");
        // The split keeps each half in order: 1 and 33 stay in bucket 1, 17 moves to bucket 17 (after 104..112).
        assert_eq!(keys(&map), vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 0]);
        assert_eq!(map.insert(Hashed(1, 1), ()), Some(()), "a present key keeps its place");
    }

    /// Nine keys of one bucket in a table of 64, put in ascending hash order: the bin becomes a red-black tree whose
    /// root (the fourth key) moves to the front of the chain, the rest keeping their order.
    #[test]
    fn a_ninth_key_in_a_bin_of_a_64_table_makes_a_tree_with_its_root_in_front() {
        let mut map = JavaHashSet::new();
        // Thirty fillers in buckets 1..=30 grow the table to 64 (past 12, then past 24).
        for label in 0..30 {
            map.insert(Hashed(label as i32 + 1, 1000 + label), ());
        }
        assert_eq!(map.capacity(), 64);
        for label in 0..9u32 {
            map.insert(Hashed(64 * (label as i32 + 1), label), ());
        }
        assert_eq!(map.capacity(), 64);
        let in_bin: Vec<u32> = keys(&map).into_iter().filter(|&k| k < 1000).collect();
        assert_eq!(in_bin, vec![3, 0, 1, 2, 4, 5, 6, 7, 8]);
        let parts = map.to_parts();
        assert_eq!(parts.trees.len(), 1);
        let restored = JavaHashMap::from_parts(&parts, 1 << 10).expect("a state the game holds");
        assert_eq!(keys(&restored), keys(&map));
        let mut map = restored;
        for label in 0..6u32 {
            assert!(map.remove(&Hashed(64 * (label as i32 + 1), label)).is_some());
        }
        assert!(JavaHashMap::from_parts(&map.to_parts(), 1 << 10).is_some());
        for label in 6..9u32 {
            assert!(map.contains_key(&Hashed(64 * (label as i32 + 1), label)));
        }
        assert_eq!(map.len(), 33);
    }

    #[test]
    fn snapshots_refuse_states_the_game_cannot_hold() {
        let mut map: JavaHashMap<Text, i32> = JavaHashMap::new();
        for (i, word) in ["Aa", "BB", "x", "y"].iter().enumerate() {
            map.insert(Text(word.to_string()), i as i32);
        }
        let parts = map.to_parts();
        assert!(JavaHashMap::from_parts(&parts, 16).is_some());
        assert!(JavaHashMap::from_parts(&parts, 8).is_none(), "a table past the caller's bound");
        let mut bad = parts.clone();
        bad.capacity = 24;
        assert!(JavaHashMap::from_parts(&bad, 64).is_none(), "not a power of two");
        let mut bad = parts.clone();
        bad.entries.reverse();
        assert!(JavaHashMap::from_parts(&bad, 64).is_none(), "out of bucket order");
        let mut bad = parts.clone();
        let first = bad.entries[0].clone();
        bad.entries.insert(1, first);
        assert!(JavaHashMap::from_parts(&bad, 64).is_none(), "a repeated key");
        let mut bad = parts;
        bad.trees.push(TreeBinParts { first: 0, links: vec![(None, None, false)] });
        assert!(JavaHashMap::from_parts(&bad, 64).is_none(), "a tree in a table under 64");
    }

    /// A restored table far longer than its entries allocates only its occupied buckets, and grows on from there as
    /// the game's would.
    #[test]
    fn a_long_restored_table_with_few_entries_behaves_as_the_long_table() {
        let parts = JavaHashMapParts { capacity: MAXIMUM_CAPACITY, entries: vec![(Hashed(5, 0), ()), (Hashed(1 << 29, 1), ())], trees: Vec::new() };
        let mut map = JavaHashMap::from_parts(&parts, MAXIMUM_CAPACITY).expect("an emptied long table");
        assert!(matches!(map.table, Table::Sparse { .. }));
        assert_eq!(keys(&map), vec![0, 1]);
        map.insert(Hashed(3, 2), ());
        assert_eq!(keys(&map), vec![2, 0, 1], "bucket 3 precedes bucket 5 in a table of 2^30");
        assert_eq!(map.to_parts().capacity, MAXIMUM_CAPACITY);
        let short = JavaHashMapParts { capacity: 8, entries: Vec::<(Hashed, ())>::new(), trees: Vec::new() };
        assert!(JavaHashMap::from_parts(&short, 64).is_none(), "below the default table");
    }

    /// An iterator's removal of a tree bin's first node neither untreeifies a small tree nor moves its root.
    #[test]
    fn poll_first_removes_through_the_iterator() {
        let mut map = JavaHashSet::new();
        for label in 0..30 {
            map.insert(Hashed(label as i32 + 1, 1000 + label), ());
        }
        for label in 0..9u32 {
            map.insert(Hashed(64 * (label as i32 + 1), label), ());
        }
        // Bucket 0 is the tree [3, 0, 1, 2, 4, 5, 6, 7, 8]; it comes first.
        let mut taken = Vec::new();
        for _ in 0..7 {
            taken.push(map.poll_first().expect("an entry").0 .1);
        }
        assert_eq!(taken, vec![3, 0, 1, 2, 4, 5, 6], "chain order, the root not moved back to the front");
        assert!(map.to_parts().trees.len() == 1, "the two-node bin is still a tree");
        assert_eq!(map.len(), 32);
        let mut rest = 0;
        while map.poll_first().is_some() {
            rest += 1;
        }
        assert_eq!(rest, 32);
        assert!(map.poll_first().is_none());
    }

    #[test]
    fn clear_keeps_the_table_and_transfer_refills_in_iteration_order() {
        let mut map = JavaHashSet::new();
        for label in 0..20 {
            map.insert(Hashed(label as i32, label), ());
        }
        assert_eq!(map.capacity(), 32);
        let copy = JavaHashSet::transfer(map.keys().cloned().map(|key| (key, ())));
        assert_eq!(copy.capacity(), 32);
        map.clear();
        assert!(map.is_empty());
        assert_eq!(map.capacity(), 32, "clear keeps the table");
    }
}
