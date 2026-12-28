//! The eval cache (route EVAL-LAZY-CACHE, its cache half; V8 `CompilationCache::LookupEval`
//! and `PutEval`): eval code and `Function()` bodies whose compile input comes again skip the
//! compile and load a copy of the unit that the first compile gave. `abi/script.rs`
//! (`Cx::compile_cached`, `Cx::load_kept`) is one of the two callers; the other is
//! `lazy_eval::load_whole` (A1 EVAL-LAZY: the eager unit of a lazy one).
//!
//! ```text
//! eval(text) / Function(p.., body) -> Cx::compile_with (still the one compile point):
//!   HostEnsureCanCompileStrings(...)   every call, a hit too (doc 13 P-R1, MC-w26-7); may throw
//!   no compiler hooks -> EvalError     (O2; nothing is read or kept)
//!   then, in its compile step:
//!   human fast paths off -> compile    (the steps of the base; nothing is read or kept)
//!   get(key) -> Some(copy of the VerifiedUnit of Runtime::units[entry.unit])   a hit
//!            -> None: compile; a failure throws and is never kept              a miss
//!   load_entry: a new LoadedUnit (new FunctionInfos, feedback, template sites, referrer)
//!   keep(key, index of that LoadedUnit)                                        a miss only
//!     key over MAX_ENTRY_BYTES -> not kept, never copied; else copied here, after the load
//! ```
//!
//! The key is every input of the compile, and the caller's realm and script (MC-w26-7):
//!
//! | Part | direct eval | indirect eval | `Function()` family |
//! |---|---|---|---|
//! | text | the shim text of the source (MC-w32-5: not the hook text) | the same | the shim text of the body |
//! | form | the `EvalContext`; the calling function (its unit index and function id); the position operand of `ResolvePossiblyDirectEval` | none: the default `EvalContext` | the kind; the parameter shim texts joined by `,` |
//! | realm | the current REALM record: the caller's realm | the current REALM record: the realm of `%eval%` | the realm of the constructor |
//! | script | the unit index of the calling function | the unit index of the nearest bytecode frame ([`NO_SCRIPT`] if none) | the same |
//! | hook | the address of `compile_eval` | the same | the address of `compile_function` |
//!
//! Why a hit gives what a compile gives:
//! - A compiler hook is a function of its arguments (`compile_eval(text, ctx)`,
//!   `compile_function(kind, params, body)`; the hooks of the CLI, the runtime and the tests
//!   pass fixed `CompileOptions`). The key holds all of them and the hook itself. Direct eval
//!   code reads the caller's bindings at run time (`LdaLookupSlot`), not at compile time, so
//!   no binding is a compile input; what the compile reads of the caller (strictness, the
//!   `new.target`, `super` and `arguments` rules, class field initializer code, the private
//!   names) is in the `EvalContext`.
//! - A hit loads a copy as a new unit, as a compile would: new FunctionInfos, new feedback,
//!   new template sites (a tagged template in two evals of one text gives two template
//!   objects, as the spec's two Parse Nodes), new closures, the ScriptOrModule of this call,
//!   the receiver flags and private names of this call. `Runtime::units` gets one unit per
//!   call, as before.
//! - Stack text of eval code names `<eval>` (or `<anonymous>`) and the line and column in its
//!   own source (`error::capture`), which the copy has.
//! - A hit on a lazy unit (A1 EVAL-LAZY) also copies the units of the functions that the earlier
//!   loads compiled alone, each at its first call (`lazy_eval.rs` Z8). They hang on the kept unit
//!   by function id, so their key is the entry's key and the source range. They are loaded units
//!   as every other, so the entry counts no bytes for them.
//! - A compile failure (an early error and every other kind) is never kept: the same text
//!   throws a new error at each call.
//! - The hook HostEnsureCanCompileStrings runs before the lookup, so a host that refuses a
//!   text refuses it on a hit too.
//!
//! Bounds and memory. An entry holds the key (the text, the parameters, the `EvalContext`) and
//! the index of a unit in `Runtime::units`, which keeps every unit until the isolate drops
//! (RT-UNIT-FREE is open). So the cache keeps no unit of its own: its bytes are the keys. The
//! text of eval code is most often the embedded source of its unit: then the entry has no copy of
//! it ([`KeptText::Unit`]) and reads it there. The bounds count it all the same. At most
//! [`MAX_ENTRIES`] entries and [`MAX_BYTES`] bytes of keys; a key of more than
//! [`MAX_ENTRY_BYTES`] is not kept; the entry used longest ago goes first. If units get freed
//! one day, an entry must keep its unit or go with it.
//!
//! The 2 fingerprints. A lookup must not read a long text more often than it has to, and a program
//! must not be able to make it slow:
//!
//! ```text
//! fast   the keyed hash of the short parts, and of the length and 3 windows of each text
//! full   the keyed hash of each whole text
//!
//! find(key): the entries with the key's fast print, equal parts and an equal text length
//!   at most FEW of them    compare the texts                 linear: at most FEW compares
//!   more                   the full print of the key, and of each of them once in its life;
//!                          compare the texts of equal full prints only
//! ```
//!
//! A program can make many texts of one length with the same windows. Then a lookup hashes its own
//! text once, and each entry's text is hashed once in the life of the entry; texts that differ
//! have other full prints, unless the keyed hash collides, which a program that does not know the
//! process key cannot aim at. So a lookup is linear in its text, whatever the entries are.
//!
//! GC. The cache holds no Value strongly. The realm of an entry is Value bits held weakly: the
//! cache's weak source (run after the mark of every collection) drops the entries whose realm
//! died, so the cache keeps no realm alive and never meets a realm that a later one reuses the
//! address of. The cache is not borrowed across a GC point (`get` and `keep` do no heap work).
//! The realm bits are compared for equality only: no hash and no order reads them (H12-Q2).
//!
//! Where it lives. One cache per isolate, made at its first kept entry: the heap's weak source
//! owns it (so it goes when the heap drops), and a per-thread table names it by `Runtime::id`
//! (as `host.rs` keeps the compile-strings hooks), so `Runtime` keeps its layout.

