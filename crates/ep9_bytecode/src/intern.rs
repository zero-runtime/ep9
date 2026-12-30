//! Tables of the builders and of BytecodeGen: a keyed hash for short texts and ids, the strings
//! of a unit under construction (`StringPool`) and a map from ids to ids ([`IdMap`]).
//!
//! ```text
//! compile of a unit:  name text --StringPool::intern_text--> pool id     one hash, no allocation
//!                     (function, pool id) --> constant index             a vector, no hash
//!                     (kind, id) --IdMap--> feedback slot                two multiplies
//! UnitBuilder::finish:  pool id --> StringId in unit order               a vector, no hash
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | The hash has two random keys per process ([`HashKeys`]) | names and strings come from the script text, so its author must not be able to pick texts that all share a hash |
//! | No table is walked to make output | the output does not depend on the keys (H2) |
//!
//! The hash is the 128-bit product of two words, high half xor low half, as in wyhash and in the
//! string hash of V8 (rapidhash). It is about ten times faster than SipHash (std) on a name.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::OnceLock;

use ep9_mem::HugeParseBlocks;

use crate::latin1::Latin1;
use crate::same::same_slice;
use crate::string::UnitString;

/// Pool threshold (`HugeParseBlocks::MIN_BLOCK`, 256 KiB): buffers at or above this live in the
/// pool and return there when cleared for TLS reuse so idle threads pin no pool blocks.
const POOL_UNIT: usize = HugeParseBlocks::MIN_BLOCK;

pub(crate) type PVec<T> = Vec<T, HugeParseBlocks>;

pub(crate) fn pvec<T>() -> PVec<T> {
    Vec::new_in(HugeParseBlocks)
}

pub(crate) fn pvec_filled<T: Clone>(value: T, len: usize) -> PVec<T> {
    let mut v = Vec::with_capacity_in(len, HugeParseBlocks);
    v.resize(len, value);
    v
}

/// Threshold above which host-backed scratch buffers are dropped before caching `Scratch` in TLS.
const HOST_KEPT: usize = 64 << 10;

#[inline]
pub(crate) fn pvec_reserve<T>(v: &mut PVec<T>, n: usize) {
    if n <= v.capacity() - v.len() {
        return;
    }
    pvec_reserve_slow(v, n);
}

#[cold]
#[inline(never)]
fn pvec_reserve_slow<T>(v: &mut PVec<T>, n: usize) {
    if v.is_empty() {
        let mut fresh = pvec();
        if fresh.try_reserve_exact(n).is_ok() {
            *v = fresh;
        }
    } else {
        let _ = v.try_reserve(n);
    }
}

#[cold]
#[inline(never)]
fn drop_pvec<T>(v: &mut PVec<T>) {
    *v = pvec();
}

#[cold]
#[inline(never)]
fn drop_vec<T>(v: &mut Vec<T>) {
    *v = Vec::new();
}

#[inline]
pub(crate) fn release_pool<T>(v: &mut PVec<T>) {
    v.clear();
    if v.capacity().saturating_mul(size_of::<T>()) >= POOL_UNIT {
        drop_pvec(v);
    }
}

/// Drops host-backed scratch buffers at or above 64 KiB while keeping small TLS buffers warm.
#[inline]
pub(crate) fn release_host<T>(v: &mut Vec<T>) {
    v.clear();
    if v.capacity().saturating_mul(size_of::<T>()) >= HOST_KEPT {
        drop_vec(v);
    }
}

/// The keys of the hash: random, one pair per process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashKeys(u64, u64);

impl Default for HashKeys {
    fn default() -> Self {
        static KEYS: OnceLock<HashKeys> = OnceLock::new();
        *KEYS.get_or_init(|| {
            let state = RandomState::new();
            HashKeys(state.hash_one(1u8), state.hash_one(2u8))
        })
    }
}

#[inline(always)]
fn fold(a: u64, b: u64) -> u64 {
    let p = u128::from(a) * u128::from(b);
    p as u64 ^ (p >> 64) as u64
}

#[inline(always)]
fn word(b: &[u8], at: usize) -> u64 {
    let mut w = [0; 8];
    w.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(w)
}

