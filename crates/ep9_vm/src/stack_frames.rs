//! The frames of an error as data: V8's stack trace API, for a host that asks for it
//! (`abi/stack.rs`, HH-12). An isolate that nobody asked keeps the text of `error.rs` in an own data
//! property, as before.
//!
//! ```text
//!  new Error() / a throw of the VM / Error.captureStackTrace(o, f)
//!      frames(): the walk of `error::each_frame`      no JS, no text, no line table
//!      ─► one ELEMENTS cell (below) in the 2 internal slots of the error, or in a private field of o
//!      ─► own accessor `stack`: the pair of the realm (V8: one pair per realm)
//!  first read of `stack`  ─► the getter of the host ─► Frame::read(): names, places, eval origins
//!      ─► the host stores the value; the frames go
//! ```
//!
//! The cell ([`cellf`]): `[count or VALUE, unit, offset, ...]`. After a read or a write: `[VALUE, unit,
//! offset, the value]`. Else 2 words for each frame, and 1 to 4 more that its [`flag`] bits name:
//!
//! ```text
//!   FunctionInfo (native word)
//!   flags << 32 | the bytecode offset (the bits of a double)
//!   NAMED   the own `name` of the function, if it is not the one that it was compiled with
//!   TYPED   what the class of the receiver was: the FunctionInfo of its constructor, a string (a
//!           @@toStringTag), or an int32 ([`TYPES`])
//!   METHOD  the name of the property of the receiver that has the function, if it is not its own name
//!   HELD    the function and the receiver, only for sloppy code while the program has its own
//!           `Error.prepareStackTrace` (of the realm of the error or of the main realm)
//! ```
//!
//! What the cell keeps alive: at most strings, that is names. A FunctionInfo and a unit live as long as the
//! isolate, whatever an error does. A frame keeps no function, no receiver and no context, except with HELD:
//! `CallSite.getThis` and `getFunction` give them, and V8 gives them for sloppy code only. V8 keeps
//! the function and the receiver of EVERY frame until the first read. So here the class of the receiver
//! is read when the error is made, and `getThis` gives undefined if the program sets its
//! `prepareStackTrace` after the error was made.
//!
//! GC: the cell is an ordinary ELEMENTS cell, so each word is traced. [`Words`] holds the words of a walk
//! in an array on the native stack (which the GC scans) or in an ELEMENTS cell, never in a Rust `Vec`.

use core::cell::{Cell, OnceCell, RefCell};
use core::ops::Range;
use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;

use ep9_bytecode::{CodeKind, Constant, FunctionId, FunctionKind, Opcode};
use ep9_heap::Heap;

use crate::abi::StackHooks;
use crate::error::{self, FrameRef};
use crate::external_ref::ExternalRef;
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits, int32_of};
use crate::function_info::FunctionInfo;
use crate::interp::Cx;
use crate::kinds::{self, cell_kind};
use crate::object::{self, attr, elems, err, genf, realmf};
use crate::props;
use crate::runtime::{Atom, ErrorKind, Runtime, Site, val};
use crate::site_text::Place;
use crate::symbol::{self, WellKnownSymbol};
use crate::unit::LoadedUnit;
use crate::{accessor, atoms, generator, jobs, property, string};

/// The words at the start of the cell.
mod cellf {
    /// The count of frames (int32), or [`VALUE`].
    pub const COUNT: usize = 0;
    /// The place of the error for a report: the unit (int32, undefined: none) and the source offset.
    pub const UNIT: usize = 1;
    pub const OFFSET: usize = 2;
    /// The first frame, or the value of `stack`.
    pub const DATA: usize = 3;
    /// COUNT of a cell with the value of `stack` in place of frames.
    pub const VALUE: i32 = -1;
}

/// What a frame is, in the second word of it (20 bits).
pub(crate) mod flag {
    pub const CONSTRUCT: u32 = 1;
    /// No receiver, the global object, or the code of a script, a module or an eval.
    pub const TOPLEVEL: u32 = 2;
    /// A frame that waits in an `await`: the offset is the id of its suspend point.
    pub const ASYNC: u32 = 4;
    /// A built-in function: no place.
    pub const BUILTIN: u32 = 8;
    pub const NAMED: u32 = 16;
    pub const TYPED: u32 = 32;
    pub const HELD: u32 = 64;
    /// The receiver finds the function under its own name.
    pub const OWN_NAME: u32 = 128;
    /// `Promise.all`, `allSettled` or `any` waits: no function, the offset is the index.
    pub const ALL: u32 = 256;
    pub const ALL_SETTLED: u32 = 512;
    pub const ANY: u32 = 1024;
    pub const METHOD: u32 = 4096;
    /// The search for METHOD looked at everything.
    pub const SEARCHED: u32 = 8192;
    /// The code of the static fields and blocks of a class.
    pub const STATIC: u32 = 16384;
    /// The step of a generator (`next`, `return` or `throw`: the offset) that a loop made with no call.
    pub const STEP: u32 = 2048;
    pub const COMBINATOR: u32 = ALL | ALL_SETTLED | ANY;
}

/// The names of [`flag::TYPED`] words that are int32s.
const TYPES: [&str; 9] = [
    "Object",
    "Proxy",
    "Arguments",
    "Function",
    "String",
    "Number",
    "Boolean",
    "Symbol",
    "BigInt",
];
const T_OBJECT: i32 = 0;
const T_PROXY: i32 = 1;
const T_ARGUMENTS: i32 = 2;
const T_FUNCTION: i32 = 3;
const T_STRING: i32 = 4;
const T_NUMBER: i32 = 5;
const T_BOOLEAN: i32 = 6;
const T_SYMBOL: i32 = 7;
const T_BIGINT: i32 = 8;

/// The keys of the stack API. Roots of the isolate.
#[derive(Default)]
struct Keys {
    /// A private name: on an %Error% the accessor pair of `stack` in its realm.
    pair: Cell<u64>,
    /// A private name: on an object that is no error the cell of its frames.
    frames: Cell<u64>,
    /// The atoms `stackTraceLimit` and `prepareStackTrace`.
    limit: Cell<u64>,
    prepare: Cell<u64>,
    /// The %Error% of the realm that turned the API on first: an error of another realm asks its
    /// `prepareStackTrace` too.
    main: Cell<u64>,
}

impl Keys {
    fn all(&self) -> [&Cell<u64>; 5] {
        [
            &self.pair,
            &self.frames,
            &self.limit,
            &self.prepare,
            &self.main,
        ]
    }
}

/// The stack API of an isolate: off until a host asks for it ([`turn_on`]).
#[derive(Default)]
pub(crate) struct StackApi {
    on: Cell<bool>,
    keys: Rc<Keys>,
    hooks: Cell<Option<StackHooks>>,
    /// The last places that a program read.
    places: Places,
    /// The answers of [`StackHooks::place`] that cost a parse: all of them, so a place never changes.
    parsed: RefCell<HashMap<Place, Option<u32>>>,
}

/// Where a trace shows an instruction.
#[derive(Clone, Copy)]
struct Shown {
    /// The source offset.
    offset: u32,
    /// Line and column. `None`: the unit has no source text.
    at: Option<(u32, u32)>,
}

type Slot = Cell<(Place, Option<Shown>)>;

/// The last places: each one has its own slot, which another one can take. A miss costs a write only, so a
/// program that reads more places than slots is not slower than without the table.
#[derive(Default)]
struct Places {
    /// Empty until the first read. (No unit has the index `u32::MAX`.)
    slots: OnceCell<Box<[Slot]>>,
}

impl Places {
    const BITS: u32 = 11;

    fn slot(&self, (unit, function, offset): Place) -> &Slot {
        let free = ((u32::MAX, 0, 0), None);
        let slots = self
            .slots
            .get_or_init(|| vec![Cell::new(free); 1 << Self::BITS].into());
        let mix = |h: u64, n: u32| (h ^ u64::from(n)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let hash = mix(mix(mix(0, unit), function).rotate_left(29), offset);
        &slots[(hash >> (64 - Self::BITS)) as usize]
    }
}

/// The place that a trace shows for the bytecode offset `offset` of `fi`.
fn shown(rt: &Runtime, fi: &FunctionInfo, offset: u32) -> Option<Shown> {
    let u = fi.loaded_unit()?;
    let api = &rt.stack_api;
    let key = (u.index, fi.function_id, offset);
    let slot = api.places.slot(key);
    let (known, answer) = slot.get();
    if known == key {
        return answer;
    }
    let shown = fi.source_offset(offset).map(|table| {
        let offset = moved(api, u, key).unwrap_or(table);
        Shown {
            offset,
            at: whole(rt, u).line_column(offset),
        }
    });
    slot.set((key, shown));
    shown
}

/// The most answers of [`StackHooks::place`] that cost a parse, in the life of an isolate: 20 us each.
const MOST_PARSES: usize = 4096;

/// The source offset for a place whose column is not the one of the position table.
fn moved(api: &StackApi, u: &LoadedUnit, key: Place) -> Option<u32> {
    let hook = api.hooks.get()?.place;
    let (_, function, offset) = key;
    if let Some(known) = hook(&u.unit, FunctionId(function), offset, false) {
        return known;
    }
    let mut parsed = api.parsed.borrow_mut();
    if let Some(&known) = parsed.get(&key) {
        return known;
    }
    if parsed.len() >= MOST_PARSES {
        return None;
    }
    let place = hook(&u.unit, FunctionId(function), offset, true).flatten();
    parsed.insert(key, place);
    place
}

impl StackApi {
    /// Whether errors keep frames in place of a text.
    #[inline(always)]
    pub fn is_on(&self) -> bool {
        self.on.get()
    }

    pub fn new(heap: &Heap) -> StackApi {
        let api = StackApi::default();
        let keys = Rc::clone(&api.keys);
        for k in keys.all() {
            k.set(UNDEFINED);
        }
        heap.add_root_source(move |t| {
            for k in keys.all() {
                t.visit_bits(k.get());
            }
        });
        api
    }
}

/// Gives the errors of the current realm the accessor `stack` with `get` and `set`, and turns the stack
/// API on for the isolate. GC point.
pub(crate) fn turn_on(rt: &Runtime, get: u64, set: u64, hooks: StackHooks) {
    let keys = &rt.stack_api.keys;
    if !rt.stack_api.on.get() {
        let name = atoms::intern_str(rt, "#.stack-accessor");
        keys.pair.set(symbol::new_private(rt, name));
        let name = atoms::intern_str(rt, "#.stack-frames");
        keys.frames.set(symbol::new_private(rt, name));
        keys.limit.set(atoms::intern_str(rt, "stackTraceLimit"));
        keys.prepare.set(atoms::intern_str(rt, "prepareStackTrace"));
        keys.main.set(error_constructor(rt));
    }
    let pair = accessor::new_pair(rt, get, set);
    let error = error_constructor(rt);
    props::own_define(
        rt,
        error,
        keys.pair.get(),
        pair,
        attr::ACCESSOR | attr::CONFIGURABLE,
    );
    rt.stack_api.hooks.set(Some(hooks));
    rt.stack_api.on.set(true);
}

/// %Error% of the current realm.
fn error_constructor(rt: &Runtime) -> u64 {
    crate::builtins::intrinsic(rt, crate::builtins::IntrinsicId::Error)
}

// ---- the capture ---------------------------------------------------------------------------------

/// The words of the frames of one walk.
struct Words {
    first: [u64; Words::FIRST],
    len: usize,
    /// An ELEMENTS cell with all words, if they do not fit into `first`.
    more: u64,
}

impl Words {
    /// 10 frames (the default limit) with one more word each, and some.
    const FIRST: usize = 40;

