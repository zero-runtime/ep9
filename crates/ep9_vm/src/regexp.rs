//! RegExp objects in the VM (owners M4-P2 RX0A, M4-P3 REGEXP1, then M5-P2 REGEXP2; V9-D15,
//! V9-A7): the RegExp object (a SLOT_OBJECT of `ObjectClass::RegExp`), `CreateRegExpLiteral`,
//! the per-isolate program table and program cache, and the Annex B legacy static values.
//!
//! ```text
//! /a+/g  (CreateRegExpLiteral)  -> create_literal: a RegExp object, MATCHER = undefined
//! Cx::regexp_create(proto, p, f) -> create: flags parsed, pattern compiled now, MATCHER = index
//! Cx::regexp_exec(re, s, i)     -> exec: program_index (compiles at the first exec of a
//!                                  literal), flatten s, Engine::exec from i on the flat
//!                                  text in place (Latin-1 or UTF-16), poll interrupts;
//!                                  the match spans + the group names
//!
//! Runtime.regexp_programs (ProgramTable, Rust memory)        RegExp object (heap)
//!   entry i: owner (weak word) ─────────────────────────────> SLOT_OBJECT, class RegExp
//!            program (Program: regress code, no Value) <───── slot MATCHER: int32 i
//!            names (the group names, UTF-16, no Value)
//!   GC: the weak source frees entry i when its owner died; i goes to the free list
//!   cache:   the last 1024 programs by (source units, flag bits), most recently used first
//!            (Rc<Compiled> shared with the entries; no Value, no GC hook)
//!   scratch: the engine's reusable exec memory (Engine::Scratch; no Value, no GC hook)
//!   legacy:  per realm (key: its %RegExp%, weak): RegExp.input and the last match (subject
//!            + spans); a root source traces the strings, the weak source drops a dead realm
//! ```
//!
//! `Engine` is the one name of the backend here (RX0 = `ep9_regexp::Rx0` on regress 0.12.0,
//! with the ep9 fork patches from M5-P3 RX0b; RX1/RX2 change only the alias, MC-w14-19). A
//! program is an int32 table index in the object, never a process address. With the ep9_vm
//! feature `rx1` on and `rx0` off (RX1 step 5, H27; `rx0`: for the differential checks) the alias
//! names RX1, `regexp_rx1::Rx1` (the irregexp port), and two checks run that RX0 does not
//! need: the native stack before each compile and each exec that makes code (RX1 recurses
//! while it makes code), and the two exec results that only RX1 returns, `StackOverflow` (a
//! RangeError) and `TooLarge` (a SyntaxError).
//!
//! Internal slots of a RegExp object ([`slot`]):
//!
//! | Slot | Spec | Value |
//! |---|---|---|
//! | 0 `SOURCE` | `[[OriginalSource]]` | the pattern text, a string |
//! | 1 `FLAGS` | `[[OriginalFlags]]` | the flags, a string in the order `dgimsuvy` |
//! | 2 `RECORD` | `[[RegExpRecord]]` | the flag bits (int32; `ep9_regexp::Flags`, bits 0-7), and bit 8 `[[LegacyFeaturesEnabled]]` (Annex B, M5-P2) |
//! | 3 `MATCHER` | `[[RegExpMatcher]]` | the int32 index of the program, or undefined before the first exec of a literal |
//! | 4 `REALM` | `[[Realm]]` (Annex B, M5-P2) | the `%RegExp%` of the realm that made the object |
//!
//! Rules:
//! - A compiled program is Rust memory with no Value in it (plan rule 8, V9-A7). It lives in
//!   `Runtime::regexp_programs` ([`ProgramTable`], made in `Runtime::new`); a RegExp object
//!   holds its int32 index, not a native pointer (so H25-Q1/Q2 do not apply).
//! - The table holds its owner weakly, as the atom table does (`atoms.rs`): the owner word
//!   is not a root and the GC never traces it. The table's weak source frees the entry of a
//!   dead owner after marking; no Rust `Drop` runs from the heap (`ep9_heap` lib.rs, H12).
//! - Never hold a borrow of the table across a GC point: the weak source borrows it.
//! - `runtime.rs` has no owner after M4-P0, so the owners change only this file.
//! - A literal compiles at its first exec (the parser already rejected bad literals; a
//!   pattern that the parser takes and regress does not throws its SyntaxError there).
//!   `regexp_create` (the RegExp constructor, M4-P3) compiles at once.
//! - The group names of a program (M4-P3 REGEXP1) come from [`group_names`], a scan of the
//!   pattern after it compiled: the `[[GroupName]]` of each capture, for the `groups` object
//!   of a match result (§22.2.7.2 steps 29-31). They are Rust memory beside the program.
//! - The backend reads both string forms in place (fork patch 0005, M5-P3 RX0b): a Latin-1
//!   subject is no longer copied to UTF-16 (the M4-P3 copy of the last subject is gone). The
//!   flat text is borrowed from its heap cell only inside [`exec`]'s engine call, which is
//!   not a GC point.
//! - One [`Scratch`] per isolate (fork patch 0006): the engine's stacks and capture ranges,
//!   reused by every exec. Rust memory with no Value and no position of a finished exec
//!   (plan rule 8); the engine drops it when an exec left it large.
//! - The program cache (M5-P2, M4-P3-OPEN (4)): a literal makes a new object per evaluation
//!   and each compiles at its first exec; the cache makes a seen (source, flags) pair cost a
//!   lookup, not a compile. Its key is the pattern's code units (a Rust copy, never a string
//!   cell), so it holds no Value (plan rule 8). A strong LRU of [`CACHE_ENTRIES`] programs
//!   (BP R8): memory stays bounded however many patterns a script makes; a pattern longer
//!   than [`CACHE_MAX_UNITS`] is never cached. A SyntaxError is never cached.
//! - Annex B legacy features (the "legacy RegExp features" proposal; M5-P2): RegExpBuiltinExec
//!   records the last match of a RegExp of the current realm ([`note_match`]); the `%RegExp%`
//!   accessors read it ([`legacy_value`]). The state is Rust memory per realm, behind the
//!   table's root source (the strings) and weak source (the realm key).

use core::cell::{Cell, RefCell};
use core::sync::atomic::Ordering;
use std::rc::Rc;

use ep9_heap::Heap;
use ep9_regexp::{Backend, ExecResult, Flags, Input, Span};
use ep9_value::Throw;

use crate::abi::{BatchEnd, LastMatch, MatchBatch, ObjectClass, RegExpIds, RegExpUse};
use crate::accessor;
use crate::atoms;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::conv::{Res, describe};
use crate::error::{FrameRef, throw_error};
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::fuse::{Descriptor, FuseRef};
use crate::interp::{Cx, interrupt, slow};
use crate::kinds;
use crate::object::{self, attr};
use crate::props;
use crate::runtime::{ErrorKind, Runtime, val};
use crate::shape;
use crate::string::{self, JsStr};

/// The RegExp backend of this build: the one place that names it (MC-w14-19). RX0 unless
/// `rx1` is on and `rx0` is off (`rx0`: the RX0 side of the differential checks, H27).
#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
type Engine = ep9_regexp::Rx0;
/// The RegExp backend of this build: the one place that names it (MC-w14-19). RX1, with
/// `rx1` on and `rx0` off (the ep9_vm features; H27, dep-guards.sh check 22).
#[cfg(all(feature = "rx1", not(feature = "rx0")))]
type Engine = crate::regexp_rx1::Rx1;
/// A compiled program of [`Engine`]: Rust memory, no Value.
type Program = <Engine as Backend>::Program;
/// The reusable exec memory of [`Engine`]: Rust memory, no Value.
type Scratch = <Engine as Backend>::Scratch;

/// The `[[GroupName]]` of each capture group of a program, by group number - 1 (`None` for
/// an unnamed group), as UTF-16 code units. Empty when the pattern has no named group
/// (shared: every match record of the program holds a clone of the `Rc`). Rust memory, no
/// Value.
pub(crate) type Names = Rc<[Option<Box<[u16]>>]>;

/// The internal slots of a RegExp object (the table in the module doc).
pub(crate) mod slot {
    /// `[[OriginalSource]]`: the pattern text (a string).
    pub const SOURCE: usize = 0;
    /// `[[OriginalFlags]]`: the flags string, in the order `dgimsuvy`.
    pub const FLAGS: usize = 1;
    /// `[[RegExpRecord]]`: the flag bits (int32).
    pub const RECORD: usize = 2;
    /// `[[RegExpMatcher]]`: the program's table index (int32), or undefined (not compiled).
    pub const MATCHER: usize = 3;
    /// `[[Realm]]` (Annex B legacy features): the `%RegExp%` of the realm that made the
    /// object (undefined in an isolate without the RegExp builtins).
    pub const REALM: usize = 4;
    /// The slot count.
    pub const COUNT: usize = 5;
    /// The `[[RegExpRecord]]` bit of `[[LegacyFeaturesEnabled]]` (above the 8 flag bits of
    /// `ep9_regexp::Flags`, which read only the low byte).
    pub const LEGACY: i32 = 1 << 8;
}

// ---- the program table ------------------------------------------------------------------------

/// A compiled program and its group names ([`group_names`]): Rust memory, no Value. Shared
/// (`Rc`) by every table entry and cache entry of the same (source, flags) (M5-P2 REGEXP2).
pub(crate) struct Compiled {
    program: Program,
    names: Names,
}

/// One table entry: a program and its owner, or a free entry (`owner` 0, no program).
struct Entry {
    /// The RegExp object's bits, held weakly (the weak source clears it); 0 = free.
    owner: u64,
    compiled: Option<Rc<Compiled>>,
}

/// The entries, and the free indices to reuse; the glue caches and the span buffer of
/// RX-GLUE-FAST live here too, behind the table's `Rc` (so `ProgramTable`, which `Runtime`
/// holds in place, keeps its size, and no `Runtime` field that a handler reads moves).
#[derive(Default)]
struct Programs {
    entries: Vec<Entry>,
    free: Vec<u32>,
    /// The glue caches of one GC epoch ([`Glue`]): the weak source empties them at every
    /// collection.
    glue: Glue,
    /// The span buffer that [`exec`] lends to the engine (no `Vec` per exec); Rust memory, no
    /// Value. An exec takes it out and puts it back, so a nested exec (JS at an interrupt
    /// poll) gets an empty one.
    spans: Vec<Option<Span>>,
    /// The match of the last [`exec_last`] (Rust memory, no Value).
    last: Last,
}

impl Programs {
    /// Frees the entries whose owner is dead. Returns how many it freed.
    fn sweep(&mut self, mut is_live: impl FnMut(u64) -> bool) -> usize {
        let mut freed = 0;
        for (i, e) in self.entries.iter_mut().enumerate() {
            if e.owner != 0 && !is_live(e.owner) {
                e.owner = 0;
                e.compiled = None;
                self.free.push(i as u32);
                freed += 1;
            }
        }
        freed
    }
}

/// The most programs the cache keeps ([`ProgramCache`]; BP R8: a small strong LRU, est.).
/// 256 since M5-P3 (RX0b: v8-v7 regexp uses 241 programs); 1024 since the RX switch so
/// workloads with >256 distinct patterns (validatorjs) stay in the LRU without recompiling
/// on every pass.
const CACHE_ENTRIES: usize = 1024;