use core::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use ep9_bytecode::{EvalContext, FunctionCtorKind, VerifiedUnit, same_text};
use ep9_mem::KBox;

use crate::error::FrameRef;
use crate::runtime::{Runtime, val};
use crate::unit::LoadedUnit;

/// The most entries of a cache.
pub(crate) const MAX_ENTRIES: usize = 64;

/// The most bytes of keys of a cache (the texts, the parameters, the `EvalContext` strings and
/// the entries): 64 MiB.
pub(crate) const MAX_BYTES: usize = 64 << 20;

/// The biggest entry that a cache keeps: a quarter of [`MAX_BYTES`], so one big text does not
/// push out all the others.
pub(crate) const MAX_ENTRY_BYTES: usize = MAX_BYTES / 4;

/// The script part of a key with no bytecode frame on the stack (a host call from the
/// embedder or from a job).
pub(crate) const NO_SCRIPT: u32 = u32::MAX;

/// The call site of a direct eval: the context that the eval code's closure gets (the caller's
/// current context), the running function and the position operand of
/// `ResolvePossiblyDirectEval`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EvalSite {
    pub context: u64,
    pub function: u64,
    pub position: u64,
}

impl EvalSite {
    /// The site of a direct eval whose closure gets `context`, run by `function` at the
    /// position operand `position`.
    pub(crate) fn new(context: u64, function: u64, position: u64) -> EvalSite {
        EvalSite {
            context,
            function,
            position,
        }
    }
}

/// A compile result of `Cx::compile_cached`: the unit, and after a miss the key (borrowed from
/// the caller's frame) to keep with the unit's index once it is loaded (`Cx::load_kept`). The
/// key is copied only then, by [`keep`], after its size check: so not across the
/// `newTarget.prototype` lookup of `Function()` (a proxy trap may run `Function()` again).
pub(crate) struct Compiled<'a> {
    pub unit: VerifiedUnit,
    pub keep: Option<Key<'a>>,
    /// (SHIM-TOSTRING) The lone surrogates of the unit's source for [`LoadedUnit::lone`]
    /// (`abi/script.rs` `lone_units`): `None` unless the text held one. Not part of the key:
    /// a hit shares the list of the kept unit ([`get`]), which the same text gave.
    ///
    /// [`LoadedUnit::lone`]: crate::unit::LoadedUnit::lone
    pub lone: Option<Rc<[crate::unit::LoneUnit]>>,
    /// (A1 EVAL-LAZY) The record of a lazy unit (`LoadedUnit::lazy`): `Some` when
    /// the lazy hook gave a lazy unit, or a hit copied one.
    pub lazy: Option<crate::lazy_eval::LazyRecord>,
}

/// The (unit index, function id) of the running closure `function` of a direct eval, or
/// ([`NO_SCRIPT`], `u32::MAX`) if it is not a bytecode function (`ResolvePossiblyDirectEval`
/// has checked that it is). Not a GC point.
pub(crate) fn calling_function(function: u64) -> (u32, u32) {
    if !crate::object::is_function(function) {
        return (NO_SCRIPT, u32::MAX);
    }
    let fi = crate::object::function_info(function);
    fi.loaded_unit()
        .map_or((NO_SCRIPT, u32::MAX), |u| (u.index, fi.function_id))
}

/// The form part of a key (the module doc's table).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Form<'a> {
    /// Direct eval: the `EvalContext`, the calling function (unit index, function id) and the
    /// position operand.
    Direct {
        ctx: &'a EvalContext,
        function: (u32, u32),
        position: u64,
    },
    /// Indirect eval (the default `EvalContext`).
    Indirect,
    /// The `Function` constructor family: the kind and the parameter text.
    Function {
        kind: FunctionCtorKind,
        params: &'a str,
    },
}

/// A key to look up (borrowed parts), with its fast fingerprint.
#[derive(Debug)]
pub(crate) struct Key<'a> {
    form: Form<'a>,
    text: &'a str,
    realm: u64,
    script: u32,
    hook: usize,
    finger: u64,
}

