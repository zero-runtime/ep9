//! The compiled-unit cache of a runtime (route RT-VM-UNIT-CACHE, R32 rank 2): a unit is
//! compiled at most twice for the same input. `node:vm` (`Script`, the `runIn*` functions,
//! `compileFunction`), the load hook ([`super::Hooks::load`]) and the CommonJS loader
//! (`cjs.rs`) use it.
//!
//! ```text
//!  key   = (kind, file name, line offset, column offset, text)   all of the compile's input
//!  value = the VerifiedUnit                                     Rust data only
//!  get   a hit gives a copy of the unit (the VM takes a unit by value and keeps it: route
//!        RT-UNIT-FREE / VM-UNIT-SHARE, ep9_vm); a miss gives None
//!  keep  after a compile that passed, from the second compile of a key on (the first one
//!        keeps only the key's hash, in a set of at most MAX_SEEN, cleared when full); at most
//!        MAX_ENTRIES entries and MAX_BYTES bytes (an estimate: the text, the file name and the
//!        unit's vectors); the entry used longest ago goes first; a unit above MAX_UNIT_BYTES is
//!        not kept
//! ```
//!
//! The second-sight rule: a program that compiles each source once (the usual case) keeps no
//! unit, so it pays no memory for the cache (M, Mac, before this rule: 1000 unique 9.6 KB
//! scripts kept about 40 MB more RSS at a 32 MiB bound). A source that repeats (a module that
//! each realm loads, a vm script run in each new context) compiles twice, then hits.
//!
//! The bounds fit the R32 case, a module graph that each new realm loads again: the estimate is
//! about 17 bytes per byte of text (M: 19936 for the 1200 bytes of the estimate test), so a
//! 9.6 KB script is about 160 KB, 64 MiB keeps a graph of about 4 MB of source, and 4096
//! entries a graph of 4096 modules (D). A graph bigger than that, loaded in the same order in
//! each realm, gets few hits: the entry used longest ago is the one the next realm needs first
//! (G; route RT-UNIT-CACHE-SCAN). The VM keeps each unit it loads anyway (RT-UNIT-FREE), so in
//! that case the cache adds at most its bound to memory.
//!
//! The key holds the whole text, so a changed file gives a miss. The map is by a hash of the key
//! (a `RandomState` per cache); an entry is used only when its stored key is equal to the one
//! asked for, so a hash collision gives a miss, never a wrong unit. The flags of a TypeScript file
//! are input too, but not in the key: `typescript.rs` `Configs` keeps each tsconfig.json as long as
//! the loader of this cache lives, so a file name has one set of flags. A unit is a function of the
//! compile's input only: the import() policy, the host data and every realm value are not in the
//! key or the value. The cache holds no JS value (rule G-1), so it pins no realm (R32 4.4: node's
//! isolate compilation cache pins the contexts of `vm.SourceTextModule`). An error is not kept:
//! a source that does not compile compiles again at each use.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::mem::size_of;

use ep9_bytecode::{Constant, UnitString, VerifiedUnit};

use super::Loader;

/// The most entries of a cache.
pub(crate) const MAX_ENTRIES: usize = 4096;

/// The most bytes (estimated) of a cache: 64 MiB.
pub(crate) const MAX_BYTES: usize = 64 << 20;

/// The biggest entry that a cache keeps: a quarter of [`MAX_BYTES`], so one big unit does not
/// push out all the others.
pub(crate) const MAX_UNIT_BYTES: usize = MAX_BYTES / 4;

/// The most key hashes of the second-sight set (8 bytes each, cleared when full): 4 times
/// [`MAX_ENTRIES`], so a graph that fills the cache gets its second sight.
pub(crate) const MAX_SEEN: usize = 4 * MAX_ENTRIES;

/// How a unit was compiled (part of the key: the same text compiles to another unit in another
/// kind).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum UnitKind {
    /// A sloppy script with its completion value (`compile_script_with_completion`): a vm
    /// script (`vm.Script`, the `runIn*` functions).
    Script,
    /// The same compile, of the wrapper script of `compileFunction` whose body passed the body
    /// check (`node/vm/compile.rs`), so a hit needs no body check.
    Function,
    /// A CommonJS module: `cjs::compile` of the text (the text is the file's text, before the
    /// wrapper).
    CommonJs,
    /// An ES module (`ep9_frontend::compile` with `SourceOpts::module()`).
    Module,
}