    fn new() -> Words {
        Words {
            first: [UNDEFINED; Words::FIRST],
            len: 0,
            more: UNDEFINED,
        }
    }

    /// GC point if the words do not fit any more.
    #[inline(always)]
    fn push(&mut self, rt: &Runtime, v: u64) {
        if let Some(place) = self.first.get_mut(self.len)
            && self.more == UNDEFINED
        {
            *place = v;
        } else {
            self.push_more(rt, v);
        }
        self.len += 1;
    }

    #[cold]
    #[inline(never)]
    fn push_more(&mut self, rt: &Runtime, v: u64) {
        let room = match self.more {
            UNDEFINED => 0,
            cell => object::list_len(cell),
        };
        if self.len == room || room == 0 {
            // GC point: the words are in `first` (on this stack) or in the old cell.
            let new = object::new_list(rt, (self.len * 2).max(4 * Words::FIRST), UNDEFINED);
            for i in 0..self.len {
                object::list_set(rt, new, i, self.get(i));
            }
            self.more = new;
        }
        object::list_set(rt, self.more, self.len, v);
    }

    fn get(&self, i: usize) -> u64 {
        match self.more {
            UNDEFINED => self.first[i],
            cell => object::list_get(cell, i),
        }
    }
}

/// The frames that a capture leaves out at the top.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Skip {
    None,
    /// All frames above the first one of this function, and that one. With no such frame: all.
    Until(u64),
}

impl Skip {
    /// Whether an async line of the function `f` stays away: each one down to the first of `Until`, and that one.
    fn leaves_out(&mut self, f: u64) -> bool {
        let Skip::Until(until) = *self else {
            return false;
        };
        if f == until {
            *self = Skip::None;
        }
        true
    }

    /// For the error that the function of the top frame makes with the new.target `nt`: the frames down to
    /// `nt`, or to the function if it was called. If the function is no constructor: none.
    pub fn constructor(rt: &Runtime, nt: u64) -> Skip {
        if !rt.stack_api.is_on() {
            return Skip::None;
        }
        let top = FrameRef(rt.stack().fp());
        // A proxy or a bound function has no frame, so as new.target it names none: then only the constructor
        // itself has no line (V8: SKIP_FIRST in place of SKIP_UNTIL_SEEN).
        if kinds::is_function(nt) {
            Skip::Until(nt)
        } else if top.is_null() || top.info().host.is_none() || !top.info().is_constructor() {
            Skip::None
        } else if top.is_construct() && kinds::is_function(top.new_target()) {
            Skip::Until(top.new_target())
        } else {
            Skip::Until(top.callee())
        }
    }
}

struct Walk {
    words: Words,
    count: usize,
    limit: usize,
    site: Option<Site>,
    /// The frames keep their function and receiver ([`flag::HELD`]): no frame of strict code or of a built-in
    /// function came yet.
    hold: bool,
    /// The last frame wants the place of its call ([`Frame::method_name`]).
    open: bool,
    /// The frame that is added now was called by bytecode, not by a host or a built-in function.
    called: bool,
    /// The last receiver, its type word, the last function and what [`method_of`] gave for them: a
    /// recursion has the same ones in each frame.
    last: (u64, u64),
    last_method: (u64, Method),
}

impl Walk {
    #[inline(always)]
    fn is_full(&self) -> bool {
        self.count >= self.limit
    }

    #[inline(always)]
    fn put(&mut self, rt: &Runtime, info: u64, flags: u32, offset: u32) {
        self.words.push(rt, info);
        self.words
            .push(rt, number_word(u64::from(flags) << 32 | u64::from(offset)));
        self.count += 1;
    }

    /// Adds a frame of the function `f` with the info `fi`.
    #[inline(always)]
    fn function(
        &mut self,
        rt: &Runtime,
        fi: &FunctionInfo,
        f: u64,
        receiver: u64,
        mut flags: u32,
        offset: u32,
    ) {
        let kind_is_code = is_code(fi);
        let is_function = kinds::is_function(f);
        let (mut ty, mut name, mut method) = (UNDEFINED, UNDEFINED, UNDEFINED);
        if is_function {
            let (value, own) = own_name(rt, f, fi);
            if own {
                name = value;
                flags |= flag::NAMED;
            }
            if flags & flag::CONSTRUCT == 0 {
                if !kind_is_code && !is_top(f, receiver) && self.last.0 != receiver {
                    self.last = (receiver, type_word(rt, receiver));
                    self.last_method.0 = HOLE;
                }
                // (undefined: a global object)
                if kind_is_code || is_top(f, receiver) || self.last.1 == UNDEFINED {
                    flags |= flag::TOPLEVEL;
                } else {
                    ty = self.last.1;
                    flags |= flag::TYPED;
                    // (a built-in function with no name, as `EventEmitter.setMaxListeners` of node:events,
                    // has the one of its property)
                    if flags & flag::BUILTIN != 0 && value != rt.atom(Atom::Empty) {
                        flags |= flag::OWN_NAME;
                    } else {
                        if self.last_method.0 != f {
                            let method = method_of(rt, receiver, value, f, fi, self.called);
                            self.last_method = (f, method);
                        }
                        flags |= match self.last_method.1 {
                            Method::Own => flag::OWN_NAME,
                            Method::Static => flag::OWN_NAME | flag::STATIC,
                            // (the text of the call tells it, if code of the program made the call)
                            Method::Unknown if self.called => 0,
                            Method::Unknown => flag::SEARCHED,
                            Method::None => flag::SEARCHED,
                            Method::Named(name) => {
                                method = name;
                                flag::METHOD
                            }
                        };
                    }
                }
            }
        } else {
            flags |= flag::TOPLEVEL;
        }
        // (V8 hides these two of all frames below one of strict code, too, and a built-in function is strict)
        self.hold &= fi.is_bytecode() && !fi.is_strict();
        let held = self.hold && is_function;
        if held {
            flags |= flag::HELD;
        }
        self.put(rt, info_word(fi), flags, offset);
        let known = flag::OWN_NAME | flag::METHOD | flag::SEARCHED;
        self.open = flags & flag::TYPED != 0 && flags & known == 0;
        if flags & flag::NAMED != 0 {
            self.words.push(rt, name);
        }
        if flags & flag::TYPED != 0 {
            self.words.push(rt, ty);
        }
        if flags & flag::METHOD != 0 {
            self.words.push(rt, method);
        }
        if held {
            // (the code of a script or of an eval has no function that a program can see)
            let f = if kind_is_code { UNDEFINED } else { f };
            self.words.push(rt, f);
            // Before `super()` returns a derived constructor has no `this`.
            let this = if receiver == HOLE {
                UNDEFINED
            } else {
                receiver
            };
            self.words.push(rt, this);
        }
    }
}

/// Whether `fi` is the code of a script, a module or an eval, not a function.
#[inline(always)]
fn is_code(fi: &FunctionInfo) -> bool {
    matches!(
        fi.kind,
        Some(FunctionKind::Script | FunctionKind::Module | FunctionKind::Eval)
    )
}

fn info_word(fi: &FunctionInfo) -> u64 {
    ExternalRef::new(crate::debug::origin(fi)).to_word()
}

/// The FunctionInfo of a word of [`info_word`].
///
/// # Safety
///
/// `word` is one of [`info_word`]. (A FunctionInfo lives as long as its isolate.)
unsafe fn info_of<'a>(word: u64) -> &'a FunctionInfo {
    // SAFETY: the caller's contract.
    unsafe { &*ExternalRef::<FunctionInfo>::from_word(word).get() }
}

/// The number `n` (below 2^49) as a Value: the double with these bits.
#[inline(always)]
fn number_word(n: u64) -> u64 {
    ep9_value::Value::double(f64::from_bits(n)).to_bits()
}

fn number_of(word: u64) -> u64 {
    val(word).as_double().map_or(0, f64::to_bits)
}

/// Whether `receiver` gives no class: V8 calls such a frame a top level one.
#[inline(always)]
fn is_top(f: u64, receiver: u64) -> bool {
    matches!(receiver, UNDEFINED | NULL | HOLE)
        || receiver == object::record_get(object::function_realm(f), realmf::GLOBAL_OBJECT)
        || crate::guard::is_guarded(receiver)
}

/// The name of the function `f`: its own data property `name` if that is a string, else the name that it
/// was compiled with; and whether it is another one than that.
#[inline(always)]
fn own_name(rt: &Runtime, f: u64, fi: &FunctionInfo) -> (u64, bool) {
    let first = match fi.loaded_unit() {
        Some(u) => match u.unit.functions[fi.function_id as usize].name {
            Some(id) => u.string(id.index()),
            None => rt.atom(Atom::Empty),
        },
        // A built-in function: only the property has the string.
        None => UNDEFINED,
    };
    let how = crate::key::Probe::Bits;
    match props::own_get_with(rt, f, rt.atom(Atom::Name), how) {
        Some((v, a)) if a & attr::ACCESSOR == 0 && kinds::is_string(v) => {
            (v, first != UNDEFINED && v != first)
        }
        _ => (first, false),
    }
}

/// The property of the receiver that has the function of a frame (V8 `CallSiteInfo::GetMethodName`).
#[derive(Clone, Copy)]
enum Method {
    /// The one with the name of the function.
    Own,
    /// The code of the static fields and blocks: V8 gives its name.
    Static,
    Named(u64),
    /// There is none, or there are two.
    None,
    /// An object with many properties: the text of the call must tell it.
    Unknown,
}

/// The most properties that [`method_of`] reads, and the most objects of a chain. An error costs the same
/// whatever the receiver is.
const MOST_READ: usize = 48;

/// Whether `receiver` is the class whose fields `fi` makes: then they are the static ones.
fn is_class_of(fi: &FunctionInfo, receiver: u64) -> bool {
    if !kinds::is_function(receiver) {
        return false;
    }
    let class = object::function_info(receiver);
    if !class.is_class_constructor() {
        return false;
    }
    let (Some(u), Some(own)) = (class.loaded_unit(), fi.loaded_unit()) else {
        return false;
    };
    let class = &u.unit.functions[class.function_id as usize];
    let fields = &own.unit.functions[fi.function_id as usize];
    u.code == own.code
        && class.source_start <= fields.source_start
        && fields.source_end <= class.source_end
}