#[inline(always)]
fn half(b: &[u8], at: usize) -> u64 {
    let mut w = [0; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u64::from(u32::from_le_bytes(w))
}

/// Odd, about half of the bits set: the second mix must not be the first one again.
const MIX: u64 = 0x2d35_8dcc_aa6c_78a5;

impl HashKeys {
    /// The hash of an id. Two products: ids in equal steps (`0.5, 1.5, 2.5, ..` as bits) get
    /// nearly equal steps from the first one, and for some keys such a step puts all of them side
    /// by side in a table.
    #[inline]
    pub fn id(self, id: u64) -> u64 {
        fold(fold(id ^ self.0, self.1 | 1) ^ MIX, self.1 | 1)
    }

    /// The hash of a text.
    #[inline]
    pub fn bytes(self, b: &[u8]) -> u64 {
        let n = b.len();
        let mut h = self.0 ^ n as u64;
        // The first and the last word (they overlap), or the few bytes there are.
        let (x, y) = if n >= 8 {
            let mut at = 0;
            while n - at > 16 {
                h = fold(word(b, at) ^ self.1, word(b, at + 8) ^ h);
                at += 16;
            }
            (word(b, at.min(n - 8)), word(b, n - 8))
        } else if n >= 4 {
            (half(b, 0), half(b, n - 4))
        } else if n > 0 {
            let few = [b[0], b[n / 2], b[n - 1]].map(u64::from);
            (few[0] | few[1] << 8 | few[2] << 16, 0)
        } else {
            (0, 0)
        };
        fold(fold(x ^ self.1, y ^ h) ^ MIX, self.1 ^ n as u64)
    }
}

/// [`HashKeys`] for a std map. A key must hash as one text (`&str`) or as one id.
impl BuildHasher for HashKeys {
    type Hasher = KeyedHasher;

    #[inline]
    fn build_hasher(&self) -> KeyedHasher {
        KeyedHasher {
            keys: *self,
            hash: 0,
        }
    }
}

/// The hasher of [`HashKeys`].
#[derive(Clone, Copy, Debug)]
pub struct KeyedHasher {
    keys: HashKeys,
    hash: u64,
}

impl Hasher for KeyedHasher {
    #[inline]
    fn write(&mut self, b: &[u8]) {
        self.hash = self.keys.bytes(b) ^ self.hash.rotate_left(23);
    }

    /// The end mark of a `str`: the hash has the length already.
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.hash = self.hash.wrapping_add(u64::from(v));
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.hash = self.keys.id(v ^ self.hash.rotate_left(23));
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

/// The strings of a unit under construction. Each text has one id: 0, 1, ... in the order in
/// which it is seen. `UnitBuilder::finish` gives the strings their order in the unit.
#[derive(Clone, Debug)]
pub(crate) struct StringPool {
    keys: HashKeys,
    list: PVec<UnitString>,
    /// Per string: its hash.
    hashes: PVec<u32>,
    /// Open addressing with linear probes, a power of two, at most half full: id + 1, or 0.
    table: PVec<u32>,
}

impl Default for StringPool {
    fn default() -> Self {
        Self {
            keys: HashKeys::default(),
            list: pvec(),
            hashes: pvec(),
            table: pvec(),
        }
    }
}

/// Two pools are equal if they hold the same strings: the keys are not part of the value.
impl PartialEq for StringPool {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list
    }
}

impl Eq for StringPool {}

impl StringPool {
    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.list.capacity()
    }

    pub(crate) fn get(&self, id: u32) -> &UnitString {
        &self.list[id as usize]
    }

    /// Drops every string and keeps the small buffers; returns pool-backed buffers to the pool.
    pub(crate) fn clear(&mut self) {
        self.list.clear();
        self.hashes.clear();
        self.table.clear();
    }

    pub(crate) fn reserve(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        pvec_reserve(&mut self.list, n);
        pvec_reserve(&mut self.hashes, n);
        if self.list.is_empty() && self.table.is_empty() {
            let size = (n.saturating_mul(2)).next_power_of_two().max(64);
            if self.table.capacity() < size {
                let mut table = pvec();
                if table.try_reserve_exact(size).is_ok() {
                    table.resize(size, 0);
                    self.table = table;
                }
            } else {
                self.table.resize(size, 0);
            }
        }
    }

    pub(crate) fn release_pool(&mut self) {
        release_pool(&mut self.list);
        release_pool(&mut self.hashes);
        release_pool(&mut self.table);
    }

    /// Moves the string `id` out: only [`StringPool::clear`] may follow for its id.
    pub(crate) fn take(&mut self, id: u32) -> UnitString {
        let empty = UnitString::Latin1(Latin1::default());
        std::mem::replace(&mut self.list[id as usize], empty)
    }

    pub(crate) fn into_strings(self) -> PVec<UnitString> {
        self.list
    }

    /// The id of `s`.
    pub(crate) fn intern(&mut self, s: UnitString) -> u32 {
        let hash = self.hash(&s);
        self.find(hash, |t| *t == s)
            .unwrap_or_else(|| self.add(hash, s))
    }

    /// The id of `s`. A string that is in the pool is not allocated again.
    pub(crate) fn intern_text(&mut self, s: &str) -> u32 {
        if !s.is_ascii() {
            return self.intern(UnitString::new(s));
        }
        let b = s.as_bytes();
        let hash = self.keys.bytes(b) as u32;
        self.find(
            hash,
            |t| matches!(t, UnitString::Latin1(t) if same_slice(t, b)),
        )
        .unwrap_or_else(|| self.add(hash, UnitString::Latin1(b.into())))
    }

    fn hash(&self, s: &UnitString) -> u32 {
        match s {
            UnitString::Latin1(b) => self.keys.bytes(b) as u32,
            UnitString::Utf16(u) => {
                let h = u.chunks(4).fold(u.len() as u64, |h, c| {
                    let w = c.iter().fold(0, |w, &x| w << 16 | u64::from(x));
                    self.keys.id(w ^ h.rotate_left(23))
                });
                h as u32
            }
        }
    }

    #[inline]
    fn find(&self, hash: u32, same: impl Fn(&UnitString) -> bool) -> Option<u32> {
        let mask = self.table.len().checked_sub(1)?;
        let mut at = hash as usize & mask;
        loop {
            let id = self.table[at].checked_sub(1)?;
            if self.hashes[id as usize] == hash && same(&self.list[id as usize]) {
                return Some(id);
            }
            at = (at + 1) & mask;
        }
    }

    fn add(&mut self, hash: u32, s: UnitString) -> u32 {
        let id = self.list.len() as u32;
        self.list.push(s);
        self.hashes.push(hash);
        if self.list.len() * 2 > self.table.len() {
            let size = (self.table.len() * 2).max(64);
            self.table = pvec_filled(0, size);
            for id in 0..self.hashes.len() as u32 {
                self.place(id);
            }
        } else {
            self.place(id);
        }
        id
    }

    fn place(&mut self, id: u32) {
        let mask = self.table.len() - 1;
        let mut at = self.hashes[id as usize] as usize & mask;
        while self.table[at] != 0 {
            at = (at + 1) & mask;
        }
        self.table[at] = id + 1;
    }
}