impl<'a> Key<'a> {
    /// The key of a compile of `text` in `form`, in the realm `realm` (REALM record bits),
    /// from the script `script` (a unit index or [`NO_SCRIPT`]), with the compiler hook at the
    /// address `hook`.
    pub(crate) fn new(
        form: Form<'a>,
        text: &'a str,
        realm: u64,
        script: u32,
        hook: usize,
    ) -> Key<'a> {
        let mut k = Key {
            form,
            text,
            realm,
            script,
            hook,
            finger: 0,
        };
        k.finger = fast_print(&k);
        k
    }

    /// The bytes that this key counts against [`MAX_BYTES`] when it is kept: its texts and
    /// strings and the entry (D: no allocator overhead). Read before any copy.
    fn bytes(&self) -> usize {
        let form = match self.form {
            Form::Direct { ctx, .. } => {
                let names = |v: &Vec<String>| {
                    v.iter().map(String::len).sum::<usize>() + v.len() * size_of::<String>()
                };
                names(&ctx.private_names)
                    + names(&ctx.private_methods)
                    + names(&ctx.private_accessors)
                    + names(&ctx.private_static)
            }
            Form::Indirect => 0,
            Form::Function { params, .. } => params.len(),
        };
        size_of::<Entry>() + self.text.len() + form
    }

    /// The owned form of the key, to keep after the load ([`EvalCache::keep`] only).
    /// `in_unit`: the text is the source of the entry's unit.
    fn to_kept(&self, in_unit: bool) -> Kept {
        #[cfg(test)]
        COPIES.set(COPIES.get() + 1);
        Kept {
            form: match self.form {
                Form::Direct {
                    ctx,
                    function,
                    position,
                } => OwnedForm::Direct {
                    ctx: ctx.clone(),
                    function,
                    position,
                },
                Form::Indirect => OwnedForm::Indirect,
                Form::Function { kind, params } => OwnedForm::Function {
                    kind,
                    params: params.into(),
                },
            },
            text: if in_unit {
                KeptText::Unit
            } else {
                KeptText::Own(self.text.into())
            },
            text_len: self.text.len(),
            realm: self.realm,
            script: self.script,
            hook: self.hook,
            finger: self.finger,
            full: Cell::new(None),
        }
    }
}

/// The text of a kept key.
#[derive(Debug)]
enum KeptText {
    Own(Box<str>),
    /// The embedded source of the entry's unit.
    Unit,
}

/// The owned form part of a kept key.
#[derive(Debug)]
enum OwnedForm {
    Direct {
        ctx: EvalContext,
        function: (u32, u32),
        position: u64,
    },
    Indirect,
    Function {
        kind: FunctionCtorKind,
        params: Box<str>,
    },
}

/// A key with owned parts: what an entry holds.
#[derive(Debug)]
struct Kept {
    form: OwnedForm,
    text: KeptText,
    text_len: usize,
    realm: u64,
    script: u32,
    hook: usize,
    /// [`fast_print`].
    finger: u64,
    /// [`full_print`], once a lookup needed it.
    full: Cell<Option<u64>>,
}

/// The units whose sources are texts of kept keys ([`KeptText::Unit`]): `Runtime::units`.
trait Sources {
    fn source(&self, unit: u32) -> Option<&str>;
}

impl Sources for [KBox<LoadedUnit>] {
    fn source(&self, unit: u32) -> Option<&str> {
        self.get(unit as usize)?.unit.source.as_deref()
    }
}

impl Kept {
    /// The borrowed form of this key, with its text `text`.
    fn as_key<'a>(&'a self, text: &'a str) -> Key<'a> {
        Key {
            form: match &self.form {
                OwnedForm::Direct {
                    ctx,
                    function,
                    position,
                } => Form::Direct {
                    ctx,
                    function: *function,
                    position: *position,
                },
                OwnedForm::Indirect => Form::Indirect,
                OwnedForm::Function { kind, params } => Form::Function {
                    kind: *kind,
                    params,
                },
            },
            text,
            realm: self.realm,
            script: self.script,
            hook: self.hook,
            finger: self.finger,
        }
    }

    /// Every part but the text is that of `k`, and the text can be: the fast fingerprint and the
    /// length are equal.
    fn may_be(&self, k: &Key<'_>) -> bool {
        self.finger == k.finger
            && self.realm == k.realm
            && self.script == k.script
            && self.hook == k.hook
            && self.text_len == k.text.len()
            && match (&self.form, &k.form) {
                (
                    OwnedForm::Direct {
                        ctx,
                        function,
                        position,
                    },
                    Form::Direct {
                        ctx: c,
                        function: f,
                        position: p,
                    },
                ) => function == f && position == p && ctx == *c,
                (OwnedForm::Indirect, Form::Indirect) => true,
                (
                    OwnedForm::Function { kind, params },
                    Form::Function {
                        kind: kd,
                        params: ps,
                    },
                ) => kind == kd && params.len() == ps.len(),
                _ => false,
            }
    }

    /// The text of the key.
    fn text<'a>(&'a self, unit: u32, sources: &'a (impl Sources + ?Sized)) -> Option<&'a str> {
        match &self.text {
            KeptText::Own(t) => Some(t),
            KeptText::Unit => sources.source(unit),
        }
    }

    /// The texts are those of `k` (the other half of [`Kept::may_be`]).
    fn has_texts(&self, text: &str, k: &Key<'_>) -> bool {
        let params = match (&self.form, &k.form) {
            (OwnedForm::Function { params, .. }, Form::Function { params: ps, .. }) => {
                same_text(params, ps)
            }
            _ => true,
        };
        params && same_text(text, k.text)
    }
}