/// The property of `receiver` that has `f`, whose name is `name`. Runs no JS: an object that answers by
/// itself (a proxy, a view) ends the search.
///
/// `called`: bytecode called the function, not a host or a built-in function.
fn method_of(
    rt: &Runtime,
    receiver: u64,
    name: u64,
    f: u64,
    fi: &FunctionInfo,
    called: bool,
) -> Method {
    if fi.kind == Some(FunctionKind::ClassFieldsInitializer) {
        return if is_class_of(fi, receiver) {
            Method::Static
        } else {
            Method::None
        };
    }
    if matches!(fi.kind, Some(FunctionKind::Getter | FunctionKind::Setter)) {
        return Method::Own;
    }
    // The function of a CommonJS file: its receiver is `module.exports`, which does not have it.
    if !called && fi.function_id == 1 && fi.loaded_unit().is_some_and(|u| u.head.get() != 0) {
        return Method::None;
    }
    let start = if kinds::is_object(receiver) {
        receiver
    } else {
        match property::primitive_proto(rt, receiver) {
            Some(p) => p,
            None => return Method::None,
        }
    };
    if kinds::is_string(name) && string::is_atom(name) && name != rt.atom(Atom::Empty) {
        match near_get(rt, start, name) {
            Some((v, a)) if has_function(v, a, |g| g == f) => return Method::Own,
            Some(_) => {}
            None => return Method::Unknown,
        }
    }
    let (mut o, mut found, mut room) = (start, Method::None, MOST_READ);
    while o != NULL {
        let s = crate::shape::shape_of(o);
        let n = props::own_count(o);
        // (each object counts for one more: a chain can be long)
        if crate::exotic::is_hooked(cell_kind(o)) || n >= room {
            return Method::Unknown;
        }
        room -= n + 1;
        let is_dictionary = crate::shape::is_dictionary(s);
        for i in 0..n {
            let (key, v, attrs) = if is_dictionary {
                props::own_entry(o, i)
            } else {
                let d = crate::shape::details_at(s, i);
                if d.attrs() & attr::ENUMERABLE == 0 {
                    continue;
                }
                let v = props::field_get(o, s, usize::from(d.field()));
                (crate::shape::key_at(s, i), v, d.attrs())
            };
            let is_it = attrs & attr::ENUMERABLE != 0 && has_function(v, attrs, |g| g == f);
            // (V8 does not look at the elements; `{ __proto__: { a: f }, a: f }` has one name)
            if is_it && kinds::is_string(key) && crate::key::array_index_of(key).is_none() {
                if matches!(found, Method::Named(other) if other != key) {
                    return Method::None;
                }
                found = Method::Named(key);
            }
        }
        o = object::proto_of(o);
    }
    found
}

/// [`property::stored_get`] that looks at [`MOST_READ`] objects of the chain at most. `None` also if it is longer.
fn near_get(rt: &Runtime, mut o: u64, key: u64) -> Option<(u64, i32)> {
    for _ in 0..MOST_READ {
        let kind = cell_kind(o);
        if crate::exotic::is_hooked(kind) {
            return None;
        }
        match props::own_value_or_proto(rt, o, key, crate::key::Probe::Bits) {
            Ok((HOLE, a)) if a & attr::ACCESSOR == 0 => return None,
            Ok(hit) => return Some(hit),
            Err(_) if property::may_be_exotic(rt, kind, o, key) => return None,
            Err(NULL) => return Some((UNDEFINED, 0)),
            Err(proto) => o = proto,
        }
    }
    None
}

/// Whether a property with the stored value `v` has a function that `is_it` takes: its value, or its getter or
/// setter.
#[inline(always)]
fn has_function(v: u64, attrs: i32, is_it: impl Fn(u64) -> bool) -> bool {
    if attrs & attr::ACCESSOR != 0 {
        is_it(accessor::getter(v)) || is_it(accessor::setter(v))
    } else {
        is_it(v)
    }
}

/// The word of [`flag::TYPED`] for `receiver` (not undefined and not null), undefined for a global object:
/// V8's `JSReceiver::GetConstructorName`. V8 knows the function that made an object. Here it is the own
/// `constructor` of the prototype, so an object whose class got a new `prototype` object with no
/// `constructor` is an `Object`. Runs no JS and allocates nothing.
fn type_word(rt: &Runtime, receiver: u64) -> u64 {
    if !kinds::is_object(receiver) {
        return int32_bits(if kinds::is_string(receiver) {
            T_STRING
        } else if kinds::is_symbol(receiver) {
            T_SYMBOL
        } else if kinds::is_bigint(receiver) {
            T_BIGINT
        } else if val(receiver).as_number().is_some() {
            T_NUMBER
        } else {
            T_BOOLEAN
        });
    }
    let kind = cell_kind(receiver);
    if kind == kinds::PROXY.get() || kind == kinds::PROXY_CALLABLE.get() {
        return int32_bits(T_PROXY);
    }
    if kind == kinds::ARGUMENTS.get() {
        return int32_bits(T_ARGUMENTS);
    }
    if kind == kinds::GENERATOR.get() {
        // V8: a generator object is made by its generator function.
        let f = object::gen_get(receiver, genf::FUNCTION);
        if kinds::is_function(f) && has_name(object::function_info(f)) {
            return info_word(object::function_info(f));
        }
    }
    if kind == kinds::FUNCTION.get() {
        let fi = object::function_info(receiver);
        let (name, own) = own_name(rt, receiver, fi);
        if own && string::str_len(name) != 0 {
            return name;
        }
        if !own && has_name(fi) {
            return info_word(fi);
        }
    }
    // The global object of another realm. (One has all the names of the standard.)
    let s = crate::shape::shape_of(receiver);
    if (crate::shape::is_dictionary(s) || crate::shape::count(s) > 32)
        && crate::realm::of_global(rt, receiver).is_some()
    {
        return UNDEFINED;
    }
    let first = object::proto_of(receiver);
    // (V8 has the function that made the object only for a base class)
    if first != NULL
        && let Some((w, false)) = constructor_word(rt, first)
    {
        return w;
    }
    let tag = symbol::well_known(rt, WellKnownSymbol::ToStringTag);
    let mut o = receiver;
    // A chain can be long; the frames of an error need no name from its end.
    for _ in 0..12 {
        let k = cell_kind(o);
        if k == kinds::PROXY.get() || k == kinds::PROXY_CALLABLE.get() {
            break;
        }
        if let Some((v, a)) = props::own_get_with(rt, o, tag, crate::key::Probe::Bits)
            && a & attr::ACCESSOR == 0
            && kinds::is_string(v)
        {
            return v;
        }
        if o != receiver
            && let Some((w, _)) = constructor_word(rt, o)
        {
            return w;
        }
        o = object::proto_of(o);
        if o == NULL {
            break;
        }
    }
    int32_bits(if kinds::is_callable(receiver) {
        T_FUNCTION
    } else {
        T_OBJECT
    })
}

/// The FunctionInfo of the own `constructor` of `o`, if it is a function with a name other than `Object`, and
/// whether it is a derived class.
#[inline(always)]
fn constructor_word(rt: &Runtime, o: u64) -> Option<(u64, bool)> {
    let how = crate::key::Probe::Bits;
    let (v, a) = props::own_get_with(rt, o, rt.atom(Atom::Constructor), how)?;
    if a & attr::ACCESSOR != 0 || !kinds::is_function(v) {
        return None;
    }
    let fi = object::function_info(v);
    (has_name(fi) && fi.name.as_str() != "Object").then(|| (info_word(fi), fi.is_derived()))
}

fn has_name(fi: &FunctionInfo) -> bool {
    match fi.name.as_str() {
        "" => {
            // (an error asks when it is made, and the answer costs up to a thousand bytes to read)
            if fi.inferred.get() == 0 {
                let has = inferred_name(fi).is_some();
                fi.inferred.set(if has { 1 } else { 2 });
            }
            fi.inferred.get() == 1
        }
        "anonymous" => !fi.loaded_unit().is_some_and(|u| is_dynamic(u, fi)),
        _ => true,
    }
}

/// `Error.stackTraceLimit` as V8 reads it: a data property of %Error% or of its prototypes. `None`: it is no
/// number, so the error keeps no frames and its `stack` is undefined.
#[inline(always)]
fn limit(rt: &Runtime, error: u64) -> Option<usize> {
    let key = rt.stack_api.keys.limit.get();
    let (v, a) = property::stored_get(rt, error, key)?;
    if a & attr::ACCESSOR != 0 {
        return None;
    }
    let n = val(v).as_number()?;
    // (NaN and what is below 0 give 0)
    Some(if n >= 2_147_483_647.0 {
        i32::MAX as usize
    } else if n > 0.0 {
        n as usize
    } else {
        0
    })
}

/// Whether the program has an `Error.prepareStackTrace` of its own now, on the `error` of the current realm or
/// on the one of the main realm.
#[inline(always)]
fn has_own_prepare(rt: &Runtime, error: u64) -> bool {
    let main = rt.stack_api.keys.main.get();
    is_prepared(rt, error) || error != main && kinds::is_object(main) && is_prepared(rt, main)
}

#[inline(always)]
fn is_prepared(rt: &Runtime, error: u64) -> bool {
    let key = rt.stack_api.keys.prepare.get();
    match property::stored_get(rt, error, key) {
        Some((v, a)) if a & attr::ACCESSOR == 0 => {
            let default = rt.stack_api.hooks.get().map(|h| h.prepare);
            let is_default = |v| {
                let host = object::function_info(v).host;
                host.zip(default)
                    .is_some_and(|(h, d)| core::ptr::fn_addr_eq(h, d))
            };
            kinds::is_callable(v) && !(kinds::is_function(v) && is_default(v))
        }
        _ => true,
    }
}

/// Whether the frame of the built-in function `fi` is left out. V8's Array and Proxy constructors have none. Its `call`,
/// `apply`, `Reflect.apply` and `Reflect.construct` jump to the function, so they have none below it, and so
/// does a method of String to the method of its RegExp.
fn jumps_on(rt: &Runtime, fi: &FunctionInfo, f: FrameRef) -> bool {
    let name = fi.name.as_str();
    if matches!(name, "Array" | "Proxy") && fi.is_constructor() {
        return true;
    }
    // A class of the host that is called with no `new`: the call throws, and V8 makes no frame for it.
    if fi.is_constructor() && !f.is_construct() && rt.host_tables.is_class(fi) {
        return true;
    }
    if f.0 == rt.stack().fp() {
        return false;
    }
    if matches!(name, "call" | "apply" | "construct") {
        return true;
    }
    fi.name.starts_with("[Symbol.") && {
        let below = f.caller();
        !below.is_null()
            && below.info().is_builtin()
            && matches!(
                below.info().name.as_str(),
                "replace" | "replaceAll" | "match" | "matchAll" | "search" | "split"
            )
            && below.info().host.is_some()
            && !below.is_construct_stub(rt)
    }
}

/// A new cell with the frames of the VM stack now, from the top: as many as `Error.stackTraceLimit` says. GC
/// point; runs no JS.
pub(crate) fn frames(cx: &mut Cx, skip: Skip) -> u64 {
    let rt = cx.rt();
    let error = error_constructor(rt);
    let limit = if kinds::is_object(error) {
        limit(rt, error)
    } else {
        Some(rt.stack_trace_limit)
    };
    let hold = limit.is_some_and(|n| n > 0) && has_own_prepare(rt, error);
    frames_up_to(cx, skip, limit, hold)
}

