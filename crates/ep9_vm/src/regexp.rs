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
//! Runtime.regexp_programs (ProgramTable, Rust memory)        slots cell (heap)       RegExp objects
//!   entry i: owner (weak word) ─────────────────────────────> SOURCE, FLAGS,   <───── SLOT_OBJECT,
//!            program (Program: engine code, no Value) <───── MATCHER: int32 i  <───── class RegExp,
//!            names (the group names, UTF-16, no Value)                                own lastIndex
//!   GC: the weak source frees entry i when its owner died; i goes to the free list
//!   cache:   at most 1024 programs by (source units, flag bits); a clock picks the one that goes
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
//! - Objects of one (pattern string, flags, realm) share one slots cell ([`shared_slots`], through
//!   the weak glue table): the slots are the same for all of them, and what differs, `lastIndex`
//!   and the prototype, is in the object. So the slots cell owns the program entry, not the
//!   object, and a literal in a loop allocates one cell, the object. A write that is for one
//!   object only (RegExp.prototype.compile, the legacy bit of a subclass) puts a new slots cell on
//!   the object first ([`set_own_slots`]); the one write in place is `MATCHER` from undefined to
//!   the program, which is right for every sharer.
//! - A literal compiles at its first exec (the parser already rejected bad literals; a
//!   pattern that the parser takes and regress does not throws its SyntaxError there).
//!   `regexp_create` (the RegExp constructor, M4-P3) compiles at once.
//! - The group names of a program (M4-P3 REGEXP1) come from [`group_names`], a scan of the
//!   pattern after it compiled: the `[[GroupName]]` of each capture, for the `groups` object
//!   of a match result (§22.2.7.2 steps 29-31). They are Rust memory beside the program.
//! - The backend reads both string forms in place (fork patch 0005, M5-P3 RX0b): a Latin-1
//!   subject is no longer copied to UTF-16 (the M4-P3 copy of the last subject is gone). The
//!   flat text is borrowed from its heap cell only inside [`with_engine`], which is not a GC
//!   point.
//! - One [`Scratch`] per isolate (fork patch 0006): the engine's stacks and capture ranges,
//!   reused by every exec. Rust memory with no Value and no position of a finished exec
//!   (plan rule 8); the engine drops it when an exec left it large.
//! - The program cache (M5-P2, M4-P3-OPEN (4)): a literal makes a new object per evaluation
//!   and each compiles at its first exec; the cache makes a seen (source, flags) pair cost a
//!   lookup, not a compile. Its key is the pattern's code units (a Rust copy, never a string
//!   cell), so it holds no Value (plan rule 8). It holds [`CACHE_ENTRIES`] programs at most
//!   (BP R8): memory stays bounded however many patterns a script makes; a pattern longer
//!   than [`CACHE_MAX_UNITS`] is never cached. A SyntaxError is never cached.
//! - Annex B legacy features (the "legacy RegExp features" proposal; M5-P2): RegExpBuiltinExec
//!   records the last match of a RegExp of the current realm ([`note_match`]); the `%RegExp%`
//!   accessors read it ([`legacy_value`]). The state is Rust memory per realm, behind the
//!   table's root source (the strings) and weak source (the realm key).

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicU32, Ordering};
use std::rc::Rc;

use ep9_heap::Heap;
use ep9_regexp::{Backend, ExecResult, Flags, Input, Span, span_at};
use ep9_value::Throw;

use crate::abi::{BatchEnd, LastMatch, MatchBatch, ObjectClass, RegExpIds, RegExpUse};
use crate::accessor;
use crate::atoms;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::conv::{Res, describe};
use crate::error::{FrameRef, throw_error};
use crate::frame::{TRUE, UNDEFINED, int32_bits, int32_of};
use crate::fuse::Descriptor;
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

/// Lets the engine make machine code (RX2) in an isolate with a tier table, that is, with T1 on.
/// `exec::install` calls it before any JS runs. Else, and in a build with no RX2, the bytecode
/// runs all.
pub(crate) fn arm_native(rt: &Runtime, exec: &crate::ExecOptions) {
    #[cfg(all(feature = "rx1", feature = "rx2", not(feature = "rx0")))]
    if exec.tier_table().is_some() {
        let forced = exec.tier_start() == crate::tier::TierStart::FirstEntry;
        rt.regexp_programs.scratch.borrow_mut().arm(forced);
    }
    #[cfg(not(all(feature = "rx1", feature = "rx2", not(feature = "rx0"))))]
    let _ = (rt, exec);
}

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
    /// The bits of the slots cell that names this entry, held weakly (the weak source clears
    /// it); 0 = free.
    owner: u64,
    compiled: Option<Rc<Compiled>>,
    facts: Facts,
    /// For a pattern with names: the shape of the last `groups` object, if [`ready`] can make the
    /// next one of it ([`note_groups`]); else 0. Held weakly.
    groups: u64,
}

/// What an exec in one step ([`ready`]) reads of the slots cell of an entry. A slots cell that owns
/// an entry never changes (`compile()` and the switch of the legacy bit put a new cell on the
/// object), so this holds while the owner lives.
#[derive(Clone, Copy, Default)]
struct Facts {
    /// `[[Realm]]` if a match writes its static values (`[[LegacyFeaturesEnabled]]`), else 0. The
    /// owner holds the cell.
    ctor: u64,
    /// The flag bits, and [`Facts::NAMES`].
    bits: u32,
}

impl Facts {
    /// A group of the pattern has a name.
    const NAMES: u32 = 1 << 8;

    /// The facts of the slots cell `owner`, all of whose slots but `MATCHER` are filled.
    fn of(owner: u64, compiled: &Compiled) -> Facts {
        let record = int32_of(slots_get(owner, slot::RECORD));
        let legacy = record & slot::LEGACY != 0;
        let names = !compiled.names.is_empty();
        Facts {
            ctor: if legacy {
                slots_get(owner, slot::REALM)
            } else {
                0
            },
            bits: u32::from(record as u8) | if names { Facts::NAMES } else { 0 },
        }
    }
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
    /// The words that the engine writes the spans of an exec to ([`Backend::exec_regs`]): Rust
    /// memory, no Value. After a hit it holds that match until the next exec; [`keep_match`]
    /// takes it with a swap, so no span is copied.
    regs: Vec<i32>,
    /// The buffers of an operation that finds all matches in one step ([`ready`]); Rust memory, no
    /// Value, and nothing in them stays.
    all: ready::Buffers,
    /// The call instruction asked [`ready`] just now, and it declined: the builtin that runs next
    /// does not ask again.
    declined: bool,
    /// Where the match of the last [`exec_last`] is (Rust memory, no Value but the realm key).
    last: Last,
    /// Results kept for the next time ([`results`]).
    results: results::Results,
    /// Mirror of [`ProgramTable::flag_getters`] so [`has_checked_flags`] compares by reference
    /// inside its existing `inner` borrow without copying 40 bytes on every `.flags` read.
    flag_getters: Option<[BuiltinId; 9]>,
}