/// The entries of one fast fingerprint that a lookup compares without the full fingerprint.
const FEW: usize = 2;

/// The keyed process hash ([`crate::string::sip13_bytes`]: SipHash-1-3 with the per-process
/// key; R20 section 7, the text is JS input) of [`FingerInput`]: the parts of a key that are
/// cheap to read, and a keyed hash of each text ([`Print`]). The realm is not an input: it is a
/// cell address, which H12-Q2 keeps out of a hash; [`Kept::may_be`] compares it for equality
/// only. Two keys with another fingerprint differ; two with the same are compared in full, so a
/// collision costs a compare, never a wrong unit.
///
/// This is the fast one: it reads at most 3 x [`WINDOW`] bytes of a text.
fn fast_print(k: &Key<'_>) -> u64 {
    crate::string::sip13_bytes(FingerInput::of(k, Print::Fast).bytes())
}

/// The fingerprint of the whole texts (about 0.3 ms per MB): texts that differ anywhere have
/// other ones, unless the keyed hash collides.
fn full_print(k: &Key<'_>) -> u64 {
    crate::string::sip13_bytes(FingerInput::of(k, Print::Full).bytes())
}

/// What a fingerprint reads of a text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Print {
    /// The first, the middle and the last [`WINDOW`] bytes; a text of 3 windows or less whole.
    Fast,
    /// Every byte.
    Full,
}

const WINDOW: usize = 64;

/// The most bytes of a [`FingerInput`]: 2 texts (the parameters and the body) of 8 + 8 bytes
/// each (the length and the hash), and 32 for the other parts.
const FINGER_BYTES: usize = 2 * (8 + 8) + 32;

/// The input of a fingerprint: the form (for a direct eval: a tag, strict, in a function, the
/// calling function, the position; indirect: a tag; `Function()`: a tag, the kind and the
/// parameters), the script, the hook, then the text. A text is its length and the keyed
/// process hash of what the [`Print`] reads. On the stack.
struct FingerInput {
    buf: [u8; FINGER_BYTES],
    len: usize,
    print: Print,
}

impl FingerInput {
    /// The input of the key `k` (no realm).
    fn of(k: &Key<'_>, print: Print) -> FingerInput {
        let mut f = FingerInput {
            buf: [0; FINGER_BYTES],
            len: 0,
            print,
        };
        match k.form {
            Form::Direct {
                ctx,
                function,
                position,
            } => {
                f.eat(&[0, u8::from(ctx.strict), u8::from(ctx.in_function)]);
                f.eat(&function.0.to_le_bytes());
                f.eat(&function.1.to_le_bytes());
                f.eat(&position.to_le_bytes());
            }
            Form::Indirect => f.eat(&[1]),
            Form::Function { kind, params } => {
                f.eat(&[2, kind as u8]);
                f.text(params);
            }
        }
        f.eat(&k.script.to_le_bytes());
        f.eat(&(k.hook as u64).to_le_bytes());
        f.text(k.text);
        f
    }

    fn eat(&mut self, bytes: &[u8]) {
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }

    fn text(&mut self, t: &str) {
        let b = t.as_bytes();
        self.eat(&(b.len() as u64).to_le_bytes());
        let hash = if self.print == Print::Full || b.len() <= 3 * WINDOW {
            crate::string::sip13_bytes(b)
        } else {
            let mut windows = [0; 3 * WINDOW];
            let starts = [0, b.len() / 2 - WINDOW / 2, b.len() - WINDOW];
            for (w, start) in windows.as_chunks_mut::<WINDOW>().0.iter_mut().zip(starts) {
                w.copy_from_slice(&b[start..start + WINDOW]);
            }
            crate::string::sip13_bytes(&windows)
        };
        self.eat(&hash.to_le_bytes());
    }

    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// One kept compile.
#[derive(Debug)]
struct Entry {
    key: Kept,
    /// The index in `Runtime::units` of the unit that the compile of `key` gave.
    unit: u32,
    /// [`Key::bytes`] of `key`.
    bytes: usize,
    /// The tick of the last use (the eviction takes the smallest).
    used: u64,
}

/// The cache of one isolate.
#[derive(Debug)]
pub(crate) struct EvalCache {
    entries: Vec<Entry>,
    bytes: usize,
    tick: u64,
    max_entries: usize,
    max_bytes: usize,
    max_entry_bytes: usize,
}

impl Default for EvalCache {
    fn default() -> EvalCache {
        EvalCache::with_bounds(MAX_ENTRIES, MAX_BYTES, MAX_ENTRY_BYTES)
    }
}

impl EvalCache {
    /// A cache with other bounds (tests).
    fn with_bounds(max_entries: usize, max_bytes: usize, max_entry_bytes: usize) -> EvalCache {
        EvalCache {
            entries: Vec::new(),
            bytes: 0,
            tick: 0,
            max_entries,
            max_bytes,
            max_entry_bytes,
        }
    }