/// [`frames`] with a `limit` of the caller. `hold`: the frames of sloppy code keep their function and receiver.
pub(crate) fn frames_up_to(cx: &mut Cx, skip: Skip, limit: Option<usize>, hold: bool) -> u64 {
    let rt = cx.rt();
    let mut w = Walk {
        words: Words::new(),
        count: 0,
        limit: limit.unwrap_or(0),
        site: None,
        hold,
        open: false,
        called: false,
        last: (HOLE, UNDEFINED),
        last_method: (HOLE, Method::Unknown),
    };
    let mut skip = skip;
    let mut bottom = None;
    let mut left_out = HOLE;
    error::each_frame(rt, |f, fi, offset| {
        bottom = Some(f);
        if w.site.is_none() && fi.is_bytecode() {
            w.site = error::site_in(fi, offset);
        }
        if let Skip::Until(until) = skip {
            if f.callee() == until {
                skip = Skip::None;
                left_out = until;
            }
            return true;
        }
        // (a default constructor that has a frame has its line in the frame of the construct below)
        if core::mem::replace(&mut left_out, HOLE) == f.callee() && f.is_construct_stub(rt) {
            return true;
        }
        if w.is_full() {
            // One more place, for the name of the property that called the last frame.
            if w.open && fi.is_bytecode() {
                w.words.push(rt, info_word(fi));
                w.words.push(rt, number_word(u64::from(offset)));
            }
            return w.open && !fi.is_bytecode() && !fi.is_builtin();
        }
        frame(rt, &mut w, f, fi, offset);
        true
    });
    if !w.is_full() {
        async_frames(rt, &mut w, bottom, skip);
    }
    let count = if limit.is_some() {
        w.count as i32
    } else {
        cellf::VALUE
    };
    let site = w.site;
    let len = if limit.is_some() { w.words.len } else { 1 };
    // GC point: the words are on this stack, or in a cell that `w` names.
    let c = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * (cellf::DATA + len));
    object::init(c, elems::CAPACITY, int32_bits((cellf::DATA + len) as i32));
    let at = |i: usize| elems::DATA + 8 * i;
    object::init(c, at(cellf::COUNT), int32_bits(count));
    let (unit, offset) = match site {
        Some(s) => (int32_bits(s.unit as i32), int32_bits(s.offset as i32)),
        None => (UNDEFINED, UNDEFINED),
    };
    object::init(c, at(cellf::UNIT), unit);
    object::init(c, at(cellf::OFFSET), offset);
    if limit.is_none() {
        object::init(c, at(cellf::DATA), UNDEFINED);
    } else {
        for i in 0..len {
            object::init(c, at(cellf::DATA + i), w.words.get(i));
        }
    }
    c.to_value().to_bits()
}

/// Adds the frame `f`, whose line is one of `fi`, to `w`, if a stack trace shows it.
#[inline(always)]
fn frame(rt: &Runtime, w: &mut Walk, f: FrameRef, fi: &FunctionInfo, offset: u32) {
    if fi.is_bytecode() {
        if is_hidden(rt, fi) {
            return;
        }
        let construct = f.is_construct() || f.is_construct_stub(rt);
        let flags = if construct { flag::CONSTRUCT } else { 0 };
        let below = f.caller();
        w.called = !below.is_null() && below.info().is_bytecode();
        w.function(rt, fi, f.callee(), f.receiver(), flags, offset);
        if fi.is_generator() && !w.is_full() {
            generator_step(rt, w, f);
        }
    } else if fi.is_builtin() && !jumps_on(rt, fi, f) {
        let construct = if f.is_construct() { flag::CONSTRUCT } else { 0 };
        w.function(
            rt,
            fi,
            f.callee(),
            f.receiver(),
            flag::BUILTIN | construct,
            0,
        );
    }
}

/// Whether the host shows no line for the code of `fi`: a module that stands for a file of the program.
#[inline(always)]
fn is_hidden(rt: &Runtime, fi: &FunctionInfo) -> bool {
    fi.loaded_unit().is_some_and(|u| {
        u.unit.header.code_kind == CodeKind::Module
            && u.hidden.get().unwrap_or_else(|| ask_if_hidden(rt, u))
    })
}

#[cold]
#[inline(never)]
fn ask_if_hidden(rt: &Runtime, u: &LoadedUnit) -> bool {
    let source = u.unit.source.as_deref().unwrap_or("");
    let hidden = rt
        .stack_api
        .hooks
        .get()
        .is_some_and(|h| (h.is_hidden)(&u.file, source));
    u.hidden.set(Some(hidden));
    hidden
}

/// The step that runs the frame `f` of a generator, if a loop made it with no call of `next`: V8 has a frame
/// of the built-in function there.
#[cold]
#[inline(never)]
fn generator_step(rt: &Runtime, w: &mut Walk, f: FrameRef) {
    let g = f.new_target();
    if f.is_construct() || !generator::is_generator(g) {
        return;
    }
    let below = f.caller();
    if !below.is_null() && below.info().is_builtin() {
        return;
    }
    let mode = object::gen_get_i32(g, genf::RESUME_MODE);
    let ty = type_word(rt, g);
    let flags = flag::STEP | flag::BUILTIN | flag::TYPED;
    w.hold = false;
    w.put(rt, UNDEFINED, flags, mode as u32);
    w.words.push(rt, ty);
}

/// The most promises that [`async_frames`] follows.
const MOST_WAITING: usize = 10_000;

/// The functions that wait for the job that runs now (V8's `CaptureAsyncStackTrace`): from the frame
/// `bottom`, the first one of the job, along the promises, as long as each has one reaction only. A step of
/// a host flow (`abi/host_flow.rs`) has no frame of its own: its function is the first line then. `skip`: what
/// the frames of the stack left of it; as in V8, it goes on over these lines.
fn async_frames(rt: &Runtime, w: &mut Walk, bottom: Option<FrameRef>, mut skip: Skip) {
    if let Some(state) = rt.jobs.running_flow() {
        let p = flow_frame(rt, w, state, 0, &mut skip);
        return waiting_frames(rt, w, p, skip);
    }
    let Some(bottom) = bottom else { return };
    let g = bottom.new_target();
    if rt.jobs.runs_finally() && !rt.jobs.is_resuming_await() && skip == Skip::None {
        // V8's function that calls the callback of `finally` has no name.
        w.put(rt, UNDEFINED, flag::BUILTIN | flag::TOPLEVEL, 0);
        if w.is_full() {
            return;
        }
    }
    let p = if !bottom.is_construct() && generator::await_object(g).is_some() {
        // (CLOSED: it returned an object, and its promise reads the `then` of that now)
        let state = object::gen_get_i32(g, genf::STATE);
        if !matches!(state, genf::STATE_EXECUTING | genf::STATE_CLOSED) || !is_job(rt) {
            return;
        }
        promise_of(g)
    } else {
        rt.jobs.running()
    };
    waiting_frames(rt, w, p, skip);
}

/// The line of the host function that began the flow with the state `state`; gives the promise of the flow,
/// or undefined. `flags`: [`flag::ASYNC`] if the flow waits.
fn flow_frame(rt: &Runtime, w: &mut Walk, state: u64, flags: u32, skip: &mut Skip) -> u64 {
    let [p, f, this] = crate::abi::host_flow::trace_items(state);
    if kinds::is_function(f) && !skip.leaves_out(f) {
        w.called = false;
        let fi = object::function_info(f);
        w.function(rt, fi, f, this, flag::BUILTIN | flags, 0);
    }
    p
}

/// The functions that wait for the promise `p` (any Value), and for theirs.
fn waiting_frames(rt: &Runtime, w: &mut Walk, mut p: u64, mut skip: Skip) {
    // (promises can wait for each other in a ring, and `Error.stackTraceLimit` can be Infinity)
    for _ in 0..MOST_WAITING {
        if w.is_full() {
            return;
        }
        let Some(next) = jobs::sole_reaction(rt, p) else {
            return;
        };
        p = match next {
            jobs::Waiter::Await(g) => {
                if !skip.leaves_out(object::gen_get(g, genf::FUNCTION)) {
                    suspended(rt, w, g);
                }
                promise_of(g)
            }
            jobs::Waiter::Promise(p) => p,
            jobs::Waiter::Element {
                kind,
                index,
                promise,
            } => {
                let flags = match kind {
                    jobs::all_record::VALUES => flag::ALL,
                    jobs::all_record::RESULTS => flag::ALL_SETTLED,
                    _ => flag::ANY,
                };
                if skip == Skip::None {
                    w.put(rt, UNDEFINED, flags | flag::ASYNC, index);
                }
                promise
            }
            jobs::Waiter::Host(state) => flow_frame(rt, w, state, flag::ASYNC, &mut skip),
        };
    }
}

/// Whether the bottom frame was started by a job, not by a call of the async function.
fn is_job(rt: &Runtime) -> bool {
    rt.jobs.is_resuming_await()
}

/// The promise that the async function or the first request of the async generator `g` settles.
fn promise_of(g: u64) -> u64 {
    if generator::is_async_generator(g) {
        generator::ag_first_promise(g)
    } else {
        object::gen_get(g, genf::ASYNC)
    }
}

/// Adds the frame of the function of `g`, which waits in an `await`.
fn suspended(rt: &Runtime, w: &mut Walk, g: u64) {
    let (f, id) = (
        object::gen_get(g, genf::FUNCTION),
        object::gen_get_i32(g, genf::STATE),
    );
    if !kinds::is_function(f) || id < 0 {
        return;
    }
    let fi = object::function_info(f);
    if is_hidden(rt, fi) {
        return;
    }
    let receiver = object::gen_get(g, genf::RECEIVER);
    // (the body of a module is its own receiver)
    let receiver = if receiver == g { UNDEFINED } else { receiver };
    w.called = false;
    w.function(rt, fi, f, receiver, flag::ASYNC, id as u32);
}

// ---- the owner of the frames -----------------------------------------------------------------------

/// Gives the new error `e` its frames and the own accessor `stack`. False, and nothing done: the realm has
/// no accessor. GC point.
#[inline(always)]
pub(crate) fn install(cx: &mut Cx, e: u64, skip: Skip) -> bool {
    let rt = cx.rt();
    let error = error_constructor(rt);
    let key = rt.stack_api.keys.pair.get();
    let how = crate::key::Probe::Bits;
    let Some((pair, _)) = kinds::is_object(error)
        .then(|| props::own_get_with(rt, error, key, how))
        .flatten()
    else {
        return false;
    };
    let c = frames(cx, skip);
    object::wr(&rt.heap, object::cell(e), err::UNIT, c);
    props::own_define(
        rt,
        e,
        rt.atom(Atom::Stack),
        pair,
        attr::ACCESSOR | attr::CONFIGURABLE,
    );
    true
}

/// `Error.captureStackTrace(o, until)` after its checks: `o` gets the frames of now and the own accessor
/// `stack` of the current realm. A TypeError if `o` refuses the property. GC point.
pub(crate) fn capture_into(cx: &mut Cx, o: u64, skip: Skip) -> crate::conv::Res<()> {
    let rt = cx.rt();
    let error = error_constructor(rt);
    let key = rt.stack_api.keys.pair.get();
    let c = frames(cx, skip);
    let how = crate::key::Probe::Bits;
    let pair = props::own_get_with(rt, error, key, how).map_or(UNDEFINED, |(p, _)| p);
    if !accessor::is_pair(pair) {
        return Ok(());
    }
    let name = rt.atom(Atom::Stack);
    let desc = accessor::stored_desc(pair, attr::ACCESSOR | attr::CONFIGURABLE);
    if property::define_own_property(cx, o, name, desc)? {
        set_cell(rt, o, c);
        return Ok(());
    }
    let text = if props::own_get(o, name).is_some() {
        "Cannot redefine property: stack"
    } else {
        "Cannot define property stack, object is not extensible"
    };
    Err(error::throw_error(cx, ErrorKind::TypeError, text))
}