/// The longest pattern (code units) the cache keeps; a longer one compiles each time.
const CACHE_MAX_UNITS: usize = 4096;

/// One cache entry: the key (source units, flag bits; `hash` of the units first) and the
/// program.
struct CacheEntry {
    hash: u64,
    flags: u8,
    source: Box<[u16]>,
    compiled: Rc<Compiled>,
}

/// The per-isolate program cache (M5-P2 REGEXP2; M4-P3-OPEN (4)): the last
/// [`CACHE_ENTRIES`] programs by (source units, flags), so a RegExp literal in a loop (a new
/// object per evaluation, §13.2.7.3) and `new RegExp(p, f)` with a seen pattern compile once.
/// Rust memory with no Value in it (plan rule 8): the key is the pattern text, never a string
/// cell. Most recently used first: a hit moves one place forward, a miss goes in front and the
/// last entry drops when the cache is full. A program lives while a cache entry or a table
/// entry holds it.
#[derive(Default)]
struct ProgramCache {
    entries: Vec<CacheEntry>,
    /// Programs compiled so far (tests: the hit and miss counts).
    #[cfg(test)]
    compiles: usize,
    /// Hits of the program index of the glue (tests, RX-GLUE-FAST).
    #[cfg(test)]
    fast_hits: usize,
}

/// The cache hash of the pattern string `source`: its keyed process hash (`string::hash`:
/// SipHash-1-3 with the per-process key, cached in the hash field), not an unkeyed hash of the
/// units. JS picks the text, so with a fixed hash it can pick texts that share one hash (R20
/// section 7, class (a)). The full text compare of `find` comes after the hash. Not a GC
/// point.
fn cache_hash(source: u64) -> u64 {
    u64::from(string::hash(source))
}

/// Whether the text `t` equals the code units `u`.
fn same_units(t: JsStr<'_>, u: &[u16]) -> bool {
    match t {
        JsStr::Latin1(b) => b.len() == u.len() && b.iter().zip(u).all(|(&a, &b)| u16::from(a) == b),
        JsStr::Utf16(w) => w == u,
    }
}

impl ProgramCache {
    /// The program of (`t`, `flags`) if the cache holds it (it moves one place forward).
    fn find(&mut self, t: JsStr<'_>, hash: u64, flags: u8) -> Option<Rc<Compiled>> {
        let i = self
            .entries
            .iter()
            .position(|e| e.hash == hash && e.flags == flags && same_units(t, &e.source))?;
        if i > 0 {
            self.entries.swap(i - 1, i);
            return Some(Rc::clone(&self.entries[i - 1].compiled));
        }
        Some(Rc::clone(&self.entries[0].compiled))
    }

    /// Puts the program of (`source`, `flags`) in front.
    fn insert(&mut self, hash: u64, flags: u8, source: &[u16], compiled: &Rc<Compiled>) {
        if source.len() > CACHE_MAX_UNITS {
            return;
        }
        if self.entries.len() == CACHE_ENTRIES {
            self.entries.pop();
        }
        let e = CacheEntry {
            hash,
            flags,
            source: source.into(),
            compiled: Rc::clone(compiled),
        };
        self.entries.insert(0, e);
    }
}

/// The legacy static values of one realm's `%RegExp%` (Annex B proposal "legacy RegExp
/// features": `[[RegExpInput]]`, `[[RegExpLastMatch]]`, `[[RegExpLastParen]]`,
/// `[[RegExpLeftContext]]`, `[[RegExpRightContext]]`, `[[RegExpParen1]]` ...
/// `[[RegExpParen9]]`). The last match is kept as its subject and spans; the getters cut the
/// strings. The strings are held by the table's root source (strong), never across a GC in
/// plain Rust memory. The realm's `%RegExp%` is held weakly: the weak source drops the state
/// of a realm whose `%RegExp%` died, so the state never keeps a realm alive.
struct LegacyRealm {
    /// The realm's `%RegExp%` (a weak word: not traced; the key).
    ctor: u64,
    /// `[[RegExpInput]]`.
    input: LegacyValue,
    /// The other slots: the subject and the spans of the last match.
    matched: LegacyValue,
    /// The spans of the last match (`caps[0]` = the whole match).
    caps: Vec<Option<Span>>,
}

/// A legacy slot: the initial empty String, the spec's `empty` (the getter throws), or a
/// string (the input, or the subject of the last match).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LegacyValue {
    Initial,
    Empty,
    Str(u64),
}

/// The legacy state of every realm that has one ([`LegacyRealm`]).
#[derive(Default)]
struct Legacy {
    realms: Vec<LegacyRealm>,
}

impl Legacy {
    /// The state of the realm whose `%RegExp%` is `ctor` (a new one in its initial state).
    fn realm(&mut self, ctor: u64) -> &mut LegacyRealm {
        let i = match self.realms.iter().position(|r| r.ctor == ctor) {
            Some(i) => i,
            None => {
                self.realms.push(LegacyRealm {
                    ctor,
                    input: LegacyValue::Initial,
                    matched: LegacyValue::Initial,
                    caps: Vec::new(),
                });
                self.realms.len() - 1
            }
        };
        &mut self.realms[i]
    }

    /// The root source: every string the state holds (not the `%RegExp%` keys).
    fn trace(&self, t: &mut ep9_heap::Tracer<'_>) {
        for r in &self.realms {
            for v in [r.input, r.matched] {
                if let LegacyValue::Str(s) = v {
                    t.visit_bits(s);
                }
            }
        }
    }
}

/// The compiled programs of the isolate, indexed by the int32 a RegExp object holds; the
/// program cache; the exec scratch; the legacy static values.
pub(crate) struct ProgramTable {
    inner: Rc<RefCell<Programs>>,
    /// The program cache ([`ProgramCache`]; no Value, no GC hook).
    cache: RefCell<ProgramCache>,
    /// The engine's exec memory ([`Scratch`]; no Value, no GC hook).
    scratch: RefCell<Scratch>,
    /// The builtin ids of the [`FLAG_ACCESSORS`] getters, from the first
    /// [`has_initial_flags`] call (no Value).
    flag_getters: Cell<Option<[BuiltinId; 9]>>,
    /// The legacy static values ([`Legacy`]), behind a root source.
    legacy: Rc<RefCell<Legacy>>,
}

impl ProgramTable {
    /// The empty table of a new isolate. `heap` is the isolate's heap, before its first
    /// allocation: the table's weak source (it holds an `Rc` clone of the entries) frees the
    /// entries whose owner died, after marking, and drops the legacy state of a dead realm;
    /// its root source traces the strings of the legacy static values.
    pub(crate) fn new(heap: &Heap) -> ProgramTable {
        let inner = Rc::new(RefCell::new(Programs::default()));
        let legacy = Rc::new(RefCell::new(Legacy::default()));
        let table = Rc::clone(&inner);
        let realms = Rc::clone(&legacy);
        heap.add_weak_source(move |w| {
            let mut t = table
                .try_borrow_mut()
                .expect("the RegExp program table is borrowed across a GC point");
            t.sweep(|b| w.is_live(val(b)));
            // Retain entries whose cells survived this collection and clear dead ones
            // (RX-GLUE-EPOCH: the heap never moves cells, so live cached Values stay valid).
            t.glue.sweep(|b| w.is_live(val(b)));
            realms
                .try_borrow_mut()
                .expect("the RegExp legacy state is borrowed across a GC point")
                .realms
                .retain(|r| w.is_live(val(r.ctor)));
        });
        let roots = Rc::clone(&legacy);
        heap.add_root_source(move |t| {
            roots
                .try_borrow()
                .expect("the RegExp legacy state is borrowed across a GC point")
                .trace(t);
        });
        ProgramTable {
            inner,
            cache: RefCell::new(ProgramCache::default()),
            scratch: RefCell::new(Scratch::default()),
            flag_getters: Cell::new(None),
            legacy,
        }
    }

    /// Stores `compiled` for the RegExp object `owner`; returns its index. Not a GC point.
    fn insert(&self, owner: u64, compiled: Rc<Compiled>) -> i32 {
        let mut t = self.inner.borrow_mut();
        let e = Entry {
            owner,
            compiled: Some(compiled),
        };
        let i = match t.free.pop() {
            Some(i) => {
                t.entries[i as usize] = e;
                i as usize
            }
            None => {
                t.entries.push(e);
                t.entries.len() - 1
            }
        };
        i32::try_from(i).expect("fewer than 2^31 RegExp programs")
    }

    /// Replaces the program of entry `index` (RegExp.prototype.compile). Not a GC point.
    fn replace(&self, index: i32, compiled: Rc<Compiled>) {
        let mut t = self.inner.borrow_mut();
        let e = &mut t.entries[index as usize];
        debug_assert!(e.owner != 0, "a live RegExp holds a live program index");
        e.compiled = Some(compiled);
    }

    /// Runs program `index` with the table's scratch (not a GC point: regress allocates only
    /// Rust memory).
    fn exec(
        &self,
        index: i32,
        input: Input<'_>,
        start: usize,
        caps: &mut Vec<Option<Span>>,
        poll: &mut dyn FnMut() -> bool,
    ) -> ExecResult {
        let t = self.inner.borrow();
        let c = t.entries[index as usize]
            .compiled
            .as_ref()
            .expect("a live RegExp holds a live program index");
        let mut scratch = self.scratch.borrow_mut();
        Engine::exec(&c.program, input, start, caps, &mut scratch, poll)
    }

    /// True when program `index` has the code of a subject form (`one_byte`: the Latin-1
    /// form): RX1 makes it at the first exec of that form, and the module's `exec` checks the
    /// native stack before an exec that makes it. Not a GC point.
    #[cfg(all(feature = "rx1", not(feature = "rx0")))]
    fn has_code(&self, index: i32, one_byte: bool) -> bool {
        let t = self.inner.borrow();
        t.entries[index as usize]
            .compiled
            .as_ref()
            .expect("a live RegExp holds a live program index")
            .program
            .has_code(one_byte)
    }

    /// The group names of program `index` (a clone of the shared `Rc`).
    fn names(&self, index: i32) -> Names {
        let t = self.inner.borrow();
        let c = t.entries[index as usize]
            .compiled
            .as_ref()
            .expect("a live RegExp holds a live program index");
        Rc::clone(&c.names)
    }