    /// The place of `key` in `entries` (the module doc's rule of the 2 fingerprints).
    fn position(&self, key: &Key<'_>, sources: &(impl Sources + ?Sized)) -> Option<usize> {
        let candidates = || {
            let entries = self.entries.iter().enumerate();
            entries.filter(|(_, e)| e.key.may_be(key))
        };
        let has_texts = |e: &Entry| {
            let text = e.key.text(e.unit, sources);
            text.is_some_and(|t| e.key.has_texts(t, key))
        };
        if candidates().nth(FEW).is_none() {
            return candidates().find(|(_, e)| has_texts(e)).map(|(i, _)| i);
        }
        let full = full_print(key);
        candidates()
            .find(|(_, e)| {
                let print = e.key.full.get().or_else(|| {
                    let text = e.key.text(e.unit, sources)?;
                    Some(full_print(&e.key.as_key(text)))
                });
                e.key.full.set(print);
                print == Some(full) && has_texts(e)
            })
            .map(|(i, _)| i)
    }

    /// The unit index of `key`, or `None`. A hit makes its entry the newest.
    fn find(&mut self, key: &Key<'_>, sources: &(impl Sources + ?Sized)) -> Option<u32> {
        self.tick += 1;
        let i = self.position(key, sources)?;
        let e = &mut self.entries[i];
        e.used = self.tick;
        Some(e.unit)
    }

    /// Keeps a copy of `key` -> `unit` (an entry of the same key goes), then drops the entries
    /// used longest ago while the cache is over a bound. A key over [`MAX_ENTRY_BYTES`] is not
    /// kept: it returns before any copy.
    fn keep(&mut self, key: &Key<'_>, unit: u32, sources: &(impl Sources + ?Sized)) {
        let bytes = key.bytes();
        if bytes > self.max_entry_bytes || bytes > self.max_bytes || self.max_entries == 0 {
            return;
        }
        if let Some(i) = self.position(key, sources) {
            let old = self.entries.swap_remove(i);
            self.bytes -= old.bytes;
        }
        let in_unit = sources
            .source(unit)
            .is_some_and(|text| std::ptr::eq(text, key.text) || text == key.text);
        self.tick += 1;
        self.entries.push(Entry {
            key: key.to_kept(in_unit),
            unit,
            bytes,
            used: self.tick,
        });
        self.bytes += bytes;
        while self.entries.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.used)
                .map(|(i, _)| i)
            else {
                break;
            };
            let e = self.entries.swap_remove(oldest);
            self.bytes -= e.bytes;
        }
    }

    /// Drops the entries whose realm is not `live` (the weak source, after the mark).
    fn sweep(&mut self, live: impl Fn(u64) -> bool) {
        let mut freed = 0;
        self.entries.retain(|e| {
            let keep = live(e.key.realm);
            if !keep {
                freed += e.bytes;
            }
            keep
        });
        self.bytes -= freed;
    }
}

std::thread_local! {
    /// The eval caches of the isolates of this thread, by `Runtime::id` (no other isolate gets
    /// that number; an isolate is not `Send`, H22-Q5). Weak: the isolate's heap owns its cache
    /// (in its weak source), so the cache goes with the heap; a dead entry here is dropped when
    /// the next cache is made. Holds no Value (rule 8).
    static CACHES: RefCell<Vec<(u64, Weak<RefCell<EvalCache>>)>> = const { RefCell::new(Vec::new()) };
}

/// The cache of `rt`'s isolate, if it has one.
fn existing(rt: &Runtime) -> Option<Rc<RefCell<EvalCache>>> {
    CACHES.with_borrow(|t| t.iter().find(|e| e.0 == rt.id).and_then(|e| e.1.upgrade()))
}

/// The cache of `rt`'s isolate; made (with its weak source) if it has none. Not a GC point.
fn get_or_make(rt: &Runtime) -> Rc<RefCell<EvalCache>> {
    if let Some(c) = existing(rt) {
        return c;
    }
    let cache = Rc::new(RefCell::new(EvalCache::default()));
    let held = Rc::clone(&cache);
    rt.heap.add_weak_source(move |w| {
        held.try_borrow_mut()
            .expect("the eval cache is borrowed across a GC point")
            .sweep(|realm| w.is_live(val(realm)));
    });
    CACHES.with_borrow_mut(|t| {
        t.retain(|e| e.1.strong_count() > 0);
        t.push((rt.id, Rc::downgrade(&cache)));
    });
    cache
}

/// What [`get`] gives on a hit.
pub(crate) struct Hit {
    /// A copy of the kept unit.
    pub unit: VerifiedUnit,
    /// Its lone-surrogate list (`LoadedUnit::lone`, SHIM-TOSTRING; shared, not copied).
    pub lone: Option<Rc<[crate::unit::LoneUnit]>>,
    /// (A1 EVAL-LAZY: the key of a lazy hook) For a lazy unit, what its first calls compiled.
    pub reuse: Option<crate::lazy_eval::Reuse>,
}

/// The [`Hit`] kept for `key`, or `None`. Not a GC point.
pub(crate) fn get(rt: &Runtime, key: &Key<'_>) -> Option<Hit> {
    let cache = existing(rt)?;
    let units = rt.units.borrow();
    let unit = cache.borrow_mut().find(key, &units[..])?;
    // Always there: `Runtime::units` only grows (see the module doc).
    let u = units.get(unit as usize)?;
    debug_assert_eq!(u.index, unit);
    Some(Hit {
        unit: u.unit.clone(),
        lone: u.lone.get().cloned(),
        reuse: u.lazy.get().map(|r| r.reuse()),
    })
}