/// Leaves out the frames of the object `o`. Its place for a report stays.
pub(crate) fn drop_frames(rt: &Runtime, o: u64) {
    if let Some(c) = own_cell(rt, o)
        && int32_of(word(c, cellf::COUNT)) != cellf::VALUE
    {
        let at = elems::DATA + 8 * cellf::COUNT;
        object::wr(&rt.heap, object::cell(c), at, int32_bits(0));
    }
}

/// The frames cell of the object `o` itself.
#[inline]
fn own_cell(rt: &Runtime, o: u64) -> Option<u64> {
    let c = if kinds::is_error(o) {
        object::rd(object::cell(o), err::UNIT)
    } else {
        let key = rt.stack_api.keys.frames.get();
        let holder = props::own_get_with(rt, o, key, crate::key::Probe::Bits)?.0;
        object::slot_get(holder, 0)
    };
    (cell_kind(c) == kinds::ELEMENTS.get()).then_some(c)
}

fn set_cell(rt: &Runtime, o: u64, c: u64) {
    if kinds::is_error(o) {
        object::wr(&rt.heap, object::cell(o), err::UNIT, c);
        return;
    }
    let key = rt.stack_api.keys.frames.get();
    match props::own_get_with(rt, o, key, crate::key::Probe::Bits) {
        Some((holder, _)) => object::slot_set(rt, holder, 0, c),
        // A property holds Values that JS may see, so the cell stands in a record. GC points.
        None => props::own_define(rt, o, key, slots(rt, c, 1), attr::WRITABLE),
    }
}

/// The object that has the frames for a read of `stack` with the receiver `o`: `o`, or the first one on its
/// prototype chain. A proxy ends the walk; no trap runs.
pub(crate) fn holder(rt: &Runtime, mut o: u64) -> Option<u64> {
    while kinds::is_object(o) {
        let k = cell_kind(o);
        if k == kinds::PROXY.get() || k == kinds::PROXY_CALLABLE.get() {
            return None;
        }
        if own_cell(rt, o).is_some() {
            return Some(o);
        }
        o = object::proto_of(o);
    }
    None
}

/// What the holder `o` ([`holder`]) has.
pub(crate) enum State {
    /// The cell of the frames: nobody read `stack` yet.
    Frames(u64),
    Value(u64),
}

pub(crate) fn state(rt: &Runtime, o: u64) -> Option<State> {
    let c = own_cell(rt, o)?;
    Some(if word(c, cellf::COUNT) == int32_bits(cellf::VALUE) {
        State::Value(word(c, cellf::DATA))
    } else {
        State::Frames(c)
    })
}

/// `stack` of the holder `o` is `v` from now on; its frames go. GC point.
pub(crate) fn set_value(rt: &Runtime, o: u64, v: u64) {
    let Some(c) = own_cell(rt, o) else { return };
    let new = object::new_list_of(
        rt,
        [
            int32_bits(cellf::VALUE),
            word(c, cellf::UNIT),
            word(c, cellf::OFFSET),
            v,
        ],
    );
    set_cell(rt, o, new);
}

/// The (unit, source offset) in the cell `c` of an error.
pub(crate) fn site_of(c: u64) -> Option<(u32, u32)> {
    let unit = word(c, cellf::UNIT);
    (unit != UNDEFINED).then(|| {
        (
            int32_of(unit) as u32,
            int32_of(word(c, cellf::OFFSET)) as u32,
        )
    })
}

/// Keeps `note` with the error `e`, if it has frames (`Cx::set_error_note`).
pub(crate) fn set_note(rt: &Runtime, e: u64, note: u64) {
    if kinds::is_error(e) && own_cell(rt, e).is_some() {
        object::wr(&rt.heap, object::cell(e), err::OFFSET, note);
    }
}

pub(crate) fn note(e: u64) -> u64 {
    if !kinds::is_error(e)
        || cell_kind(object::rd(object::cell(e), err::UNIT)) != kinds::ELEMENTS.get()
    {
        return UNDEFINED;
    }
    object::rd(object::cell(e), err::OFFSET)
}

/// More frames than this in a [`record`] get a list of their places.
const FEW: usize = 16;

/// An object of the host with the cell `c` in its first slot. The frames have no fixed length, so the second
/// slot of one with many frames has the list of their places in the cell. GC points.
pub(crate) fn record(rt: &Runtime, c: u64) -> u64 {
    let record = slots(rt, c, 2);
    if cell_kind(c) == kinds::ELEMENTS.get() && count(c) > FEW {
        let places = object::new_list(rt, count(c), UNDEFINED);
        let mut at = cellf::DATA;
        for i in 0..count(c) {
            object::list_set(rt, places, i, int32_bits(at as i32));
            at = Frame::at(c, at).1;
        }
        object::slot_set(rt, record, 1, places);
    }
    record
}

/// An object that no program sees, with `n` slots and `c` in the first one. GC point.
fn slots(rt: &Runtime, c: u64, n: usize) -> u64 {
    let class = crate::abi::ObjectClass::PromiseReaction.id();
    let o = object::new_slot_object(rt, NULL, class, n);
    object::slot_set(rt, o, 0, c);
    o
}

/// Frame `i` of a [`record`]. Any object.
pub(crate) fn frame_of_record(o: u64, i: usize) -> Option<Frame> {
    if object::slot_class(o) != Some(crate::abi::ObjectClass::PromiseReaction.id())
        || object::slot_count(o) != 2
    {
        return None;
    }
    let (c, places) = (object::slot_get(o, 0), object::slot_get(o, 1));
    if cell_kind(c) != kinds::ELEMENTS.get() || i >= count(c) {
        return None;
    }
    let at = if cell_kind(places) == kinds::ELEMENTS.get() {
        int32_of(object::list_get(places, i)) as usize
    } else {
        (0..i).fold(cellf::DATA, |at, _| Frame::at(c, at).1)
    };
    Some(Frame::with_caller(c, at).0)
}

/// The text of `stack` for a report of the engine, made with no JS: the error with this [`State`] keeps its
/// frames. `None`: `stack` is no string.
pub(crate) fn text_for_report(cx: &mut Cx, e: u64, state: State) -> Option<String> {
    // The program can put a data property in place of the accessor, or delete it.
    let (own, attrs) = props::own_get(e, cx.rt().atom(Atom::Stack))?;
    if attrs & attr::ACCESSOR == 0 {
        return kinds::is_string(own).then(|| string::to_rust_string(own));
    }
    match state {
        State::Value(v) => kinds::is_string(v).then(|| string::to_rust_string(v)),
        State::Frames(c) => {
            let mut text = error::error_header(cx, e);
            write_lines(cx.rt(), c, &mut text);
            Some(text)
        }
    }
}

/// The function that runs now and the bytecode offset in it: the topmost frame with bytecode.
pub(crate) fn caller(rt: &Runtime) -> Option<(*const FunctionInfo, u32)> {
    let mut found = None;
    error::each_frame(rt, |_, fi, offset| {
        if fi.is_bytecode() {
            found = Some((crate::debug::origin(fi), offset));
        }
        found.is_none()
    });
    found
}

fn word(c: u64, i: usize) -> u64 {
    object::list_get(c, i)
}

// ---- the frames as a program sees them --------------------------------------------------------------

/// The count of frames of the frames cell `c`.
pub(crate) fn count(c: u64) -> usize {
    usize::try_from(int32_of(word(c, cellf::COUNT))).unwrap_or(0)
}

/// One frame of a frames cell.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    info: u64,
    pub flags: u32,
    offset: u32,
    name: u64,
    ty: u64,
    method: u64,
    function: u64,
    this: u64,
    /// The frame below it called it: where, for the name of the property.
    caller: Option<(u64, u32)>,
}

impl Frame {
    /// The frame at the word `at` of `c`, and where the next one is.
    fn at(c: u64, at: usize) -> (Frame, usize) {
        let place = number_of(word(c, at + 1));
        let mut f = Frame {
            info: word(c, at),
            flags: (place >> 32) as u32,
            offset: place as u32,
            name: UNDEFINED,
            ty: UNDEFINED,
            method: UNDEFINED,
            function: UNDEFINED,
            this: UNDEFINED,
            caller: None,
        };
        let mut next = at + 2;
        let mut take = |bit| {
            if f.flags & bit == 0 {
                return UNDEFINED;
            }
            next += 1;
            word(c, next - 1)
        };
        f.name = take(flag::NAMED);
        f.ty = take(flag::TYPED);
        f.method = take(flag::METHOD);
        f.function = take(flag::HELD);
        if f.flags & flag::HELD != 0 {
            f.this = word(c, next);
            next += 1;
        }
        (f, next)
    }

    /// Calls `each` for the frames of `c`.
    pub(crate) fn each(c: u64, mut each: impl FnMut(Frame)) {
        let (n, mut at) = (count(c), cellf::DATA);
        for _ in 0..n {
            let (f, next) = Frame::with_caller(c, at);
            each(f);
            at = next;
        }
    }

    /// [`Frame::at`] with the place that called the frame, which stands behind it.
    fn with_caller(c: u64, at: usize) -> (Frame, usize) {
        let (mut f, next) = Frame::at(c, at);
        if next < object::list_len(c) {
            let (below, _) = Frame::at(c, next);
            if below.flags & (flag::ASYNC | flag::BUILTIN) == 0 {
                f.caller = Some((below.info, below.offset));
            }
        }
        (f, next)
    }

    fn info<'a>(&self) -> Option<&'a FunctionInfo> {
        // SAFETY: a frame has the native word of a FunctionInfo, which lives as long as the isolate.
        (self.info != UNDEFINED).then(|| unsafe { info_of(self.info) })
    }