    /// The number of entries that hold a program (tests).
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        let t = self.inner.borrow();
        t.entries.iter().filter(|e| e.compiled.is_some()).count()
    }

    /// The number of programs compiled so far (tests: a cache hit compiles none).
    #[cfg(test)]
    pub(crate) fn compiles(&self) -> usize {
        self.cache.borrow().compiles
    }

    /// The number of program index hits so far (tests, RX-GLUE-FAST).
    #[cfg(test)]
    pub(crate) fn fast_hits(&self) -> usize {
        self.cache.borrow().fast_hits
    }

    /// The number of programs the cache holds (tests).
    #[cfg(test)]
    pub(crate) fn cached(&self) -> usize {
        self.cache.borrow().entries.len()
    }

    /// The number of realms with legacy static state (tests).
    #[cfg(test)]
    pub(crate) fn legacy_realms(&self) -> usize {
        self.legacy.borrow().realms.len()
    }

    /// Sets `[[RegExpInput]]` of the realm whose `%RegExp%` is `ctor` to the string `s`
    /// (tests: an isolate with no RegExp builtins keys a realm by any object of it).
    #[cfg(test)]
    pub(crate) fn set_legacy_input_of(&self, ctor: u64, s: u64) {
        self.legacy.borrow_mut().realm(ctor).input = LegacyValue::Str(s);
    }

    /// The table index of `re`'s program if it has one (tests).
    #[cfg(test)]
    pub(crate) fn index_of(re: u64) -> Option<i32> {
        let m = object::slot_get(re, slot::MATCHER);
        (m != UNDEFINED).then(|| int32_of(m))
    }

    /// The glue caches (a borrow of the entries' cell: never across a GC point).
    fn glue(&self) -> core::cell::Ref<'_, Glue> {
        core::cell::Ref::map(self.inner.borrow(), |p| &p.glue)
    }

    /// The glue caches, to change (a borrow of the entries' cell: never across a GC point).
    fn glue_mut(&self) -> core::cell::RefMut<'_, Glue> {
        core::cell::RefMut::map(self.inner.borrow_mut(), |p| &mut p.glue)
    }

    /// Whether the glue caches hold anything (tests: a collection empties them).
    #[cfg(test)]
    pub(crate) fn glue_is_empty(&self) -> bool {
        self.glue().is_empty()
    }
}

// ---- the glue caches (RX-GLUE-FAST) -----------------------------------------------------------
//
// The work around the engine (route RX-GLUE-FAST; the JetStream 3 profiles of
// OfflineAssembler, js-tokens, validatorjs and regexp-octane): a RegExp literal makes a new
// object per evaluation, and each object, each exec and each match result interned the same
// property names, looked up the same shapes and scanned the program cache by text. These
// caches keep the answers for one GC epoch:
//
//   keys          the atoms of "lastIndex", "index", "input", "groups", "indices", "exec"
//   flag_texts    the [[OriginalFlags]] string of each flag set
//   object        (prototype, shape) of a new RegExp object: lastIndex in its in-object field
//   match_shapes  (%Array.prototype%, shapes) of a match result with no named group: the
//                 fields index, input, groups (and indices with the d flag), PACKED_ELEMENTS
//   exec          (realm, id, function) of the builtin exec
//   flags_fuse    (prototype, word) of the has_initial_flags fuse: its GuardFuse read
//   programs      a direct-mapped index (source string, flag bits) -> program: no LRU scan
//
// Rules:
// - Values in Rust memory, valid for one GC epoch: the table's weak source empties every
//   cache at each collection (minor and major), as atoms.rs empties its number cache (H19-Q6).
//   So no cached Value outlives a GC point that could free its cell (plan rule 8), the caches
//   root nothing, and they keep no realm alive. Within an epoch no cell dies or moves, so a
//   bits compare is an identity compare.
// - They live in `Programs`, behind the table's `Rc` (`ProgramTable`, which `Runtime` holds in
//   place, keeps its size: no `Runtime` field offset that a handler reads moves).
// - Never hold a borrow of them across a GC point: the weak source borrows the entries' cell.
//   Each reader copies out, drops the borrow, then allocates.
// - Bounded: 6 + 256 words, 2 pairs, 1 triple, 1 word handle and 256 program entries of 24
//   bytes (about 8.2 KiB). A program entry holds an `Rc` of a program the LRU holds too, or
//   held until the entry's epoch: at most 256 programs (each of a pattern of at most
//   CACHE_MAX_UNITS code units) stay alive through the index alone, until the next GC.
// - Each fast path that reads a cache reads the human fast-path switch first
//   (`call::human_fast_paths`): with it off the code runs the steps of b4224644.

/// The spans that a [`Spans`] value keeps in place.
const INLINE_SPANS: usize = 4;

/// The longest span buffer (spans) that [`exec`] keeps for the next exec: 1,024 spans, 24 KiB.
const KEPT_SPANS: usize = 1024;

/// The capture spans of one match, as [`exec`] gives them (`[0]` the whole match, then each
/// group: a span in code units, or `None`): up to [`INLINE_SPANS`] in place, with no
/// allocation (a pattern with at most 3 groups), else in a `Vec`. One form per length, so the
/// derived equality compares spans. Rust memory, no Value. Derefs to the span slice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spans {
    Inline(u8, [Option<Span>; INLINE_SPANS]),
    Heap(Vec<Option<Span>>),
}

impl Spans {
    /// The spans `caps`, copied.
    pub(crate) fn of(caps: &[Option<Span>]) -> Spans {
        if caps.len() <= INLINE_SPANS {
            let mut a = [None; INLINE_SPANS];
            a[..caps.len()].copy_from_slice(caps);
            Spans::Inline(caps.len() as u8, a)
        } else {
            Spans::Heap(caps.to_vec())
        }
    }
}

impl Default for Spans {
    fn default() -> Spans {
        Spans::Inline(0, [None; INLINE_SPANS])
    }
}

impl core::ops::Deref for Spans {
    type Target = [Option<Span>];

    fn deref(&self) -> &[Option<Span>] {
        match self {
            Spans::Inline(n, a) => &a[..usize::from(*n)],
            Spans::Heap(v) => v,
        }
    }
}

/// A property name of the RegExp glue: [`key`] gives its atom with no hash and no probe after
/// the first use in a GC epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    LastIndex,
    Index,
    Input,
    Groups,
    Indices,
    Exec,
}

/// The text of each [`Key`], in its order.
const KEY_TEXTS: [&str; 6] = ["lastIndex", "index", "input", "groups", "indices", "exec"];

/// Entries of the program index ([`Glue::programs`]; a power of two). A direct-mapped index
/// in front of the [`CACHE_ENTRIES`] LRU, so hot literal patterns hit with no scan.
const FAST_PROGRAMS: usize = 256;

/// One program index entry: the pattern string (bits; 0 = empty), the flag bits, the program.
#[derive(Clone, Default)]
struct FastProgram {
    source: u64,
    flags: u8,
    compiled: Option<Rc<Compiled>>,
}

/// The glue caches of one GC epoch (the section doc). 0 means "none" in each word: no cell has
/// the bits 0.
struct Glue {
    keys: [u64; KEY_TEXTS.len()],
    flag_texts: Box<[u64; 256]>,
    object: (u64, u64),
    match_shapes: (u64, [u64; 2]),
    exec: Option<(u64, BuiltinId, u64)>,
    flags_fuse: Option<(u64, Rc<crate::fuse::FuseWord>)>,
    programs: Box<[FastProgram]>,
}

impl Default for Glue {
    fn default() -> Glue {
        Glue::new()
    }
}

impl Glue {
    fn new() -> Glue {
        Glue {
            keys: [0; KEY_TEXTS.len()],
            flag_texts: Box::new([0; 256]),
            object: (0, 0),
            match_shapes: (0, [0; 2]),
            exec: None,
            flags_fuse: None,
            programs: vec![FastProgram::default(); FAST_PROGRAMS].into_boxed_slice(),
        }
    }

    /// Drops dead entries after marking and keeps live ones (RX-GLUE-EPOCH). Not a GC point.
    fn sweep(&mut self, is_live: impl FnMut(u64) -> bool) {
        self.sweep_live(is_live);
    }

    /// True if every cached non-zero cell in the glue passes `is_live` (tests).
    #[cfg(test)]
    fn all_live(&self, is_live: impl FnMut(u64) -> bool) -> bool {
        self.all_live_impl(is_live)
    }

    /// Whether every entry is empty (tests).
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.keys == [0; KEY_TEXTS.len()]
            && self.flag_texts.iter().all(|&t| t == 0)
            && self.object == (0, 0)
            && self.match_shapes == (0, [0; 2])
            && self.exec.is_none()
            && self.flags_fuse.is_none()
            && self
                .programs
                .iter()
                .all(|p| p.source == 0 && p.compiled.is_none())
    }
}

/// The atom of the glue name `k`: interned at its first use in a GC epoch, then read from the
/// cache. GC point (that first use).
pub(crate) fn key(rt: &Runtime, k: Key) -> u64 {
    let i = k as usize;
    let have = rt.regexp_programs.glue().keys[i];
    if have != 0 {
        return have;
    }
    // GC point; no borrow held. A collection here starts a new epoch, and `a` (in this frame)
    // is live in it.
    let a = atoms::intern_str(rt, KEY_TEXTS[i]);
    rt.regexp_programs.glue_mut().keys[i] = a;
    a
}

/// The `[[OriginalFlags]]` string of `flags`: one string per flag set and GC epoch (a string
/// is a value: sharing it is not observable). GC point.
fn flags_text(rt: &Runtime, flags: Flags) -> u64 {
    let b = usize::from(flags.bits());
    let have = rt.regexp_programs.glue().flag_texts[b];
    if have != 0 {
        return have;
    }
    let t = object::new_string(rt, &flags.to_letters());
    rt.regexp_programs.glue_mut().flag_texts[b] = t;
    t
}

/// The program index slot of a pattern with cache hash `hash` and flag bits `flags`.
fn fast_slot(hash: u64, flags: u8) -> usize {
    let h = hash ^ u64::from(flags).wrapping_mul(0x9E37_79B9);
    (h as usize) & (FAST_PROGRAMS - 1)
}

/// The shape of a new RegExp object of prototype `proto`: the root of `proto` for SLOT_OBJECT
/// with 1 in-object field, plus `lastIndex` ({w}) in it. One per GC epoch (the last
/// prototype asked). `None` if the add does not give such a fast shape. GC point (when it is
/// not cached): `proto` lives in this frame.
fn object_shape(rt: &Runtime, proto: u64) -> Option<u64> {
    let (p, s) = rt.regexp_programs.glue().object;
    if s != 0 && p == proto {
        return Some(s);
    }
    let key = key(rt, Key::LastIndex);
    let root = shape::initial_shape(rt, proto, kinds::SLOT_OBJECT, 1);
    let bits = crate::field_rep::initial(int32_bits(0));
    let shape::Added::Shape(s) = shape::add_with(rt, root, key, attr::WRITABLE, bits) else {
        return None;
    };
    let fit = !shape::is_dictionary(s)
        && shape::count(s) == 1
        && shape::capacity(s) == 1
        && shape::proto(s) == proto
        && shape::key_at(s, 0) == key
        && shape::details_at(s, 0).attrs() == attr::WRITABLE
        && usize::from(shape::details_at(s, 0).field()) == 0;
    if !fit {
        return None;
    }
    rt.regexp_programs.glue_mut().object = (proto, s);
    Some(s)
}

/// A new RegExp object of shape `s` ([`object_shape`]) whose internal slots hold `slots` (in
/// [`slot`] order) and whose `lastIndex` is +0, in its in-object field: what
/// `new_slot_object` and the `lastIndex` define make, with no key, no transition lookup and
/// no out-of-line field cell. GC point: `s` and the values live in this frame.
fn alloc_regexp(rt: &Runtime, s: u64, slots: [u64; slot::COUNT]) -> u64 {
    // The slots cell first, filled while it is the newest cell (E2), as `new_slot_object`.
    let c = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * slot::COUNT);
    object::init(c, object::elems::CAPACITY, int32_bits(slot::COUNT as i32));
    for (i, &v) in slots.iter().enumerate() {
        object::init(c, object::elems::DATA + 8 * i, v);
    }
    // GC point: `c` lives in this frame.
    let o = object::alloc_from_shape(rt, kinds::SLOT_OBJECT, s);
    let class = int32_bits(i32::from(ObjectClass::RegExp.id()));
    object::init(o, object::slot_obj::CLASS, class);
    object::init(o, object::slot_obj::SLOTS, c.to_value().to_bits());
    let o = o.to_value().to_bits();
    // The first store of `lastIndex` (field 0), as `own_add` makes it (field_rep).
    props::field_init(rt, o, s, 0, int32_bits(0));
    o
}