/// Keeps `key` -> the unit at `unit` in `Runtime::units` (after its load and push): the cache
/// copies the key here, after its size check ([`EvalCache::keep`]). Not a GC point.
pub(crate) fn keep(rt: &Runtime, key: &Key<'_>, unit: u32) {
    let units = rt.units.borrow();
    get_or_make(rt).borrow_mut().keep(key, unit, &units[..]);
}

/// The script part of a key for indirect eval and `Function()`: the unit index of the nearest
/// frame that runs bytecode (of a lazy eval code: one index for all its units), or
/// [`NO_SCRIPT`]. Not a GC point.
pub(crate) fn nearest_script(rt: &Runtime) -> u32 {
    let mut f = FrameRef(rt.stack().fp());
    while !f.is_null() {
        if let Some(u) = f.info().loaded_unit() {
            return u.code;
        }
        f = f.caller();
    }
    NO_SCRIPT
}

/// The number of entries and the bytes of `rt`'s cache (tests).
#[cfg(test)]
pub(crate) fn stats(rt: &Runtime) -> (usize, usize) {
    existing(rt).map_or((0, 0), |c| {
        let c = c.borrow();
        (c.entries.len(), c.bytes)
    })
}

/// The texts of `rt`'s cache, the one used longest ago first (tests).
#[cfg(test)]
pub(crate) fn texts(rt: &Runtime) -> Vec<String> {
    existing(rt).map_or_else(Vec::new, |c| {
        let c = c.borrow();
        let mut e: Vec<&Entry> = c.entries.iter().collect();
        e.sort_by_key(|e| e.used);
        let units = rt.units.borrow();
        let text = |e: &&Entry| e.key.text(e.unit, &units[..]).expect("a text").to_owned();
        e.iter().map(text).collect()
    })
}