    /// The unit whose text the frame has (of a part of eval code: `LoadedUnit::code`).
    pub(crate) fn unit<'a>(&self, rt: &'a Runtime) -> Option<&'a LoadedUnit> {
        self.info()?.loaded_unit().map(|u| whole(rt, u))
    }

    /// The function and the receiver, if the frame kept them.
    pub(crate) fn held(&self) -> Option<(u64, u64)> {
        (self.flags & flag::HELD != 0).then_some((self.function, self.this))
    }

    pub(crate) fn is_eval(&self) -> bool {
        self.info()
            .and_then(FunctionInfo::loaded_unit)
            .is_some_and(is_eval)
    }

    /// Where the frame is.
    fn shown(&self, rt: &Runtime) -> Option<Shown> {
        let fi = self.info()?;
        if self.flags & flag::ASYNC != 0 {
            return shown(rt, fi, suspend_place(fi, self.offset)?);
        }
        shown(rt, fi, self.offset)
    }

    /// The source offset where the function starts.
    pub(crate) fn start(&self) -> Option<u32> {
        let fi = self.info()?;
        let u = fi.loaded_unit()?;
        Some(u.unit.functions[fi.function_id as usize].source_start)
    }

    /// The name of the function (V8 `CallSiteInfo::GetFunctionName`).
    pub(crate) fn function_name<'a>(&self) -> Option<Cow<'a, str>> {
        if self.flags & flag::STEP != 0 {
            return Some(Cow::Borrowed(match self.offset as i32 {
                genf::RESUME_RETURN => "return",
                genf::RESUME_THROW => "throw",
                _ => "next",
            }));
        }
        let fi = self.info()?;
        if self.flags & flag::STATIC != 0 {
            return Some(Cow::Borrowed("<static_initializer>"));
        }
        if self.flags & flag::NAMED != 0 {
            let name = string::to_rust_string(self.name);
            return (!name.is_empty()).then_some(Cow::Owned(name));
        }
        debug_name(fi).or_else(|| self.is_eval().then_some(Cow::Borrowed("eval")))
    }

    /// The class of the receiver (V8 `CallSiteInfo::GetTypeName`).
    pub(crate) fn type_name<'a>(&self) -> Option<Cow<'a, str>> {
        if self.flags & flag::TYPED == 0 {
            return None;
        }
        let ty = self.ty;
        if kinds::is_string(ty) {
            return Some(Cow::Owned(string::to_rust_string(ty)));
        }
        if let Some(n) = val(ty).as_int32() {
            return TYPES.get(n as usize).map(|&t| Cow::Borrowed(t));
        }
        // SAFETY: the third form of the word is the native word of a FunctionInfo.
        debug_name(unsafe { info_of(ty) })
    }

    /// The name of the property that has the function (V8 `CallSiteInfo::GetMethodName`). V8 asks the
    /// receiver at the read; here the walk did it ([`method_of`]), as an error keeps no receiver. If the
    /// receiver has too many properties, the name is the one in the text of the call, `o.name(...)`.
    pub(crate) fn method_name<'a>(&self) -> Option<Cow<'a, str>> {
        // (STATIC: the code of the static parts of a class is no property)
        if self.flags & flag::TYPED == 0 || self.flags & flag::STATIC != 0 {
            return None;
        }
        if self.flags & flag::STEP != 0 {
            return self.function_name();
        }
        if self.flags & flag::METHOD != 0 {
            return Some(Cow::Owned(string::to_rust_string(self.method)));
        }
        if self.flags & flag::OWN_NAME != 0 {
            let name = self.function_name()?;
            let kind = self.info().and_then(|fi| fi.kind);
            if matches!(kind, Some(FunctionKind::Getter | FunctionKind::Setter)) {
                return name
                    .split_once(' ')
                    .map(|(_, name)| Cow::Owned(name.to_owned()));
            }
            return Some(name);
        }
        if self.flags & flag::SEARCHED != 0 {
            return None;
        }
        let (caller, offset) = self.caller?;
        // SAFETY: as in `Frame::info`.
        let caller = unsafe { info_of(caller) };
        called_name(caller, offset).map(Cow::Borrowed)
    }

    /// [`Frame::method_name`], and for a sloppy function that ran with no receiver the name of the property of the
    /// global object that has it. No frame keeps its function, so one with the same code counts.
    pub(crate) fn method_name_at_read<'a>(&self, rt: &Runtime) -> Option<Cow<'a, str>> {
        let fi = self.info()?;
        let is_sloppy_call = fi.is_bytecode()
            && !fi.is_strict()
            && self.flags & (flag::TOPLEVEL | flag::CONSTRUCT) == flag::TOPLEVEL
            && !is_code(fi);
        if !is_sloppy_call {
            return self.method_name();
        }
        let global = crate::guard::storage(rt.global());
        let name = self.function_name();
        let mut found = None;
        for i in 0..props::own_count(global) {
            let (key, v, attrs) = props::own_entry(global, i);
            let is_it = |g| kinds::is_function(g) && core::ptr::eq(object::function_info(g), fi);
            if !kinds::is_string(key) || !has_function(v, attrs, is_it) {
                continue;
            }
            let key = string::to_rust_string(key);
            if name.as_deref() == Some(key.as_str()) {
                return name;
            }
            if attrs & attr::ENUMERABLE != 0 && found.replace(key).is_some() {
                return None;
            }
        }
        found.map(Cow::Owned)
    }

    /// The name of the file, as the host shows it. `None` for a built-in function and for eval code; a
    /// function of a host table has the file of its table (`abi/host_class.rs`).
    pub(crate) fn file<'a>(&self, rt: &'a Runtime) -> Option<Cow<'a, str>> {
        let Some(u) = self.unit(rt) else {
            return rt.host_tables.file(self.info()?).map(Cow::Borrowed);
        };
        (!is_eval(u)).then(|| shown_file(rt, u))
    }

    /// The name that a `sourceURL` comment gives the code, or [`Frame::file`].
    pub(crate) fn file_or_url<'a>(&self, rt: &'a Runtime) -> Option<Cow<'a, str>> {
        let url = self.unit(rt).and_then(source_url).map(Cow::Borrowed);
        url.or_else(|| self.file(rt))
    }

    /// `eval at f (file:1:2)` for eval code.
    pub(crate) fn eval_origin(&self, rt: &Runtime) -> Option<String> {
        let u = self.unit(rt)?;
        is_eval(u).then(|| origin_text(rt, u))
    }

    /// Appends the text of the frame (V8 `SerializeJSStackFrame`). `memo`: of the frame before it in `out`.
    pub(crate) fn write(&self, rt: &Runtime, memo: &mut Memo, out: &mut String) {
        use core::fmt::Write as _;
        if self.flags & flag::ASYNC != 0 {
            out.push_str("async ");
            let name = match self.flags & flag::COMBINATOR {
                flag::ALL => "all",
                flag::ALL_SETTLED => "allSettled",
                flag::ANY => "any",
                _ => "",
            };
            if !name.is_empty() {
                let _ = write!(out, "Promise.{name} (index {})", self.offset);
                return;
            }
        }
        let name = self.function_name();
        if self.flags & flag::CONSTRUCT != 0 {
            out.push_str("new ");
            out.push_str(name.as_deref().unwrap_or("<anonymous>"));
        } else if self.flags & flag::TYPED != 0 {
            self.write_method(name.as_deref(), out);
        } else if let Some(name) = name {
            out.push_str(&name);
        } else {
            self.write_place(rt, memo, out);
            return;
        }
        out.push_str(" (");
        self.write_place(rt, memo, out);
        out.push(')');
    }

    fn write_method(&self, name: Option<&str>, out: &mut String) {
        let ty = self.type_name();
        let method = self.method_name();
        let Some(name) = name else {
            if let Some(ty) = ty {
                out.push_str(&ty);
                out.push('.');
            }
            out.push_str(method.as_deref().unwrap_or("<anonymous>"));
            return;
        };
        // V8 puts the class in front of a name only, not in front of `get x`, `[x]` or `a.b`.
        if let Some(ty) = ty
            && !ty.is_empty()
            && ty != name
            && is_identifier(name)
        {
            out.push_str(&ty);
            out.push('.');
        }
        out.push_str(name);
        if let Some(method) = method
            && !method.is_empty()
            && !ends_with_name(name, &method)
        {
            out.push_str(" [as ");
            out.push_str(&method);
            out.push(']');
        }
    }

    fn write_place(&self, rt: &Runtime, memo: &mut Memo, out: &mut String) {
        let what = (self.info, self.offset, self.flags & flag::ASYNC);
        if memo.what == what && !memo.place.is_empty() {
            out.extend_from_within(memo.place.clone());
            return;
        }
        let start = out.len();
        self.write_new_place(rt, out);
        *memo = Memo {
            what,
            place: start..out.len(),
        };
    }

    fn write_new_place(&self, rt: &Runtime, out: &mut String) {
        let file = self.file_or_url(rt);
        if file.is_none()
            && let Some(origin) = self.eval_origin(rt)
        {
            out.push_str(&origin);
            out.push_str(", ");
        }
        out.push_str(file.as_deref().unwrap_or("<anonymous>"));
        push_place(out, self.line_column(rt));
    }

    pub(crate) fn line_column(&self, rt: &Runtime) -> Option<(u32, u32)> {
        self.shown(rt)?.at
    }

    /// The place in the text of the file in UTF-16 code units, from 0.
    pub(crate) fn position(&self, rt: &Runtime) -> Option<u32> {
        let u = self.unit(rt)?;
        let head = u
            .unit
            .source
            .as_deref()?
            .get(..self.shown(rt)?.offset as usize)?;
        let units = if head.is_ascii() {
            head.len()
        } else {
            head.encode_utf16().count()
        };
        let units = u32::try_from(units).ok()?;
        Some(units.saturating_sub(u.head.get()))
    }

    /// The index of the element of a `Promise.all`, `allSettled` or `any`.
    pub(crate) fn promise_index(&self) -> Option<u32> {
        (self.flags & flag::COMBINATOR != 0).then_some(self.offset)
    }
}

/// Appends `:<line>:<column>`.
fn push_place(out: &mut String, at: Option<(u32, u32)>) {
    let Some((line, column)) = at else { return };
    for n in [line, column] {
        let (mut digits, mut first, mut n) = ([b'0'; 10], 9, n);
        while n > 9 {
            digits[first] = b'0' + (n % 10) as u8;
            n /= 10;
            first -= 1;
        }
        digits[first] = b'0' + n as u8;
        out.push(':');
        out.extend(digits[first..].iter().map(|&d| char::from(d)));
    }
}

/// The last place in a text of frames: a recursion has the same one many times.
#[derive(Default)]
pub(crate) struct Memo {
    /// The FunctionInfo, the offset, and whether the frame waits.
    what: (u64, u32, u32),
    /// Where its text is.
    place: Range<usize>,
}

/// Appends a line for each frame of `c`.
pub(crate) fn write_lines(rt: &Runtime, c: u64, out: &mut String) {
    let mut memo = Memo::default();
    out.reserve(64 * count(c).min(1 << 16));
    Frame::each(c, |f| {
        out.push_str("\n    at ");
        f.write(rt, &mut memo, out);
    });
}

/// Whether `name` is `method`, or ends with it after a dot or a space.
fn ends_with_name(name: &str, method: &str) -> bool {
    name.strip_suffix(method)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with(['.', ' ']))
}

fn is_identifier(name: &str) -> bool {
    let start = |c: char| c == '$' || c == '_' || c.is_alphabetic();
    let mut chars = name.chars();
    chars.next().is_some_and(start)
        && chars.all(|c| start(c) || c.is_alphanumeric() || matches!(c, '\u{200c}' | '\u{200d}'))
}

/// The name that `fi` was compiled with, or the one that its place in the text gives (V8 `DebugName`).
fn debug_name(fi: &FunctionInfo) -> Option<Cow<'_, str>> {
    match fi.kind {
        // The code of a file or of an eval has no name.
        Some(FunctionKind::Script | FunctionKind::Module | FunctionKind::Eval) => return None,
        Some(FunctionKind::ClassFieldsInitializer) => {
            return Some(Cow::Borrowed("<instance_members_initializer>"));
        }
        _ => {}
    }
    // `new Function()`: V8 has no name for it here.
    if fi.name.as_str() == "anonymous" && fi.loaded_unit().is_some_and(|u| is_dynamic(u, fi)) {
        return None;
    }
    if !fi.name.is_empty() {
        return Some(Cow::Borrowed(fi.name.as_str()));
    }
    inferred_name(fi).map(Cow::Owned)
}

/// Whether `fi` is the function that `Function()` made with the unit `u`.
fn is_dynamic(u: &LoadedUnit, fi: &FunctionInfo) -> bool {
    is_eval(u) && u.file == crate::abi::FUNCTION_FILE && fi.function_id == 1
}

fn is_eval(u: &LoadedUnit) -> bool {
    u.unit.header.code_kind == CodeKind::Eval
}

/// The unit that stands for the code of `u`.
fn whole<'a>(rt: &'a Runtime, u: &'a LoadedUnit) -> &'a LoadedUnit {
    if u.code == u.index {
        return u;
    }
    // SAFETY: a unit index names a unit of `rt`, and a unit lives as long as `rt`.
    unsafe { &*rt.unit(u.code) }
}