/// The key of a unit: all of the compile's input (the file name stands for the flags of a TypeScript
/// file, module doc). `line` and `column` are the offsets that the
/// caller gave (`node/vm/script.rs` puts them into the text too); 0 for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct UnitKey<'a> {
    pub(crate) kind: UnitKind,
    pub(crate) file: &'a str,
    pub(crate) line: i32,
    pub(crate) column: i32,
    pub(crate) text: &'a str,
}

impl<'a> UnitKey<'a> {
    /// The key of a file's text (no offsets).
    pub(crate) fn file(kind: UnitKind, file: &'a str, text: &'a str) -> UnitKey<'a> {
        UnitKey {
            kind,
            file,
            line: 0,
            column: 0,
            text,
        }
    }
}

/// The counts of a cache (tests read them).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CacheStats {
    pub(crate) hits: u64,
    pub(crate) misses: u64,
    pub(crate) evictions: u64,
}

struct Entry {
    kind: UnitKind,
    file: Box<str>,
    line: i32,
    column: i32,
    text: Box<str>,
    unit: VerifiedUnit,
    bytes: usize,
    /// The tick of the last use (the eviction takes the smallest).
    used: u64,
}

impl Entry {
    fn is(&self, key: &UnitKey<'_>) -> bool {
        self.kind == key.kind
            && self.line == key.line
            && self.column == key.column
            && *self.file == *key.file
            && *self.text == *key.text
    }
}

/// The cache of one runtime (a field of its [`Loader`]).
pub(crate) struct UnitCache {
    map: HashMap<u64, Entry>,
    /// The hashes of the keys compiled once and not kept yet (the second-sight rule).
    seen: HashSet<u64>,
    hasher: RandomState,
    bytes: usize,
    tick: u64,
    max_entries: usize,
    max_bytes: usize,
    max_unit_bytes: usize,
    stats: CacheStats,
}

impl Default for UnitCache {
    fn default() -> UnitCache {
        UnitCache::with_bounds(MAX_ENTRIES, MAX_BYTES, MAX_UNIT_BYTES)
    }
}

impl UnitCache {
    /// A cache with other bounds (tests).
    pub(crate) fn with_bounds(
        max_entries: usize,
        max_bytes: usize,
        max_unit_bytes: usize,
    ) -> UnitCache {
        UnitCache {
            map: HashMap::new(),
            seen: HashSet::new(),
            hasher: RandomState::new(),
            bytes: 0,
            tick: 0,
            max_entries,
            max_bytes,
            max_unit_bytes,
            stats: CacheStats::default(),
        }
    }

    fn hash(&self, key: &UnitKey<'_>) -> u64 {
        self.hasher.hash_one(key)
    }

    /// A copy of the unit of `key`, or `None`.
    pub(crate) fn get(&mut self, key: &UnitKey<'_>) -> Option<VerifiedUnit> {
        // Most programs keep no unit: no hash of the text then.
        if self.map.is_empty() {
            self.stats.misses += 1;
            return None;
        }
        let h = self.hash(key);
        self.tick += 1;
        match self.map.get_mut(&h) {
            Some(e) if e.is(key) => {
                e.used = self.tick;
                self.stats.hits += 1;
                Some(e.unit.clone())
            }
            _ => {
                self.stats.misses += 1;
                None
            }
        }
    }

    /// Whether the next compile of `key` is the one that the cache keeps, and its eager unit is not too
    /// big for it (about 17 bytes per byte of text).
    fn keeps_next(&self, key: &UnitKey<'_>) -> bool {
        key.text.len() <= self.max_unit_bytes / 17 && self.seen.contains(&self.hash(key))
    }