/// The builtin `id` of the current realm (`builtins::existing_function`), cached for the GC
/// epoch by (realm, id). Not a GC point.
fn builtin_function(rt: &Runtime, id: BuiltinId) -> Option<u64> {
    let realm = rt.root(crate::runtime::Root::Realm);
    if let Some((r, i, f)) = rt.regexp_programs.glue().exec
        && r == realm
        && i == id
    {
        return Some(f);
    }
    let f = builtins::existing_function(rt, id)?;
    rt.regexp_programs.glue_mut().exec = Some((realm, id, f));
    Some(f)
}

/// The value of `Get(r, key)` when `r` is a RegExp object whose only own property is
/// `lastIndex` (a fast shape of one key: `lastIndex` is made first and cannot be deleted), its
/// `[[Prototype]]` is the current realm's `%RegExp.prototype%`, and there `key` (an atom or a
/// symbol other than `lastIndex`) is an own data property: that property's value, read with
/// no walk and no JS (`r` has no own `key`). `None` otherwise, and with the human fast paths
/// off. The prototype is read at each call: a value store on it calls no hook, so no fuse can
/// keep it. Not a GC point.
///
/// The one key is checked ([`is_last_index`]): an object of class RegExp that an embedder made
/// with `Cx::new_object_with_slots` has no `lastIndex`, and its one own key may be `key`
/// (Codex review round 1, finding 1).
fn proto_value(rt: &Runtime, r: u64, key: u64) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return None;
    }
    let s = shape::shape_of(r);
    if shape::is_dictionary(s) || shape::count(s) != 1 || !is_last_index(rt, shape::key_at(s, 0)) {
        return None;
    }
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    if !kinds::is_object(proto) || shape::proto(s) != proto {
        return None;
    }
    let (v, a) = props::own_get_with(rt, proto, key, crate::key::Probe::Bits)?;
    (a & attr::ACCESSOR == 0).then_some(v)
}

/// Whether the property key `k` is `lastIndex`: its cached atom ([`key`]), or, while that cache
/// word is 0 (before the first use in a GC epoch), an atom of the text `lastIndex`, which is
/// then cached (an atom is the only atom of its text, so it is the one [`key`] interns). No
/// intern, so not a GC point: a collection empties the cache, and the next call reads the text.
fn is_last_index(rt: &Runtime, k: u64) -> bool {
    let i = Key::LastIndex as usize;
    let have = rt.regexp_programs.glue().keys[i];
    if have != 0 {
        return k == have;
    }
    let hit = string::is_atom(k) && string::equals_text(k, JsStr::Latin1(KEY_TEXTS[i].as_bytes()));
    if hit {
        rt.regexp_programs.glue_mut().keys[i] = k;
    }
    hit
}

/// Whether `Get(r, "exec")` gives the builtin `id` of the current realm with no JS run, so
/// RegExpExec (§22.2.7.1) may run RegExpBuiltinExec at once ([`proto_value`] of `exec` is that
/// function). False when the human fast paths are off. GC point at the first call of a GC
/// epoch (the key).
pub(crate) fn exec_is_builtin(rt: &Runtime, r: u64, id: BuiltinId) -> bool {
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return false;
    }
    // GC point first: `r` lives in this frame.
    let key = key(rt, Key::Exec);
    let Some(f) = builtin_function(rt, id) else {
        return false;
    };
    let hit = proto_value(rt, r, key) == Some(f);
    if hit {
        crate::call::fast_hit!(17);
    }
    hit
}

/// `Get(r, w)` of a well-known symbol `w` (a RegExp method key: `@@match`, `@@replace`, ...)
/// when [`proto_value`] gives it: the method found on `%RegExp.prototype%` with no walk, for
/// GetMethod in the String pattern methods. `None` otherwise. Not a GC point.
pub(crate) fn symbol_method(
    rt: &Runtime,
    r: u64,
    w: crate::symbol::WellKnownSymbol,
) -> Option<u64> {
    let v = proto_value(rt, r, crate::symbol::well_known(rt, w))?;
    crate::call::fast_hit!(17);
    Some(v)
}

/// Where the own `lastIndex` of the RegExp object `r` (atom `key`) is, if `r` has a fast
/// shape: its first descriptor (`lastIndex` is the first property a RegExp object gets, and it
/// cannot be deleted, so a fast shape keeps it at descriptor 0): (shape, field, attributes).
/// `None` for a dictionary shape. Not a GC point.
fn last_index_field(r: u64, key: u64) -> Option<(u64, usize, i32)> {
    let s = shape::shape_of(r);
    if shape::is_dictionary(s) || shape::count(s) == 0 || shape::key_at(s, 0) != key {
        return None;
    }
    let d = shape::details_at(s, 0);
    Some((s, usize::from(d.field()), d.attrs()))
}

/// `Get(r, "lastIndex")` of the RegExp object `r`: its own `lastIndex` value, read with the
/// cached key (in a fast shape from descriptor 0 with no lookup). A RegExp object always has
/// an own data `lastIndex` (made with the object, not configurable, so never an accessor),
/// so the Get reads no prototype and runs no JS. `None` when the human fast paths are off or
/// `r` is not a RegExp object. GC point at the first use of a GC epoch (the key).
pub(crate) fn last_index(rt: &Runtime, r: u64) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return None;
    }
    let key = key(rt, Key::LastIndex);
    let (v, a) = match last_index_field(r, key) {
        Some((s, f, a)) => (props::field_get(r, s, f), a),
        None => props::own_get_with(rt, r, key, crate::key::Probe::Bits)?,
    };
    if a & attr::ACCESSOR != 0 {
        return None;
    }
    crate::call::fast_hit!(16);
    Some(v)
}

/// `Set(r, "lastIndex", v, true)` of the RegExp object `r` when its own `lastIndex` is
/// writable: `v` is stored in place (in a fast shape the field of descriptor 0, with the
/// field-representation step of every field store, `props::field_set`), as OrdinarySet does
/// for an own writable data property of the receiver (`property::ordinary_set_walk`, which
/// finds it before any prototype). False, with nothing stored, when the human fast paths are
/// off, `r` is not a RegExp object or its `lastIndex` is not writable (the caller's Set then
/// throws). GC point at the first use of a GC epoch (the key): `r` and `v` live in this frame.
pub(crate) fn set_last_index(rt: &Runtime, r: u64, v: u64) -> bool {
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return false;
    }
    let key = key(rt, Key::LastIndex);
    let stored = match last_index_field(r, key) {
        // No WRITABLE bit: read-only (an accessor has none either).
        Some((_, _, a)) if a & attr::WRITABLE == 0 => false,
        Some((s, f, _)) => {
            props::field_set(rt, r, s, f, v);
            true
        }
        None => props::own_store_if_writable(rt, r, key, crate::key::Probe::Bits, v) == Some(true),
    };
    if stored {
        crate::call::fast_hit!(16);
    }
    stored
}

/// The shape of a match result with no named group ([`match_array`]): the realm's array root
/// of elements kind PACKED_ELEMENTS, then `index`, `input`, `groups` (and `indices` if
/// `indices` is not `None`), each {w, e, c} (CreateDataProperty), in fields 0-3. `values` are
/// the first values (the field bits of a new transition). One pair per GC epoch. `None` if a
/// step does not give a fast shape. GC point: the values live in this frame.
fn result_shape(rt: &Runtime, values: [u64; 3], indices: Option<u64>) -> Option<u64> {
    let proto = rt.root(crate::runtime::Root::ArrayPrototype);
    let w = usize::from(indices.is_some());
    let (p, shapes) = rt.regexp_programs.glue().match_shapes;
    if p == proto && shapes[w] != 0 {
        return Some(shapes[w]);
    }
    let names = [Key::Index, Key::Input, Key::Groups, Key::Indices];
    let n = 3 + w;
    let mut keys = [0u64; 4];
    for (k, &name) in keys.iter_mut().zip(&names).take(n) {
        *k = key(rt, name);
    }
    let root = shape::initial_shape(rt, proto, kinds::ARRAY, n as u8);
    let packed = crate::elements::kind::PACKED_ELEMENTS;
    let mut s = shape::with_elements_kind(rt, root, packed)?;
    for (i, &k) in keys.iter().enumerate().take(n) {
        let v = if i < 3 { values[i] } else { indices? };
        let bits = crate::field_rep::initial(v);
        let shape::Added::Shape(c) = shape::add_with(rt, s, k, attr::DEFAULT, bits) else {
            return None;
        };
        s = c;
    }
    let fit = !shape::is_dictionary(s)
        && shape::count(s) == n
        && usize::from(shape::capacity(s)) == n
        && shape::proto(s) == proto
        && shape::elements_kind(s) == packed
        && (0..n).all(|i| {
            let d = shape::details_at(s, i);
            shape::key_at(s, i) == keys[i]
                && d.attrs() == attr::DEFAULT
                && usize::from(d.field()) == i
        });
    if !fit {
        return None;
    }
    let mut g = rt.regexp_programs.glue_mut();
    if g.match_shapes.0 != proto {
        g.match_shapes = (proto, [0; 2]);
    }
    g.match_shapes.1[w] = s;
    Some(s)
}

/// The result array of RegExpBuiltinExec (§22.2.7.2 steps 20-34) for the match `caps` (code
/// unit spans; `caps[0]` the whole match) in the string `s`, for a pattern with no named group
/// (so `groups` is undefined) and with the indices array `indices` (the d flag) or none: an
/// Array of `caps.len()` elements (each capture's substring, or undefined) with the cached
/// shape of [`result_shape`] and its 3 or 4 fields stored in place. The properties are those
/// of the spec steps: the elements, then `index`, `input`, `groups` and `indices`, each a
/// {w, e, c} data property (CreateDataPropertyOrThrow on a new array cannot fail). No JS runs.
/// `None`, with nothing made, when the human fast paths are off or the shape is not a fast
/// one. GC point: `s` and `indices` live in this frame.
pub(crate) fn match_array(
    rt: &Runtime,
    s: u64,
    caps: &[Option<Span>],
    indices: Option<u64>,
) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let n = caps.len();
    let (start, _) = caps.first().copied().flatten()?;
    if n > object::arr::MAX_LENGTH as usize {
        return None;
    }
    let index = int32_bits(i32::try_from(start).ok()?);
    let shape = result_shape(rt, [index, s, UNDEFINED], indices)?;
    // The elements cell first (Values: kind PACKED_ELEMENTS), then each value: a substring is
    // a GC point, so the cell holds each value as it is made (barriered stores).
    let e = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * n);
    object::init(e, object::elems::CAPACITY, int32_bits(n as i32));
    let e = e.to_value().to_bits();
    for (i, &span) in caps.iter().enumerate() {
        let v = match span {
            // GC point: `e`, `s` and `shape` live in this frame.
            Some((from, to)) => string::substring(rt, s, from, to),
            None => UNDEFINED,
        };
        object::list_set(rt, e, i, v);
    }
    // GC point: `e` lives in this frame.
    let a = object::alloc_from_shape(rt, kinds::ARRAY, shape);
    object::init(a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(a, object::obj::ELEMENTS, e);
    let a = a.to_value().to_bits();
    // RX-RESULT-INLINE: all 3 or 4 fields are in-object (no out-of-line SLOTS cell).
    debug_assert_eq!(usize::from(shape::capacity(shape)), shape::count(shape));
    props::field_init(rt, a, shape, 0, index);
    props::field_init(rt, a, shape, 1, s);
    props::field_init(rt, a, shape, 2, UNDEFINED);
    if let Some(ix) = indices {
        props::field_init(rt, a, shape, 3, ix);
    }
    crate::call::fast_hit!(18);
    Some(a)
}