/// The offset of the instruction that suspends at `id`: it stands before the place where the frame goes on.
fn suspend_place(fi: &FunctionInfo, id: u32) -> Option<u32> {
    let u = fi.loaded_unit()?;
    let f = &u.unit.functions[fi.function_id as usize];
    let mut at = 0;
    while let Ok(insn) = ep9_bytecode::decode_at(&f.bytecode, at) {
        if insn.opcode == Opcode::SwitchOnGeneratorState
            && let Some(Constant::JumpTable(t)) = f.constants.get(insn.operand(1) as usize)
            && let Some(&off) = t.get(id as usize)
        {
            return at.checked_add(off)?.checked_sub(1);
        }
        at = insn.next_offset();
        if at as usize >= f.bytecode.len() {
            break;
        }
    }
    None
}

fn shown_file<'a>(rt: &Runtime, u: &'a LoadedUnit) -> Cow<'a, str> {
    let is_module = u.unit.header.code_kind == CodeKind::Module;
    rt.stack_api
        .hooks
        .get()
        .and_then(|h| (h.file)(&u.file, is_module))
        .map_or(Cow::Borrowed(u.file.as_str()), Cow::Owned)
}

/// `eval at <the function that called eval> (<where>)` (V8 `FormatEvalOrigin`).
fn origin_text(rt: &Runtime, unit: &LoadedUnit) -> String {
    let mut out = String::new();
    let mut ends = 0;
    let mut unit = unit;
    // Eval code in eval code: from the inside to the file. (Each step is an older unit.)
    loop {
        if let Some(url) = source_url(unit) {
            out.push_str(url);
            break;
        }
        out.push_str("eval at ");
        let Some((info, offset)) = unit.origin.get() else {
            out.push_str("<anonymous>");
            break;
        };
        // SAFETY: a FunctionInfo of a unit lives as long as the isolate.
        let fi = unsafe { &*info };
        out.push_str(debug_name(fi).as_deref().unwrap_or("<anonymous>"));
        let Some(u) = fi.loaded_unit() else { break };
        out.push_str(" (");
        ends += 1;
        let u = whole(rt, u);
        if !is_eval(u) {
            out.push_str(&shown_file(rt, u));
            push_place(&mut out, shown(rt, fi, offset).and_then(|s| s.at));
            break;
        }
        unit = u;
    }
    for _ in 0..ends {
        out.push(')');
    }
    out
}

/// The URL of a comment `//# sourceURL=x` in the code `u`: the last one. A file can be long, so there only its end
/// is searched, where the tools put the comment.
fn source_url(u: &LoadedUnit) -> Option<&str> {
    const END: usize = 2048;
    let text = u.unit.source.as_deref()?;
    let place = u.source_url.get_or_init(|| {
        let start = if is_eval(u) {
            0
        } else {
            text.ceil_char_boundary(text.len().saturating_sub(END))
        };
        let url = url_in(&text[start..])?;
        Some(url.start + start..url.end + start)
    });
    text.get(place.clone()?)
}

/// The place of the URL in the last comment `//# sourceURL=x` of `text`.
fn url_in(text: &str) -> Option<Range<usize>> {
    let start = ["//# sourceURL=", "//@ sourceURL="]
        .iter()
        .filter_map(|m| text.rfind(m).map(|i| i + m.len()))
        .max()?;
    let rest = &text[start..];
    let line = rest.split(['\n', '\r', '\u{2028}', '\u{2029}']).next()?;
    let start = start + line.len() - line.trim_start().len();
    let url = line.trim();
    // (the text of such a comment in a template is none: `//# sourceURL=${id}`)
    let is_url =
        !url.is_empty() && !url.contains([' ', '\t', '"', '\'', '`']) && !url.contains("${");
    is_url.then(|| start..start + url.len())
}

/// The name of the property that the call at `offset` of `caller` names: `x` of `o.x(...)`. The place of
/// such a call is the name itself. `call` and `apply` are not the function that runs.
fn called_name(caller: &FunctionInfo, offset: u32) -> Option<&str> {
    let text = caller.loaded_unit()?.unit.source.as_deref()?;
    let at = caller.source_offset(offset)? as usize;
    let (head, rest) = (text.get(..at)?, text.get(at..)?);
    if !head.trim_end().ends_with('.') {
        return None;
    }
    let end = rest.find(|c: char| {
        !(c == '$' || c == '_' || c.is_alphanumeric() || matches!(c, '\u{200c}' | '\u{200d}'))
    });
    let name = &rest[..end.unwrap_or(rest.len())];
    (!name.is_empty() && !matches!(name, "call" | "apply")).then_some(name)
}

/// The name that V8 infers for a function with none, from the target of its assignment and the keys of the
/// object literals around it:
///
/// ```text
///   exports.run = function () {}           exports.run
///   A.prototype.b = () => {}               A.b            (`prototype` is left out)
///   a.b = a.b || function () {}            a.b
///   a.b = c ? function () {} : null        a.b
///   a.b = { c: d && function () {} }       a.b.c
///   a.b = c.d = function () {}             a.b.c.d
///   a = b.c = function () {}               b.c            (of two variables only the second)
///   a = [1, function () {}]                a
///   f({ a: b || function () {} })          f.a
///   a.b = (function () {})                 none
///   a.b = f(function () {})                none
///   a.b = [function () {}].map(f)          none           (nor in front of any other call)
///   function A() { this.b = function () {} }    A.b       (the name of a constructor around it)
/// ```
///
/// It reads the text in front of the function, backward, and for a function in a list the text behind it,
/// [`Backward::FAR`] bytes at most each, and gives up at what it does not know. (A wrong name would be worse than none.)
fn inferred_name(fi: &FunctionInfo) -> Option<String> {
    let u = fi.loaded_unit()?;
    let text = u.unit.source.as_deref()?.as_bytes();
    let id = fi.function_id as usize;
    let own = &u.unit.functions[id];
    let (start, end) = (own.source_start as usize, own.source_end as usize);
    let is_arrow = fi.kind == Some(FunctionKind::Arrow);
    let behind = text.get(end..)?;
    // `a = function () {}.bind(b)`, `a = function () {}()` (an arrow function cannot be called like this)
    if !is_arrow && has_call(&behind[..behind.len().min(Backward::FAR)]) {
        return None;
    }
    let is_async_arrow = is_arrow && fi.is_async_function();
    let name = name_between(text.get(..start)?, behind, is_async_arrow)?;
    Some(match constructor_around(u, id) {
        Some(around) => format!("{around}.{name}"),
        None => name,
    })
}

/// The name of the function around function `id` of `u`, if it starts with a capital letter. V8 gives it when
/// it compiles that function on its own, so not to one that is called where it stands.
fn constructor_around(u: &LoadedUnit, id: usize) -> Option<String> {
    /// The most functions to look at: a file can have thousands beside each other.
    const NEAR: usize = 256;
    let own = &u.unit.functions[id];
    let is_around = |f: &&ep9_bytecode::Function| {
        f.source_start <= own.source_start && own.source_end <= f.source_end
    };
    let before = u.unit.functions[..id].iter().rev().take(NEAR);
    let around = before.clone().find(is_around)?;
    let text = u
        .unit
        .source
        .as_deref()?
        .get(..around.source_start as usize)?;
    if text.trim_end().ends_with('(') {
        return None;
    }
    let name = String::from_utf16(&u.unit.string(around.name?).to_utf16()).ok()?;
    name.starts_with(char::is_uppercase).then_some(name)
}

/// [`inferred_name`] of a function between `text` and `behind`, with no function around it.
fn name_between(text: &[u8], behind: &[u8], is_async_arrow: bool) -> Option<String> {
    let far = text.len().saturating_sub(Backward::FAR);
    let mut b = Backward {
        text: &text[far..],
        is_cut: far > 0,
        ran_out: false,
    };
    // The names from the right to the left, and whether each one is a variable.
    let mut names: Vec<(String, bool)> = Vec::new();
    // The lists and groups around it, up to the first object literal.
    let mut lists = 0;
    b.space();
    // (V8 takes `(function () {})` as one that is called at once, but not an async arrow function)
    if !is_async_arrow && b.text.ends_with(b"(") {
        return None;
    }
    loop {
        b.space();
        if b.takes_assign() {
            b.names(&mut names);
            // (`a = b = function () {}`)
            while b.is_behind(b'=') && b.takes_assign() {
                b.names(&mut names);
            }
            // The default value of a parameter gives no name: `(p, q = r || function () {}) => q`.
            let is_parameter = matches!(names[..], [(_, true)])
                && (b.is_behind(b'(') || b.is_behind(b',') && b.elements() == Some(b'('));
            if is_parameter {
                return None;
            }
            break;
        }
        if [&b"||"[..], b"&&", b"??", b"?"].iter().any(|op| b.take(op)) {
            b.operand()?;
        } else if b.take(b":") {
            match b.object_key() {
                Some(key) => {
                    if is_called(behind, core::mem::take(&mut lists)) {
                        return None;
                    }
                    names.extend(key.map(|key| (key, false)));
                    if !b.take(b"{") && b.elements()? != b'{' {
                        return None;
                    }
                }
                // `c ? x : function () {}`
                None => b.condition()?,
            }
        } else if b.take(b"(") {
            if !b.is_group() {
                b.callee(&mut names)?;
                break;
            }
            lists += u32::from(names.is_empty());
        } else if b.take(b",") {
            match b.elements()? {
                b'(' if !b.is_group() => {
                    b.callee(&mut names)?;
                    break;
                }
                b'[' | b'(' => lists += u32::from(names.is_empty()),
                _ => return None,
            }
        } else if b.take(b"[") {
            lists += u32::from(names.is_empty());
        } else if b.is_cut && b.text.is_empty() {
            return None;
        } else {
            // `return { k: a && function () {} }`
            break;
        }
    }
    // (the first half of a name would be a wrong one)
    if b.ran_out || is_called(behind, lists) {
        return None;
    }
    let mut out = String::new();
    let mut names = names.into_iter().rev().peekable();
    while let Some((name, is_variable)) = names.next() {
        let is_before_another = is_variable && names.peek().is_some_and(|n| n.1);
        if is_before_another || !is_variable && name == "prototype" {
            continue;
        }
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(&name);
    }
    (!out.is_empty()).then_some(out)
}

/// Whether a value in front of `text` is called: `.map(f)`, `(b)`.
fn has_call(text: &[u8]) -> bool {
    let is_name = |c: &u8| Backward::is_name(c) || b".? \n\r\t".contains(c);
    let end = text.iter().position(|c| !is_name(c));
    let (name, next) = text.split_at(end.unwrap_or(text.len()));
    let name = name.trim_ascii();
    let is_member = name.starts_with(b".") || name.starts_with(b"?.");
    matches!(next.first(), Some(b'(' | b'`')) && (is_member || name.is_empty())
}