impl Programs {
    /// Frees the entries whose owner is dead. Returns how many it freed.
    fn sweep(&mut self, mut is_live: impl FnMut(u64) -> bool) -> usize {
        let mut freed = 0;
        for (i, e) in self.entries.iter_mut().enumerate() {
            if e.owner != 0 && !is_live(e.owner) {
                e.owner = 0;
                e.compiled = None;
                e.facts = Facts::default();
                e.groups = 0;
                self.free.push(i as u32);
                freed += 1;
            }
            if e.groups != 0 && !is_live(e.groups) {
                e.groups = 0;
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
    /// A hit since the clock hand passed.
    used: bool,
    /// The next entry of the same bucket, or [`NO_ENTRY`].
    next: u16,
    source: Box<[u16]>,
    compiled: Rc<Compiled>,
}

/// The per-isolate program cache (M5-P2 REGEXP2; M4-P3-OPEN (4)): the last
/// [`CACHE_ENTRIES`] programs by (source units, flags), so a RegExp literal in a loop (a new
/// object per evaluation, §13.2.7.3) and `new RegExp(p, f)` with a seen pattern compile once.
/// Rust memory with no Value in it (plan rule 8): the key is the pattern text, never a string
/// cell. The entries stay in place, in a hash table with chains. When the cache is full, a clock
/// picks the one that goes: the first from the hand on with no hit since the hand passed it. A
/// program lives while a cache entry or a table entry holds it.
#[derive(Default)]
struct ProgramCache {
    entries: Vec<CacheEntry>,
    /// The first entry of each bucket ([`bucket`]), or [`NO_ENTRY`]; empty before the first insert.
    heads: Vec<u16>,
    /// The clock hand: an entry.
    hand: usize,
    /// The last [`create`] compiled its program: no cache had it (`results::note_made`).
    new: bool,
    /// Programs compiled so far (tests: the hit and miss counts).
    #[cfg(test)]
    compiles: usize,
    /// Hits of the program index of the glue (tests, RX-GLUE-FAST).
    #[cfg(test)]
    fast_hits: usize,
}

/// No entry, in a chain of [`ProgramCache`].
const NO_ENTRY: u16 = u16::MAX;

/// The bucket of the key hash `hash`, one for each entry of a full cache.
#[inline]
fn bucket(hash: u64) -> usize {
    hash as usize & (CACHE_ENTRIES - 1)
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
    /// The program of (`t`, `flags`) if the cache holds it.
    fn find(&mut self, t: JsStr<'_>, hash: u64, flags: u8) -> Option<Rc<Compiled>> {
        let mut i = *self.heads.get(bucket(hash))?;
        while let Some(e) = self.entries.get_mut(usize::from(i)) {
            if e.hash == hash && e.flags == flags && same_units(t, &e.source) {
                e.used = true;
                return Some(Rc::clone(&e.compiled));
            }
            i = e.next;
        }
        None
    }

    /// Adds the program of (`source`, `flags`), which the cache does not hold.
    fn insert(&mut self, hash: u64, flags: u8, source: &[u16], compiled: &Rc<Compiled>) {
        if source.len() > CACHE_MAX_UNITS {
            return;
        }
        if self.heads.is_empty() {
            self.heads = vec![NO_ENTRY; CACHE_ENTRIES];
        }
        let at = if self.entries.len() < CACHE_ENTRIES {
            self.entries.len()
        } else {
            self.unlink_oldest()
        };
        let e = CacheEntry {
            hash,
            flags,
            used: false,
            next: core::mem::replace(&mut self.heads[bucket(hash)], at as u16),
            source: source.into(),
            compiled: Rc::clone(compiled),
        };
        match self.entries.get_mut(at) {
            Some(old) => *old = e,
            None => self.entries.push(e),
        }
    }

    /// Moves the clock hand to the entry that goes, and takes that entry out of its chain. The
    /// hand clears the marks on its way, so it stops in its second round at the latest.
    fn unlink_oldest(&mut self) -> usize {
        let at = loop {
            let at = self.hand;
            self.hand = (at + 1) % self.entries.len();
            if !core::mem::take(&mut self.entries[at].used) {
                break at;
            }
        };
        let (b, next) = (bucket(self.entries[at].hash), self.entries[at].next);
        let mut i = self.heads[b];
        if usize::from(i) == at {
            self.heads[b] = next;
            return at;
        }
        while let Some(e) = self.entries.get_mut(usize::from(i)) {
            if usize::from(e.next) == at {
                e.next = next;
                break;
            }
            i = e.next;
        }
        at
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
    /// The spans of the last match, 2 words per group ([`span_at`]; group 0 = the whole match).
    caps: Vec<i32>,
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
    #[inline(always)]
    fn realm(&mut self, ctor: u64) -> &mut LegacyRealm {
        let i = match self.realms.first() {
            Some(r) if r.ctor == ctor => 0,
            _ => self.index_of(ctor),
        };
        &mut self.realms[i]
    }

    /// The place of that state in `realms`.
    #[inline(never)]
    fn index_of(&mut self, ctor: u64) -> usize {
        if let Some(i) = self.realms.iter().position(|r| r.ctor == ctor) {
            return i;
        }
        self.realms.push(LegacyRealm {
            ctor,
            input: LegacyValue::Initial,
            matched: LegacyValue::Initial,
            caps: Vec::new(),
        });
        self.realms.len() - 1
    }

    /// The static values of the realm of `ctor` after a match in the string `s` of a RegExp that
    /// writes them: the spans `caps` move there, and the old ones come back as a buffer.
    #[inline(always)]
    fn write(&mut self, ctor: u64, s: u64, caps: &mut Vec<i32>) {
        let r = self.realm(ctor);
        (r.input, r.matched) = (LegacyValue::Str(s), LegacyValue::Str(s));
        core::mem::swap(&mut r.caps, caps);
    }

    /// Writes the strings of a match of `re` (made in the realm of `ctor`) in `s`: the span
    /// buffer to fill. `None` when the `[[LegacyFeaturesEnabled]]` of `re` is false: every
    /// value is then the spec's `empty`.
    #[inline]
    fn update(&mut self, ctor: u64, re: u64, s: u64) -> Option<&mut Vec<i32>> {
        let enabled = int32_of(object::slot_get(re, slot::RECORD)) & slot::LEGACY != 0;
        let r = self.realm(ctor);
        let v = if enabled {
            LegacyValue::Str(s)
        } else {
            LegacyValue::Empty
        };
        r.input = v;
        r.matched = v;
        if !enabled {
            r.caps.clear();
        }
        enabled.then_some(&mut r.caps)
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
    /// The counts of RX2, if this isolate makes machine code.
    #[cfg(all(
        any(test, feature = "fastdiff-hits"),
        feature = "rx1",
        feature = "rx2",
        not(feature = "rx0")
    ))]
    pub(crate) fn native_stats(&self) -> Option<ep9_rx2::Stats> {
        self.scratch.borrow().native_stats()
    }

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

    /// Stores `compiled` for the slots cell `owner`; returns its index. Not a GC point.
    fn insert(&self, owner: u64, compiled: Rc<Compiled>) -> i32 {
        let mut t = self.inner.borrow_mut();
        let e = Entry {
            owner,
            facts: Facts::of(owner, &compiled),
            compiled: Some(compiled),
            groups: 0,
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

    /// The program of entry `index` of `t`. Not a GC point.
    #[inline(always)]
    fn compiled_at(entries: &[Entry], index: i32) -> &Compiled {
        entries[index as usize]
            .compiled
            .as_ref()
            .expect("a live RegExp holds a live program index")
    }

    /// The program of entry `index`, shared. Not a GC point.
    fn shared_at(&self, index: i32) -> Rc<Compiled> {
        let t = self.inner.borrow();
        let c = t.entries[index as usize].compiled.as_ref();
        Rc::clone(c.expect("a live RegExp holds a live program index"))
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

    /// Takes the note that [`ready`] declined for a RegExp object (tests).
    #[cfg(test)]
    pub(crate) fn take_declined(&self) -> bool {
        core::mem::take(&mut self.inner.borrow_mut().declined)
    }

    /// [`Plain::object`] of the entry, if there is one (tests).
    #[cfg(test)]
    pub(crate) fn plain_object(&self) -> Option<u64> {
        self.glue().plain.as_ref().map(|p| p.object)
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
//   plain         what the receiver checks compare with ([`Plain`], the section "the receiver")
//   programs      a direct-mapped index (source string, flag bits) -> the program, with no LRU
//                 scan, and the slots cell that the RegExp objects of the pair share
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
// - Bounded: 6 + 256 words, 2 pairs, 1 triple, 1 [`Plain`] (2.3 KiB) and, from the first
//   RegExp on, 1,024 program entries of 32 bytes. A program entry holds an `Rc` of a program
//   the LRU holds too, or held until the entry's epoch: at most 1,024 programs (each of a
//   pattern of at most CACHE_MAX_UNITS code units) stay alive through the index alone, until
//   the pattern string dies.
// - Each fast path that reads a cache reads the human fast-path switch first
//   (`call::human_fast_paths`): with it off the code runs the steps of b4224644.

/// The groups (group 0 counted) that a [`Spans`] value keeps in place.
const INLINE_SPANS: usize = 4;

/// The longest span buffer (words) that the table keeps for the next exec: 64 KiB.
const KEPT_REGS: usize = 1 << 14;

/// The capture spans of one match, copied out of the table ([`exec`]): 2 words per group, the
/// start and the end in code units, or -1 twice for a group that took no part. Up to
/// [`INLINE_SPANS`] groups are in place, with no allocation, else in a box. One form per
/// length, so the derived equality compares spans. Rust memory, no Value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spans {
    Inline(u8, [i32; 2 * INLINE_SPANS]),
    Heap(Box<[i32]>),
}

impl Spans {
    /// The spans in the words `regs` ([`Backend::exec_regs`]), copied.
    pub(crate) fn of(regs: &[i32]) -> Spans {
        let mut out = if regs.len() <= 2 * INLINE_SPANS {
            let mut a = [-1; 2 * INLINE_SPANS];
            a[..regs.len()].copy_from_slice(regs);
            Spans::Inline(regs.len() as u8, a)
        } else {
            Spans::Heap(regs.into())
        };
        let words = match &mut out {
            Spans::Inline(n, a) => &mut a[..usize::from(*n)],
            Spans::Heap(b) => &mut b[..],
        };
        for pair in words.as_chunks_mut::<2>().0 {
            if pair[0] < 0 || pair[1] < 0 {
                *pair = [-1; 2];
            }
        }
        out
    }

    /// The words, 2 per group.
    #[inline]
    pub(crate) fn words(&self) -> &[i32] {
        match self {
            Spans::Inline(n, a) => &a[..usize::from(*n)],
            Spans::Heap(b) => b,
        }
    }

    /// The span of group `i`: `None` if it took no part or there is no such group.
    #[inline]
    pub(crate) fn get(&self, i: usize) -> Option<Span> {
        span_at(self.words(), i)
    }

    /// The number of groups (group 0 counted).
    pub(crate) fn len(&self) -> usize {
        self.words().len() / 2
    }
}

impl Default for Spans {
    fn default() -> Spans {
        Spans::Inline(0, [-1; 2 * INLINE_SPANS])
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
/// in front of the [`CACHE_ENTRIES`] LRU, so hot literal patterns hit with no scan. As many as
/// the LRU has (32 KiB, made at the first RegExp).
const FAST_PROGRAMS: usize = 1024;

/// One program index entry: the pattern string (bits; 0 = empty), the flag bits, the program
/// (`None` before its first exec), and the slots cell that the objects of the pair share (0 =
/// none).
#[derive(Clone, Default)]
struct FastProgram {
    source: u64,
    flags: u8,
    compiled: Option<Rc<Compiled>>,
    slots: u64,
}

impl FastProgram {
    /// This entry for the pair (`source`, `flags`): emptied first if it holds another pair.
    fn of(&mut self, source: u64, flags: Flags) -> &mut FastProgram {
        if self.source != source || self.flags != flags.bits() {
            *self = FastProgram {
                source,
                flags: flags.bits(),
                ..FastProgram::default()
            };
        }
        self
    }
}

/// The glue caches of one GC epoch (the section doc). 0 means "none" in each word: no cell has
/// the bits 0.
struct Glue {
    keys: [u64; KEY_TEXTS.len()],
    flag_texts: Box<[u64; 256]>,
    object: (u64, u64),
    match_shapes: (u64, [u64; 4]),
    exec: Option<(u64, BuiltinId, u64)>,
    plain: Option<Plain>,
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
            match_shapes: (0, [0; 4]),
            exec: None,
            plain: None,
            programs: Box::default(),
        }
    }

    /// The program index entry of (`source`, `flags`), if the index holds the pair.
    #[inline]
    fn program(&self, i: usize, source: u64, flags: Flags) -> Option<&FastProgram> {
        let e = self.programs.get(i)?;
        (e.source == source && e.flags == flags.bits()).then_some(e)
    }

    /// Place `i` of the program index, for the pair (`source`, `flags`).
    fn program_mut(&mut self, i: usize, source: u64, flags: Flags) -> &mut FastProgram {
        if self.programs.is_empty() {
            self.programs = vec![FastProgram::default(); FAST_PROGRAMS].into_boxed_slice();
        }
        self.programs[i].of(source, flags)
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
            && self.match_shapes == (0, [0; 4])
            && self.exec.is_none()
            && self.plain.is_none()
            && self
                .programs
                .iter()
                .all(|p| p.source == 0 && p.compiled.is_none() && p.slots == 0)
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
#[inline]
fn fast_slot(hash: u64, flags: u8) -> usize {
    let h = hash ^ u64::from(flags).wrapping_mul(0x9E37_79B9);
    (h as usize) & (FAST_PROGRAMS - 1)
}

/// Internal slot `i` of a slots cell `c` ([`slot`]).
#[inline]
fn slots_get(c: u64, i: usize) -> u64 {
    object::rd(object::cell(c), object::elems::DATA + 8 * i)
}

/// The slots cell of the RegExp object `re`: the owner of its program entry.
#[inline]
fn slots_cell(re: u64) -> u64 {
    object::rd(object::cell(re), object::slot_obj::SLOTS)
}

/// A new slots cell with `slots` (in [`slot`] order). GC point: the values live in this frame.
fn new_slots_cell(rt: &Runtime, slots: [u64; slot::COUNT]) -> u64 {
    let c = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * slot::COUNT);
    // Filled while it is the newest cell (E2), as `new_slot_object`.
    object::init(c, object::elems::CAPACITY, int32_bits(slot::COUNT as i32));
    for (i, &v) in slots.iter().enumerate() {
        object::init(c, object::elems::DATA + 8 * i, v);
    }
    c.to_value().to_bits()
}

/// Puts a new slots cell with `slots` on the RegExp object `re`, which shares it with no other
/// object; `compiled` is its program, if it has one (`MATCHER` of `slots` is not read). GC point:
/// `re` and the values live in this frame.
fn set_own_slots(
    rt: &Runtime,
    re: u64,
    mut slots: [u64; slot::COUNT],
    compiled: Option<Rc<Compiled>>,
) {
    slots[slot::MATCHER] = UNDEFINED;
    let c = new_slots_cell(rt, slots);
    object::wr(&rt.heap, object::cell(re), object::slot_obj::SLOTS, c);
    if let Some(p) = compiled {
        let i = rt.regexp_programs.insert(c, p);
        object::slot_set(rt, re, slot::MATCHER, int32_bits(i));
    }
}

/// The slots cell for a new RegExp object with the pattern string `source` and `flags` in the
/// current realm: the one that an object of the same three has (the program index, held weakly:
/// after marking, a dead one leaves it), else a new one, put in the index. Its `MATCHER` can be
/// undefined. GC point: `source` lives in this frame.
#[inline]
fn shared_slots(rt: &Runtime, source: u64, flags: Flags) -> u64 {
    let realm = builtins::intrinsic(rt, IntrinsicId::RegExp);
    // The bound of the program cache: a longer pattern has no hash there.
    let i = (string::str_len(source) <= CACHE_MAX_UNITS)
        .then(|| fast_slot(cache_hash(source), flags.bits()));
    if let Some(i) = i
        && let Some(e) = rt.regexp_programs.glue().program(i, source, flags)
        && e.slots != 0
        && slots_get(e.slots, slot::REALM) == realm
    {
        #[cfg(test)]
        {
            let made = slots_get(e.slots, slot::MATCHER) != UNDEFINED;
            rt.regexp_programs.cache.borrow_mut().fast_hits += usize::from(made);
        }
        return e.slots;
    }
    let text = flags_text(rt, flags);
    let record = int32_bits(i32::from(flags.bits()) | slot::LEGACY);
    let c = new_slots_cell(rt, [source, text, record, UNDEFINED, realm]);
    if let Some(i) = i {
        rt.regexp_programs
            .glue_mut()
            .program_mut(i, source, flags)
            .slots = c;
    }
    c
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

/// A new RegExp object of shape `s` ([`object_shape`]) with the slots cell `slots` and with
/// `lastIndex` +0 in its in-object field: what `new_slot_object` and the `lastIndex` define make,
/// with no key, no transition lookup and no out-of-line field cell. GC point: `s` and `slots`
/// live in this frame.
#[inline]
fn alloc_regexp(rt: &Runtime, s: u64, slots: u64) -> u64 {
    let o = object::alloc_from_shape(rt, kinds::SLOT_OBJECT, s);
    let class = int32_bits(i32::from(ObjectClass::RegExp.id()));
    object::init(o, object::slot_obj::CLASS, class);
    object::init(o, object::slot_obj::SLOTS, slots);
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

// ---- the receiver -------------------------------------------------------------------------------
//
// Each RegExp builtin asks the same of its receiver: is it a RegExp with nothing of its own but
// `lastIndex`, and does the prototype give the builtin exec, method and flag getters? [`Plain`]
// holds the answers that stay, so the check is a few loads and compares:
//
//   what can change                               how the check sees it
//   the receiver: own properties, prototype,      its shape is not `Plain::object`
//     frozen, a read-only lastIndex
//   the realm                                     `Plain::realm`
//   the prototype or %Object.prototype%: a        the fuse word is popped (fuse.rs, kind 1), for good
//     property added, deleted or reconfigured
//   the value of `exec`, of a symbol method, of   read at each call, from the known field: a value
//     `constructor`                                store pops no fuse
//
// The first check of a receiver runs the full steps, and on success writes the entry
// ([`remember`]). With no entry that fits, the full steps run each time.

/// A property of %RegExp.prototype% whose value the checks read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Exec,
    Match,
    MatchAll,
    Replace,
    Search,
    Split,
    Constructor,
}

/// The number of [`Method`]s.
const METHODS: usize = 7;

/// Where a data property of %RegExp.prototype% is, while that object keeps its shape: the byte in
/// the object, or, plus [`Place::OUT_OF_LINE`], the byte in its SLOTS cell.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Place(u32);

impl Place {
    /// It has no such data property.
    const NONE: Place = Place(0);
    const OUT_OF_LINE: u32 = 1 << 31;

    /// The place of field `f` of an object with the fast shape `s` (as `props::field_get`).
    fn of(s: u64, f: usize) -> Place {
        let (cap, kind) = shape::field_layout(s);
        let (at, bit) = if f < cap {
            (object::obj::FIXED + 8 * (object::fixed_count(kind) + f), 0)
        } else {
            (shape::slf::DATA + 8 * (f - cap), Place::OUT_OF_LINE)
        };
        match u32::try_from(at) {
            Ok(at) if at < Place::OUT_OF_LINE => Place(at | bit),
            _ => Place::NONE,
        }
    }

    /// The value there in `o` (not [`Place::NONE`]).
    #[inline(always)]
    fn read(self, o: u64) -> u64 {
        let c = object::cell(o);
        if self.0 & Place::OUT_OF_LINE == 0 {
            return object::rd(c, self.0 as usize);
        }
        let at = (self.0 & !Place::OUT_OF_LINE) as usize;
        object::rd(object::cell(object::rd(c, object::obj::SLOTS)), at)
    }
}

impl Method {
    const ALL: [Method; METHODS] = [
        Method::Exec,
        Method::Match,
        Method::MatchAll,
        Method::Replace,
        Method::Search,
        Method::Split,
        Method::Constructor,
    ];

    /// The method of the well-known symbol `w`, if it is one.
    fn of(w: crate::symbol::WellKnownSymbol) -> Option<Method> {
        use crate::symbol::WellKnownSymbol as W;
        Some(match w {
            W::Match => Method::Match,
            W::MatchAll => Method::MatchAll,
            W::Replace => Method::Replace,
            W::Search => Method::Search,
            W::Split => Method::Split,
            _ => return None,
        })
    }

    /// The property key. GC point (the first use of an atom).
    fn key(self, rt: &Runtime) -> u64 {
        use crate::symbol::{WellKnownSymbol as W, well_known};
        match self {
            Method::Exec => key(rt, Key::Exec),
            Method::Match => well_known(rt, W::Match),
            Method::MatchAll => well_known(rt, W::MatchAll),
            Method::Replace => well_known(rt, W::Replace),
            Method::Search => well_known(rt, W::Search),
            Method::Split => well_known(rt, W::Split),
            Method::Constructor => atoms::intern_str(rt, "constructor"),
        }
    }
}

/// What the receiver checks compare with, for one realm (the section doc). The cells are held
/// weakly, as all of [`Glue`].
struct Plain {
    /// The realm (`Root::Realm`), its %RegExp.prototype%, and the shape of that object.
    realm: u64,
    proto: u64,
    proto_shape: u64,
    /// The shape of a RegExp object whose one own property is a writable `lastIndex` in field 0 and
    /// whose prototype is `proto` (0 = none seen). Not a UNIQUE shape: that is of one object (a
    /// RegExp that is a prototype), and would only push out the one that the others share.
    object: u64,
    /// The word of the fuse of the chain of `proto` ([`prototype_fuse`]); `None` if it cannot be
    /// armed (it popped before): then no check uses this entry.
    word: Option<Rc<crate::fuse::FuseWord>>,
    /// Where each [`Method`] of `proto` is.
    at: [Place; METHODS],
    /// The builtin function of each [`Method`] that a check asked for, by its id.
    functions: [Option<(BuiltinId, u64)>; METHODS],
    /// The 9 flag getters of `proto` are the builtins ([`has_initial_flags`]), checked since the
    /// fuse is armed. (An armed fuse alone does not say it: [`remember`] arms it for any check.)
    flags: bool,
    /// %RegExp% of the realm, for [`ready`] (0: that intrinsic is not an object).
    ctor: u64,
    /// The shape of a result array in the realm, for [`ready`] (`[plain, /d, indices, pair]`; 0 = not made yet).
    match_shapes: [u64; 4],
    /// What [`ready::learn`] found out for [`ready`].
    asked: Asked,
}

/// The answers of a [`Plain`] entry for one list of builtin ids ([`ready`]).
#[derive(Clone, Copy, Default)]
struct Asked {
    /// The list; `None`: no question yet.
    ids: Option<&'static RegExpIds>,
    /// The uses that [`ready::learn`] asked for (one bit each, by [`RegExpUse`]) ...
    tried: u8,
    /// ... and the ones with a yes: [`Plain::functions`] and [`Plain::flags`] hold what the use
    /// needs, from this list. A new function or shape in the entry, the flag check and a sweep
    /// take the answers back.
    yes: u8,
    /// The byte of `lastIndex` in an object of the shape [`Plain::object`], if a use has a yes: it is
    /// in the object itself then.
    index_at: usize,
    /// [`ready`] stored an int32 there: its field takes each int32.
    index_stored: bool,
}

impl Plain {
    /// Whether the fuse of the prototype chain is armed and did not pop.
    #[inline(always)]
    fn is_armed(&self) -> bool {
        self.word.as_ref().is_some_and(|w| w.intact())
    }

    /// Whether the value of `m` on the prototype is now the builtin function that
    /// [`Plain::functions`] holds, if the prototype has the shape [`Plain::proto_shape`] and
    /// [`Asked::yes`] has a use of `m`.
    #[inline(always)]
    fn is_known(&self, m: Method) -> bool {
        self.functions[m as usize].is_some_and(|(_, f)| self.value(m) == Some(f))
    }

    /// Notes the builtin function of the method `m`. Another one takes back all answers.
    fn set_function(&mut self, m: Method, id: BuiltinId, f: u64) {
        let new = Some((id, f));
        if self.functions[m as usize] != new {
            self.functions[m as usize] = new;
            self.asked = Asked::default();
        }
    }

    /// Whether nothing changed on the prototype chain since this entry was made, and it is of the
    /// current realm.
    #[inline]
    fn holds(&self, rt: &Runtime) -> bool {
        self.is_armed()
            && self.realm == rt.root(crate::runtime::Root::Realm)
            && shape::shape_of(self.proto) == self.proto_shape
    }

    /// The value of `m` on the prototype now (after [`Plain::holds`]).
    #[inline(always)]
    fn value(&self, m: Method) -> Option<u64> {
        let at = self.at[m as usize];
        (at != Place::NONE).then(|| at.read(self.proto))
    }

    /// Whether the value of `m` on the prototype is now the builtin `id` (after
    /// [`Plain::holds`]); false too if no check asked for that function before.
    #[inline]
    fn is_builtin(&self, m: Method, id: BuiltinId) -> bool {
        self.functions[m as usize].is_some_and(|(i, f)| i == id && self.value(m) == Some(f))
    }

    /// Drops the dead cells after marking. False if the entry is of no more use.
    fn sweep(&mut self, is_live: &mut impl FnMut(u64) -> bool) -> bool {
        if ![self.realm, self.proto, self.proto_shape]
            .into_iter()
            .all(&mut *is_live)
        {
            return false;
        }
        if self.object != 0 && !is_live(self.object) {
            self.object = 0;
            self.asked = Asked::default();
        }
        for f in &mut self.functions {
            if f.take_if(|f| !is_live(f.1)).is_some() {
                self.asked = Asked::default();
            }
        }
        if self.ctor != 0 && !is_live(self.ctor) {
            self.ctor = 0;
            self.asked = Asked::default();
        }
        for s in &mut self.match_shapes {
            if *s != 0 && !is_live(*s) {
                *s = 0;
            }
        }
        true
    }

    /// Whether each cell passes `is_live` (tests).
    #[cfg(test)]
    fn all_live(&self, is_live: &mut impl FnMut(u64) -> bool) -> bool {
        let functions = self.functions.iter().flatten().map(|f| f.1);
        let cells = [self.realm, self.proto, self.proto_shape];
        (cells.into_iter())
            .chain([self.object, self.ctor])
            .chain(self.match_shapes)
            .chain(functions)
            .all(|c| c == 0 || is_live(c))
    }
}

/// Runs `f` on the [`Plain`] entry if the RegExp object `r` is a receiver that it describes and
/// it holds. Not a GC point: neither is `f`.
#[inline(always)]
fn with_plain<R>(rt: &Runtime, r: u64, f: impl FnOnce(&Plain) -> Option<R>) -> Option<R> {
    let g = rt.regexp_programs.glue();
    let p = g.plain.as_ref()?;
    if shape::shape_of(r) != p.object || !p.holds(rt) {
        return None;
    }
    f(p)
}

/// Whether `s` is the shape of an untouched RegExp object with the prototype `proto`, and fit for
/// [`Plain::object`]. Not a GC point.
fn is_plain_shape(rt: &Runtime, s: u64, proto: u64) -> bool {
    if shape::flags(s) & (shape::flag::DICTIONARY | shape::flag::UNIQUE) != 0
        || shape::count(s) != 1
        || !is_last_index(rt, shape::key_at(s, 0))
    {
        return false;
    }
    let d = shape::details_at(s, 0);
    d.attrs() == attr::WRITABLE && usize::from(d.field()) == 0 && shape::proto(s) == proto
}

/// Writes the [`Plain`] entry of the current realm after a check passed for a RegExp object with
/// the shape `s`: arms the fuse, then reads where the methods are. Each of `functions` is a method
/// and its builtin function, by its id. True if the entry holds. GC point: `s` and the functions
/// live in this frame.
#[cold]
#[inline(never)]
fn remember(rt: &Runtime, s: u64, functions: &[(Method, BuiltinId, u64)]) -> bool {
    let realm = rt.root(crate::runtime::Root::Realm);
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    let known = {
        let g = rt.regexp_programs.glue();
        let p = g.plain.as_ref();
        p.filter(|p| p.realm == realm && p.proto == proto)
            .map(|p| (p.word.as_ref().is_some_and(|w| w.intact()), p.holds(rt)))
    };
    // A popped fuse never arms again.
    if let Some((false, _)) = known {
        return false;
    }
    if known != Some((true, true)) {
        // GC points; no borrow held. Arming can give `proto` its unique shape, so it comes first.
        let word = rt.fuses.arm(rt, prototype_fuse(), proto).ok();
        let keys = Method::ALL.map(|m| m.key(rt));
        let ps = shape::shape_of(proto);
        // The values of a dictionary have no fixed field: the full steps read them.
        let fields = word.is_some() && !shape::is_dictionary(ps);
        let at = keys.map(|k| {
            let found = fields
                .then(|| shape::lookup_with(ps, k, crate::key::Probe::Bits))
                .flatten();
            found
                .filter(|f| f.details.attrs() & attr::ACCESSOR == 0)
                .map_or(Place::NONE, |f| Place::of(ps, f.index))
        });
        rt.regexp_programs.glue_mut().plain = Some(Plain {
            realm,
            proto,
            proto_shape: ps,
            object: 0,
            word,
            at,
            functions: [None; METHODS],
            flags: false,
            ctor: if kinds::is_object(ctor) { ctor } else { 0 },
            match_shapes: [0; 4],
            asked: Asked::default(),
        });
    }
    let plain = is_plain_shape(rt, s, proto);
    let mut g = rt.regexp_programs.glue_mut();
    let Some(p) = &mut g.plain else { return false };
    if plain && p.object != s {
        p.object = s;
        p.asked = Asked::default();
    }
    for &(m, id, f) in functions {
        p.set_function(m, id, f);
    }
    p.holds(rt)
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
/// function). False when the human fast paths are off. GC point.
pub(crate) fn exec_is_builtin(rt: &Runtime, r: u64, id: BuiltinId) -> bool {
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return false;
    }
    let known = with_plain(rt, r, |p| Some(p.is_builtin(Method::Exec, id)));
    if known == Some(true) {
        crate::call::fast_hit!(17);
        return true;
    }
    // GC points: `r` and `f` live in this frame.
    let key = key(rt, Key::Exec);
    let Some(f) = builtin_function(rt, id) else {
        return false;
    };
    let hit = proto_value(rt, r, key) == Some(f);
    if hit {
        crate::call::fast_hit!(17);
        remember(rt, shape::shape_of(r), &[(Method::Exec, id, f)]);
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
    if !crate::call::human_fast_paths(rt) || !is_regexp(r) {
        return None;
    }
    let known = Method::of(w).and_then(|m| with_plain(rt, r, |p| p.value(m)));
    let v = match known {
        Some(v) => v,
        None => proto_value(rt, r, crate::symbol::well_known(rt, w))?,
    };
    crate::call::fast_hit!(17);
    Some(v)
}

/// Where the own `lastIndex` of the RegExp object `r` is, if `r` has a fast
/// shape: its first descriptor (`lastIndex` is the first property a RegExp object gets, and it
/// cannot be deleted, so a fast shape keeps it at descriptor 0): (shape, field, attributes).
/// `None` for a dictionary shape. Not a GC point.
///
/// The object shape of the [`Plain`] entry says it with no key (whatever the entry's realm).
#[inline]
fn last_index_field(rt: &Runtime, r: u64) -> Option<(u64, usize, i32)> {
    let s = shape::shape_of(r);
    if (rt.regexp_programs.glue().plain.as_ref()).is_some_and(|p| p.object == s) {
        return Some((s, 0, attr::WRITABLE));
    }
    last_index_descriptor(rt, s)
}

/// [`last_index_field`] from the descriptor of the shape `s`. Not a GC point.
fn last_index_descriptor(rt: &Runtime, s: u64) -> Option<(u64, usize, i32)> {
    if shape::is_dictionary(s) || shape::count(s) == 0 || !is_last_index(rt, shape::key_at(s, 0)) {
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
    let (v, a) = match last_index_field(rt, r) {
        Some((s, f, a)) => (props::field_get(r, s, f), a),
        None => {
            let key = key(rt, Key::LastIndex);
            props::own_get_with(rt, r, key, crate::key::Probe::Bits)?
        }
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
    let stored = match last_index_field(rt, r) {
        // No WRITABLE bit: read-only (an accessor has none either).
        Some((_, _, a)) if a & attr::WRITABLE == 0 => false,
        Some((s, f, _)) => {
            props::field_set(rt, r, s, f, v);
            true
        }
        None => {
            let key = key(rt, Key::LastIndex);
            props::own_store_if_writable(rt, r, key, crate::key::Probe::Bits, v) == Some(true)
        }
    };
    if stored {
        crate::call::fast_hit!(16);
    }
    stored
}

/// Notes the shape `s` of the result arrays (`w = 0`: plain, `w = 1`: `/d`) of the current realm for [`ready`].
fn note_result(rt: &Runtime, w: usize, s: u64) {
    if let Some(p) = &mut rt.regexp_programs.glue_mut().plain
        && p.realm == rt.root(crate::runtime::Root::Realm)
    {
        p.match_shapes[w] = s;
    }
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
        note_result(rt, w, shapes[w]);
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
    // The bits of a field only widen (field_rep.rs), so after this every result of the shape
    // may store its fields with no further look at them ([`new_match_array`]): an int32 in
    // `index`, a cell or undefined in the others.
    for (i, v) in values.into_iter().chain(indices).enumerate() {
        crate::field_rep::on_init_store(rt, s, i, v);
    }
    let mut g = rt.regexp_programs.glue_mut();
    if g.match_shapes.0 != proto {
        g.match_shapes = (proto, [0; 4]);
    }
    g.match_shapes.1[w] = s;
    drop(g);
    note_result(rt, w, s);
    Some(s)
}

/// The result array of RegExpBuiltinExec (§22.2.7.2 steps 20-34) for the match `caps` (2 words
/// per group, [`span_at`]; group 0 the whole match) in the string `s`, for a pattern with no named group
/// (so `groups` is undefined) and with the indices array `indices` (the d flag) or none: an
/// Array of one element per group (each capture's substring, or undefined) with the cached
/// shape of [`result_shape`] and its 3 or 4 fields stored in place. The properties are those
/// of the spec steps: the elements, then `index`, `input`, `groups` and `indices`, each a
/// {w, e, c} data property (CreateDataPropertyOrThrow on a new array cannot fail). No JS runs.
/// `None`, with nothing made, when the human fast paths are off or the shape is not a fast
/// one. GC point: `s` and `indices` live in this frame.
pub(crate) fn match_array(rt: &Runtime, s: u64, caps: &[i32], indices: Option<u64>) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let n = caps.len() / 2;
    let (start, _) = span_at(caps, 0)?;
    if n > object::arr::MAX_LENGTH as usize {
        return None;
    }
    let index = int32_bits(i32::try_from(start).ok()?);
    let shape = result_shape(rt, [index, s, UNDEFINED], indices)?;
    let a = new_match_array(rt, s, shape, caps, index, indices);
    crate::call::fast_hit!(18);
    Some(a)
}

/// The Array of [`match_array`] with the shape `shape` ([`result_shape`]) and `index` (an int32).
/// GC point: `s`, `shape` and `indices` live in this frame.
fn new_match_array(
    rt: &Runtime,
    s: u64,
    shape: u64,
    caps: &[i32],
    index: u64,
    indices: Option<u64>,
) -> u64 {
    let n = caps.len() / 2;
    // The elements cell first (Values: kind PACKED_ELEMENTS), then each value: a substring is
    // a GC point, so the cell holds each value as it is made (barriered stores).
    let e = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * n);
    object::init(e, object::elems::CAPACITY, int32_bits(n as i32));
    let e = e.to_value().to_bits();
    for i in 0..n {
        let v = match span_at(caps, i) {
            // GC point: `e`, `s` and `shape` live in this frame.
            Some((from, to)) => string::substring(rt, s, from, to),
            None => UNDEFINED,
        };
        object::list_set(rt, e, i, v);
    }
    // GC point: `e` lives in this frame. Then no GC point: `a` is the newest cell (E2).
    let a = object::alloc_from_shape(rt, kinds::ARRAY, shape);
    object::init(a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(a, object::obj::ELEMENTS, e);
    // RX-RESULT-INLINE: all 3 or 4 fields are in-object (no out-of-line SLOTS cell), and
    // [`result_shape`] widened them.
    debug_assert_eq!(usize::from(shape::capacity(shape)), shape::count(shape));
    let field = |i, v| {
        debug_assert!(crate::field_rep::fits(shape::details_at(shape, i).rep(), v));
        object::init(a, RESULT_FIELD0 + 8 * i, v);
    };
    field(0, index);
    field(1, s);
    field(2, UNDEFINED);
    if let Some(ix) = indices {
        field(3, ix);
    }
    a.to_value().to_bits()
}

/// The first in-object field of an ARRAY cell.
const RESULT_FIELD0: usize = object::obj::FIXED + 8 * object::arr::FIXED;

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
    let known = &rt.regexp_programs.flag_getters;
    let asked = known.get();
    if asked.is_some_and(|g| g != *getters) {
        return false;
    }
    if with_plain(rt, rx, |p| Some(p.flags)) == Some(true) {
        return true;
    }
    let s = shape::shape_of(rx);
    if shape::is_dictionary(s) || shape::count(s) != 1 || !is_last_index(rt, shape::key_at(s, 0)) {
        return false;
    }
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    if !kinds::is_object(proto) || shape::proto(s) != proto {
        return false;
    }
    // A receiver whose shape the entry cannot hold (a RegExp that is a prototype).
    if (rt.regexp_programs.glue().plain.as_ref()).is_some_and(|p| p.flags && p.holds(rt)) {
        return true;
    }
    // Not checked since the entry was made: check the accessors, then arm.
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
    // GC point, and no JS since the check: `s` lives in this frame.
    if !remember(rt, s, &[]) {
        return false;
    }
    note_initial_flags(rt, getters);
    known.set(Some(*getters));
    true
}

/// [`has_initial_flags`], known from the check of an earlier call; false if there was none. Not a GC point.
#[inline(always)]
pub(crate) fn has_checked_flags(rt: &Runtime, rx: u64, getters: &[BuiltinId; 9]) -> bool {
    has_checked_flags_fast(rt, rx, getters)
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
/// with prototype `proto`, pattern `source` (a string), `flags`, and an own `lastIndex` = 0 ({w},
/// not enumerable, not configurable). Its `[[Realm]]` is the current realm and
/// `[[LegacyFeaturesEnabled]]` is true (the RegExp constructor clears it for a NewTarget that is
/// not `%RegExp%`). Its program compiles later ([`program_index`]), unless an object with the same
/// slots cell has it. GC point; `proto` and `source` stay in Rust locals (conservative scan).
///
/// RX-GLUE-FAST (a human fast path, FASTDIFF row `regexp-literal`): the object takes the
/// cached shape of `proto` with `lastIndex` in its in-object field ([`object_shape`]) and the
/// slots cell of its pattern ([`shared_slots`]); the same slots and the same own property. With
/// the fast paths off, or no such shape, the steps below run as before.
fn new_regexp(rt: &Runtime, proto: u64, source: u64, flags: Flags) -> u64 {
    if crate::call::human_fast_paths(rt) {
        // GC points: `proto`, `source`, `s` and the slots cell live in this frame.
        if let Some(s) = object_shape(rt, proto) {
            crate::call::fast_hit!(15);
            return alloc_regexp(rt, s, shared_slots(rt, source, flags));
        }
    }
    let flags_text = object::new_string(rt, &flags.to_letters());
    let o = object::new_slot_object(rt, proto, ObjectClass::RegExp.id(), slot::COUNT);
    object::slot_set(rt, o, slot::SOURCE, source);
    object::slot_set(rt, o, slot::FLAGS, flags_text);
    let record = i32::from(flags.bits()) | slot::LEGACY;
    object::slot_set(rt, o, slot::RECORD, int32_bits(record));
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
    let source = FrameRef(fp).info().constant(pattern);
    debug_assert!(kinds::is_string(source), "the pattern constant is a string");
    // Every evaluation but the first one of a GC epoch.
    if let Some(o) = results::literal_again(cx.rt(), cx.realm, source, flags) {
        return o;
    }
    let Ok(bits) = u8::try_from(flags) else {
        throw_error(
            cx,
            ErrorKind::SyntaxError,
            "Invalid regular expression flags",
        );
        return 0;
    };
    let rt = cx.rt();
    let o = new_regexp(rt, literal_proto(rt), source, Flags::from_bits(bits));
    results::note_literal(rt, cx.realm);
    o
}

/// The SyntaxError of a pattern or flags that do not compile.
fn syntax_error(cx: &mut Cx, message: &str) -> Throw {
    throw_error(cx, ErrorKind::SyntaxError, message)
}

/// The flags of the string `flags` (§22.2.3.3 steps 5-6), else the SyntaxError.
fn parse_flags(cx: &mut Cx, flags: u64) -> Res<Flags> {
    if let Some(f) = parse_flags_fast(cx.rt(), flags) {
        return Ok(f);
    }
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
    cx.rt().regexp_programs.cache.borrow_mut().new = false;
    // The object first: its slots cell owns the program. With a SyntaxError no one sees it.
    let o = new_regexp(cx.rt(), proto, pattern, f);
    program_index(cx, o)?;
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
    let record = int32_bits(i32::from(f.bits()) | legacy);
    let realm = object::slot_get(re, slot::REALM);
    // Other objects can share the old slots cell: `re` gets its own.
    let slots = [pattern, flags_text, record, UNDEFINED, realm];
    set_own_slots(rt, re, slots, Some(compiled));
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
    // For every object that shares the slots cell.
    let i = rt.regexp_programs.insert(slots_cell(re), p);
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
    if let Some(i) = fast
        && let Some(e) = table.glue().program(i, source, flags)
        && let Some(c) = &e.compiled
    {
        // (No FASTDIFF hit count: a hit depends on when the last GC ran.)
        #[cfg(test)]
        {
            table.cache.borrow_mut().fast_hits += 1;
        }
        return Ok(Rc::clone(c));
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
            cache.new = true;
            cache.insert(hash.unwrap_or(0), flags.bits(), &units, &c);
            c
        }
    };
    // No GC point since the lookup: `source` is the same live cell in this epoch.
    if let Some(i) = fast {
        let mut g = table.glue_mut();
        g.program_mut(i, source, flags).compiled = Some(Rc::clone(&c));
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
/// `index` > the length). With a match: the program's group names too, if it has any. The form
/// of the spec paths: the spans are copied out ([`exec_last`] leaves them in the table). The
/// errors and the GC points of [`run_matcher`].
pub(crate) fn exec(
    cx: &mut Cx,
    re: u64,
    s: u64,
    index: usize,
) -> Res<Option<(Spans, Option<Names>)>> {
    let Some(program) = run_matcher(cx, re, s, index)? else {
        return Ok(None);
    };
    let t = cx.rt().regexp_programs.inner.borrow();
    let names = &ProgramTable::compiled_at(&t.entries, program).names;
    let names = (!names.is_empty()).then(|| Rc::clone(names));
    Ok(Some((Spans::of(&t.regs), names)))
}

/// What an exec of the RegExp object `re` in `s` needs, once for any number of execs: the index of
/// its program and the flat text of `s`. A TypeError if `re` is not a RegExp object; a SyntaxError
/// if a literal's pattern does not compile. GC point: the table holds the owner of the program
/// only weakly, so the caller keeps `re` in a Rust local (conservative scan) until the last exec
/// has run (a `black_box`, or an optimized build may drop it and the GC frees the program; Codex
/// M4-P2 R1B), and the flat text too.
fn matcher_of(cx: &mut Cx, re: u64, s: u64) -> Res<(i32, u64)> {
    if !is_regexp(re) {
        let msg = format!("{} is not a RegExp object", describe(re));
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    let program = program_index(cx, re)?;
    let flat = string::flatten(cx, s);
    Ok((program, flat))
}

/// The engine, set up for one program and one flat text ([`with_engine`]).
struct Runner<'a> {
    compiled: &'a Compiled,
    input: Input<'a>,
    /// [`Programs::regs`].
    regs: &'a mut Vec<i32>,
    scratch: &'a mut Scratch,
    /// How each exec ends before it starts, if this is no `NoMatch`: an interrupt, or the native
    /// stack has no room.
    start: ExecResult,
    poll: &'a mut dyn FnMut() -> bool,
}

impl Runner<'_> {
    /// One exec from code unit `index`; on a hit the spans are in `regs`.
    #[inline(always)]
    fn exec(&mut self, index: usize) -> ExecResult {
        if self.start != ExecResult::NoMatch {
            return self.start;
        }
        let program = &self.compiled.program;
        Engine::exec_regs(
            program,
            self.input,
            index,
            self.regs,
            self.scratch,
            self.poll,
        )
    }

    /// The code units that AdvanceStringIndex (§22.2.7.3) steps over at `at`: 2 for a surrogate
    /// pair if `unicode` (the flag `u` or `v`), else 1.
    fn advance(&self, at: usize, unicode: bool) -> usize {
        let Input::Utf16(u) = self.input else {
            return 1;
        };
        let pair = unicode
            && u.get(at).is_some_and(|c| (0xD800..0xDC00).contains(c))
            && u.get(at + 1).is_some_and(|c| (0xDC00..0xE000).contains(c));
        1 + usize::from(pair)
    }
}

/// Whether the isolate has an interrupt: what a running exec asks from time to time, and its caller
/// asks once at the start.
#[derive(Clone, Copy)]
pub(crate) struct Poll<'a> {
    word: &'a AtomicU32,
    rt: &'a Runtime,
}

impl<'a> Poll<'a> {
    #[inline(always)]
    fn of(cx: &'a Cx) -> Poll<'a> {
        Poll {
            // SAFETY: `cx.interrupt` points at the runtime's interrupt word, which lives as long as
            // the Runtime (an Arc it holds; `slow::interrupt`).
            word: unsafe { &*cx.interrupt },
            rt: cx.rt(),
        }
    }

    #[inline(always)]
    pub(crate) fn now(self) -> bool {
        let bits = self.word.load(Ordering::Relaxed);
        bits & (interrupt::TERMINATE | interrupt::REQUEST) != 0 || self.rt.terminating.get()
    }
}

/// Runs `f` with the engine on the text `flat` and the program `program` ([`matcher_of`]). The
/// text is read in its cell and the table is borrowed: `f` must not reach a GC point.
#[inline(always)]
fn with_engine<R>(cx: &Cx, program: i32, flat: u64, f: impl FnOnce(&mut Runner<'_>) -> R) -> R {
    let rt = cx.rt();
    let table = &rt.regexp_programs;
    let input = match string::view_seq_first(cx, flat) {
        JsStr::Latin1(b) => Input::Latin1(b),
        JsStr::Utf16(u) => Input::Utf16(u),
    };
    let mut t = table.inner.borrow_mut();
    let Programs { entries, regs, .. } = &mut *t;
    let compiled = ProgramTable::compiled_at(entries, program);
    // RX1 makes the code of a subject form at its first exec, and that recurses. An exec
    // of code made before is a flat loop: it runs here as with RX0 (and V8).
    #[cfg(all(feature = "rx1", not(feature = "rx0")))]
    let fits = crate::regexp_rx1::native_stack_ok(rt)
        || compiled.program.has_code(matches!(input, Input::Latin1(_)));
    #[cfg(any(not(feature = "rx1"), feature = "rx0"))]
    let fits = true;
    let poll = Poll::of(cx);
    let start = if !fits {
        ExecResult::StackOverflow
    } else if poll.now() {
        ExecResult::Interrupted
    } else {
        ExecResult::NoMatch
    };
    f(&mut Runner {
        compiled,
        input,
        regs,
        scratch: &mut table.scratch.borrow_mut(),
        start,
        poll: &mut || poll.now(),
    })
}

/// If a hot program found no room for its machine code (RX2) and asks for a GC: runs one, and says
/// so. The code of dead programs goes with it; their RegExp objects are a few small cells, so the
/// heap has no reason of its own for a GC. Most of them are young: a major GC runs only if the minor
/// one was not enough. GC point.
fn collect_for_code(rt: &Runtime) -> bool {
    #[cfg(all(feature = "rx1", feature = "rx2", not(feature = "rx0")))]
    {
        let scratch = &rt.regexp_programs.scratch;
        if !scratch.borrow().take_gc_request() {
            return false;
        }
        rt.heap.collect_minor();
        if scratch.borrow().is_full() {
            rt.heap.collect();
        }
        true
    }
    #[cfg(not(all(feature = "rx1", feature = "rx2", not(feature = "rx0"))))]
    {
        let _ = rt;
        false
    }
}

/// After an exec that ended with `r`, not a match and not a miss: `Ok` if the caller tries the same
/// exec again. Interrupts: the backend polls the interrupt word, and a pending request runs
/// `slow::interrupt` (callbacks, termination); or RX2 asks for a GC ([`collect_for_code`]), and an
/// interrupt that is there too stops the next try. GC point.
#[cold]
#[inline(never)]
fn stopped(cx: &mut Cx, re: u64, r: ExecResult) -> Res<()> {
    match r {
        ExecResult::Match | ExecResult::NoMatch => Ok(()),
        ExecResult::Interrupted => {
            if collect_for_code(cx.rt()) {
                return Ok(());
            }
            if slow::interrupt(cx, core::ptr::null_mut()) == 0 {
                return Err(Throw);
            }
            Ok(())
        }
        ExecResult::BudgetExceeded => {
            let msg = "Maximum regular expression backtrack budget exceeded";
            Err(throw_error(cx, ErrorKind::RangeError, msg))
        }
        // RX1 only: the backtrack stack is full (V8 `isolate->StackOverflow()`), or no
        // native stack to make the code.
        ExecResult::StackOverflow => crate::error::stack_overflow(cx),
        // RX1 only: the code of this subject form could not be made (V8 `RegExpTooBig`).
        ExecResult::TooLarge => {
            let msg = too_large_message(re);
            Err(syntax_error(cx, &msg))
        }
    }
}

/// Runs the program of the RegExp object `re` on `s` from code unit `index`: on a hit the index
/// of the program, and the spans are in [`Programs::regs`] until the next exec. The errors of
/// [`matcher_of`] and [`stopped`]. An interrupt callback can run another exec, which only changes
/// `regs`. GC point (the flat string, an error).
fn run_matcher(cx: &mut Cx, re: u64, s: u64, index: usize) -> Res<Option<i32>> {
    let (program, flat) = matcher_of(cx, re, s)?;
    let out = loop {
        match with_engine(cx, program, flat, |e| e.exec(index)) {
            ExecResult::Match => break Ok(Some(program)),
            ExecResult::NoMatch => break Ok(None),
            r => {
                if let Err(e) = stopped(cx, re, r) {
                    break Err(e);
                }
            }
        }
    };
    core::hint::black_box(&re);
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
        || (val(matcher).is_int32() && rt.regexp_programs.owns(slots_cell(re), int32_of(matcher)));
    matcher_ok && int32_of(record) & slot::LEGACY != 0 && same_realm_ctor(rt, re).is_some()
}

/// Sets `[[LegacyFeaturesEnabled]]` of the RegExp object `re` to false (RegExpAlloc for a
/// NewTarget that is not the current realm's `%RegExp%`). On a slots cell of its own: another
/// object of the same pattern keeps the bit. GC point: `re` lives in this frame.
pub(crate) fn disable_legacy_features(rt: &Runtime, re: u64) {
    if !is_regexp(re) || object::slot_count(re) != slot::COUNT {
        return;
    }
    let mut slots = [UNDEFINED; slot::COUNT];
    for (i, v) in slots.iter_mut().enumerate() {
        *v = object::slot_get(re, i);
    }
    let record = int32_of(slots[slot::RECORD]);
    if record & slot::LEGACY == 0 {
        return;
    }
    slots[slot::RECORD] = int32_bits(record & !slot::LEGACY);
    let m = slots[slot::MATCHER];
    let compiled = (m != UNDEFINED).then(|| rt.regexp_programs.shared_at(int32_of(m)));
    set_own_slots(rt, re, slots, compiled);
    core::hint::black_box(&re);
}

/// The legacy step of RegExpBuiltinExec after a match of the RegExp object `re` in the
/// string `s` with spans `caps` (legacy proposal): in `re`'s realm, with
/// `[[LegacyFeaturesEnabled]]` true, UpdateLegacyRegExpStaticProperties(%RegExp%, S,
/// lastIndex, e, capturedValues); with it false, InvalidateLegacyRegExpStaticProperties
/// (%RegExp%); in another realm nothing. Not a GC point (Rust memory only).
pub(crate) fn note_match(rt: &Runtime, re: u64, s: u64, caps: &Spans) {
    if is_regexp(re) {
        note_words(rt, re, s, caps.words());
    }
}

/// [`note_match`] of the RegExp object `re`, with the spans as words (2 per group).
fn note_words(rt: &Runtime, re: u64, s: u64, spans: &[i32]) {
    if let Some(ctor) = same_realm_ctor(rt, re) {
        let mut legacy = rt.regexp_programs.legacy.borrow_mut();
        if let Some(to) = legacy.update(ctor, re, s) {
            to.clear();
            to.extend_from_slice(spans);
        }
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
    // The span of group `which - 4`, of the last group for `[[RegExpLastParen]]`, and of the
    // whole match.
    let (input, matched, whole, group) = {
        let mut legacy = rt.regexp_programs.legacy.borrow_mut();
        let r = legacy.realm(ctor);
        let last = (r.caps.len() / 2).saturating_sub(1);
        let g = if which == 2 {
            last
        } else {
            (which as usize).saturating_sub(4)
        };
        let group = if g == 0 { None } else { span_at(&r.caps, g) };
        (r.input, r.matched, span_at(&r.caps, 0), group)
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
    let (start, end) = whole.unwrap_or((0, 0));
    let span = match which {
        1 => Some((start, end)),
        3 => Some((0, start)),
        4 => Some((end, len)),
        _ => group,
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
                self.match_shapes = (0, [0; 4]);
            } else {
                for s in &mut self.match_shapes.1 {
                    if *s != 0 && !is_live(*s) {
                        *s = 0;
                    }
                }
                if self.match_shapes.1 == [0; 4] {
                    self.match_shapes.0 = 0;
                }
            }
        }
        if let Some((realm, _, func)) = self.exec
            && !(is_live(realm) && is_live(func))
        {
            self.exec = None;
        }
        if let Some(p) = &mut self.plain
            && !p.sweep(&mut is_live)
        {
            self.plain = None;
        }
        for p in self.programs.iter_mut() {
            if p.source != 0 && !is_live(p.source) {
                *p = FastProgram::default();
            } else if p.slots != 0 && !is_live(p.slots) {
                p.slots = 0;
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
        let plain_ok = self.plain.as_ref().is_none_or(|p| p.all_live(&mut is_live));
        let progs_ok = self
            .programs
            .iter()
            .all(|p| p.source == 0 || (is_live(p.source) && (p.slots == 0 || is_live(p.slots))));
        keys_ok && flags_ok && obj_ok && shapes_ok && exec_ok && plain_ok && progs_ok
    }
}

impl ProgramTable {
    /// True if `index` is a valid live program table entry owned by the slots cell `slots`. Not
    /// a GC point.
    fn owns(&self, slots: u64, index: i32) -> bool {
        let Ok(i) = usize::try_from(index) else {
            return false;
        };
        let t = self.inner.borrow();
        t.entries
            .get(i)
            .is_some_and(|e| e.owner == slots && e.compiled.is_some())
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

/// Where the match of the last [`exec_last`] is, and what [`last_array`] needs of its program.
#[derive(Default)]
struct Last {
    /// The `%RegExp%` whose legacy state holds the spans ([`LegacyRealm::caps`]), or 0: they
    /// are in `side`. A key to compare, held weakly.
    realm: u64,
    /// The spans of a match with no legacy state (`[[LegacyFeaturesEnabled]]` false, or a
    /// RegExp of another realm).
    side: Vec<i32>,
    /// The group names, if the pattern has any.
    names: Option<Names>,
    /// The pattern has the `d` flag.
    indices: bool,
    /// The entry of the program.
    entry: usize,
}

impl ProgramTable {
    /// Runs `f` on the spans of the last match of [`exec_last`]. Not a GC point.
    #[inline]
    fn with_last<R>(&self, f: impl FnOnce(&[i32]) -> R) -> R {
        let t = self.inner.borrow();
        if t.last.realm == 0 {
            return f(&t.last.side);
        }
        let legacy = self.legacy.borrow();
        let r = legacy.realms.iter().find(|r| r.ctor == t.last.realm);
        f(r.map_or(&[], |r| &r.caps))
    }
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
    if let Some(hit) = with_plain(rt, rx, |p| plain_receiver(rt, rx, p, ids, u)) {
        if u != RegExpUse::Exec {
            crate::call::fast_hit!(17);
        }
        return Some(hit);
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
        // GC point: `rx` lives in this frame.
        remember(rt, s, &[]);
        return Some((flags, li));
    }
    if !exec_is_builtin(rt, rx, ids.exec) {
        return None;
    }
    let Some((m, id)) = method_of(ids, u) else {
        return Some((flags, li));
    };
    let method = proto_value(rt, rx, m.key(rt))?;
    if builtins::existing_function(rt, id) != Some(method) || !has_initial_flags(rt, rx, &ids.flags)
    {
        return None;
    }
    remember(rt, s, &[(m, id, method)]);
    if matches!(u, RegExpUse::Split | RegExpUse::MatchAll) && !species_is_regexp(rt, rx, ids) {
        return None;
    }
    Some((flags, li))
}

/// The symbol method of the use `u` and its builtin id, if the use has one.
#[inline]
fn method_of(ids: &RegExpIds, u: RegExpUse) -> Option<(Method, BuiltinId)> {
    Some(match u {
        RegExpUse::Exec | RegExpUse::Test => return None,
        RegExpUse::Match => (Method::Match, ids.match_),
        RegExpUse::MatchAll => (Method::MatchAll, ids.match_all),
        RegExpUse::Replace => (Method::Replace, ids.replace),
        RegExpUse::Search => (Method::Search, ids.search),
        RegExpUse::Split => (Method::Split, ids.split),
    })
}

/// [`fast_receiver`] with the entry `p`, which describes the RegExp object `rx`. `None`: the full
/// steps say. Not a GC point.
#[inline]
fn plain_receiver(
    rt: &Runtime,
    rx: u64,
    p: &Plain,
    ids: &RegExpIds,
    u: RegExpUse,
) -> Option<(u8, u32)> {
    let li = props::field_get(rx, p.object, 0);
    if !val(li).is_int32() {
        return None;
    }
    let li = u32::try_from(int32_of(li)).ok()?;
    if u != RegExpUse::Exec {
        if !p.is_builtin(Method::Exec, ids.exec) {
            return None;
        }
        if let Some((m, id)) = method_of(ids, u) {
            // `flags` says that the getters are the ones of the first caller.
            if !p.is_builtin(m, id)
                || !p.flags
                || rt.regexp_programs.flag_getters.get() != Some(ids.flags)
            {
                return None;
            }
            if matches!(u, RegExpUse::Split | RegExpUse::MatchAll) {
                let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
                if p.value(Method::Constructor) != Some(ctor) || !has_builtin_species(rt, ctor, ids)
                {
                    return None;
                }
            }
        }
    }
    Some((int32_of(object::slot_get(rx, slot::RECORD)) as u8, li))
}

/// Whether SpeciesConstructor(rx, %RegExp%) (§7.3.22) is %RegExp% with no JS run, for a RegExp
/// `rx` that [`fast_receiver`] checked: `constructor` of its prototype is %RegExp%, whose own
/// @@species is an accessor with the builtin getter. GC point (the key).
fn species_is_regexp(rt: &Runtime, rx: u64, ids: &RegExpIds) -> bool {
    let key = atoms::intern_str(rt, "constructor");
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    kinds::is_object(ctor)
        && proto_value(rt, rx, key) == Some(ctor)
        && has_builtin_species(rt, ctor, ids)
}

/// Whether the own @@species of %RegExp% (`ctor`) is an accessor with the builtin getter. Not a GC
/// point.
fn has_builtin_species(rt: &Runtime, ctor: u64, ids: &RegExpIds) -> bool {
    let species = crate::symbol::well_known(rt, crate::symbol::WellKnownSymbol::Species);
    props::own_get_with(rt, ctor, species, crate::key::Probe::Bits).is_some_and(|(v, a)| {
        a & attr::ACCESSOR != 0
            && builtins::existing_function(rt, ids.species) == Some(accessor::getter(v))
    })
}

/// Takes the match of `re` in `s` that [`run_matcher`] left in [`Programs::regs`]: the legacy
/// step ([`note_match`]), and [`Programs::last`]. The spans move by a swap: the legacy state of
/// the realm is their one home (or [`Last::side`]). Not a GC point.
#[inline]
fn keep_match(rt: &Runtime, re: u64, s: u64) {
    let table = &rt.regexp_programs;
    let t = &mut *table.inner.borrow_mut();
    if t.regs.capacity() > KEPT_REGS {
        // A pattern with thousands of registers: do not keep its buffer.
        t.regs = t.regs.as_slice().to_vec();
    }
    if let Some(ctor) = same_realm_ctor(rt, re)
        && let Some(caps) = table.legacy.borrow_mut().update(ctor, re, s)
    {
        core::mem::swap(caps, &mut t.regs);
        t.last.realm = ctor;
    } else {
        core::mem::swap(&mut t.last.side, &mut t.regs);
        t.last.realm = 0;
    }
}

/// The matcher, then on a hit the legacy step and the spans kept for [`last_span`] and
/// [`last_array`] ([`keep_match`]). A miss and an error change neither. GC point.
pub(crate) fn exec_last(cx: &mut Cx, re: u64, s: u64, index: usize) -> Res<Option<LastMatch>> {
    let Some(program) = run_matcher(cx, re, s, index)? else {
        return Ok(None);
    };
    let rt = cx.rt();
    let m = {
        let t = &mut *rt.regexp_programs.inner.borrow_mut();
        let names = &ProgramTable::compiled_at(&t.entries, program).names;
        let named = !names.is_empty();
        if named || t.last.names.is_some() {
            t.last.names = named.then(|| Rc::clone(names));
        }
        let flags = Flags::from_bits(int32_of(object::slot_get(re, slot::RECORD)) as u8);
        t.last.indices = flags.contains(Flags::HAS_INDICES);
        t.last.entry = program as usize;
        let (start, end) = span_at(&t.regs, 0).expect("the span of the whole match");
        LastMatch {
            start: start as u32,
            end: end as u32,
            groups: (t.regs.len() / 2) as u32 - 1,
            named,
        }
    };
    keep_match(rt, re, s);
    Ok(Some(m))
}

/// Span `i` of the last match of [`exec_last`]. Not a GC point.
pub(crate) fn last_span(rt: &Runtime, i: usize) -> Option<Span> {
    rt.regexp_programs.with_last(|c| span_at(c, i))
}

/// The result array (§22.2.7.2 steps 20-34) of the last match of [`exec_last`] in its subject
/// `s`. `None`, with nothing made, for a pattern with the `d` flag, with the human fast paths
/// off, or if no fast shape fits. No JS. GC point: `s` lives in this frame.
pub(crate) fn last_array(rt: &Runtime, s: u64) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let names = {
        let t = rt.regexp_programs.inner.borrow();
        if t.last.indices {
            return None;
        }
        t.last.names.clone()
    };
    // The spans are copied out: the array is a GC point, and the weak source borrows the table.
    const WORDS: usize = 32;
    let mut few = [0i32; WORDS];
    let mut many = Vec::new();
    let n = rt.regexp_programs.with_last(|c| {
        match few.get_mut(..c.len()) {
            Some(few) => few.copy_from_slice(c),
            None => many.extend_from_slice(c),
        }
        c.len()
    });
    let spans = if n <= WORDS { &few[..n] } else { &many };
    let a = match_array(rt, s, spans, None)?;
    if let Some(names) = names {
        // The `groups` field of the new array: the array lives in this frame.
        let g = groups_object(rt, a, spans, &names);
        let key = key(rt, Key::Groups);
        object::own_define(rt, a, key, g, attr::DEFAULT);
        note_groups(rt, g, &names);
    }
    Some(a)
}

/// Keeps the shape of the `groups` object `g`, just made for `names` of the last match, in the entry
/// of its program: if it is a fast shape with one plain field in the object for each name, in the
/// order of the groups (so no name is there twice). Not a GC point.
fn note_groups(rt: &Runtime, g: u64, names: &Names) {
    let (s, n) = (shape::shape_of(g), names.iter().flatten().count());
    let t = &mut *rt.regexp_programs.inner.borrow_mut();
    // (A GC can have freed the entry of a RegExp that nothing holds, and another one took it.)
    let entry = t.entries.get_mut(t.last.entry).filter(|e| {
        let c = e.compiled.as_ref();
        c.is_some_and(|c| Rc::ptr_eq(&c.names, names))
    });
    if let Some(e) = entry
        && !shape::is_dictionary(s)
        && shape::count(s) == n
        && shape::field_layout(s).0 >= n
        && (0..n).all(|i| {
            let d = shape::details_at(s, i);
            d.attrs() == attr::DEFAULT && usize::from(d.field()) == i
        })
    {
        e.groups = s;
    }
}

/// The `groups` object of a match (§22.2.7.2 steps 29 and 32.f) with the spans `caps` and the
/// group names `names`; `a` is the result array, which holds each captured string: a null
/// prototype, one {w, e, c} property per name in the order of the groups. With a name twice,
/// the value of the group that took part. GC point: `a` lives in this frame.
fn groups_object(rt: &Runtime, a: u64, caps: &[i32], names: &Names) -> u64 {
    let g = object::new_object(rt, crate::frame::NULL);
    for (i, name) in names.iter().enumerate() {
        let Some(name) = name else { continue };
        // A group of the same name that took part, before this one, keeps its value.
        let matched = |j: usize| span_at(caps, j + 1).is_some();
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
/// matches found before it there. GC point.
///
/// The engine is set up once ([`with_engine`]), and the matches go from its registers to `out`. The
/// legacy step runs for the last match only, before a callback, an error or the caller can read
/// the static values: no JS runs between two matches.
pub(crate) fn exec_batch(
    cx: &mut Cx,
    re: u64,
    s: u64,
    index: usize,
    out: &mut MatchBatch,
) -> Res<BatchEnd> {
    out.clear();
    let (program, flat) = matcher_of(cx, re, s)?;
    let flags = Flags::from_bits(int32_of(object::slot_get(re, slot::RECORD)) as u8);
    let unicode = flags.contains(Flags::UNICODE) || flags.contains(Flags::UNICODE_SETS);
    let (mut index, mut n) = (index, 0);
    let end = loop {
        let before = n;
        // `None`: the batch is full.
        let r = with_engine(cx, program, flat, |e| {
            let named = !e.compiled.names.is_empty();
            while n < BATCH {
                let r = e.exec(index);
                if r != ExecResult::Match {
                    return Some(r);
                }
                out.push(e.regs, named);
                n += 1;
                let (start, end) = span_at(e.regs, 0).expect("the span of the whole match");
                index = end;
                if start == end {
                    index += e.advance(end, unicode);
                }
            }
            None
        });
        if n > before {
            note_words(cx.rt(), re, s, out.last_words());
        }
        match r {
            None => break Ok(BatchEnd::More(index)),
            Some(ExecResult::NoMatch) => break Ok(BatchEnd::Done),
            Some(r) => {
                if let Err(e) = stopped(cx, re, r) {
                    break Err(e);
                }
            }
        }
    };
    core::hint::black_box(&re);
    end
}

// ---- one step ([`ready`]) for the builtins ---------------------------------------------------------
//
// A call instruction asked `ready` before the builtin runs. Another kind of call did not
// (`Reflect.apply`, a callback of a builtin, one more argument), so the builtin asks too.

/// The answer of `f`, a function of [`ready`], for the use `u` of the Value `rx` and the text (or
/// replacement) `text`, or `None` with nothing done. After a no the entry learns about the use. GC
/// point; no JS.
#[inline(always)]
fn direct(
    cx: &mut Cx,
    rx: u64,
    text: u64,
    ids: &'static RegExpIds,
    u: RegExpUse,
    f: impl FnOnce(&mut Cx) -> u64,
) -> Option<u64> {
    // (With a String for the pattern, a call instruction asked already.)
    if !is_regexp(rx) || !ready::is_text(text) {
        return None;
    }
    let asked = {
        let mut t = cx.rt().regexp_programs.inner.borrow_mut();
        core::mem::take(&mut t.declined)
    };
    if !asked {
        let r = f(cx);
        if r != crate::leaf::DECLINE {
            return Some(r);
        }
        cx.rt().regexp_programs.inner.borrow_mut().declined = false;
    }
    ready::learn(cx.rt(), rx, ids, u);
    None
}

/// RegExp.prototype.test ( S ) (§22.2.6.16) of any two Values in one step.
pub(crate) fn test_direct(cx: &mut Cx, rx: u64, s: u64, ids: &'static RegExpIds) -> Option<bool> {
    direct(cx, rx, s, ids, RegExpUse::Test, |cx| {
        ready::test(cx, rx, s, UNDEFINED)
    })
    .map(|r| r == TRUE)
}

/// `exec`, `match`, `search`, or `split` with no limit (`u`) of any two Values in one step: the
/// result.
pub(crate) fn exec_direct(
    cx: &mut Cx,
    rx: u64,
    s: u64,
    ids: &'static RegExpIds,
    u: RegExpUse,
) -> Option<u64> {
    direct(cx, rx, s, ids, u, |cx| match u {
        RegExpUse::Exec => ready::exec(cx, rx, s, UNDEFINED),
        RegExpUse::Match => ready::match_(cx, s, rx, UNDEFINED),
        RegExpUse::Search => ready::search(cx, s, rx, UNDEFINED),
        RegExpUse::Split => ready::split(cx, s, rx, UNDEFINED),
        _ => crate::leaf::DECLINE,
    })
}

/// `s.split(rx, limit)` of any two Values with a `limit` of 1 or more in one step: the result.
pub(crate) fn split_direct(
    cx: &mut Cx,
    rx: u64,
    s: u64,
    limit: u32,
    ids: &'static RegExpIds,
) -> Option<u64> {
    direct(cx, rx, s, ids, RegExpUse::Split, |cx| {
        ready::split_up_to(cx, s, rx, limit)
    })
}

/// `s.matchAll(rx)` of any two Values in one step: the iterator.
pub(crate) fn match_all_direct(
    cx: &mut Cx,
    rx: u64,
    s: u64,
    ids: &'static RegExpIds,
) -> Option<u64> {
    direct(cx, rx, s, ids, RegExpUse::MatchAll, |cx| {
        match_all::match_all(cx, s, rx, UNDEFINED)
    })
}

/// `next` of the RegExp String Iterator `it`, any Value, in one step: the result object.
pub(crate) fn next_direct(cx: &mut Cx, it: u64, ids: &'static RegExpIds) -> Option<u64> {
    let rx = match_all::regexp_of(it)?;
    let made = direct(cx, rx, UNDEFINED, ids, RegExpUse::Test, |cx| {
        match_all::next(cx, it, UNDEFINED, UNDEFINED)
    });
    if made.is_none() && is_regexp(rx) {
        // The exec of `next` is one of the use of `exec`.
        ready::learn(cx.rt(), rx, ids, RegExpUse::Exec);
    }
    made
}

/// `s.replace(rx, with)` of any three Values in one step.
pub(crate) fn replace_direct(
    cx: &mut Cx,
    rx: u64,
    s: u64,
    with: u64,
    ids: &'static RegExpIds,
) -> Option<u64> {
    direct(cx, rx, with, ids, RegExpUse::Replace, |cx| {
        ready::replace(cx, s, rx, with)
    })
}

mod cells;
pub mod match_all;
pub(crate) mod ready;
pub(crate) mod results;

/// Lets each program get the fused form of the interpreter at its first exec, not when it is hot. An
/// isolate with the feedback threshold 0 asks for it: most patterns of a test run once, so with it (the
/// test262 run with eager feedback) they test that form. No result changes.
pub(crate) fn fuse_at_once(rt: &Runtime) {
    #[cfg(all(feature = "rx1", not(feature = "rx0")))]
    rt.regexp_programs.scratch.borrow_mut().fuse_at_once();
    #[cfg(any(not(feature = "rx1"), feature = "rx0"))]
    let _ = rt;
}

// ---- helpers kept below H27 cited lines (`regexp.rs:1993-2000`) -------------------------------

/// Marks `Plain::flags` and mirrors `getters` into `Programs::flag_getters` for
/// [`has_checked_flags_fast`]. Not a GC point.
fn note_initial_flags(rt: &Runtime, getters: &[BuiltinId; 9]) {
    let mut t = rt.regexp_programs.inner.borrow_mut();
    if let Some(p) = &mut t.glue.plain {
        p.flags = true;
        p.asked = Asked::default();
    }
    t.flag_getters = Some(*getters);
}

/// Inner fast path for [`has_checked_flags`]: compares `flag_getters` by reference inside the
/// existing `inner` borrow without copying 40 bytes on every `.flags` read. Not a GC point.
#[inline(always)]
fn has_checked_flags_fast(rt: &Runtime, rx: u64, getters: &[BuiltinId; 9]) -> bool {
    if !is_regexp(rx) {
        return false;
    }
    let t = rt.regexp_programs.inner.borrow();
    let Some(p) = &t.glue.plain else {
        return false;
    };
    p.flags
        && shape::shape_of(rx) == p.object
        && t.flag_getters.as_ref() == Some(getters)
        && p.holds(rt)
}

/// Stack-buffered Latin-1 fast path for [`parse_flags`]: avoids heap `Vec<u16>` allocation on
/// valid short ASCII flag strings. Not a GC point.
#[inline(always)]
fn parse_flags_fast(rt: &Runtime, flags: u64) -> Option<Flags> {
    let cells::Text::Latin1(_, bytes) = cells::text_of(rt, flags) else {
        return None;
    };
    if bytes.len() > 16 {
        return None;
    }
    let mut buf = [0u16; 16];
    for (dst, &b) in buf.iter_mut().zip(bytes) {
        *dst = u16::from(b);
    }
    Flags::parse(&buf[..bytes.len()])
}

/// Notes the shapes `(indices_shape, pair_shape)` of `/d` match indices in the current realm for
/// [`ready`]. Not a GC point.
fn note_indices_shapes(rt: &Runtime, indices_shape: u64, pair_shape: u64) {
    if let Some(p) = &mut rt.regexp_programs.glue_mut().plain
        && p.realm == rt.root(crate::runtime::Root::Realm)
    {
        p.match_shapes[2] = indices_shape;
        p.match_shapes[3] = pair_shape;
    }
}

/// The shapes `(indices_shape, pair_shape)` of a `/d` (`hasIndices`) match in the current realm:
/// `indices_shape` is a `PACKED_ELEMENTS` Array with 1 in-object field `groups` ({w, e, c});
/// `pair_shape` is a `PACKED_INT32` Array with 0 fields. Cached in `Glue::match_shapes.1[2..4]`.
/// GC point on cache miss.
fn indices_shapes(rt: &Runtime) -> Option<(u64, u64)> {
    let proto = rt.root(crate::runtime::Root::ArrayPrototype);
    let (p, shapes) = rt.regexp_programs.glue().match_shapes;
    if p == proto && shapes[2] != 0 && shapes[3] != 0 {
        note_indices_shapes(rt, shapes[2], shapes[3]);
        return Some((shapes[2], shapes[3]));
    }
    let groups_key = key(rt, Key::Groups);
    let idx_root = shape::initial_shape(rt, proto, kinds::ARRAY, 1);
    let packed = crate::elements::kind::PACKED_ELEMENTS;
    let idx_packed = shape::with_elements_kind(rt, idx_root, packed)?;
    let bits = crate::field_rep::initial(UNDEFINED);
    let shape::Added::Shape(is) = shape::add_with(rt, idx_packed, groups_key, attr::DEFAULT, bits)
    else {
        return None;
    };
    let is_fit = !shape::is_dictionary(is)
        && shape::count(is) == 1
        && shape::capacity(is) == 1
        && shape::proto(is) == proto
        && shape::elements_kind(is) == packed
        && shape::key_at(is, 0) == groups_key
        && shape::details_at(is, 0).attrs() == attr::DEFAULT
        && usize::from(shape::details_at(is, 0).field()) == 0;
    if !is_fit {
        return None;
    }
    crate::field_rep::on_init_store(rt, is, 0, UNDEFINED);

    let pair_root = shape::initial_shape(rt, proto, kinds::ARRAY, 0);
    let int32_kind = crate::elements::kind::PACKED_INT32;
    let ps = shape::with_elements_kind(rt, pair_root, int32_kind)?;
    let ps_fit = !shape::is_dictionary(ps)
        && shape::count(ps) == 0
        && shape::capacity(ps) == 0
        && shape::proto(ps) == proto
        && shape::elements_kind(ps) == int32_kind;
    if !ps_fit {
        return None;
    }

    let mut g = rt.regexp_programs.glue_mut();
    if g.match_shapes.0 != proto {
        g.match_shapes = (proto, [0; 4]);
    }
    g.match_shapes.1[2] = is;
    g.match_shapes.1[3] = ps;
    drop(g);
    note_indices_shapes(rt, is, ps);
    Some((is, ps))
}

/// Ensures the `/d` (`hasIndices`) shapes (`match_indices_shape`, `indices_shape`, `pair_shape`)
/// exist in `Glue::match_shapes` and are noted on `Plain` for subsequent [`ready`] calls.
/// No JS; GC point.
#[inline(never)]
pub(super) fn warm_indices_shapes(rt: &Runtime) -> Option<(u64, u64, u64)> {
    let (is, ps) = indices_shapes(rt)?;
    // Field reps for `/d` match results: index=INT32, input=HEAP (String), groups=HEAP
    // (undefined), indices=HEAP (Array). Any non-number Value has `rep_of == rep::HEAP`.
    let ms = result_shape(rt, [int32_bits(0), UNDEFINED, UNDEFINED], Some(UNDEFINED))?;
    // Keep `is` and `ps` live on the stack across `result_shape`'s allocations even when the
    // caller ignores the return value (so weak `Glue`/`Plain` caches are not swept mid-warm).
    core::hint::black_box((ms, is, ps));
    Some((ms, is, ps))
}

/// Builds the `indices` Array (§22.2.7.8 MakeMatchIndicesIndexPairArray, without `groups`) for
/// `caps` using the cached `indices_shape` and `pair_shape`. GC point: `indices_shape` and
/// `pair_shape` live in this frame.
pub(super) fn new_indices_array(
    rt: &Runtime,
    caps: &[i32],
    indices_shape: u64,
    pair_shape: u64,
) -> u64 {
    let n = caps.len() / 2;
    let e = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * n);
    object::init(e, object::elems::CAPACITY, int32_bits(n as i32));
    let e = e.to_value().to_bits();
    for i in 0..n {
        if let Some((from, to)) = span_at(caps, i) {
            // GC point: `e`, `indices_shape`, `pair_shape` live in this frame.
            let pe = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 16);
            object::init(pe, object::elems::CAPACITY, int32_bits(2));
            object::init(pe, object::elems::DATA, int32_bits(from as i32));
            object::init(pe, object::elems::DATA + 8, int32_bits(to as i32));
            let pe = pe.to_value().to_bits();
            let pa = object::alloc_from_shape(rt, kinds::ARRAY, pair_shape);
            object::init(pa, object::arr::LENGTH, int32_bits(2));
            object::init(pa, object::obj::ELEMENTS, pe);
            object::list_set(rt, e, i, pa.to_value().to_bits());
        }
    }
    let a = object::alloc_from_shape(rt, kinds::ARRAY, indices_shape);
    object::init(a, object::arr::LENGTH, int32_bits(n as i32));
    object::init(a, object::obj::ELEMENTS, e);
    debug_assert!(crate::field_rep::fits(
        shape::details_at(indices_shape, 0).rep(),
        UNDEFINED
    ));
    object::init(a, RESULT_FIELD0, UNDEFINED);
    a.to_value().to_bits()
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

#[cfg(test)]
mod program_cache_tests {
    use super::{
        Backend, CACHE_ENTRIES, CacheEntry, Compiled, Engine, Flags, JsStr, NO_ENTRY, ProgramCache,
    };
    use std::rc::Rc;

    fn compiled() -> Rc<Compiled> {
        let Ok(program) = Engine::compile(&[u16::from(b'a')], Flags::from_bits(0)) else {
            panic!("compiles")
        };
        Rc::new(Compiled {
            program,
            names: Rc::default(),
        })
    }

    /// Every entry is in one chain, the one of its bucket.
    fn check_chains(c: &ProgramCache) {
        let mut seen = vec![false; c.entries.len()];
        for (b, &head) in c.heads.iter().enumerate() {
            let mut i = head;
            while i != NO_ENTRY {
                let e: &CacheEntry = &c.entries[usize::from(i)];
                assert_eq!(super::bucket(e.hash), b);
                assert!(
                    !core::mem::replace(&mut seen[usize::from(i)], true),
                    "twice"
                );
                i = e.next;
            }
        }
        assert!(seen.iter().all(|&s| s), "an entry is in no chain");
    }

    /// Few buckets, so long chains, and three rounds of the whole cache: each key finds its own
    /// program or none, and a key that is used all the time stays.
    #[test]
    fn a_full_cache_with_long_chains_finds_the_right_program() {
        let mut c = ProgramCache::default();
        assert!(
            c.find(JsStr::Latin1(b"0"), 0, 0).is_none(),
            "an empty cache"
        );
        let hash = |i: usize| (i % 7 + (i % 3) * CACHE_ENTRIES) as u64;
        let mut made: Vec<(Vec<u8>, Rc<Compiled>)> = Vec::new();
        let hot = (b"hot".to_vec(), compiled());
        c.insert(3, 1, &[104, 111, 116], &hot.1);
        for i in 0..3 * CACHE_ENTRIES + 17 {
            let text = i.to_string().into_bytes();
            let units: Vec<u16> = text.iter().map(|&b| u16::from(b)).collect();
            assert!(c.find(JsStr::Utf16(&units), hash(i), 0).is_none());
            // The programs are the same: the `Rc`s tell them apart.
            let p = compiled();
            c.insert(hash(i), 0, &units, &p);
            made.push((text, p));
            let got = c
                .find(JsStr::Latin1(&hot.0), 3, 1)
                .expect("a used one stays");
            assert!(Rc::ptr_eq(&got, &hot.1));
            assert!(c.find(JsStr::Latin1(&hot.0), 3, 0).is_none(), "other flags");
            assert!(c.entries.len() <= CACHE_ENTRIES);
            if i % 257 == 0 {
                check_chains(&c);
            }
        }
        check_chains(&c);
        let mut found = 0;
        for (i, (text, p)) in made.iter().enumerate() {
            if let Some(got) = c.find(JsStr::Latin1(text), hash(i), 0) {
                assert!(Rc::ptr_eq(&got, p), "{i}");
                assert!(i >= made.len() - CACHE_ENTRIES, "{i}: the oldest go first");
                found += 1;
            }
        }
        assert_eq!(found + 1, CACHE_ENTRIES);
    }
}