// ---- RegExp objects ---------------------------------------------------------------------------

/// The accessors of `%RegExp.prototype%` that `Get(R, "flags")` reads on a RegExp object
/// `R` (§22.2.6.4 steps 4-11, after `flags` itself), in the order of the getter ids that
/// [`has_initial_flags`] takes.
pub(crate) const FLAG_ACCESSORS: [&str; 9] = [
    "flags",
    "hasIndices",
    "global",
    "ignoreCase",
    "multiline",
    "dotAll",
    "unicode",
    "unicodeSets",
    "sticky",
];

/// Whether `? ToString(? Get(rx, "flags"))` is the text of the flag bits of `rx` with no JS
/// run and nothing else observable (the RegExp fast paths, M5-P3 RX0b): `rx` is a RegExp
/// object whose only own property is `lastIndex` (the initial shape: no own property hides
/// an accessor), its `[[Prototype]]` is the current realm's `%RegExp.prototype%`, and on that
/// prototype each of [`FLAG_ACCESSORS`] is an accessor whose getter is the builtin of the
/// same place in `getters`. The prototype half is checked once and then kept by the kind-1
/// fuse `ProtoChain(Intrinsic(RegExpPrototype))` of H31: any structural change of an object
/// on its chain (an accessor replaced, a property added or deleted) pops it, and a popped
/// fuse makes every later call false. One `getters` list per isolate: a call with another
/// list is false. GC point (the check interns the names and arms the fuse); `rx` stays in a
/// Rust local.
pub(crate) fn has_initial_flags(rt: &Runtime, rx: u64, getters: &[BuiltinId; 9]) -> bool {
    if !is_regexp(rx) {
        return false;
    }
    let s = shape::shape_of(rx);
    if shape::is_dictionary(s) || shape::count(s) != 1 || !is_last_index(rt, shape::key_at(s, 0)) {
        return false;
    }
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    if !kinds::is_object(proto) || shape::proto(s) != proto {
        return false;
    }
    let known = &rt.regexp_programs.flag_getters;
    match known.get() {
        Some(g) if g != *getters => return false,
        _ => {}
    }
    let d = prototype_fuse();
    if known.get().is_some() && flags_fuse_intact(rt, d, proto) {
        return true;
    }
    // Not armed yet (or swept after a GC): check the accessors, then arm.
    for (name, &id) in FLAG_ACCESSORS.iter().zip(getters) {
        let key = atoms::intern_str(rt, name);
        let Some((pair, attrs)) = props::own_get(proto, key) else {
            return false;
        };
        if attrs & attr::ACCESSOR == 0
            || builtins::existing_function(rt, id) != Some(accessor::getter(pair))
        {
            return false;
        }
    }
    if rt.fuses.arm(rt, d, proto).is_err() {
        return false;
    }
    known.set(Some(*getters));
    true
}

/// `rt.fuses.intact(rt, Dynamic(d), proto)` as a GuardFuse read of a held word (RX-GLUE-FAST):
/// the first read of a GC epoch asks the registry ([`crate::fuse::Registry::guard`]: the
/// subject's word, if it is armed with its current validity cell and not popped) and keeps the
/// word with `proto`; later reads of the epoch load the word. A pop writes POPPED into that
/// word (`fuse::on_proto_change` pops eagerly at the structural change), so the load sees it.
/// Holding the word keeps the subject armed in the registry's sweep until the epoch ends. Not
/// a GC point.
fn flags_fuse_intact(rt: &Runtime, d: Descriptor, proto: u64) -> bool {
    if let Some((p, w)) = &rt.regexp_programs.glue().flags_fuse
        && *p == proto
    {
        return w.intact();
    }
    match rt.fuses.guard(rt, FuseRef::Dynamic(d), proto) {
        Ok(w) if w.intact() => {
            rt.regexp_programs.glue_mut().flags_fuse = Some((proto, w));
            true
        }
        _ => false,
    }
}

/// The fuse that keeps the [`has_initial_flags`] check of `%RegExp.prototype%`.
fn prototype_fuse() -> Descriptor {
    Descriptor::ProtoChain(ep9_facts::ProtoRef::Intrinsic(
        IntrinsicId::RegExpPrototype as u32,
    ))
}

/// True if `v` is a RegExp object (it has a `[[RegExpMatcher]]` slot). Any Value.
pub(crate) fn is_regexp(v: u64) -> bool {
    object::slot_class(v) == Some(ObjectClass::RegExp.id())
}

/// RegExpAlloc + the slot stores of RegExpInitialize (§22.2.3.1, §22.2.3.3): a RegExp object
/// with prototype `proto`, pattern `source` (a string), `flags` and `matcher` (an int32 index
/// or undefined), and an own `lastIndex` = 0 ({w}, not enumerable, not configurable). Its
/// `[[Realm]]` is the current realm and `[[LegacyFeaturesEnabled]]` is true (the RegExp
/// constructor clears it for a NewTarget that is not `%RegExp%`). GC point; `proto` and
/// `source` stay in Rust locals (conservative scan).
///
/// RX-GLUE-FAST (a human fast path, FASTDIFF row `regexp-literal`): the object takes the
/// cached shape of `proto` with `lastIndex` in its in-object field ([`object_shape`]) and the
/// cached flags string ([`flags_text`]); the same slots and the same own property. With the
/// fast paths off, or no such shape, the steps below run as before.
fn new_regexp(rt: &Runtime, proto: u64, source: u64, flags: Flags, matcher: u64) -> u64 {
    if crate::call::human_fast_paths(rt) {
        // GC points: `proto`, `source` and `text` live in this frame.
        let text = flags_text(rt, flags);
        if let Some(s) = object_shape(rt, proto) {
            let record = int32_bits(i32::from(flags.bits()) | slot::LEGACY);
            let realm = builtins::intrinsic(rt, IntrinsicId::RegExp);
            crate::call::fast_hit!(15);
            return alloc_regexp(rt, s, [source, text, record, matcher, realm]);
        }
    }
    let flags_text = object::new_string(rt, &flags.to_letters());
    let o = object::new_slot_object(rt, proto, ObjectClass::RegExp.id(), slot::COUNT);
    object::slot_set(rt, o, slot::SOURCE, source);
    object::slot_set(rt, o, slot::FLAGS, flags_text);
    let record = i32::from(flags.bits()) | slot::LEGACY;
    object::slot_set(rt, o, slot::RECORD, int32_bits(record));
    object::slot_set(rt, o, slot::MATCHER, matcher);
    let realm = builtins::intrinsic(rt, IntrinsicId::RegExp);
    object::slot_set(rt, o, slot::REALM, realm);
    let key = atoms::intern_str(rt, "lastIndex");
    object::own_define(rt, o, key, int32_bits(0), attr::WRITABLE);
    o
}

/// The prototype of a RegExp literal: the current realm's %RegExp.prototype%, or
/// %Object.prototype% in an isolate whose builtin table does not make it (ep9_vm tests).
fn literal_proto(rt: &Runtime) -> u64 {
    let p = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    if kinds::is_object(p) {
        p
    } else {
        builtins::intrinsic(rt, IntrinsicId::ObjectPrototype)
    }
}

/// The UTF-16 code units of the string `s` (any string kind; not a GC point).
fn units_of(s: u64) -> Vec<u16> {
    string::with_text(s, |t| t.to_utf16())
}

/// `CreateRegExpLiteral` (the cold body; pattern constant `pattern`, Literal slot `slot`,
/// `flags` the RegExp flag bits) at `pc` in frame `fp`: a new RegExp object whose program
/// compiles at its first exec (from the program cache when the pattern was seen). The
/// Literal slot records nothing yet (no boilerplate: every evaluation makes a new object,
/// §13.2.7.3). Returns 0 with an exception pending only if the flags operand is not a flag
/// set.
#[cold]
#[inline(never)]
pub(crate) fn create_literal(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    pattern: u32,
    _slot: u32,
    flags: u16,
) -> u64 {
    cx.rt().enter(fp, pc);
    let Ok(bits) = u8::try_from(flags) else {
        throw_error(
            cx,
            ErrorKind::SyntaxError,
            "Invalid regular expression flags",
        );
        return 0;
    };
    let rt = cx.rt();
    let source = FrameRef(fp).info().constant(pattern);
    debug_assert!(kinds::is_string(source), "the pattern constant is a string");
    new_regexp(
        rt,
        literal_proto(rt),
        source,
        Flags::from_bits(bits),
        UNDEFINED,
    )
}

/// The SyntaxError of a pattern or flags that do not compile.
fn syntax_error(cx: &mut Cx, message: &str) -> Throw {
    throw_error(cx, ErrorKind::SyntaxError, message)
}

/// The flags of the string `flags` (§22.2.3.3 steps 5-6), else the SyntaxError.
fn parse_flags(cx: &mut Cx, flags: u64) -> Res<Flags> {
    let flag_units = units_of(flags);
    match Flags::parse(&flag_units) {
        Some(f) => Ok(f),
        None => {
            let msg = format!(
                "Invalid flags supplied to RegExp constructor '{}'",
                String::from_utf16_lossy(&flag_units)
            );
            Err(syntax_error(cx, &msg))
        }
    }
}

/// RegExpAlloc(proto) then RegExpInitialize(obj, pattern, flags) (§22.2.3.1, §22.2.3.3) for
/// the strings `pattern` and `flags` (the caller ran ToString): a SyntaxError for a flag that
/// is not one of `dgimsuvy`, a flag twice, `u` with `v`, or a pattern that does not compile.
/// The program comes from the cache or compiles now. GC point.
pub(crate) fn create(cx: &mut Cx, proto: u64, pattern: u64, flags: u64) -> Res<u64> {
    let f = parse_flags(cx, flags)?;
    let compiled = compiled(cx, pattern, f)?;
    let rt = cx.rt();
    // Not compiled into the table yet: the object must exist to own the entry.
    let o = new_regexp(rt, proto, pattern, f, UNDEFINED);
    let i = rt.regexp_programs.insert(o, compiled);
    object::slot_set(rt, o, slot::MATCHER, int32_bits(i));
    Ok(o)
}