/// Whether one of the `lists` innermost lists and groups that are open in front of `text` has a call behind it:
/// `].map(f)`. `false` if the text does not tell it soon.
fn is_called(text: &[u8], lists: u32) -> bool {
    let text = &text[..text.len().min(Backward::FAR)];
    let (mut lists, mut open, mut i) = (lists, 0, 0);
    while lists > 0
        && let Some(&c) = text.get(i)
    {
        i += 1;
        match c {
            b'(' | b'[' | b'{' => open += 1,
            b')' | b']' | b'}' if open > 0 => open -= 1,
            b')' | b']' => {
                lists -= 1;
                if has_call(&text[i..]) {
                    return true;
                }
            }
            b'}' => return false,
            b'\'' | b'"' | b'`' => {
                let end = text[i..].iter().position(|&q| q == c);
                i = end.map_or(text.len(), |end| i + end + 1);
            }
            b'/' if matches!(text.get(i), Some(b'/' | b'*')) => {
                let end: &[u8] = if text[i] == b'/' { b"\n" } else { b"*/" };
                let at = text[i + 1..].windows(end.len()).position(|w| w == end);
                i = at.map_or(text.len(), |at| i + 1 + at + end.len());
            }
            _ => {}
        }
    }
    false
}

/// Reads a text from its end.
struct Backward<'a> {
    text: &'a [u8],
    /// There is more text in front of it.
    is_cut: bool,
    /// The target of the assignment began in front of it.
    ran_out: bool,
}

impl Backward<'_> {
    /// The most bytes that are read for one name.
    const FAR: usize = 1000;

    fn take(&mut self, end: &[u8]) -> bool {
        match self.text.strip_suffix(end) {
            Some(rest) => {
                self.text = rest;
                true
            }
            None => false,
        }
    }

    /// Goes over `=`, `||=`, `&&=` or `??=`. (`=>`, `==` and `+=` give no name.)
    fn takes_assign(&mut self) -> bool {
        let Some(rest) = self.text.strip_suffix(b"=") else {
            return false;
        };
        for op in [b"||", b"&&", b"??"] {
            if let Some(rest) = rest.strip_suffix(op) {
                self.text = rest;
                return true;
            }
        }
        if rest.last().is_some_and(|c| b"=!<>+-*/%&|^".contains(c)) {
            return false;
        }
        self.text = rest;
        true
    }

    /// Whether the byte `c` stands behind the spaces (and comments) at the end. Goes over them then.
    fn is_behind(&mut self, c: u8) -> bool {
        let is_it = |b: &Self| b.text.trim_ascii_end().last() == Some(&c);
        // (most functions have a comment or another statement in front of them: nothing to read)
        is_it(self) && {
            self.space();
            is_it(self)
        }
    }

    /// Goes over spaces, line ends and comments. Gives whether there was a line end.
    fn space(&mut self) -> bool {
        let mut any = false;
        loop {
            let end = self.text.trim_ascii_end().len();
            let has_line_end = self.text[end..].contains(&b'\n');
            any |= has_line_end;
            self.text = &self.text[..end];
            if has_line_end && let Some(start) = self.line_comment() {
                self.text = &self.text[..start];
                continue;
            }
            let Some(inside) = self.text.strip_suffix(b"*/") else {
                return any;
            };
            let start = inside.windows(2).rposition(|w| w == b"/*");
            self.text = &inside[..start.unwrap_or(0)];
        }
    }

    /// Where the `//` comment starts with which the last line of the text ends. (Not the `//` of a URL.)
    fn line_comment(&self) -> Option<usize> {
        let line = self.text.iter().rposition(|&c| c == b'\n');
        let start = line.map_or(0, |i| i + 1);
        let line = &self.text[start..];
        (0..line.len().saturating_sub(1))
            .find(|&i| line[i..].starts_with(b"//") && (i == 0 || line[i - 1] != b':'))
            .map(|i| start + i)
    }

    fn is_name(c: &u8) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, b'$' | b'_') || *c >= 0x80
    }

    /// The word at the end, which can be empty.
    fn last_word(&self) -> &[u8] {
        let n = self.text.iter().rev().take_while(|c| Self::is_name(c));
        &self.text[self.text.len() - n.count()..]
    }

    fn word(&mut self) -> Option<String> {
        let word = self.last_word();
        if word.first().is_none_or(u8::is_ascii_digit) {
            return None;
        }
        let mut name = core::str::from_utf8(word).ok()?.to_owned();
        self.text = &self.text[..self.text.len() - name.len()];
        if self.take(b"#") {
            name.insert(0, '#');
        }
        // (else it can be the end of a longer word)
        (!self.text.is_empty() || !self.is_cut).then_some(name)
    }

    /// Adds the names of the target of an assignment, from the right: `a.b['c']`. A pattern has none.
    fn names(&mut self, names: &mut Vec<(String, bool)>) {
        let before = names.len();
        if self.target(names).is_none() {
            names.truncate(before);
            self.ran_out = self.is_cut && self.text.is_empty();
            self.text = &[];
        }
    }

    fn target(&mut self, names: &mut Vec<(String, bool)>) -> Option<()> {
        loop {
            self.space();
            if self.take(b"]") {
                names.push((self.key()?, false));
                continue;
            }
            if self.take(b")") {
                // `f(x).a`, `(a || b).c`
                self.elements().filter(|&c| c == b'(')?;
                if self.is_group() {
                    return Some(());
                }
                continue;
            }
            let name = self.word()?;
            self.space();
            let is_first = !self.take(b".");
            // (`let [a] = ..`)
            if is_first && is_keyword(name.as_bytes()) || names.len() > 32 {
                return None;
            }
            if is_first && matches!(name.as_str(), "this" | "new") {
                return Some(());
            }
            names.push((name, is_first));
            if is_first {
                return Some(());
            }
        }
    }

    /// Adds the names of the callee in front of a `(` that was read. An argument alone gets no name:
    /// `f(function () {})`.
    fn callee(&mut self, names: &mut Vec<(String, bool)>) -> Option<()> {
        if names.is_empty() {
            return None;
        }
        self.names(names);
        Some(())
    }

    /// The key in front of a `]`, and its `[`.
    fn key(&mut self) -> Option<String> {
        self.space();
        if let Some(name) = self.quoted()? {
            self.space();
            return self.take(b"[").then_some(name);
        }
        (self.elements()? == b'[').then(|| "<computed>".to_owned())
    }

    /// The text in quotes at the end, if there is one. The outer `None`: one that has no name.
    fn quoted(&mut self) -> Option<Option<String>> {
        let Some(quote) = self.text.last().filter(|c| matches!(c, b'\'' | b'"')) else {
            return Some(None);
        };
        let end = self.text.len() - 1;
        let start = self.text[..end].iter().rposition(|c| c == quote)?;
        let name = &self.text[start + 1..end];
        if name.contains(&b'\\') || name.contains(&b'\n') {
            return None;
        }
        let name = core::str::from_utf8(name).ok()?.to_owned();
        self.text = &self.text[..start];
        Some(Some(name))
    }

    /// The key of an object literal in front of a `:`; the inner `None`: `[k]:`. The outer `None`, and nothing
    /// read: it is another `:`.
    fn object_key(&mut self) -> Option<Option<String>> {
        let start = self.text;
        self.space();
        let key = if self.take(b"]") {
            (self.elements() == Some(b'[')).then_some(None)
        } else {
            let quoted = self.quoted().flatten();
            let number = || {
                let word = core::str::from_utf8(self.last_word()).ok()?;
                (!word.is_empty() && word.bytes().all(|c| c.is_ascii_digit())).then_some(word)
            };
            if quoted.is_some() {
                Some(quoted)
            } else if let Some(n) = number().map(str::to_owned) {
                self.text = &self.text[..self.text.len() - n.len()];
                Some(Some(n))
            } else {
                self.word().map(Some)
            }
        };
        self.space();
        let key = key.filter(|_| matches!(self.text.last(), Some(b'{' | b',')));
        if key.is_none() {
            self.text = start;
        }
        key
    }

    /// Whether the `(` that was read last is no call and not the head of a statement.
    fn is_group(&mut self) -> bool {
        self.space();
        let word = self.last_word();
        if word.is_empty() {
            !matches!(
                self.text.last(),
                Some(b')' | b']' | b'}' | b'"' | b'\'' | b'`')
            )
        } else {
            matches!(word, b"return" | b"await" | b"yield")
        }
    }

    /// Goes over `c ? x` in front of a `:`.
    fn condition(&mut self) -> Option<()> {
        let mut open = 1;
        while open > 0 {
            self.operand()?;
            if self.take(b":") {
                open += 1;
            } else if self.take(b"?") {
                open -= 1;
            } else {
                return None;
            }
        }
        self.operand()
    }

    /// Goes over an expression with operators, up to an assignment, a `?`, a `:`, a `,` or an open bracket.
    fn operand(&mut self) -> Option<()> {
        self.back(false).map(|_| ())
    }

    /// Goes over the elements of a list and its open bracket, which it gives.
    fn elements(&mut self) -> Option<u8> {
        self.back(true)
    }

    fn back(&mut self, is_list: bool) -> Option<u8> {
        let mut open = 0;
        // The byte that was read last, and whether it stands right behind the text.
        let (mut next, mut is_near) = (b' ', false);
        loop {
            let len = self.text.len();
            let is_new_line = self.space();
            is_near &= self.text.len() == len;
            let &c = self.text.last()?;
            // (two values with no operator between them: a statement starts at the second one)
            let ends_value = Self::is_name(&c) || matches!(c, b')' | b']' | b'}' | b'\'' | b'"');
            if is_new_line && open == 0 && ends_value && Self::is_name(&next) {
                return None;
            }
            let behind = if is_near { next } else { b' ' };
            match c {
                b')' | b']' | b'}' => open += 1,
                b'(' | b'[' | b'{' if open > 0 => open -= 1,
                b'(' | b'[' | b'{' => {
                    if is_list {
                        self.text = &self.text[..self.text.len() - 1];
                    }
                    return Some(c);
                }
                b'\'' | b'"' | b'`' => {
                    let end = self.text.len() - 1;
                    let start = self.text[..end].iter().rposition(|&q| q == c)?;
                    let inside = &self.text[start..end];
                    if inside.ends_with(b"\\") || c != b'`' && inside.contains(&b'\n') {
                        return None;
                    }
                    self.text = &self.text[..start];
                    (next, is_near) = (c, true);
                    continue;
                }
                b';' if open == 0 => return None,
                b'=' if open == 0 && !is_list && behind == b'>' => return None,
                b',' | b':' if open == 0 && !is_list => return Some(c),
                b'?' if open == 0 && !is_list && behind != b'.' && behind != b'?' => {
                    if !self.text.ends_with(b"??") {
                        return Some(c);
                    }
                }
                b'=' if open == 0 && !is_list && behind != b'=' => {
                    let mut rest = Backward { ..*self };
                    if rest.takes_assign() {
                        return Some(c);
                    }
                }
                _ if open == 0 && Self::is_name(&c) => {
                    let word = self.last_word();
                    if is_keyword(word) {
                        return None;
                    }
                    (next, is_near) = (word[0], true);
                    self.text = &self.text[..self.text.len() - word.len()];
                    continue;
                }
                _ => {}
            }
            (next, is_near) = (c, true);
            self.text = &self.text[..self.text.len() - 1];
        }
    }
}

/// Whether an expression cannot have the word `word` in front of its first operand or between two.
fn is_keyword(word: &[u8]) -> bool {
    matches!(
        word,
        b"return"
            | b"throw"
            | b"case"
            | b"else"
            | b"do"
            | b"const"
            | b"let"
            | b"var"
            | b"default"
            | b"export"
            | b"if"
            | b"while"
            | b"for"
            | b"yield"
    )
}