#[cfg(test)]
std::thread_local! {
    /// The copies of keys ([`Key::to_kept`]) made on this thread (tests).
    static COPIES: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// The copies of keys ([`Key::to_kept`]) made on this thread so far (tests).
#[cfg(test)]
pub(crate) fn copies() -> usize {
    COPIES.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No unit has a source: each entry owns its text.
    const NONE: &[Option<&str>] = &[];

    impl Sources for [Option<&str>] {
        fn source(&self, unit: u32) -> Option<&str> {
            *self.get(unit as usize)?
        }
    }

    impl EvalCache {
        fn find_own(&mut self, key: &Key<'_>) -> Option<u32> {
            self.find(key, NONE)
        }

        fn keep_own(&mut self, key: &Key<'_>, unit: u32) {
            self.keep(key, unit, NONE);
        }
    }

    fn key<'a>(text: &'a str, realm: u64) -> Key<'a> {
        Key::new(Form::Indirect, text, realm, 7, 0x1000)
    }

    #[test]
    fn a_hit_needs_every_part_of_the_key() {
        let mut c = EvalCache::default();
        let ctx = EvalContext {
            direct: true,
            ..EvalContext::default()
        };
        let strict = EvalContext {
            strict: true,
            ..ctx.clone()
        };
        let direct = |ctx, function, position| Form::Direct {
            ctx,
            function,
            position,
        };
        let base = Key::new(direct(&ctx, (3, 1), 40), "x + 1", 0x10, 3, 0x1000);
        c.keep_own(&base, 9);
        assert_eq!(c.find_own(&base), Some(9));
        let others = [
            Key::new(direct(&ctx, (3, 1), 40), "x + 2", 0x10, 3, 0x1000),
            Key::new(direct(&strict, (3, 1), 40), "x + 1", 0x10, 3, 0x1000),
            Key::new(direct(&ctx, (3, 2), 40), "x + 1", 0x10, 3, 0x1000),
            Key::new(direct(&ctx, (3, 1), 41), "x + 1", 0x10, 3, 0x1000),
            Key::new(direct(&ctx, (3, 1), 40), "x + 1", 0x20, 3, 0x1000),
            Key::new(direct(&ctx, (3, 1), 40), "x + 1", 0x10, 4, 0x1000),
            Key::new(direct(&ctx, (3, 1), 40), "x + 1", 0x10, 3, 0x2000),
            Key::new(Form::Indirect, "x + 1", 0x10, 3, 0x1000),
            Key::new(
                Form::Function {
                    kind: FunctionCtorKind::Normal,
                    params: "",
                },
                "x + 1",
                0x10,
                3,
                0x1000,
            ),
        ];
        for k in &others {
            assert_eq!(c.find_own(k), None, "{k:?}");
        }
        let f = |kind, params| Form::Function { kind, params };
        let g = Key::new(f(FunctionCtorKind::Normal, "a,b"), "return a", 1, 2, 3);
        c.keep_own(&g, 11);
        assert_eq!(c.find_own(&g), Some(11));
        for k in [
            Key::new(f(FunctionCtorKind::Generator, "a,b"), "return a", 1, 2, 3),
            Key::new(f(FunctionCtorKind::Normal, "a"), "return a", 1, 2, 3),
            Key::new(f(FunctionCtorKind::Normal, "a,b"), "return b", 1, 2, 3),
        ] {
            assert_eq!(c.find_own(&k), None, "{k:?}");
        }
    }

    /// `n` texts of one length that agree in the 3 windows, so in the fast fingerprint.
    fn same_windows(n: u32) -> Vec<String> {
        let text = |i| format!("{}{i:08}{}", "a".repeat(100), "b".repeat(900));
        (0..n).map(text).collect()
    }

    /// Codex r1 item 3: texts of one length that agree in the first, middle and last 64 bytes and
    /// differ outside them do not hit. From more than [`FEW`] of them on, a lookup compares the
    /// texts of equal full fingerprints only, and hashes each kept text once.
    #[test]
    fn texts_that_differ_only_outside_the_windows_do_not_hit() {
        let texts = same_windows(6);
        let keys: Vec<Key<'_>> = texts.iter().map(|t| key(t, 1)).collect();
        assert!(keys.iter().all(|k| k.finger == keys[0].finger));
        let full: Vec<u64> = keys.iter().map(full_print).collect();
        let mut c = EvalCache::default();
        for (i, k) in keys.iter().enumerate().take(5) {
            assert_eq!(c.find_own(k), None);
            c.keep_own(k, i as u32);
            for (j, k) in keys.iter().enumerate().take(i + 1) {
                assert_eq!(c.find_own(k), Some(j as u32));
            }
        }
        assert_eq!(c.find_own(&keys[5]), None);
        // The miss hashed each kept text; a wrong print would be used, so it is not made again.
        let kept: Vec<_> = c.entries.iter().map(|e| e.key.full.get()).collect();
        assert_eq!(kept, full[..5].iter().map(|&p| Some(p)).collect::<Vec<_>>());
        c.entries[2].key.full.set(Some(0));
        assert_eq!(c.find_own(&keys[2]), None);
        // Few entries: no full fingerprint.
        let mut c = EvalCache::default();
        for (i, k) in keys.iter().enumerate().take(FEW) {
            c.keep_own(k, i as u32);
            assert_eq!(c.find_own(k), Some(i as u32));
        }
        assert_eq!(c.find_own(&keys[5]), None);
        assert!(c.entries.iter().all(|e| e.key.full.get().is_none()));
    }

    /// A text that is its unit's source is not copied: the entry reads it there. It hits, misses
    /// and counts as an entry with a copy does, also by the full fingerprints.
    #[test]
    fn a_text_in_its_unit_is_not_copied() {
        let texts = same_windows(5);
        let mut sources: Vec<Option<&str>> = texts.iter().map(|t| Some(&**t)).collect();
        // Unit 3 has no source, and unit 4 another text (`Function()`).
        sources[3] = None;
        sources[4] = Some("(function anonymous() {})");
        let mut c = EvalCache::default();
        for (i, t) in texts.iter().enumerate() {
            c.keep(&key(t, 1), i as u32, &sources[..]);
            let own = matches!(c.entries[i].key.text, KeptText::Own(_));
            assert_eq!(own, i > 2, "{i}");
            assert_eq!(c.entries[i].bytes, key(t, 1).bytes());
            for (j, t) in texts.iter().enumerate() {
                let hit = (j <= i).then_some(j as u32);
                assert_eq!(c.find(&key(t, 1), &sources[..]), hit, "{j} of {i}");
            }
        }
        // The same key with another unit: its entry goes.
        c.keep(&key(&texts[0], 1), 1, &sources[..]);
        assert_eq!(c.entries.len(), 5);
        assert_eq!(c.find(&key(&texts[0], 1), &sources[..]), Some(1));
    }

    /// H12-Q2 (a) and R20 section 7: the fingerprint is the keyed process hash of its input,
    /// and the realm (a cell address) is not in that input; it is compared for equality only.
    /// A text goes in as its length and the keyed hash of its windows or of all its bytes. For
    /// each form, with a
    /// short text and a long one. The asserts hold for any process key, so the test does not
    /// set `EP9_HASH_SEED`.
    #[test]
    fn the_fingerprint_is_keyed_and_reads_no_realm() {
        use crate::string::testing;
        let ctx = EvalContext {
            direct: true,
            ..EvalContext::default()
        };
        // Long: another byte in each window.
        let long = format!("{}{}{}", "x".repeat(400), "y".repeat(200), "z".repeat(400));
        let windows = [&long[..64], &long[468..532], &long[936..]].concat();
        let forms = [
            Form::Direct {
                ctx: &ctx,
                function: (3, 1),
                position: 40,
            },
            Form::Indirect,
            Form::Function {
                kind: FunctionCtorKind::Normal,
                params: "a,b",
            },
        ];
        let keys = testing::keys();
        let other = (keys.0 ^ 1, keys.1);
        for form in forms {
            for text in ["x + 1", long.as_str()] {
                let a = Key::new(form, text, 0x100, 3, 0x1000);
                let b = Key::new(form, text, 0x200, 3, 0x1000);
                for (print, read, finger) in [
                    (
                        Print::Fast,
                        if text == long { &windows } else { text },
                        a.finger,
                    ),
                    (Print::Full, text, full_print(&a)),
                ] {
                    let input = FingerInput::of(&a, print);
                    let of_b = FingerInput::of(&b, print);
                    assert_eq!(input.bytes(), of_b.bytes(), "no realm");
                    assert!(!input.bytes().is_empty() && input.len <= FINGER_BYTES);
                    let hash = testing::sip13_latin1(keys, read.as_bytes());
                    let tail = [(text.len() as u64).to_le_bytes(), hash.to_le_bytes()].concat();
                    assert!(input.bytes().ends_with(&tail), "the text, keyed");
                    let keyed = |keys| testing::sip13_latin1(keys, input.bytes());
                    assert_eq!(finger, keyed(keys), "keyed");
                    assert_ne!(finger, keyed(other));
                }
                assert_eq!(a.finger, b.finger);
                let mut c = EvalCache::default();
                c.keep_own(&a, 3);
                assert_eq!(c.find_own(&b), None, "another realm: a miss");
                assert_eq!(c.find_own(&a), Some(3));
            }
        }
    }

    /// Codex r1 item 2: a key is measured before any copy ([`Key::bytes`] for each form, the
    /// same as the copy's), and `keep` of a key over the entry bound makes no copy and keeps
    /// nothing; at the bound it makes one copy.
    #[test]
    fn a_key_is_measured_before_any_copy() {
        let ctx = EvalContext {
            direct: true,
            private_names: vec!["#a".into(), "#bc".into()],
            private_methods: vec!["#m".into()],
            ..EvalContext::default()
        };
        let (entry, string) = (size_of::<Entry>(), size_of::<String>());
        let forms = [
            (
                Form::Direct {
                    ctx: &ctx,
                    function: (3, 1),
                    position: 40,
                },
                (2 + 3 + 2 * string) + (2 + string),
            ),
            (Form::Indirect, 0),
            (
                Form::Function {
                    kind: FunctionCtorKind::Normal,
                    params: "a,b",
                },
                3,
            ),
        ];
        for (form, form_bytes) in forms {
            let k = Key::new(form, "x + 1", 1, 2, 3);
            let want = entry + 5 + form_bytes;
            assert_eq!(k.bytes(), want, "{k:?}");
            let made = copies();
            let kept = k.to_kept(false);
            assert_eq!(kept.as_key(k.text).bytes(), want, "{k:?}");
            assert_eq!(copies(), made + 1);
            // Over the entry bound: no copy, no entry.
            let mut c = EvalCache::with_bounds(64, usize::MAX, want - 1);
            let made = copies();
            c.keep_own(&k, 0);
            assert_eq!((copies(), c.entries.len(), c.bytes), (made, 0, 0), "{k:?}");
            // At the bound: one copy, one entry.
            let mut c = EvalCache::with_bounds(64, usize::MAX, want);
            c.keep_own(&k, 0);
            assert_eq!((copies(), c.entries.len(), c.bytes), (made + 1, 1, want));
            assert_eq!(c.find_own(&k), Some(0));
        }
    }

    #[test]
    fn the_bounds_hold_and_the_oldest_use_goes_first() {
        let texts: Vec<String> = (0..6).map(|i| format!("text {i}")).collect();
        let per = key(&texts[0], 1).bytes();
        // 4 entries at most.
        let mut c = EvalCache::with_bounds(4, usize::MAX, usize::MAX);
        for (i, t) in texts.iter().enumerate().take(4) {
            c.keep_own(&key(t, 1), i as u32);
        }
        // Use 0 again: 1 is now the oldest.
        assert_eq!(c.find_own(&key(&texts[0], 1)), Some(0));
        c.keep_own(&key(&texts[4], 1), 4);
        assert_eq!(c.entries.len(), 4);
        assert_eq!(c.find_own(&key(&texts[1], 1)), None);
        for i in [0, 2, 3, 4] {
            assert_eq!(c.find_own(&key(&texts[i], 1)), Some(i as u32));
        }
        // A byte bound of 2 entries.
        let mut c = EvalCache::with_bounds(64, 2 * per, usize::MAX);
        for (i, t) in texts.iter().enumerate().take(3) {
            c.keep_own(&key(t, 1), i as u32);
        }
        assert_eq!((c.entries.len(), c.bytes), (2, 2 * per));
        assert_eq!(c.find_own(&key(&texts[0], 1)), None);
        // An entry over the entry bound is not kept.
        let mut c = EvalCache::with_bounds(64, usize::MAX, per - 1);
        c.keep_own(&key(&texts[0], 1), 0);
        assert_eq!((c.entries.len(), c.bytes), (0, 0));
        // The same key again replaces its entry.
        let mut c = EvalCache::default();
        c.keep_own(&key(&texts[0], 1), 0);
        c.keep_own(&key(&texts[0], 1), 5);
        assert_eq!((c.entries.len(), c.bytes), (1, per));
        assert_eq!(c.find_own(&key(&texts[0], 1)), Some(5));
    }

    #[test]
    fn the_sweep_drops_the_entries_of_dead_realms() {
        let mut c = EvalCache::default();
        c.keep_own(&key("a", 0x100), 0);
        c.keep_own(&key("b", 0x200), 1);
        c.keep_own(&key("c", 0x100), 2);
        let per = key("a", 1).bytes();
        c.sweep(|r| r != 0x100);
        assert_eq!((c.entries.len(), c.bytes), (1, per));
        assert_eq!(c.find_own(&key("b", 0x200)), Some(1));
        assert_eq!(c.find_own(&key("a", 0x100)), None);
    }
}