/// The slot steps of RegExpInitialize (§22.2.3.3 steps 5-15) on the existing RegExp object
/// `re` (Annex B RegExp.prototype.compile, B.2.4.1) for the strings `pattern` and `flags`:
/// the flags and the program are checked first (a SyntaxError changes nothing), then
/// `[[OriginalSource]]`, `[[OriginalFlags]]`, `[[RegExpRecord]]` (the legacy bit kept) and
/// `[[RegExpMatcher]]` change. No `lastIndex` step (the caller's Set). A TypeError if `re`
/// is not a RegExp object. GC point.
pub(crate) fn initialize(cx: &mut Cx, re: u64, pattern: u64, flags: u64) -> Res<()> {
    if !is_regexp(re) {
        let msg = format!("{} is not a RegExp object", describe(re));
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    let f = parse_flags(cx, flags)?;
    let compiled = compiled(cx, pattern, f)?;
    let rt = cx.rt();
    // GC point: `re` and `pattern` are in this frame.
    let flags_text = object::new_string(rt, &f.to_letters());
    let legacy = int32_of(object::slot_get(re, slot::RECORD)) & slot::LEGACY;
    object::slot_set(rt, re, slot::SOURCE, pattern);
    object::slot_set(rt, re, slot::FLAGS, flags_text);
    object::slot_set(
        rt,
        re,
        slot::RECORD,
        int32_bits(i32::from(f.bits()) | legacy),
    );
    let m = object::slot_get(re, slot::MATCHER);
    if m == UNDEFINED {
        let i = rt.regexp_programs.insert(re, compiled);
        object::slot_set(rt, re, slot::MATCHER, int32_bits(i));
    } else {
        rt.regexp_programs.replace(int32_of(m), compiled);
    }
    core::hint::black_box(&re);
    Ok(())
}

/// The program index of the RegExp object `re`, compiling it at the first exec of a literal
/// (from the program cache when the pattern was seen). GC point only through the SyntaxError.
fn program_index(cx: &mut Cx, re: u64) -> Res<i32> {
    let m = object::slot_get(re, slot::MATCHER);
    if m != UNDEFINED {
        return Ok(int32_of(m));
    }
    let source = object::slot_get(re, slot::SOURCE);
    let flags = Flags::from_bits(int32_of(object::slot_get(re, slot::RECORD)) as u8);
    let p = compiled(cx, source, flags)?;
    let rt = cx.rt();
    let i = rt.regexp_programs.insert(re, p);
    object::slot_set(rt, re, slot::MATCHER, int32_bits(i));
    Ok(i)
}

/// The program of the pattern string `source` with `flags`: from the program cache, else
/// compiled now (and cached). A SyntaxError if it does not compile (never cached). GC point
/// only through the error.
///
/// RX-GLUE-FAST (FASTDIFF row `regexp-literal`): first the program index of the GC epoch
/// ([`Glue`]), by the identity of the string `source` and the flag bits, so a literal
/// evaluated again (its pattern is one constant string) finds its program with no scan and no
/// text compare. The LRU stays the owner of the bound; the index only points at programs.
fn compiled(cx: &mut Cx, source: u64, flags: Flags) -> Res<Rc<Compiled>> {
    let rt = cx.rt();
    let table = &rt.regexp_programs;
    // `insert` keeps no pattern longer than CACHE_MAX_UNITS, so a longer one has no hash.
    let hash = (string::str_len(source) <= CACHE_MAX_UNITS).then(|| cache_hash(source));
    let fast = hash
        .filter(|_| crate::call::human_fast_paths(rt))
        .map(|h| fast_slot(h, flags.bits()));
    if let Some(i) = fast {
        let g = table.glue();
        let e = &g.programs[i];
        if e.source == source
            && e.flags == flags.bits()
            && let Some(c) = &e.compiled
        {
            // (No FASTDIFF hit count: a hit depends on when the last GC ran.)
            #[cfg(test)]
            {
                table.cache.borrow_mut().fast_hits += 1;
            }
            return Ok(Rc::clone(c));
        }
    }
    let find = |t: JsStr<'_>, h| table.cache.borrow_mut().find(t, h, flags.bits());
    let hit = hash.and_then(|h| string::with_text(source, |t| find(t, h)));
    let c = match hit {
        Some(c) => c,
        None => {
            let units = units_of(source);
            // RX1 recurses while it parses and compiles: it needs its native stack first.
            #[cfg(all(feature = "rx1", not(feature = "rx0")))]
            if !crate::regexp_rx1::native_stack_ok(rt) {
                return crate::error::stack_overflow(cx);
            }
            let c = match Engine::compile(&units, flags) {
                Ok(program) => Rc::new(Compiled {
                    program,
                    names: group_names(&units, flags),
                }),
                Err(e) => return Err(syntax_error(cx, &e.message)),
            };
            let mut cache = table.cache.borrow_mut();
            #[cfg(test)]
            {
                cache.compiles += 1;
            }
            cache.insert(hash.unwrap_or(0), flags.bits(), &units, &c);
            c
        }
    };
    // No GC point since the lookup: `source` is the same live cell in this epoch.
    if let Some(i) = fast {
        table.glue_mut().programs[i] = FastProgram {
            source,
            flags: flags.bits(),
            compiled: Some(Rc::clone(&c)),
        };
    }
    Ok(c)
}

/// The `[[GroupName]]` of each capture group of `pattern` (§22.2.1.1 CapturingGroupName; the
/// groups are numbered by their left parentheses, §22.2.2.1), for a pattern that compiled.
/// A scan, not a parser: it skips an escape (a backslash and the next code unit) and a
/// character class (`[` ... `]`, nested classes with `v`), counts each `(` not followed by
/// `?`, and reads the name of `(?<name>` (not `(?<=`, `(?<!`). A name's `\uXXXX` and
/// `\u{...}` escapes are decoded to UTF-16. Empty if the pattern has no named group.
pub(crate) fn group_names(pattern: &[u16], flags: Flags) -> Names {
    const BACKSLASH: u16 = b'\\' as u16;
    let nested = flags.contains(Flags::UNICODE_SETS);
    let unit = |i: usize| pattern.get(i).copied();
    let (mut names, mut any) = (Vec::new(), false);
    let (mut i, mut class_depth) = (0, 0usize);
    while i < pattern.len() {
        let c = pattern[i];
        if c == BACKSLASH {
            i += 2;
            continue;
        }
        if class_depth > 0 {
            if c == u16::from(b']') {
                class_depth -= 1;
            } else if c == u16::from(b'[') && nested {
                class_depth += 1;
            }
            i += 1;
            continue;
        }
        if c == u16::from(b'[') {
            class_depth = 1;
        } else if c == u16::from(b'(') {
            if unit(i + 1) != Some(u16::from(b'?')) {
                names.push(None);
            } else if unit(i + 2) == Some(u16::from(b'<'))
                && !matches!(unit(i + 3), Some(0x3D | 0x21))
            {
                // `(?<name>`: the name ends at the first `>` (an escape in a name has none).
                let start = i + 3;
                let end = pattern[start..]
                    .iter()
                    .position(|&u| u == u16::from(b'>'))
                    .map_or(pattern.len(), |n| start + n);
                names.push(Some(decode_name(&pattern[start..end])));
                any = true;
                i = end;
            }
        }
        i += 1;
    }
    if any { Rc::from(names) } else { Rc::from([]) }
}

/// A group name as UTF-16: `\uXXXX` and `\u{X...}` decoded, every other code unit kept.
fn decode_name(raw: &[u16]) -> Box<[u16]> {
    let hex = |s: &[u16]| -> Option<u32> {
        let t = String::from_utf16(s).ok()?;
        u32::from_str_radix(&t, 16).ok()
    };
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == u16::from(b'\\') && raw.get(i + 1) == Some(&u16::from(b'u')) {
            if raw.get(i + 2) == Some(&u16::from(b'{')) {
                if let Some(close) = raw[i + 3..].iter().position(|&u| u == u16::from(b'}'))
                    && let Some(c) = hex(&raw[i + 3..i + 3 + close]).and_then(char::from_u32)
                {
                    let mut buf = [0u16; 2];
                    out.extend_from_slice(c.encode_utf16(&mut buf));
                    i += 4 + close;
                    continue;
                }
            } else if let Some(u) = raw.get(i + 2..i + 6).and_then(hex) {
                out.push(u as u16);
                i += 6;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out.into_boxed_slice()
}

/// The matcher of RegExpBuiltinExec (§22.2.7.2) without the `lastIndex` steps: the first
/// match of the RegExp object `re` in the string `s` at or after code unit `index` (a sticky
/// RegExp: only at `index`), as capture spans in code units; `None` for no match (also when
/// `index` > the length). A TypeError if `re` is not a RegExp object; a SyntaxError if a
/// literal's pattern does not compile. Interrupts: the backend polls the interrupt word, and
/// a pending request runs `slow::interrupt` (callbacks, termination) before a retry. With a
/// match: the program's group names too. GC point (the flat string, an error).
pub(crate) fn exec(cx: &mut Cx, re: u64, s: u64, index: usize) -> Res<Option<(Spans, Names)>> {
    if !is_regexp(re) {
        let msg = format!("{} is not a RegExp object", describe(re));
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    let program = program_index(cx, re)?;
    // GC points below: the flatten, an interrupt callback, an error. The table holds `re`
    // only weakly, so `re` must stay in a Rust local (conservative scan) until the program
    // has run: the `black_box` after the loop keeps it live, or an optimized build may drop
    // it after `program_index` and the GC frees the program (Codex M4-P2 R1B). `s` stays
    // live until the flatten, then `flat` does.
    let flat = string::flatten(cx, s);
    let word = cx.interrupt;
    // RX-GLUE-FAST: the table's span buffer, taken out for this exec (no allocation per exec;
    // a nested exec at an interrupt finds the cell empty and makes its own).
    let mut caps = core::mem::take(&mut cx.rt().regexp_programs.inner.borrow_mut().spans);
    let out = loop {
        let rt = cx.rt();
        // RX1 makes the code of a subject form at its first exec, and that recurses. An exec
        // of code made before is a flat loop: it runs here as with RX0 (and V8).
        #[cfg(all(feature = "rx1", not(feature = "rx0")))]
        if !crate::regexp_rx1::native_stack_ok(rt)
            && !rt
                .regexp_programs
                .has_code(program, matches!(string::view(cx, flat), JsStr::Latin1(_)))
        {
            break crate::error::stack_overflow(cx);
        }
        let r = {
            // Not a GC point from here to the end of the block: the text is borrowed from the
            // flat cell in place.
            let input = match string::view(cx, flat) {
                JsStr::Latin1(b) => Input::Latin1(b),
                JsStr::Utf16(u) => Input::Utf16(u),
            };
            let mut poll = || {
                // SAFETY: `cx.interrupt` points at the runtime's interrupt word, which lives
                // as long as the Runtime (an Arc it holds; `slow::interrupt`).
                let bits = unsafe { (*word).load(Ordering::Relaxed) };
                bits & (interrupt::TERMINATE | interrupt::REQUEST) != 0 || rt.terminating.get()
            };
            rt.regexp_programs
                .exec(program, input, index, &mut caps, &mut poll)
        };
        match r {
            ExecResult::Match => {
                break Ok(Some((Spans::of(&caps), rt.regexp_programs.names(program))));
            }
            ExecResult::NoMatch => break Ok(None),
            ExecResult::Interrupted => {
                if slow::interrupt(cx, core::ptr::null_mut()) == 0 {
                    break Err(Throw);
                }
            }
            ExecResult::BudgetExceeded => {
                let msg = "Maximum regular expression backtrack budget exceeded";
                break Err(throw_error(cx, ErrorKind::RangeError, msg));
            }
            // RX1 only: the backtrack stack is full (V8 `isolate->StackOverflow()`).
            ExecResult::StackOverflow => break crate::error::stack_overflow(cx),
            // RX1 only: the code of this subject form could not be made (V8 `RegExpTooBig`).
            ExecResult::TooLarge => {
                let msg = too_large_message(re);
                break Err(syntax_error(cx, &msg));
            }
        }
    };
    core::hint::black_box(&re);
    if caps.capacity() <= KEPT_SPANS {
        caps.clear();
        cx.rt().regexp_programs.inner.borrow_mut().spans = caps;
    }
    out
}

/// The SyntaxError text of [`ExecResult::TooLarge`] (RX1 only; V8 `RegExpTooBig` at the first
/// exec of a subject form): `Invalid regular expression: /<source>/<flags>: Regular expression
/// too large`, the source and the flags from the slots of the RegExp object `re`, as V8 words
/// it. Not a GC point.
fn too_large_message(re: u64) -> String {
    let text = |i| String::from_utf16_lossy(&units_of(object::slot_get(re, i)));
    format!(
        "Invalid regular expression: /{}/{}: Regular expression too large",
        text(slot::SOURCE),
        text(slot::FLAGS)
    )
}

// ---- Annex B legacy features --------------------------------------------------------------------

/// The current realm's `%RegExp%` if `re` was made in the current realm (its `[[Realm]]`),
/// else `None` (also in an isolate without the RegExp builtins).
fn same_realm_ctor(rt: &Runtime, re: u64) -> Option<u64> {
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    (kinds::is_object(ctor) && object::slot_get(re, slot::REALM) == ctor).then_some(ctor)
}

/// Whether `re` (a RegExp object with initialized VM RegExp slots) has
/// `[[LegacyFeaturesEnabled]]` true and was made in the current realm: the checks of
/// RegExp.prototype.compile (legacy proposal, B.2.4.1 steps 3-6) and `RX-SPLIT-DIRECT`.
/// Host-created `ObjectClass::RegExp` objects without full VM slots safely return `false`.
pub(crate) fn legacy_features(rt: &Runtime, re: u64) -> bool {
    if !is_regexp(re) || object::slot_count(re) != slot::COUNT {
        return false;
    }
    let source = object::slot_get(re, slot::SOURCE);
    let flags = object::slot_get(re, slot::FLAGS);
    let record = object::slot_get(re, slot::RECORD);
    let matcher = object::slot_get(re, slot::MATCHER);
    if !kinds::is_string(source) || !kinds::is_string(flags) || !val(record).is_int32() {
        return false;
    }
    let matcher_ok = matcher == UNDEFINED
        || (val(matcher).is_int32() && rt.regexp_programs.owns(re, int32_of(matcher)));
    matcher_ok && int32_of(record) & slot::LEGACY != 0 && same_realm_ctor(rt, re).is_some()
}

/// Sets `[[LegacyFeaturesEnabled]]` of the RegExp object `re` to false (RegExpAlloc for a
/// NewTarget that is not the current realm's `%RegExp%`). Not a GC point.
pub(crate) fn disable_legacy_features(rt: &Runtime, re: u64) {
    if is_regexp(re) {
        let record = int32_of(object::slot_get(re, slot::RECORD)) & !slot::LEGACY;
        object::slot_set(rt, re, slot::RECORD, int32_bits(record));
    }
}

/// The legacy step of RegExpBuiltinExec after a match of the RegExp object `re` in the
/// string `s` with spans `caps` (legacy proposal): in `re`'s realm, with
/// `[[LegacyFeaturesEnabled]]` true, UpdateLegacyRegExpStaticProperties(%RegExp%, S,
/// lastIndex, e, capturedValues); with it false, InvalidateLegacyRegExpStaticProperties
/// (%RegExp%); in another realm nothing. Not a GC point (Rust memory only).
pub(crate) fn note_match(rt: &Runtime, re: u64, s: u64, caps: &[Option<Span>]) {
    if !is_regexp(re) {
        return;
    }
    let Some(ctor) = same_realm_ctor(rt, re) else {
        return;
    };
    let enabled = int32_of(object::slot_get(re, slot::RECORD)) & slot::LEGACY != 0;
    let mut legacy = rt.regexp_programs.legacy.borrow_mut();
    let r = legacy.realm(ctor);
    if enabled {
        r.input = LegacyValue::Str(s);
        r.matched = LegacyValue::Str(s);
        r.caps.clear();
        r.caps.extend_from_slice(caps);
    } else {
        r.input = LegacyValue::Empty;
        r.matched = LegacyValue::Empty;
        r.caps.clear();
    }
}

/// The legacy static values (the getters of `RegExp.input` ... `RegExp.$9`), by index:
/// 0 `[[RegExpInput]]`, 1 `[[RegExpLastMatch]]`, 2 `[[RegExpLastParen]]`, 3
/// `[[RegExpLeftContext]]`, 4 `[[RegExpRightContext]]`, 5 + n - 1 `[[RegExpParen<n>]]`
/// (n = 1 ... 9).
pub(crate) const LEGACY_SLOTS: u32 = 14;

/// The value of legacy slot `which` ([`LEGACY_SLOTS`]) of the current realm's `%RegExp%`:
/// `None` for the spec's `empty` (the getter throws its TypeError), else the string (the
/// empty String before any match). An undefined capture reads as the empty String (V8).
/// GC point (the new string).
pub(crate) fn legacy_value(rt: &Runtime, which: u32) -> Option<u64> {
    assert!(which < LEGACY_SLOTS, "a legacy slot index");
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    let empty = || rt.atom(atoms::Atom::Empty);
    let (input, matched, caps) = {
        let mut legacy = rt.regexp_programs.legacy.borrow_mut();
        let r = legacy.realm(ctor);
        (r.input, r.matched, r.caps.clone())
    };
    // From here GC points: the strings are held by the root source and by these locals.
    if which == 0 {
        return match input {
            LegacyValue::Initial => Some(empty()),
            LegacyValue::Empty => None,
            LegacyValue::Str(s) => Some(s),
        };
    }
    let s = match matched {
        LegacyValue::Initial => return Some(empty()),
        LegacyValue::Empty => return None,
        LegacyValue::Str(s) => s,
    };
    let len = string::str_len(s);
    let (start, end) = caps.first().copied().flatten().unwrap_or((0, 0));
    let span = match which {
        1 => Some((start, end)),
        2 => {
            if caps.len() > 1 {
                caps[caps.len() - 1]
            } else {
                None
            }
        }
        3 => Some((0, start)),
        4 => Some((end, len)),
        n => caps.get((n - 4) as usize).copied().flatten(),
    };
    let out = match span {
        Some((from, to)) => cut(rt, s, from, to),
        None => empty(),
    };
    core::hint::black_box(&s);
    Some(out)
}

/// SetLegacyRegExpStaticProperty(%RegExp%, ..., `[[RegExpInput]]`, s) after the caller's
/// checks and ToString: `[[RegExpInput]]` of the current realm's `%RegExp%` = the string `s`.
/// Not a GC point.
pub(crate) fn set_legacy_input(rt: &Runtime, s: u64) {
    debug_assert!(kinds::is_string(s));
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    rt.regexp_programs.legacy.borrow_mut().realm(ctor).input = LegacyValue::Str(s);
}

/// The code units `from..to` of the string `s` as a new string (a copy). GC point.
fn cut(rt: &Runtime, s: u64, from: usize, to: usize) -> u64 {
    if from == 0 && to == string::str_len(s) {
        return s;
    }
    // Copied out first: the view of a flat cell must not live across the allocation.
    let units: Vec<u16> = string::with_text(s, |t| (from..to).map(|i| t.at(i)).collect());
    string::new_string_utf16(rt, &units)
}

impl Glue {
    /// Retains entries whose cached heap cells are live after marking and clears dead ones
    /// (RX-GLUE-EPOCH). Cells in `ep9_heap` never move, so live atoms, shapes, flag texts,
    /// functions, prototypes, realms and pattern strings keep their identity across minor and
    /// major collections without keeping anything alive. Not a GC point.
    fn sweep_live(&mut self, mut is_live: impl FnMut(u64) -> bool) {
        for k in &mut self.keys {
            if *k != 0 && !is_live(*k) {
                *k = 0;
            }
        }
        for t in self.flag_texts.iter_mut() {
            if *t != 0 && !is_live(*t) {
                *t = 0;
            }
        }
        if self.object.1 != 0 && !(is_live(self.object.0) && is_live(self.object.1)) {
            self.object = (0, 0);
        }
        if self.match_shapes.0 != 0 {
            if !is_live(self.match_shapes.0) {
                self.match_shapes = (0, [0; 2]);
            } else {
                for s in &mut self.match_shapes.1 {
                    if *s != 0 && !is_live(*s) {
                        *s = 0;
                    }
                }
                if self.match_shapes.1 == [0; 2] {
                    self.match_shapes.0 = 0;
                }
            }
        }
        if let Some((realm, _, func)) = self.exec
            && !(is_live(realm) && is_live(func))
        {
            self.exec = None;
        }
        if let Some((proto, ref word)) = self.flags_fuse
            && (!is_live(proto) || !word.intact())
        {
            self.flags_fuse = None;
        }
        for p in self.programs.iter_mut() {
            if p.source != 0 && !is_live(p.source) {
                *p = FastProgram::default();
            }
        }
    }

    #[cfg(test)]
    fn all_live_impl(&self, mut is_live: impl FnMut(u64) -> bool) -> bool {
        let keys_ok = self.keys.iter().all(|&k| k == 0 || is_live(k));
        let flags_ok = self.flag_texts.iter().all(|&t| t == 0 || is_live(t));
        let obj_ok = self.object.1 == 0 || (is_live(self.object.0) && is_live(self.object.1));
        let shapes_ok = self.match_shapes.0 == 0
            || (is_live(self.match_shapes.0)
                && self.match_shapes.1.iter().all(|&s| s == 0 || is_live(s)));
        let exec_ok = self
            .exec
            .is_none_or(|(realm, _, func)| is_live(realm) && is_live(func));
        let fuse_ok = self
            .flags_fuse
            .as_ref()
            .is_none_or(|(proto, word)| is_live(*proto) && word.intact());
        let progs_ok = self
            .programs
            .iter()
            .all(|p| p.source == 0 || is_live(p.source));
        keys_ok && flags_ok && obj_ok && shapes_ok && exec_ok && fuse_ok && progs_ok
    }
}

impl ProgramTable {
    /// True if `index` is a valid live program table entry owned by `re`. Not a GC point.
    fn owns(&self, re: u64, index: i32) -> bool {
        let Ok(i) = usize::try_from(index) else {
            return false;
        };
        let t = self.inner.borrow();
        t.entries
            .get(i)
            .is_some_and(|e| e.owner == re && e.compiled.is_some())
    }
}

#[cfg(test)]
impl ProgramTable {
    /// True if every cached cell in the glue is currently live in `rt.heap` (tests).
    pub(crate) fn glue_all_live(&self, rt: &Runtime) -> bool {
        self.glue()
            .all_live(|b| !kinds::is_cell_bits(b) || rt.heap.is_cell(b as usize))
    }

    /// Number of non-empty program index entries currently cached in the glue (tests).
    pub(crate) fn glue_program_count(&self) -> usize {
        self.glue()
            .programs
            .iter()
            .filter(|p| p.source != 0 && p.compiled.is_some())
            .count()
    }
}

// ---- the last match (H20 part 2: `Cx::regexp_fast` ... `Cx::regexp_exec_batch`) -----------------
//
//   fast_receiver   may a builtin skip the property steps? (no JS, nothing observable)
//   exec_last       the matcher; on a hit the spans go to `Programs::last` and the legacy step
//                   runs; the caller gets a small Copy value
//   last_span, last_array   read `Programs::last`
//   exec_batch      up to BATCH matches, for the global loops

/// The most matches of one [`exec_batch`].
const BATCH: usize = 64;

/// The match of the last [`exec_last`].
#[derive(Default)]
struct Last {
    spans: Spans,
    names: Names,
    /// The pattern has the `d` flag.
    indices: bool,
}

/// `Cx::regexp_fast` (the rules are there): the flag bits and `lastIndex` of `rx`, if no step
/// of the use `u` that reads a property can run JS or give another value. GC point (the first
/// use of a key in a GC epoch); no JS.
pub(crate) fn fast_receiver(
    rt: &Runtime,
    rx: u64,
    ids: &RegExpIds,
    u: RegExpUse,
) -> Option<(u8, u32)> {
    if !crate::call::human_fast_paths(rt) || !is_regexp(rx) || object::slot_count(rx) != slot::COUNT
    {
        return None;
    }
    let s = shape::shape_of(rx);
    if shape::is_dictionary(s) || shape::count(s) != 1 || !is_last_index(rt, shape::key_at(s, 0)) {
        return None;
    }
    let d = shape::details_at(s, 0);
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    if d.attrs() != attr::WRITABLE || !kinds::is_object(proto) || shape::proto(s) != proto {
        return None;
    }
    let li = props::field_get(rx, s, usize::from(d.field()));
    if !val(li).is_int32() {
        return None;
    }
    let li = u32::try_from(int32_of(li)).ok()?;
    let flags = int32_of(object::slot_get(rx, slot::RECORD)) as u8;
    if u == RegExpUse::Exec {
        return Some((flags, li));
    }
    if !exec_is_builtin(rt, rx, ids.exec) {
        return None;
    }
    use crate::symbol::WellKnownSymbol as W;
    let (w, id) = match u {
        RegExpUse::Exec | RegExpUse::Test => return Some((flags, li)),
        RegExpUse::Match => (W::Match, ids.match_),
        RegExpUse::MatchAll => (W::MatchAll, ids.match_all),
        RegExpUse::Replace => (W::Replace, ids.replace),
        RegExpUse::Search => (W::Search, ids.search),
        RegExpUse::Split => (W::Split, ids.split),
    };
    let method = proto_value(rt, rx, crate::symbol::well_known(rt, w))?;
    if builtins::existing_function(rt, id) != Some(method) || !has_initial_flags(rt, rx, &ids.flags)
    {
        return None;
    }
    if matches!(u, RegExpUse::Split | RegExpUse::MatchAll) && !species_is_regexp(rt, rx, ids) {
        return None;
    }
    Some((flags, li))
}

/// Whether SpeciesConstructor(rx, %RegExp%) (§7.3.22) is %RegExp% with no JS run, for a RegExp
/// `rx` that [`fast_receiver`] checked: `constructor` of its prototype is %RegExp%, whose own
/// @@species is an accessor with the builtin getter. GC point (the key).
fn species_is_regexp(rt: &Runtime, rx: u64, ids: &RegExpIds) -> bool {
    let key = atoms::intern_str(rt, "constructor");
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    if !kinds::is_object(ctor) || proto_value(rt, rx, key) != Some(ctor) {
        return false;
    }
    let species = crate::symbol::well_known(rt, crate::symbol::WellKnownSymbol::Species);
    props::own_get_with(rt, ctor, species, crate::key::Probe::Bits).is_some_and(|(v, a)| {
        a & attr::ACCESSOR != 0
            && builtins::existing_function(rt, ids.species) == Some(accessor::getter(v))
    })
}

/// [`exec`], then on a hit the legacy step ([`note_match`]) and the spans to
/// [`Programs::last`]. A miss and an error change neither. GC point.
pub(crate) fn exec_last(cx: &mut Cx, re: u64, s: u64, index: usize) -> Res<Option<LastMatch>> {
    let Some((spans, names)) = exec(cx, re, s, index)? else {
        return Ok(None);
    };
    let rt = cx.rt();
    note_match(rt, re, s, &spans);
    let (start, end) = spans[0].expect("the span of the whole match");
    let m = LastMatch {
        start: start as u32,
        end: end as u32,
        groups: spans.len() as u32 - 1,
        named: !names.is_empty(),
    };
    let flags = Flags::from_bits(int32_of(object::slot_get(re, slot::RECORD)) as u8);
    rt.regexp_programs.inner.borrow_mut().last = Last {
        spans,
        names,
        indices: flags.contains(Flags::HAS_INDICES),
    };
    Ok(Some(m))
}

/// Span `i` of the last match of [`exec_last`]. Not a GC point.
pub(crate) fn last_span(rt: &Runtime, i: usize) -> Option<Span> {
    let t = rt.regexp_programs.inner.borrow();
    t.last.spans.get(i).copied().flatten()
}

/// The result array (§22.2.7.2 steps 20-34) of the last match of [`exec_last`] in its subject
/// `s`. `None`, with nothing made, for a pattern with the `d` flag, with the human fast paths
/// off, or if no fast shape fits. No JS. GC point: `s` lives in this frame.
pub(crate) fn last_array(rt: &Runtime, s: u64) -> Option<u64> {
    let (spans, names) = {
        let t = rt.regexp_programs.inner.borrow();
        if t.last.indices {
            return None;
        }
        (t.last.spans.clone(), Rc::clone(&t.last.names))
    };
    let a = match_array(rt, s, &spans, None)?;
    if !names.is_empty() {
        // The `groups` field of the new array: the array lives in this frame.
        let g = groups_object(rt, a, &spans, &names);
        let key = key(rt, Key::Groups);
        object::own_define(rt, a, key, g, attr::DEFAULT);
    }
    Some(a)
}

/// The `groups` object of a match (§22.2.7.2 steps 29 and 32.f) with the spans `caps` and the
/// group names `names`; `a` is the result array, which holds each captured string: a null
/// prototype, one {w, e, c} property per name in the order of the groups. With a name twice,
/// the value of the group that took part. GC point: `a` lives in this frame.
fn groups_object(rt: &Runtime, a: u64, caps: &[Option<Span>], names: &Names) -> u64 {
    let g = object::new_object(rt, crate::frame::NULL);
    for (i, name) in names.iter().enumerate() {
        let Some(name) = name else { continue };
        // A group of the same name that took part, before this one, keeps its value.
        let matched = |j: usize| caps.get(j + 1).copied().flatten().is_some();
        if (0..i).any(|j| names[j].as_deref() == Some(&**name) && matched(j)) {
            continue;
        }
        let key = atoms::intern_utf16(rt, name);
        // Read again after the GC point: the elements cell of `a` holds the string.
        let e = object::rd(object::cell(a), object::obj::ELEMENTS);
        object::own_define(rt, g, key, object::list_get(e, i + 1), attr::DEFAULT);
    }
    core::hint::black_box(&a);
    g
}

/// The matches of the RegExp object `re` in `s` from code unit `index` on, at most [`BATCH`],
/// as RegExpExec in a global loop gives them (@@match and @@replace): after an empty match the
/// next start is one unit later, with `u` or `v` one code point (AdvanceStringIndex, §22.2.7.3);
/// a sticky pattern stops at the first miss. `out` is cleared first; an error leaves the
/// matches found before it there. The legacy step runs for each match. GC point.
pub(crate) fn exec_batch(
    cx: &mut Cx,
    re: u64,
    s: u64,
    index: usize,
    out: &mut MatchBatch,
) -> Res<BatchEnd> {
    out.clear();
    let mut index = index;
    for _ in 0..BATCH {
        let Some((spans, names)) = exec(cx, re, s, index)? else {
            return Ok(BatchEnd::Done);
        };
        note_match(cx.rt(), re, s, &spans);
        out.push(&spans, !names.is_empty());
        let (start, end) = spans[0].expect("the span of the whole match");
        index = end;
        if start == end {
            let flags = Flags::from_bits(int32_of(object::slot_get(re, slot::RECORD)) as u8);
            index += step_past_empty(s, end, flags);
        }
    }
    Ok(BatchEnd::More(index))
}

/// The code units that AdvanceStringIndex (§22.2.7.3) steps over at `at` in `s`: 2 for a
/// surrogate pair with `u` or `v`, else 1. Not a GC point.
fn step_past_empty(s: u64, at: usize, flags: Flags) -> usize {
    if !(flags.contains(Flags::UNICODE) || flags.contains(Flags::UNICODE_SETS)) {
        return 1;
    }
    let pair = string::with_text(s, |t| {
        at + 1 < t.len()
            && (0xD800..0xDC00).contains(&t.at(at))
            && (0xDC00..0xE000).contains(&t.at(at + 1))
    });
    1 + usize::from(pair)
}

#[cfg(test)]
mod group_name_tests {
    use super::{Flags, group_names};

    /// The names of `pattern` as strings ("-" for an unnamed group).
    fn names(pattern: &str, flags: &str) -> Vec<String> {
        let p: Vec<u16> = pattern.encode_utf16().collect();
        let f: Vec<u16> = flags.encode_utf16().collect();
        let n = group_names(&p, Flags::parse(&f).unwrap());
        n.iter()
            .map(|x| x.as_deref().map_or("-".into(), String::from_utf16_lossy))
            .collect()
    }

    #[test]
    fn groups_are_counted_by_left_parenthesis() {
        let p = r"(a)(?<x>b)(?:c)(?=d)(?<=e)(?<!f)(?<y>g)(?i:h)";
        assert_eq!(names(p, ""), ["-", "x", "y"]);
        // No named group: no names at all (the record has no `groups` object).
        assert!(names(r"(a)(b)", "").is_empty());
    }

    #[test]
    fn escapes_and_classes_hide_parentheses() {
        assert_eq!(names(r"\((?<w>a)[(](?<z>b)", ""), ["w", "z"]);
        assert_eq!(names(r"[\]((](?<q>x)", ""), ["q"]);
        // With v a class nests: the "(" inside the inner class is no group.
        assert_eq!(names(r"[[(]--[a]](?<v>x)", "v"), ["v"]);
    }

    #[test]
    fn name_escapes_are_decoded() {
        assert_eq!(names(r"(?<ab>.)(?<\u{63}>.)", ""), ["ab", "c"]);
        assert_eq!(names("(?<\u{1d49c}>.)", "u"), ["\u{1d49c}"]);
        assert_eq!(names(r"(?<𝒜>.)", ""), ["\u{1d49c}"]);
    }
}