/// A map from 64-bit ids to 32-bit ids. [`IdMap::clear`] costs nothing, so one map serves every
/// function of a unit.
#[derive(Clone, Debug)]
pub struct IdMap {
    keys: HashKeys,
    /// Open addressing with linear probes, a power of two, at most half full. An entry of an
    /// older round is empty.
    table: PVec<IdEntry>,
    round: u32,
    len: usize,
}

impl Default for IdMap {
    fn default() -> Self {
        Self {
            keys: HashKeys::default(),
            table: pvec(),
            round: 0,
            len: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct IdEntry {
    id: u64,
    /// The round of the entry; 0 is no round.
    round: u32,
    value: u32,
}

impl IdMap {
    /// The bytes of the table, which [`IdMap::clear`] keeps.
    pub fn buffer_bytes(&self) -> usize {
        self.table.capacity() * size_of::<IdEntry>()
    }

    /// Makes the table of an empty map large enough for `n` ids (best-effort; leaves the map
    /// unchanged if allocation fails so speculative reservations cannot abort).
    pub fn try_reserve(&mut self, n: usize) {
        let size = (n.saturating_mul(2)).max(16).next_power_of_two();
        if self.len == 0 && self.table.len() < size {
            let mut table = pvec();
            if table.try_reserve_exact(size).is_ok() {
                table.resize(size, IdEntry::default());
                self.table = table;
                self.round = 1;
            }
        }
    }

    /// Makes the table of an empty map large enough for `n` ids.
    pub fn reserve(&mut self, n: usize) {
        let size = (n * 2).max(16).next_power_of_two();
        if self.len == 0 && self.table.len() < size {
            self.table = pvec_filled(IdEntry::default(), size);
            self.round = 1;
        }
    }

    /// Drops every entry.
    pub fn clear(&mut self) {
        if self.len != 0 {
            self.len = 0;
            self.round = self.round.wrapping_add(1);
            if self.round == 0 {
                self.table.clear();
            }
        }
    }

    /// Drops every entry and returns a pool-backed table (`>= 64 KiB`) to the pool.
    pub fn release_pool(&mut self) {
        self.clear();
        if self.buffer_bytes() >= POOL_UNIT {
            self.table = pvec();
            self.round = 0;
        }
    }

    /// The value of `id`.
    #[inline]
    pub fn get(&self, id: u64) -> Option<u32> {
        if self.len == 0 {
            return None;
        }
        let e = self.table[self.slot(id)];
        (e.round == self.round).then_some(e.value)
    }

    /// Sets the value of `id`.
    pub fn insert(&mut self, id: u64, value: u32) {
        if self.len * 2 >= self.table.len() {
            let empty = pvec_filled(IdEntry::default(), (self.table.len() * 2).max(16));
            let old = std::mem::replace(&mut self.table, empty);
            let round = std::mem::replace(&mut self.round, 1);
            for e in old {
                if e.round == round && round != 0 {
                    let at = self.slot(e.id);
                    self.table[at] = IdEntry { round: 1, ..e };
                }
            }
        }
        let at = self.slot(id);
        let e = &mut self.table[at];
        self.len += usize::from(e.round != self.round);
        *e = IdEntry {
            id,
            round: self.round,
            value,
        };
    }

    /// The entry of `id`, or the empty entry where it goes.
    #[inline]
    fn slot(&self, id: u64) -> usize {
        let mask = self.table.len() - 1;
        let mut at = self.keys.id(id) as usize & mask;
        loop {
            let e = &self.table[at];
            if e.round != self.round || e.id == id {
                return at;
            }
            at = (at + 1) & mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    #[test]
    fn a_text_has_one_id() {
        let texts: Vec<String> = (0..5000)
            .map(|i| match i % 5 {
                0 => format!("n{i}"),
                1 => format!("a long common start {i}"),
                2 => format!("caf\u{e9}{i}"),
                3 => format!("\u{20ac}{i}"),
                _ => "x".repeat(i / 100),
            })
            .collect();
        let mut pool = StringPool::default();
        let mut want: HashMap<UnitString, u32> = HashMap::new();
        for round in 0..2 {
            for (i, t) in texts.iter().enumerate() {
                let next = want.len() as u32;
                let id = *want.entry(UnitString::new(t)).or_insert(next);
                // Both entries give the same id, in any order.
                if i % 2 == round {
                    assert_eq!(pool.intern_text(t), id, "{t}");
                    assert_eq!(pool.intern(UnitString::new(t)), id, "{t}");
                } else {
                    assert_eq!(pool.intern(UnitString::new(t)), id, "{t}");
                    assert_eq!(pool.intern_text(t), id, "{t}");
                }
            }
        }
        assert_eq!(pool.len(), want.len());
        let lone = UnitString::from_utf16(&[0xD800, 0x61]);
        assert_eq!(pool.intern(lone.clone()), want.len() as u32);
        assert_eq!(pool.into_strings().pop(), Some(lone));
    }

    /// Texts that differ in one place, in the length, or in the order of their words.
    #[test]
    fn near_texts_have_different_hashes() {
        let keys = HashKeys::default();
        let mut texts: Vec<Vec<u8>> = Vec::new();
        for n in 0..70 {
            texts.push(vec![0; n]);
            for i in 0..n {
                for bit in 0..8 {
                    let mut t = vec![0; n];
                    t[i] = 1 << bit;
                    texts.push(t);
                }
            }
        }
        let hashes: HashSet<u64> = texts.iter().map(|t| keys.bytes(t)).collect();
        assert_eq!(hashes.len(), texts.len());
        // The low bits pick the slot of a table.
        for low in [
            texts.iter().map(|t| keys.bytes(t) & 0xffff).collect(),
            (0..texts.len() as u64)
                .map(|i| keys.id(i << 32) & 0xffff)
                .collect(),
        ] {
            let low: HashSet<u64> = low;
            assert!(low.len() > texts.len() / 2, "{}", low.len());
        }
    }

    /// Ids in equal steps do not come to lie side by side, whatever the keys are. With one
    /// product per id, each of the first four keys needs more than 100 probes per entry.
    #[test]
    fn ids_in_equal_steps_need_few_probes() {
        let patterns: [fn(u64) -> u64; 4] = [
            |i| (i as f64 + 0.5).to_bits(),
            |i| (i as f64 * 4_294_967_296.0).to_bits(),
            |i| 0xffff_0002_0000_0000 | i,
            |i| i << 32,
        ];
        let mut keys = vec![
            HashKeys(0x5e3f_2eb1_4d90_fb0a, 0x9ff3_eb70_0024_f3e1),
            HashKeys(0xb7de_ce28_4e69_1432, 0x756c_da67_ffef_d769),
            HashKeys(0x0618_e27f_c0c0_fa97, 0xf758_2fb9_8eac_0800),
            HashKeys(0x7267_4f97_f771_28a6, 0xa707_f7ff_e6df_15bd),
        ];
        let seed = keys[0];
        keys.extend((0..20).map(|i| HashKeys(seed.id(2 * i), seed.id(2 * i + 1))));
        for keys in keys {
            for (p, id) in patterns.iter().enumerate() {
                let mut map = IdMap {
                    keys,
                    ..IdMap::default()
                };
                let n = 4096;
                for i in 0..n {
                    map.insert(id(i), i as u32);
                }
                let mask = map.table.len() - 1;
                let probes: usize = (0..n)
                    .map(|i| map.slot(id(i)).wrapping_sub(keys.id(id(i)) as usize) & mask)
                    .sum();
                assert!(
                    probes < 2 * n as usize,
                    "{probes} probes, {keys:x?}, pattern {p}"
                );
            }
        }
    }

    /// A map with room finds and misses, also with no room asked for; a map with entries keeps them.
    #[test]
    fn id_map_with_room() {
        for n in [0, 1, 8, 9, 1000] {
            let mut map = IdMap::default();
            map.reserve(n);
            let bytes = map.buffer_bytes();
            for id in 0..n as u64 {
                assert_eq!(map.get(id), None);
                map.insert(id, 7);
            }
            assert_eq!((map.get(n as u64), map.buffer_bytes()), (None, bytes));
            map.insert(5000, 1);
            map.reserve(100_000);
            assert_eq!(
                (map.get(5000), map.buffer_bytes() < 100_000),
                (Some(1), true)
            );
            map.clear();
            map.reserve(2000);
            assert_eq!(map.get(5000), None);
        }
    }

    #[test]
    fn id_map_equals_a_hash_map() {
        let mut map = IdMap::default();
        for round in 0..50u64 {
            map.clear();
            let mut want = HashMap::new();
            for i in 0..(round * 37) % 400 {
                let id = (i * 7919 % 211) << (round % 3 * 20);
                assert_eq!(map.get(id), want.get(&id).copied());
                map.insert(id, i as u32);
                want.insert(id, i as u32);
            }
            for id in (0..250).map(|i| i << (round % 3 * 20)) {
                assert_eq!(map.get(id), want.get(&id).copied(), "{id}");
            }
        }
    }
}