    /// After a compile of `key`: at the first sight of `key`, keeps its hash only; else keeps a
    /// copy of `unit` as the unit of `key` (an entry of the same hash goes), then removes the
    /// entries used longest ago while the cache is over a bound.
    pub(crate) fn insert(&mut self, key: &UnitKey<'_>, unit: &VerifiedUnit) {
        let h = self.hash(key);
        if !self.seen.remove(&h) {
            if self.seen.len() >= MAX_SEEN {
                self.seen.clear();
            }
            self.seen.insert(h);
            return;
        }
        let bytes = key.text.len() + key.file.len() + size_of::<Entry>() + unit_bytes(unit);
        if bytes > self.max_unit_bytes || bytes > self.max_bytes || self.max_entries == 0 {
            return;
        }
        self.tick += 1;
        if let Some(old) = self.map.remove(&h) {
            self.bytes -= old.bytes;
        }
        self.map.insert(
            h,
            Entry {
                kind: key.kind,
                file: key.file.into(),
                line: key.line,
                column: key.column,
                text: key.text.into(),
                unit: unit.clone(),
                bytes,
                used: self.tick,
            },
        );
        self.bytes += bytes;
        while self.map.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some(oldest) = self.map.iter().min_by_key(|(_, e)| e.used).map(|(h, _)| *h) else {
                break;
            };
            if let Some(e) = self.map.remove(&oldest) {
                self.bytes -= e.bytes;
                self.stats.evictions += 1;
            }
        }
    }

    /// The number of entries.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// The estimated bytes of all entries.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        self.stats
    }
}

/// A copy of the unit of `key` in the cache of `loader` (one short borrow).
pub(crate) fn cached(loader: &RefCell<Loader>, key: &UnitKey<'_>) -> Option<VerifiedUnit> {
    loader.borrow_mut().units.get(key)
}

/// Keeps a copy of `unit` as the unit of `key` in the cache of `loader` (one short borrow).
pub(crate) fn keep(loader: &RefCell<Loader>, key: &UnitKey<'_>, unit: &VerifiedUnit) {
    loader.borrow_mut().units.insert(key, unit);
}

/// Compiles through the cache of `loader`: a hit gives a copy of the kept unit; on a miss,
/// `compile` runs with no borrow of the loader held (rule G-5) and its unit is kept.
pub(crate) fn compile_cached<E>(
    loader: &RefCell<Loader>,
    key: &UnitKey<'_>,
    compile: impl FnOnce() -> Result<VerifiedUnit, E>,
) -> Result<VerifiedUnit, E> {
    if let Some(unit) = cached(loader, key) {
        return Ok(unit);
    }
    // The kept unit is an eager one: with stubs each hit would compile its functions again.
    let again = || loader.borrow().units.keeps_next(key);
    let unit = ep9_frontend::compile_whole_if(again, compile)?;
    keep(loader, key, &unit);
    Ok(unit)
}

/// An estimate of the heap bytes of `unit`: its vectors and boxed slices, element sizes
/// included (D: no allocator overhead, no spare capacity).
pub(crate) fn unit_bytes(unit: &VerifiedUnit) -> usize {
    fn slice<T>(n: usize) -> usize {
        n * size_of::<T>()
    }
    let u = unit.unit();
    let mut n = size_of::<VerifiedUnit>();
    n += u
        .strings
        .iter()
        .map(|s| match s {
            UnitString::Latin1(b) => b.len(),
            UnitString::Utf16(w) => w.len() * 2,
        })
        .sum::<usize>();
    n += slice::<UnitString>(u.strings.len());
    n += u
        .scopes
        .iter()
        .map(|s| size_of::<ep9_bytecode::Scope>() + slice::<ep9_bytecode::ScopeSlot>(s.slots.len()))
        .sum::<usize>();
    for f in &u.functions {
        n += size_of::<ep9_bytecode::Function>()
            + f.bytecode.len()
            + slice::<Constant>(f.constants.len())
            + slice::<ep9_bytecode::FeedbackSlotKind>(f.feedback_slots.len())
            + slice::<ep9_bytecode::Handler>(f.handlers.len())
            + f.positions.heap_bytes()
            + f.mapped_parameters
                .as_ref()
                .map_or(0, |m| slice::<Option<u32>>(m.slots.len()));
        n += f.constants.iter().map(constant_bytes).sum::<usize>();
    }
    n += u.source.as_ref().map_or(0, |s| s.len());
    n += u.hints.as_ref().map_or(0, Vec::len);
    if let Some(m) = &u.module_records {
        n += slice::<ep9_bytecode::ModuleRequest>(m.requested_modules.len())
            + slice::<ep9_bytecode::ImportEntry>(m.import_entries.len())
            + slice::<ep9_bytecode::LocalExportEntry>(m.local_export_entries.len())
            + slice::<ep9_bytecode::IndirectExportEntry>(m.indirect_export_entries.len())
            + slice::<u32>(m.star_export_entries.len());
    }
    n
}

/// The bytes of the boxed slice of a constant (0 for one with none).
fn constant_bytes(c: &Constant) -> usize {
    match c {
        Constant::BigInt(b) => b.limbs.len() * size_of::<u64>(),
        Constant::JumpTable(t) => t.len() * size_of::<u32>(),
        Constant::ArrayBoilerplate(a) => a.len() * size_of::<Option<ep9_bytecode::ConstIndex>>(),
        Constant::ObjectBoilerplate(o) => {
            o.len() * size_of::<(ep9_bytecode::ConstIndex, Option<ep9_bytecode::ConstIndex>)>()
        }
        Constant::TemplateObject(t) => {
            t.len() * size_of::<(ep9_bytecode::StringId, Option<ep9_bytecode::StringId>)>()
        }
        _ => 0,
    }
}

// The cache holds no scoped JS handle (`Local<'s>` has a lifetime): a static check of rule G-1
// for this file. The runtime check that it pins no realm is
// `node::vm::tests::a_context_realm_is_freed_while_the_cache_holds_its_units`.
const _: fn() = || {
    fn holds_no_js_value<T: Send + 'static>() {}
    holds_no_js_value::<UnitCache>();
};

#[cfg(test)]
#[allow(clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use ep9_frontend::{CompileOptions, SourceOpts, Strictness};

    fn script(text: &str) -> VerifiedUnit {
        match ep9_frontend::compile_script_with_completion(text, Strictness::Sloppy) {
            Ok(u) => u,
            Err(e) => panic!("{text}: {e:?}"),
        }
    }

    fn module(text: &str) -> VerifiedUnit {
        match ep9_frontend::compile(text, SourceOpts::module(), CompileOptions::default()) {
            Ok(u) => u,
            Err(e) => panic!("{text}: {e:?}"),
        }
    }

    fn key<'a>(kind: UnitKind, file: &'a str, text: &'a str) -> UnitKey<'a> {
        UnitKey::file(kind, file, text)
    }

    /// Two compiles of `k` (the second one is kept).
    fn put(c: &mut UnitCache, k: &UnitKey<'_>, u: &VerifiedUnit) {
        c.insert(k, u);
        c.insert(k, u);
    }

    #[test]
    fn a_hit_gives_the_same_unit() {
        let mut c = UnitCache::default();
        let k = key(UnitKind::Script, "a.js", "var x = 1; x + 1");
        assert!(c.get(&k).is_none());
        let u = script(k.text);
        put(&mut c, &k, &u);
        assert_eq!(c.get(&k).as_ref(), Some(&u));
        assert_eq!(c.get(&k).as_ref(), Some(&u));
        assert_eq!(
            c.stats(),
            CacheStats {
                hits: 2,
                misses: 1,
                evictions: 0
            }
        );
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn the_first_compile_keeps_only_the_hash() {
        let mut c = UnitCache::default();
        let k = key(UnitKind::Script, "a.js", "1 + 1");
        let u = script(k.text);
        c.insert(&k, &u);
        assert_eq!((c.len(), c.bytes()), (0, 0));
        assert!(c.get(&k).is_none());
        c.insert(&k, &u);
        assert_eq!(c.len(), 1);
        assert!(c.get(&k).is_some());
        // Another key's first compile does not admit this one: each key counts its own.
        let k2 = key(UnitKind::Script, "b.js", "1 + 1");
        c.insert(&k2, &u);
        assert!(c.get(&k2).is_none());
        // The set is cleared when full: a key seen before that is a first sight again.
        let texts: Vec<String> = (0..MAX_SEEN)
            .map(|i| format!("{i}"))
            .collect::<Vec<String>>();
        for t in &texts {
            c.insert(&key(UnitKind::Script, "n.js", t), &u);
        }
        assert!(c.seen.len() <= MAX_SEEN);
        c.insert(&k2, &u);
        assert!(c.get(&k2).is_none());
    }

    #[test]
    fn a_changed_text_file_offset_or_kind_misses() {
        let mut c = UnitCache::default();
        let text = "var x = 1; x + 1";
        let k = key(UnitKind::Script, "a.js", text);
        put(&mut c, &k, &script(text));
        assert!(
            c.get(&key(UnitKind::Script, "a.js", "var x = 1; x + 2"))
                .is_none()
        );
        assert!(
            c.get(&key(UnitKind::Script, "a.js", "var x = 1; x + 1 "))
                .is_none()
        );
        assert!(c.get(&key(UnitKind::Script, "b.js", text)).is_none());
        assert!(c.get(&UnitKey { line: 1, ..k }).is_none());
        assert!(c.get(&UnitKey { column: 2, ..k }).is_none());
        assert!(c.get(&UnitKey { line: -1, ..k }).is_none());
        for kind in [UnitKind::Function, UnitKind::CommonJs, UnitKind::Module] {
            assert!(c.get(&UnitKey { kind, ..k }).is_none());
        }
        assert!(c.get(&k).is_some());
        assert_eq!(c.stats().hits, 1);
        assert_eq!(c.stats().misses, 9);
    }

    #[test]
    fn the_least_recently_used_entry_goes_first() {
        let mut c = UnitCache::with_bounds(3, MAX_BYTES, MAX_UNIT_BYTES);
        let texts = ["1", "2", "3", "4"];
        for t in &texts[..3] {
            put(&mut c, &key(UnitKind::Script, "f.js", t), &script(t));
        }
        // "1" is used again, so "2" is the oldest when "4" comes in.
        assert!(c.get(&key(UnitKind::Script, "f.js", "1")).is_some());
        put(&mut c, &key(UnitKind::Script, "f.js", "4"), &script("4"));
        assert_eq!(c.len(), 3);
        assert!(c.get(&key(UnitKind::Script, "f.js", "2")).is_none());
        for t in ["1", "3", "4"] {
            assert!(c.get(&key(UnitKind::Script, "f.js", t)).is_some(), "{t}");
        }
        assert_eq!(c.stats().evictions, 1);
    }

    #[test]
    fn the_byte_bound_holds() {
        let one = {
            let t = "var a = [1, 2, 3].map((x) => x * 2); a.length";
            let k = key(UnitKind::Script, "f.js", t);
            t.len() + k.file.len() + size_of::<Entry>() + unit_bytes(&script(t))
        };
        // Room for 2 entries of about that size.
        let mut c = UnitCache::with_bounds(100, one * 2 + one / 2, one * 2);
        let texts: Vec<String> = (0..5)
            .map(|i| format!("var a = [1, 2, 3].map((x) => x * {i}); a.length"))
            .collect::<Vec<String>>();
        for t in &texts {
            put(&mut c, &key(UnitKind::Script, "f.js", t), &script(t));
            assert!(c.bytes() <= one * 2 + one / 2, "{} > bound", c.bytes());
        }
        assert_eq!(c.len(), 2);
        assert_eq!(c.stats().evictions, 3);
        for t in &texts[3..] {
            assert!(c.get(&key(UnitKind::Script, "f.js", t)).is_some());
        }
        // A unit above the per-unit bound is not kept.
        let mut small = UnitCache::with_bounds(100, MAX_BYTES, 64);
        let k = key(UnitKind::Script, "f.js", &texts[0]);
        put(&mut small, &k, &script(&texts[0]));
        assert_eq!(small.len(), 0);
        assert_eq!(small.bytes(), 0);
    }

    #[test]
    fn a_module_and_a_script_of_one_text_are_2_entries() {
        let mut c = UnitCache::default();
        let t = "export default 1;";
        put(&mut c, &key(UnitKind::Module, "m.mjs", t), &module(t));
        let u = c.get(&key(UnitKind::Module, "m.mjs", t));
        assert!(u.is_some_and(|u| u.unit().module_records.is_some()));
        assert!(c.get(&key(UnitKind::Script, "m.mjs", t)).is_none());
    }

    #[test]
    fn the_estimate_grows_with_the_unit() {
        let small = unit_bytes(&script("1"));
        let mid: String = (0..20)
            .map(|i| format!("function t{i}(a) {{ return [a, {i}].map((x) => x + 1).join(); }}\n"))
            .collect::<String>();
        let big = unit_bytes(&script(&mid));
        assert!(small > 0 && big > small + mid.len(), "{small} {big}");
        // The bench notes read this line (vmq log, --nocapture).
        eprintln!(
            "unit_bytes: '1' {small}; 20 functions ({} bytes of text) {big}",
            mid.len()
        );
    }
}
