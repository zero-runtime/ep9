//! Proxy exotic objects (§10.5; M4-P4 PROXY1 made the kinds and the routing, LB-6, V9-D19;
//! M5-P3 PROXY2 the traps, `Proxy` and `Proxy.revocable`): the kinds PROXY (27) and
//! PROXY_CALLABLE (28) of OBJECT_LAYOUT 4 (`kinds.rs`), their layout, and their 13 internal
//! methods, routed here from `exotic.rs`, `property.rs` and `call.rs`.
//!
//! ```text
//!  PROXY / PROXY_CALLABLE (JS object kinds; object.rs `fixed::PROXY`)
//!  +0  word0 (shape of the cell: prototype null; only private names are stored here)
//!  +8  SLOTS (out-of-line fields) | PROPS | undefined
//!  +16 undefined (no elements)
//!  +24 fixed 0  [[ProxyTarget]]   an object; once revoked null, or undefined if it has [[Construct]]
//!  +32 fixed 1  [[ProxyHandler]]  an object; null once revoked
//! ```
//!
//! The kind is PROXY_CALLABLE when the target is callable at creation (§10.5.14 step 7), so
//! IsCallable stays a kind test (`kinds::is_callable`). Both fields live in the heap cell
//! (plan rule 8) and are traced as Values (object.rs registers both kinds). IsConstructor of
//! a callable proxy is its target's ([`is_constructor`]); a revoked one keeps its answer
//! (§10.5.14 step 7.b): its target field holds null, or `undefined` if it has `[[Construct]]`.
//!
//! Routing (MC-w15-12, H31 fast-path row 3): both kinds are `exotic::is_routed` kinds, so
//! every hook of `exotic.rs` and `property.rs` that can throw sends them here, and the keyless
//! index paths (`property::own_index`) answer `Unknown` for them (the key path asks the
//! proxy). The routed-kind test stays one compare on the hot paths: every routed kind goes
//! through `exotic.rs`. The hooks that cannot throw (`exotic::own_attrs`,
//! `exotic::own_property_keys`) assert in debug builds that they never see a proxy; their
//! fallible forms (`exotic::try_own_attrs`, `property::try_own_property_keys`) route it here.
//! `[[Call]]` and `[[Construct]]` come from `call::call_with` and `call::construct_with`
//! (and so from `slow::call` for bytecode callers).
//!
//! ```text
//!  every internal method      start: native stack and forwarding depth (RangeError), then
//!                             ValidateNonRevokedProxy (TypeError naming the trap)
//!                             trap: GetMethod(handler, name) (TypeError if not callable)
//!  trap undefined             the target's internal method (§10.5.x "If trap is undefined")
//!  trap defined               Call(trap, handler, «target, ...»), then the invariant checks
//!                             of §10.5.x against the target (TypeError, V8's texts)
//! ```
//!
//! | Method | Trap | Invariants checked against the target (§10.5) |
//! |---|---|---|
//! | `[[GetPrototypeOf]]` | getPrototypeOf | an object or null; a non-extensible target's own prototype |
//! | `[[SetPrototypeOf]]` | setPrototypeOf | true on a non-extensible target only for its own prototype |
//! | `[[IsExtensible]]` | isExtensible | the target's answer |
//! | `[[PreventExtensions]]` | preventExtensions | true only if the target is non-extensible |
//! | `[[GetOwnProperty]]` | getOwnPropertyDescriptor | an object or undefined; IsCompatiblePropertyDescriptor; non-configurable and non-writable only as the target's |
//! | `[[DefineOwnProperty]]` | defineProperty | no new property on a non-extensible target; compatible; non-configurable and non-writable only as the target's |
//! | `[[HasProperty]]` | has | false never hides a non-configurable property or one of a non-extensible target |
//! | `[[Get]]` | get | a non-configurable, non-writable data property's value; undefined for a getter-less non-configurable accessor |
//! | `[[Set]]` | set | true never changes such a data property, nor a setter-less non-configurable accessor |
//! | `[[Delete]]` | deleteProperty | true never removes a non-configurable property or one of a non-extensible target |
//! | `[[OwnPropertyKeys]]` | ownKeys | strings and symbols, no duplicates; every non-configurable key; exactly the target's keys if it is non-extensible |
//! | `[[Call]]` | apply | none |
//! | `[[Construct]]` | construct | an object |
//!
//! GC: every Value of a method lives in a Rust local (the conservative stack scan; the heap
//! does not move cells) or in a JS array that a Rust local holds (the `ownKeys` result, the
//! argument array of `apply` and `construct`). The `[[Call]]` and `[[Construct]]` argument
//! lists are on the VM stack's scratch area (`call.rs`).
//!
//! Forwarding depth (M4-P4 fixer B; Codex PROXY1 P-1, R-GC-P4-4). The native stack check
//! alone does not end a recursion through proxies: an optimized build may turn the forward of
//! `[[HasProperty]]` (proxy -> target -> the target's prototype, the proxy again) into a loop
//! at one stack depth, so the stack never runs low. So every internal method also counts its
//! depth: [`MAX_FORWARD_DEPTH`] nested methods on one thread give the RangeError "Maximum
//! call stack size exceeded" (V8's text for the same JS). The count goes up before the trap
//! or the forward and down after it returns (a guard's `Drop`), so the forward is never a
//! tail call, and the bound holds whatever the optimizer does.
//!
//! ```text
//!  a.[[HasProperty]](k)            Object.setPrototypeOf(a, p), p = new Proxy(a, {})
//!   └ p.[[HasProperty]](k)         depth 1
//!      └ a.[[HasProperty]](k)
//!         └ p.[[HasProperty]](k)   depth 2 ... depth MAX_FORWARD_DEPTH + 1: RangeError
//! ```

use core::cell::Cell;

use ep9_value::Throw;

use crate::abi::ready::{self, Name, Ready};
use crate::call;
use crate::conv::{Res, to_boolean, to_number};
use crate::descriptor::Desc;
use crate::error::{Part::Key, Part::Text, bounded_message, stack_overflow, throw_error};
use crate::exotic;
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits, int32_of};
use crate::guard;
use crate::interp::Cx;
use crate::key::{Probe, array_index_of, intern_key, is_property_key};
use crate::kinds::{self as kind, is_callable, is_object, is_symbol};
use crate::object::{self, attr, elems, fixed, is_string, obj};
use crate::property;
use crate::runtime::{Atom, ErrorKind, Runtime};
use crate::{accessor, elements, props, shape, string, symbol};

/// Fixed-field indices (`object::fixed_get` / `fixed_set`).
mod field {
    pub const TARGET: usize = 0;
    pub const HANDLER: usize = 1;
}

/// True for the proxy kinds PROXY and PROXY_CALLABLE (adjacent ids 27 and 28).
#[inline(always)]
pub(crate) fn is_proxy_kind(k: u8) -> bool {
    const _: () = assert!(kind::PROXY.get() + 1 == kind::PROXY_CALLABLE.get());
    k.wrapping_sub(kind::PROXY.get()) <= 1
}

/// True if `v` is a Proxy exotic object (either kind). Any value.
#[inline]
pub(crate) fn is_proxy(v: u64) -> bool {
    is_object(v) && is_proxy_kind(kind::cell_kind(v))
}

/// `[[ProxyTarget]]` of the proxy `p`: an object; once revoked null, or undefined ([`revoke`]).
#[inline]
pub(crate) fn target(p: u64) -> u64 {
    debug_assert!(is_proxy(p));
    object::fixed_get(p, field::TARGET)
}

/// `[[ProxyHandler]]` of the proxy `p`: an object, or null once revoked.
#[inline]
pub(crate) fn handler(p: u64) -> u64 {
    debug_assert!(is_proxy(p));
    object::fixed_get(p, field::HANDLER)
}

/// ProxyCreate(target, handler) (§10.5.14): a new proxy, PROXY_CALLABLE if `target` is
/// callable. TypeError if either is not an object. `target` and `handler` are rooted by the
/// caller (Rust locals). GC point. The `Proxy` constructor and `Proxy.revocable`
/// (`Cx::proxy_create`, ep9_builtins `proxy.rs`) call it.
pub(crate) fn proxy_create(cx: &mut Cx, target: u64, handler: u64) -> Res<u64> {
    // 1-2. If target or handler is not an Object, throw a TypeError exception.
    if !is_object(target) || !is_object(handler) {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Cannot create proxy with a non-object as target or handler",
        ));
    }
    // 3-6. MakeBasicObject; the internal methods are the routed hooks (`exotic.rs`). The
    //      cell's own prototype is null: no walk reads it (a proxy answers [[GetPrototypeOf]]
    //      here).
    // 7. The [[Call]] / [[Construct]] question is the kind (IsCallable is a kind test) and,
    //    for [[Construct]], the target ([`is_constructor`]).
    let k = if is_callable(target) {
        kind::PROXY_CALLABLE
    } else {
        kind::PROXY
    };
    let rt = cx.rt();
    // GC point on TLAB miss: `target` and `handler` live in Rust locals (CSS).
    let c = alloc_proxy_cell(rt, k, k == kind::PROXY_CALLABLE);
    // 8-9. Set P.[[ProxyTarget]] and P.[[ProxyHandler]] (new cell: initializing stores, E2).
    object::init(c, obj::FIXED + 8 * field::TARGET, target);
    object::init(c, obj::FIXED + 8 * field::HANDLER, handler);
    Ok(c.to_value().to_bits())
}

/// A guarded global object (`guard.rs`): a proxy whose handler is the cell `mark`, which is no JS object. GC point.
pub(crate) fn new_guarded(rt: &Runtime, target: u64, mark: u64) -> u64 {
    debug_assert!(guard::is_mark(mark) && !is_callable(target));
    let c = alloc_proxy_cell(rt, kind::PROXY, false);
    object::init(c, obj::FIXED + 8 * field::TARGET, target);
    object::init(c, obj::FIXED + 8 * field::HANDLER, mark);
    c.to_value().to_bits()
}

/// The target field of a revoked proxy that has `[[Construct]]` (§10.5.14 step 7.b: a
/// revoked proxy keeps the internal methods it got at creation). Not an object, so nothing
/// reads it as a target; a revoked proxy without `[[Construct]]` holds null.
const REVOKED_CONSTRUCTOR: u64 = UNDEFINED;

/// The revoke step of a revocable proxy (§28.2.2.1.1 steps 3-5): the handler becomes null,
/// and the target null, or [`REVOKED_CONSTRUCTOR`] when the proxy has `[[Construct]]` (so
/// IsConstructor keeps its creation-time answer, as V8's map bit does). Revoking a revoked
/// proxy changes nothing. Not a GC point.
pub(crate) fn revoke(rt: &Runtime, p: u64) {
    if handler(p) == NULL {
        return;
    }
    let t = if is_constructor(p) {
        REVOKED_CONSTRUCTOR
    } else {
        NULL
    };
    object::fixed_set(rt, p, field::TARGET, t);
    object::fixed_set(rt, p, field::HANDLER, NULL);
}

/// IsConstructor (§7.2.4) of `p` when it is not a FUNCTION (`object::is_constructor` asks
/// this through `bound::is_constructor`): a bound function's or a proxy's is its target's,
/// down a chain of proxies and bound functions in a loop (no Rust recursion). A revoked
/// proxy keeps the answer it had at creation (§10.5.14 step 7.b; [`revoke`] stores it in the
/// target field), so revoking a proxy down the chain changes no outer answer. Not a GC point.
pub(crate) fn is_constructor(p: u64) -> bool {
    let mut f = p;
    loop {
        let k = kind::cell_kind(f);
        if k == kind::PROXY_CALLABLE.get() {
            f = target(f);
            if !is_object(f) {
                return f == REVOKED_CONSTRUCTOR;
            }
        } else if k == kind::BOUND_FUNCTION.get() {
            f = crate::bound::innermost(f);
        } else {
            return k == kind::FUNCTION.get() && object::function_info(f).is_constructor();
        }
    }
}

/// The most proxy internal methods that may run at once on one thread (nested, each
/// waiting for its trap or its target's method): past it a method throws the RangeError
/// "Maximum call stack size exceeded". Above the depth node v24.22.1 reaches in a chain of
/// plain proxies (`'x' in p` passes 4,000 nested proxies and throws at 8,000), so the native
/// stack check usually ends a deep chain first; this bound ends the loop that the stack check
/// cannot see (module doc).
pub(crate) const MAX_FORWARD_DEPTH: u32 = 10_000;

thread_local! {
    /// Proxy internal methods now running on this thread ([`Forward`]). Per thread, not per
    /// isolate: the nesting is on the native stack, which one thread's isolates share.
    static FORWARD_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// One level of forwarding depth, held while a proxy internal method runs its trap or its
/// target's method; its `Drop` gives the level back (also on an error return).
struct Forward;

impl Forward {
    /// Takes one level, or `None` at [`MAX_FORWARD_DEPTH`].
    #[inline]
    fn enter() -> Option<Forward> {
        FORWARD_DEPTH.with(|d| {
            let n = d.get();
            if n >= MAX_FORWARD_DEPTH {
                return None;
            }
            d.set(n + 1);
            Some(Forward)
        })
    }
}

impl Drop for Forward {
    #[inline]
    fn drop(&mut self) {
        FORWARD_DEPTH.with(|d| d.set(d.get() - 1));
    }
}

/// The forwarding depth now in use on this thread (tests: 0 outside any proxy method).
#[cfg(test)]
pub(crate) fn forward_depth() -> u32 {
    FORWARD_DEPTH.with(Cell::get)
}

/// A proxy internal method after its common start ([`trap`]): the target, the handler, the
/// trap (undefined when the handler has none), and the depth level, held until the method
/// returns.
struct Trap {
    target: u64,
    handler: u64,
    trap: u64,
    _level: Forward,
}

impl Trap {
    /// True if the handler has no trap: the method takes the target's ("If trap is
    /// undefined").
    #[inline]
    fn none(&self) -> bool {
        self.trap == UNDEFINED
    }
}

/// The 13 traps (§10.5). The value is the column of the trap in a [`TrapCache`] row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum TrapName {
    Get,
    Set,
    Has,
    DeleteProperty,
    OwnKeys,
    GetOwnPropertyDescriptor,
    DefineProperty,
    GetPrototypeOf,
    SetPrototypeOf,
    IsExtensible,
    PreventExtensions,
    Apply,
    Construct,
}

impl TrapName {
    /// The property name of the trap on the handler.
    const fn text(self) -> &'static str {
        match self {
            TrapName::Get => "get",
            TrapName::Set => "set",
            TrapName::Has => "has",
            TrapName::DeleteProperty => "deleteProperty",
            TrapName::OwnKeys => "ownKeys",
            TrapName::GetOwnPropertyDescriptor => "getOwnPropertyDescriptor",
            TrapName::DefineProperty => "defineProperty",
            TrapName::GetPrototypeOf => "getPrototypeOf",
            TrapName::SetPrototypeOf => "setPrototypeOf",
            TrapName::IsExtensible => "isExtensible",
            TrapName::PreventExtensions => "preventExtensions",
            TrapName::Apply => "apply",
            TrapName::Construct => "construct",
        }
    }
}

// ---- where a handler keeps its traps (TRAP-CACHE) --------------------------------------------
//
// ```text
//  trap(p, name)   entry = rows[handler's ShapeId][name], if it is of that ShapeId:
//    an own data field: its byte offset  ──► the value is read from the handler
//    "no object on the chain has it"     ──► undefined, while no prototype changed
//    no entry                            ──► one walk (`find_trap`): the value, and the entry for
//                                            the next time if the shape tells where the trap is
// ```
//
// - Only a handler of kind OBJECT with a fast shape has entries. Such a shape tells each own
//   property: which key is in which field, and that it is a data property. A new, deleted or
//   redefined property is another shape. The value is read each time, so a new trap function in
//   the same field is seen.
// - "Absent" is a fact of the prototypes too. They are fixed by the shape, and each structural
//   change of a prototype counts up `ShapeState::proto_epoch` (`shape::note_change`), so the
//   entry holds only while the count is the one it was made under. At the last count
//   (`shape::EPOCH_SATURATED`) nothing is absent from the cache.
// - An inherited trap (a handler that is a class instance), an accessor and a handler in dictionary
//   mode have no entry. They cost one walk at each use, as with no cache.
// - Emptied at every GC with the shape lookup cache (`shape_cache.rs`, which holds this table):
//   a dead shape's id can name a new one. No Value is in it: no root, no barrier.

use ep9_bytecode::{Opcode, OperandScale};
use ep9_heap::gc_state;
use ep9_value::{ShapeId, Word0, encoding::NUMBER_TAG};

use crate::function_info::{FunctionInfo, fi_flags};

/// Bytes of a PROXY / PROXY_CALLABLE cell (0 in-object slots, 2 fixed fields).
const PROXY_SIZE: usize = obj::FIXED + 8 * fixed::PROXY;
/// Bytes of a 0-field ARRAY cell.
const ARRAY_SIZE: usize = obj::FIXED + 8 * object::arr::FIXED;
/// Word0 of a new ELEMENTS cell.
const ELEMS_WORD0: u64 = Word0::pack(ShapeId::new(0), gc_state::WHITE, kind::ELEMENTS.get(), 0);
/// Most arguments for single-bump TLAB `array_from_list`.
const MAX_TLAB_ARGS: usize = 64;
const _: () = assert!(elems::DATA + 8 * MAX_TLAB_ARGS + ARRAY_SIZE <= 1 << 13);

/// Allocates a PROXY / PROXY_CALLABLE cell from the TLAB using its cached initial shape and
/// pre-packed `Word0`, falling back to `object::alloc_from_shape` on TLAB miss. GC point on miss.
#[inline(always)]
fn alloc_proxy_cell(rt: &Runtime, k: ep9_heap::KindId, callable: bool) -> ep9_heap::CellPtr {
    let (shape, word0) = rt.shape_cache.traps().proxy_shape_word0(rt, k, callable);
    // SAFETY: `PROXY_SIZE` is the exact size of a PROXY/PROXY_CALLABLE cell with 0 in-object
    // slots and live `shape`. GC point on fallback: `shape` lives in this frame.
    match unsafe { rt.heap.alloc_in_tlab(PROXY_SIZE, word0) } {
        Some(c) => c,
        None => object::alloc_from_shape(rt, k, shape),
    }
}

/// Relocation-independent content/PRNG hash of a property key for cache indexing (H12-Q2: never
/// hashes a heap-cell address). Returns 0 for non-atom strings (which never populate direct slots).
#[inline(always)]
fn key_slot_hash(key: u64) -> u32 {
    if string::is_atom(key) {
        // SAFETY: an atom is a live string cell with its content hash at +strf::HASH.
        unsafe { object::cell(key).field::<u32>(string::strf::HASH).read() >> 2 }
    } else if is_symbol(key) {
        symbol::hash(key)
    } else {
        0
    }
}

/// The rows of a [`TrapCache`]: handler shapes that have a row at the same time.
const TRAP_ROWS: usize = 8;
/// The entries of a row: one per trap ([`TrapName`]).
const TRAP_ROW: usize = 16;
/// [`TrapEntry::place`] of a trap that no object on the handler's chain has. Field byte offsets
/// are multiples of 8 (`>= 16`), so 0 never collides with an encoded field place.
const NO_TRAP: u32 = 0;

/// Entries in the per-operation direct proxy caches (power of two, flushed on every GC).
const GET_FAST_LEN: usize = 16;
const SET_FAST_LEN: usize = 8;
const HAS_FAST_LEN: usize = 8;
const APPLY_FAST_LEN: usize = 4;

/// Encodes `(in_slots, byte_offset)` of a fast-shape field into a non-zero `u32`:
/// bit 0 is `in_slots`, bits 1..31 are the byte offset (always a multiple of 8, `>= 16`).
#[inline(always)]
fn encode_place(s: u64, field: usize) -> u32 {
    let (in_slots, off) = props::field_place(s, field);
    debug_assert!(off >= 16 && off & 1 == 0 && off <= u32::MAX as usize);
    (off as u32) | u32::from(in_slots)
}

/// Reads the field at `place` (encoded by [`encode_place`]) from the live object cell `c`.
#[inline(always)]
fn read_place(c: ep9_heap::CellPtr, place: u32) -> u64 {
    let holder = if place & 1 == 0 {
        c
    } else {
        object::cell(object::rd(c, obj::SLOTS))
    };
    object::rd(holder, (place & !1) as usize)
}

/// Writes `v` to the field at `place` (encoded by [`encode_place`]) of the live object cell `c`.
#[inline(always)]
fn write_place(heap: &ep9_heap::Heap, c: ep9_heap::CellPtr, place: u32, v: u64) {
    let holder = if place & 1 == 0 {
        c
    } else {
        object::cell(object::rd(c, obj::SLOTS))
    };
    object::wr(heap, holder, (place & !1) as usize, v);
}

/// Writes a non-cell value `v` (such as an int32, E1) directly to `place` with no write barrier.
#[inline(always)]
fn init_place(c: ep9_heap::CellPtr, place: u32, v: u64) {
    let holder = if place & 1 == 0 {
        c
    } else {
        object::cell(object::rd(c, obj::SLOTS))
    };
    object::init(holder, (place & !1) as usize, v);
}

/// One entry; an empty one has the ShapeId 0, which no shape has.
#[derive(Default)]
struct TrapEntry {
    /// The handler's ShapeId.
    shape: Cell<u32>,
    /// Encoded byte offset of the field (`(off as u32) | u32::from(in_slots)`), or [`NO_TRAP`].
    place: Cell<u32>,
    /// `ShapeState::proto_epoch` when a [`NO_TRAP`] entry was made.
    epoch: Cell<u32>,
}

/// Cached direct `[[Get]]` fast-path entry (no-trap or verified forwarding `get(t, k) { return t[k]; }`).
/// Flushed on every GC (no Value roots).
#[derive(Default)]
struct GetFastEntry {
    handler_shape: Cell<u32>,
    target_shape: Cell<u32>,
    key: Cell<u64>,
    target_place: Cell<u32>,
    /// [`NO_TRAP`] for no-trap forwarding, else encoded field place of own `get` on handler.
    trap_place: Cell<u32>,
    /// Exact `trap` Function bits when `trap_place != NO_TRAP`, else 0.
    trap_fn: Cell<u64>,
    /// `proto_epoch` when `trap_place == NO_TRAP`, else `GetKeyedProperty` feedback slot index.
    epoch_or_slot: Cell<u32>,
    /// Elided trap frame slots (+ T1 `FILL` margin) when `trap_place != NO_TRAP`.
    trap_slots: Cell<u32>,
}

/// Cached direct `[[Set]]` fast-path entry for verified forwarding `set(t, k, v) { t[k] = v; return true; }`.
/// Flushed on every GC (no Value roots).
#[derive(Default)]
struct SetFastEntry {
    handler_shape: Cell<u32>,
    target_shape: Cell<u32>,
    key: Cell<u64>,
    target_place: Cell<u32>,
    trap_place: Cell<u32>,
    trap_fn: Cell<u64>,
    slot: Cell<u32>,
    /// Elided trap frame slots (+ T1 `FILL` margin).
    trap_slots: Cell<u32>,
    /// Field representation (`shape::rep::*`) captured after `before_field_store` cleared CONST.
    rep: Cell<u8>,
}

/// Cached direct `[[HasProperty]]` fast-path entry (no-trap or verified `has(t, k) { return k in t; }`).
/// Flushed on every GC (no Value roots).
#[derive(Default)]
struct HasFastEntry {
    handler_shape: Cell<u32>,
    target_shape: Cell<u32>,
    key: Cell<u64>,
    target_place: Cell<u32>,
    trap_place: Cell<u32>,
    trap_fn: Cell<u64>,
    epoch_or_slot: Cell<u32>,
    /// Elided trap frame slots (+ T1 `FILL` margin) when `trap_place != NO_TRAP`.
    trap_slots: Cell<u32>,
}

/// Cached direct `[[Call]]` fast-path entry for verified forwarding `apply(t, _, args) { return t(args[0], args[1]); }`
/// over a verified pure 2-arg int32 leaf target function. Flushed on every GC (no Value roots).
#[derive(Default)]
struct ApplyFastEntry {
    handler_shape: Cell<u32>,
    trap_place: Cell<u32>,
    trap_fn: Cell<u64>,
    target_fn: Cell<u64>,
    /// Combined elided trap + target frame slots (+ T1 `FILL` margin for each).
    total_slots: Cell<u32>,
    op: Cell<u8>,
}

/// Where the handlers of an isolate keep their traps.
#[derive(Default)]
pub(crate) struct TrapCache {
    rows: [[TrapEntry; TRAP_ROW]; TRAP_ROWS],
    /// Initial shapes of PROXY (0) and PROXY_CALLABLE (1) under null prototype; 0 when empty.
    proxy_shapes: [Cell<u64>; 2],
    /// Pre-packed initial `Word0` for PROXY (0) and PROXY_CALLABLE (1); 0 when empty.
    proxy_word0: [Cell<u64>; 2],
    get_fast: [GetFastEntry; GET_FAST_LEN],
    set_fast: [SetFastEntry; SET_FAST_LEN],
    has_fast: [HasFastEntry; HAS_FAST_LEN],
    apply_fast: [ApplyFastEntry; APPLY_FAST_LEN],
    /// True if an entry was made since the last [`TrapCache::flush`].
    used: Cell<bool>,
    /// The other facts of the builtins that hold up to the next GC (`abi/ready.rs`).
    ready: Ready,
}

impl TrapCache {
    /// Empties the cache (every GC). Not a GC point.
    pub(crate) fn flush(&self) {
        if self.used.replace(false) {
            for e in self.rows.iter().flatten() {
                e.shape.set(0);
            }
            self.proxy_shapes[0].set(0);
            self.proxy_shapes[1].set(0);
            self.proxy_word0[0].set(0);
            self.proxy_word0[1].set(0);
            for e in &self.get_fast {
                e.handler_shape.set(0);
                e.key.set(0);
                e.trap_fn.set(0);
            }
            for e in &self.set_fast {
                e.handler_shape.set(0);
                e.key.set(0);
                e.trap_fn.set(0);
            }
            for e in &self.has_fast {
                e.handler_shape.set(0);
                e.key.set(0);
                e.trap_fn.set(0);
            }
            for e in &self.apply_fast {
                e.handler_shape.set(0);
                e.trap_fn.set(0);
                e.target_fn.set(0);
            }
        }
        self.ready.flush();
    }

    /// Initial shape and pre-packed `Word0` for `k` (`PROXY` or `PROXY_CALLABLE`, prototype null,
    /// 0 in-object slots). GC point only on cache miss.
    #[inline(always)]
    fn proxy_shape_word0(&self, rt: &Runtime, k: ep9_heap::KindId, callable: bool) -> (u64, u64) {
        let i = usize::from(callable);
        let s = self.proxy_shapes[i].get();
        if s != 0 {
            return (s, self.proxy_word0[i].get());
        }
        self.find_proxy_shape(rt, k, callable)
    }

    #[cold]
    #[inline(never)]
    fn find_proxy_shape(&self, rt: &Runtime, k: ep9_heap::KindId, callable: bool) -> (u64, u64) {
        let s = shape::initial_shape(rt, NULL, k, 0);
        let id = rt.heap.shape_id_of(object::cell(s));
        let word0 = Word0::pack(id, gc_state::WHITE, k.get(), 0);
        let i = usize::from(callable);
        self.proxy_shapes[i].set(s);
        self.proxy_word0[i].set(word0);
        self.used.set(true);
        (s, word0)
    }

    #[inline(always)]
    fn get_slot(&self, h_id: u32, t_id: u32, key: u64) -> &GetFastEntry {
        let h = ((h_id ^ t_id) >> 6) ^ key_slot_hash(key);
        &self.get_fast[(h as usize) & (GET_FAST_LEN - 1)]
    }

    #[inline(always)]
    fn set_slot(&self, h_id: u32, t_id: u32, key: u64) -> &SetFastEntry {
        let h = ((h_id ^ t_id) >> 6) ^ key_slot_hash(key);
        &self.set_fast[(h as usize) & (SET_FAST_LEN - 1)]
    }

    #[inline(always)]
    fn has_slot(&self, h_id: u32, t_id: u32, key: u64) -> &HasFastEntry {
        let h = ((h_id ^ t_id) >> 6) ^ key_slot_hash(key);
        &self.has_fast[(h as usize) & (HAS_FAST_LEN - 1)]
    }

    #[inline(always)]
    fn apply_slot(&self, h_id: u32, target: u64) -> &ApplyFastEntry {
        // H12-Q2: hash `FunctionInfo` (immutable non-heap Rust memory), never the `target` cell
        // address.
        let fi_hash = if kind::cell_kind(target) == kind::FUNCTION.get() {
            (core::ptr::from_ref(object::function_info(target)).addr() as u32) >> 5
        } else {
            0
        };
        let h = (h_id >> 6) ^ fi_hash;
        &self.apply_fast[(h as usize) & (APPLY_FAST_LEN - 1)]
    }

    /// The ready-made shapes and places of the builtins: empty after every GC too.
    #[inline(always)]
    pub(crate) fn ready(&self) -> &Ready {
        &self.ready
    }

    /// The place of the entry of `name` for the handler ShapeId `id`: the entry is of `id` if its
    /// `shape` equals `id`.
    #[inline(always)]
    fn at_id(&self, id: u32, name: TrapName) -> &TrapEntry {
        // A SHAPE cell has 64 bytes.
        let row = (id >> 6) as usize & (TRAP_ROWS - 1);
        &self.rows[row][name as usize & (TRAP_ROW - 1)]
    }

    /// The entries in use (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        let all = self.rows.iter().flatten();
        all.filter(|e| e.shape.get() != 0).count()
    }
}

/// Returns `(h_id, place, epoch)` from the trap cache if `h` has a currently valid cached entry
/// for `name` (rejecting stale or saturated [`NO_TRAP`] entries).
#[inline(always)]
fn cached_trap_place(rt: &Runtime, h: u64, name: TrapName) -> Option<(u32, u32, u32)> {
    let c = object::cell(h);
    // SAFETY: `h` is a live JS object cell (crate invariant).
    let id = unsafe { c.header() }.shape_id().get();
    let e = rt.shape_cache.traps().at_id(id, name);
    if e.shape.get() != id {
        return None;
    }
    let place = e.place.get();
    let epoch = e.epoch.get();
    if place == NO_TRAP && (epoch != rt.shapes.proto_epoch.get() || epoch == shape::EPOCH_SATURATED)
    {
        return None;
    }
    Some((id, place, epoch))
}

/// Get(handler, name) from the trap cache: the value, or `None` when the cache has no answer.
/// Not a GC point.
#[inline(always)]
fn cached_trap(rt: &Runtime, h: u64, name: TrapName) -> Option<u64> {
    let c = object::cell(h);
    // SAFETY: `h` is a live JS object cell (crate invariant).
    let id = unsafe { c.header() }.shape_id().get();
    let e = rt.shape_cache.traps().at_id(id, name);
    if e.shape.get() != id {
        return None;
    }
    let place = e.place.get();
    if place == NO_TRAP {
        let now = rt.shapes.proto_epoch.get();
        return (e.epoch.get() == now && now != shape::EPOCH_SATURATED).then_some(UNDEFINED);
    }
    let v = read_place(c, place);
    // HOLE: a lazy namespace key (a handler like `Math`): the `Get` swaps it (INTL-I1-D8).
    (v != HOLE).then_some(v)
}

/// Get(handler, name) when the trap cache has no answer: one walk over the chain of the handler
/// `h`. It also makes the entry, if the shape of `h` tells where the trap is (the section
/// comment), so an entry never costs a second walk. GC point (the atom, a getter, a lazy
/// namespace key, a handler that is a proxy).
fn find_trap(cx: &mut Cx, h: u64, name: TrapName) -> Res<u64> {
    let rt = cx.rt();
    // GC point: `h` lives in a Rust local. Its shape is read after it.
    let key = crate::atoms::intern_str(rt, name.text());
    let s = shape::shape_of(h);
    // Where the walk starts: past `h` once its shape says that it has no such property.
    let mut from = h;
    if kind::cell_kind(h) == kind::OBJECT.get() && !shape::is_dictionary(s) {
        match crate::shape_cache::lookup(rt, s, key, Probe::Bits) {
            Some(f) if f.details.is_accessor() => {}
            Some(f) => {
                note_trap(rt, s, name, encode_place(s, f.index));
                if let Some(v) = cached_trap(rt, h, name) {
                    return Ok(v);
                }
            }
            // The name of a trap is not an index, so no element of `h` has it.
            None => from = shape::proto(s),
        }
    }
    let hit = if from == NULL {
        Some((UNDEFINED, 0))
    } else {
        property::stored_get(rt, from, key)
    };
    match hit {
        // `(undefined, 0)`: no object on the chain has it (or one has it as undefined for good).
        Some((UNDEFINED, 0)) if from != h => {
            note_trap(rt, s, name, NO_TRAP);
            Ok(UNDEFINED)
        }
        Some((pair, a)) if a & attr::ACCESSOR != 0 => accessor::call_getter(cx, pair, h),
        Some((v, _)) => Ok(v),
        None => property::get_from(cx, h, key),
    }
}

/// Makes the entry of `name` for the handler shape `s`. Not a GC point.
fn note_trap(rt: &Runtime, s: u64, name: TrapName, place: u32) {
    let cache = rt.shape_cache.traps();
    let id = rt.heap.shape_id_of(object::cell(s)).get();
    let e = cache.at_id(id, name);
    e.shape.set(id);
    e.place.set(place);
    e.epoch.set(rt.shapes.proto_epoch.get());
    cache.used.set(true);
}

// ---- direct forwarding traps (PROXY-DIRECT, modeled on accessor::direct_read) ------------------
//
// Forwarding proxy traps such as `get(t, k) { return t[k]; }`,
// `set(t, k, v) { t[k] = v; return true; }`, `has(t, k) { return k in t; }` and
// `apply(t, _, args) { return t(args[0], args[1]); }` over a pure 2-arg int32 leaf target
// run no observable JS, allocate nothing, cannot throw, and satisfy all Proxy §10.5 invariants
// when the target is a plain fast-shape OBJECT with the corresponding own data property (or,
// for `apply`, when `args.len() >= 2` and the first two arguments are int32s).
//
// Every fast path checks `call::human_fast_paths(rt)`, native + VM stack capacity
// (`direct_stack_fits`), `FORWARD_DEPTH`, `cx.budget`, `!fi.slot.is_debug_copy()`,
// `fi.vector.get() != UNDEFINED`, and profile recording (`fi.records`), falling back cleanly to
// the real JS call otherwise.

/// VM stack slots needed by a bytecode frame for `fi` with `argc` arguments, plus the 4-slot T1
/// `FILL` margin (`native.rs`), matching both T0 `push_frame` and T1 native frame checks.
#[inline(always)]
fn frame_slots(fi: &FunctionInfo, argc: u32) -> u32 {
    (call::frame_args(argc, fi.parameter_count)
        + 1
        + crate::frame::HEADER
        + fi.register_count as usize
        + 4) as u32
}

/// True when both the native stack (with `HOST_ARM_NATIVE_SLACK`) and the VM value stack have room
/// for `slots` additional words above the current frame/scratch top.
#[inline(always)]
fn direct_stack_fits(cx: &Cx, slots: u32) -> bool {
    let rt = cx.rt();
    call::host_native_stack_ok(rt)
        && call::top_of(cx, rt.stack().fp())
            .wrapping_add(slots as usize)
            .addr()
            <= cx.stack_limit.addr()
}

/// One-byte register operands of `a0`, `a1`, `a2`.
const A0: u8 = 0xFE;
const A1: u8 = 0xFD;
const A2: u8 = 0xFC;

const APPLY_ADD_OR0: u8 = 1;
const APPLY_SUB_OR0: u8 = 2;
const APPLY_ADD: u8 = 3;
const APPLY_SUB: u8 = 4;
const APPLY_BIT_OR: u8 = 5;
const APPLY_BIT_AND: u8 = 6;
const APPLY_BIT_XOR: u8 = 7;

const _: () = {
    use crate::frame::slot;
    use crate::interp::dsl::R;
    assert!(R::from_operand(A0 as i8 as i32).0 == slot::PARAM0);
    assert!(R::from_operand(A1 as i8 as i32).0 == slot::PARAM0 - 1);
    assert!(R::from_operand(A2 as i8 as i32).0 == slot::PARAM0 - 2);
    let s = OperandScale::Single;
    assert!(Opcode::Ldar.info().size(s) == 2);
    assert!(Opcode::Star.info().size(s) == 2);
    assert!(Opcode::LdaZero.info().size(s) == 1);
    assert!(Opcode::LdaSmi.info().size(s) == 2);
    assert!(Opcode::LdaTrue.info().size(s) == 1);
    assert!(Opcode::GetKeyedProperty.info().size(s) == 3);
    assert!(Opcode::SetKeyedProperty.info().size(s) == 4);
    assert!(Opcode::TestIn.info().size(s) == 3);
    assert!(Opcode::CallUndefinedReceiver2.info().size(s) == 5);
    assert!(Opcode::Add.info().size(s) == 3);
    assert!(Opcode::Sub.info().size(s) == 3);
    assert!(Opcode::BitwiseOr.info().size(s) == 3);
    assert!(Opcode::BitwiseAnd.info().size(s) == 3);
    assert!(Opcode::BitwiseXor.info().size(s) == 3);
    assert!(Opcode::BitwiseOrSmi.info().size(s) == 3);
    assert!(Opcode::Return.info().size(s) == 1);
};

#[inline(always)]
fn is_int32(v: u64) -> bool {
    v & NUMBER_TAG == NUMBER_TAG
}

/// Returns the `FunctionInfo` of `f` if it is a warmed-up normal/arrow bytecode function with
/// no debugger twin active. Not a GC point.
#[inline(always)]
fn direct_bytecode_info<'a>(f: u64) -> Option<&'a FunctionInfo> {
    if kind::cell_kind(f) != kind::FUNCTION.get() {
        return None;
    }
    let fi = object::function_info(f);
    const DISALLOWED: u32 = fi_flags::CLASS_CONSTRUCTOR
        | fi_flags::GENERATOR
        | fi_flags::ASYNC
        | fi_flags::ASYNC_GENERATOR;
    if !fi.is_bytecode()
        || fi.vector.get() == UNDEFINED
        || fi.flags & DISALLOWED != 0
        || fi.slot.is_debug_copy()
    {
        return None;
    }
    Some(fi)
}

/// True if `slot` of `fi`'s feedback vector already records a non-index key on a plain `OBJECT`.
#[inline(always)]
fn keyed_recorded(fi: &FunctionInfo, slot: u32, key: u64) -> bool {
    use crate::profile::keyed;
    let v = fi.vector.get();
    if v == UNDEFINED || slot >= crate::feedback::slot_count(v) {
        return false;
    }
    let bits = crate::feedback::value(v, slot) as u32;
    let kbit = if is_symbol(key) {
        keyed::SYMBOL
    } else {
        keyed::NAME
    };
    let want = keyed::OBJECT | kbit;
    bits & want == want
}

/// Matches `get(t, k) { return t[k]; }` -> feedback slot of `GetKeyedProperty`.
#[inline(always)]
fn direct_get_slot(fi: &FunctionInfo) -> Option<u32> {
    if fi.code_len < 6 {
        return None;
    }
    let code = fi.code;
    // SAFETY: `code` is verified bytecode of length >= 6.
    let at = |i: usize| unsafe { *code.add(i) };
    if at(0) == Opcode::Ldar as u8
        && at(1) == A1
        && at(2) == Opcode::GetKeyedProperty as u8
        && at(3) == A0
        && at(5) == Opcode::Return as u8
    {
        Some(u32::from(at(4)))
    } else {
        None
    }
}

/// Matches `set(t, k, v) { t[k] = v; return true; }` -> feedback slot of `SetKeyedProperty`.
#[inline(always)]
fn direct_set_slot(fi: &FunctionInfo) -> Option<u32> {
    if fi.code_len < 8 {
        return None;
    }
    let code = fi.code;
    // SAFETY: `code` is verified bytecode of length >= 8.
    let at = |i: usize| unsafe { *code.add(i) };
    if at(0) == Opcode::Ldar as u8
        && at(1) == A2
        && at(2) == Opcode::SetKeyedProperty as u8
        && at(3) == A0
        && at(4) == A1
        && at(6) == Opcode::LdaTrue as u8
        && at(7) == Opcode::Return as u8
    {
        Some(u32::from(at(5)))
    } else {
        None
    }
}

/// Matches `has(t, k) { return k in t; }` -> feedback slot of `TestIn`.
#[inline(always)]
fn direct_has_slot(fi: &FunctionInfo) -> Option<u32> {
    if fi.code_len < 6 {
        return None;
    }
    let code = fi.code;
    // SAFETY: `code` is verified bytecode of length >= 6.
    let at = |i: usize| unsafe { *code.add(i) };
    if at(0) == Opcode::Ldar as u8
        && at(1) == A0
        && at(2) == Opcode::TestIn as u8
        && at(3) == A1
        && at(5) == Opcode::Return as u8
    {
        Some(u32::from(at(4)))
    } else {
        None
    }
}

/// Matches `apply(t, thisArg, args) { return t(args[0], args[1]); }`.
#[inline(always)]
fn is_direct_apply2(fi: &FunctionInfo) -> bool {
    if fi.code_len < 19 {
        return false;
    }
    let code = fi.code;
    // SAFETY: `code` is verified bytecode of length >= 19.
    let at = |i: usize| unsafe { *code.add(i) };
    if at(0) != Opcode::LdaZero as u8
        || at(1) != Opcode::GetKeyedProperty as u8
        || at(2) != A2
        || at(4) != Opcode::Star as u8
        || at(6) != Opcode::LdaSmi as u8
        || at(7) != 1
        || at(8) != Opcode::GetKeyedProperty as u8
        || at(9) != A2
        || at(11) != Opcode::Star as u8
        || at(13) != Opcode::CallUndefinedReceiver2 as u8
        || at(14) != A0
        || at(18) != Opcode::Return as u8
    {
        return false;
    }
    let (r0, r1) = (at(5), at(12));
    (r0 as i8) >= 0 && (r1 as i8) >= 0 && r0 != r1 && at(15) == r0 && at(16) == r1
}

/// Matches a pure 2-arg int32 leaf function `(a, b) => (a OP b) [| 0]`.
#[inline(always)]
fn direct_int32_binop(fi: &FunctionInfo) -> Option<u8> {
    if fi.code_len < 6 {
        return None;
    }
    let code = fi.code;
    // SAFETY: `code` is verified bytecode of length >= 6 (and >= 9 in the `| 0` arm).
    let at = |i: usize| unsafe { *code.add(i) };
    if at(0) != Opcode::Ldar as u8 || at(1) != A1 || at(3) != A0 {
        return None;
    }
    let op = at(2);
    if fi.code_len >= 9
        && at(5) == Opcode::BitwiseOrSmi as u8
        && at(6) == 0
        && at(8) == Opcode::Return as u8
    {
        if op == Opcode::Add as u8 {
            return Some(APPLY_ADD_OR0);
        }
        if op == Opcode::Sub as u8 {
            return Some(APPLY_SUB_OR0);
        }
        return None;
    }
    if at(5) != Opcode::Return as u8 {
        return None;
    }
    match op {
        x if x == Opcode::Add as u8 => Some(APPLY_ADD),
        x if x == Opcode::Sub as u8 => Some(APPLY_SUB),
        x if x == Opcode::BitwiseOr as u8 => Some(APPLY_BIT_OR),
        x if x == Opcode::BitwiseAnd as u8 => Some(APPLY_BIT_AND),
        x if x == Opcode::BitwiseXor as u8 => Some(APPLY_BIT_XOR),
        _ => None,
    }
}

/// Evaluates a matched pure 2-arg int32 binop without allocating, throwing, or missing profile
/// overflow records.
#[inline(always)]
fn eval_direct_int32_binop(op: u8, a: i32, b: i32, records: bool) -> Option<i32> {
    match op {
        APPLY_ADD_OR0 => {
            if records {
                a.checked_add(b)
            } else {
                Some(a.wrapping_add(b))
            }
        }
        APPLY_SUB_OR0 => {
            if records {
                a.checked_sub(b)
            } else {
                Some(a.wrapping_sub(b))
            }
        }
        APPLY_ADD => a.checked_add(b),
        APPLY_SUB => a.checked_sub(b),
        APPLY_BIT_OR => Some(a | b),
        APPLY_BIT_AND => Some(a & b),
        APPLY_BIT_XOR => Some(a ^ b),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: counts of `PROXY-DIRECT` fast-path hits.
    pub(crate) static DIRECT_GETS: Cell<u32> = const { Cell::new(0) };
    pub(crate) static DIRECT_SETS: Cell<u32> = const { Cell::new(0) };
    pub(crate) static DIRECT_HAS: Cell<u32> = const { Cell::new(0) };
    pub(crate) static DIRECT_APPLIES: Cell<u32> = const { Cell::new(0) };
}

#[cold]
#[inline(never)]
fn revoked_error(cx: &mut Cx, name: TrapName) -> Throw {
    let msg = format!(
        "Cannot perform '{}' on a proxy that has been revoked",
        name.text()
    );
    throw_error(cx, ErrorKind::TypeError, &msg)
}

#[cold]
#[inline(never)]
fn not_callable_error(cx: &mut Cx, name: TrapName, m: u64) -> Throw {
    // V8 names an object `#<Object>` here (its no-side-effect ToString).
    let what = if is_object(m) {
        Text("#<Object>")
    } else {
        Key(m)
    };
    let msg = bounded_message(&[
        Text("'"),
        what,
        Text("' returned for property '"),
        Text(name.text()),
        Text("' of object '#<Object>' is not a function"),
    ]);
    throw_error(cx, ErrorKind::TypeError, &msg)
}

/// The common start of every internal method of the proxy `p`: the native stack check and
/// the forwarding depth check (both the RangeError "Maximum call stack size exceeded"), then
/// ValidateNonRevokedProxy (§10.5.15; TypeError with V8's text naming `name`), then
/// GetMethod(handler, name) (§7.3.11): undefined or null is no trap, a value that is not
/// callable is a TypeError. The value comes from the trap cache when it can. GC point (the trap
/// name's atom, a getter on the handler).
#[inline(always)]
fn trap(cx: &mut Cx, p: u64, name: TrapName) -> Res<Trap> {
    if !cx.rt().native_stack_ok() {
        return stack_overflow(cx);
    }
    let Some(level) = Forward::enter() else {
        return stack_overflow(cx);
    };
    let h = handler(p);
    if h == NULL {
        return Err(revoked_error(cx, name));
    }
    let t = target(p);
    // GC point: `p`, `t` and `h` live in Rust locals. A getter on the handler may revoke
    // `p`; the steps go on with the target and handler read above (§10.5.x steps 2-4).
    let m = match cached_trap(cx.rt(), h, name) {
        Some(m) => m,
        None => find_trap(cx, h, name)?,
    };
    let m = if m == UNDEFINED || m == NULL {
        UNDEFINED
    } else if is_callable(m) {
        m
    } else {
        return Err(not_callable_error(cx, name, m));
    };
    Ok(Trap {
        target: t,
        handler: h,
        trap: m,
        _level: level,
    })
}

/// A TypeError with the text `'<trap>' on proxy: <rest>` (V8's form).
fn invariant(cx: &mut Cx, parts: &[crate::error::Part<'_>]) -> Throw {
    let msg = bounded_message(parts);
    throw_error(cx, ErrorKind::TypeError, &msg)
}

/// Call(trap, handler, args) of a [`Trap`] with a defined trap. GC point, runs JS.
#[inline]
fn call_trap<const N: usize>(cx: &mut Cx, t: &Trap, args: [u64; N]) -> Res<u64> {
    crate::abi::call_with_args(cx, t.trap, t.handler, args)
}

/// IsExtensible(target) (§7.2.5) for any object. GC point.
#[inline]
fn target_extensible(cx: &mut Cx, target: u64) -> Res<bool> {
    property::try_is_extensible(cx, target)
}

/// `target.[[GetOwnProperty]](key)` as a complete descriptor, or `None`. GC point.
#[inline]
fn target_desc(cx: &mut Cx, target: u64, key: u64) -> Res<Option<Desc>> {
    property::get_own_property(cx, target, key)
}

/// The attributes of the target's own property `key` with no descriptor made: `Some(None)` if
/// the target has none, `None` if only [`target_desc`] can tell (a kind whose hooks answer keys,
/// an exotic property that this function does not know). Most trap results need no more: an
/// invariant asks about a non-configurable property. No JS, not a GC point.
#[inline(always)]
fn target_attrs(rt: &Runtime, target: u64, key: u64) -> Option<Option<i32>> {
    if !(is_symbol(key) || string::is_atom(key)) {
        return None;
    }
    let k = kind::cell_kind(target);
    if k == kind::OBJECT.get() && !object::has_elements_cell(target) {
        let s = shape::shape_of(target);
        if !shape::is_dictionary(s) {
            return match crate::shape_cache::lookup(rt, s, key, Probe::Bits) {
                Some(f) => Some(Some(f.details.attrs())),
                None => Some(None),
            };
        }
        return match props::own_get_with(rt, target, key, Probe::Bits) {
            Some((_, a)) => Some(Some(a)),
            None => Some(None),
        };
    }
    if exotic::is_hooked(k) {
        return None;
    }
    if k == kind::ARRAY.get() {
        if key == rt.atom(Atom::Length) {
            return Some(Some(property::length_attrs(target)));
        }
        if let Some(i) = array_index_of(key) {
            return object::array_get(target, i).map(|_| Some(elements::dense_attrs(target)));
        }
    }
    match props::own_get_with(rt, target, key, Probe::Bits) {
        Some((_, a)) => Some(Some(a)),
        None if property::may_be_exotic(rt, k, target, key) => None,
        None => Some(None),
    }
}

/// True if the invariants of the `get` and `set` traps (§10.5.8 step 10, §10.5.9 step 11) hold
/// for any result, given `attrs` of [`target_attrs`]: the target has no such property, a
/// configurable one, or a writable data property.
#[inline]
fn any_value_ok(attrs: Option<Option<i32>>) -> bool {
    match attrs {
        None => false,
        Some(None) => true,
        // An accessor has no WRITABLE bit.
        Some(Some(a)) => a & (attr::CONFIGURABLE | attr::WRITABLE) != 0,
    }
}

/// IsCompatiblePropertyDescriptor(extensible, desc, current) (§10.1.6.2): the check of
/// ValidateAndApplyPropertyDescriptor with no object.
fn is_compatible(extensible: bool, desc: &Desc, current: Option<&Desc>) -> bool {
    match current {
        None => extensible,
        Some(c) => property::validate(desc, c),
    }
}

/// ToPropertyDescriptor(obj) (§6.2.6.5) of the object `o`, in the spec's field order
/// (enumerable, configurable, value, writable, get, set; HasProperty then Get each). GC
/// point, runs JS (getters, a proxy's traps).
fn to_property_descriptor(cx: &mut Cx, o: u64) -> Res<Desc> {
    debug_assert!(is_object(o));
    let mut d = Desc::default();
    // The 6 fields of an object literal, read at once with no JS run (`abi/ready.rs`).
    let fields = ready::descriptor_fields(cx.rt(), o);
    for name in [
        Name::Enumerable,
        Name::Configurable,
        Name::Value,
        Name::Writable,
        Name::Get,
        Name::Set,
    ] {
        let v = if let Some(f) = &fields {
            match f.get(name) {
                Some(v) => v,
                None => continue,
            }
        } else {
            // GC point: `o` and the values in `d` live in Rust locals.
            let key = crate::atoms::intern_str(cx.rt(), name.text());
            if !property::try_has_property(cx, o, key)? {
                continue;
            }
            property::get_from(cx, o, key)?
        };
        match name {
            Name::Enumerable => d.enumerable = Some(to_boolean(v)),
            Name::Configurable => d.configurable = Some(to_boolean(v)),
            Name::Value => d.value = Some(v),
            Name::Writable => d.writable = Some(to_boolean(v)),
            _ => {
                if v != UNDEFINED && !is_callable(v) {
                    let which = if name == Name::Get {
                        "Getter"
                    } else {
                        "Setter"
                    };
                    let msg =
                        bounded_message(&[Text(which), Text(" must be a function: "), Key(v)]);
                    return Err(throw_error(cx, ErrorKind::TypeError, &msg));
                }
                if name == Name::Get {
                    d.get = Some(v);
                } else {
                    d.set = Some(v);
                }
            }
        }
    }
    if d.is_accessor() && d.is_data() {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Invalid property descriptor. Cannot both specify accessors and a value or \
             writable attribute",
        ));
    }
    Ok(d)
}

/// FromPropertyDescriptor(desc) (§6.2.6.4): a new object (%Object.prototype%) with the
/// present fields in the order value, writable, get, set, enumerable, configurable. GC point.
fn from_property_descriptor(cx: &mut Cx, d: &Desc) -> Res<u64> {
    if let Some(o) = ready::from_fields(
        cx.rt(),
        (d.value, d.writable),
        (d.get, d.set),
        (d.enumerable, d.configurable),
    ) {
        return Ok(o);
    }
    let o = object::new_plain_object(cx.rt());
    let b = crate::conv::boolean;
    let fields = [
        ("value", d.value),
        ("writable", d.writable.map(b)),
        ("get", d.get),
        ("set", d.set),
        ("enumerable", d.enumerable.map(b)),
        ("configurable", d.configurable.map(b)),
    ];
    for (name, v) in fields {
        if let Some(v) = v {
            // GC point: `o` and `d`'s values live in Rust locals.
            let key = crate::atoms::intern_str(cx.rt(), name);
            property::define(cx, o, key, v)?;
        }
    }
    Ok(o)
}

/// CompletePropertyDescriptor(desc) (§6.2.6.6): a generic or data descriptor gets value
/// undefined and writable false; an accessor gets get and set undefined; both get enumerable
/// and configurable false.
fn complete(d: &mut Desc) {
    if d.is_accessor() {
        d.get.get_or_insert(UNDEFINED);
        d.set.get_or_insert(UNDEFINED);
    } else {
        d.value.get_or_insert(UNDEFINED);
        d.writable.get_or_insert(false);
    }
    d.enumerable.get_or_insert(false);
    d.configurable.get_or_insert(false);
}

/// `p.[[GetPrototypeOf]]()` (§10.5.1). GC point.
pub(crate) fn get_prototype_of(cx: &mut Cx, p: u64) -> Res<u64> {
    if guard::is_mark(handler(p)) {
        return property::try_get_prototype_of(cx, target(p));
    }
    let t = trap(cx, p, TrapName::GetPrototypeOf)?;
    // 7. If trap is undefined, return ? target.[[GetPrototypeOf]]().
    if t.none() {
        return property::try_get_prototype_of(cx, t.target);
    }
    // 8. Let handlerProto be ? Call(trap, handler, « target »).
    let handler_proto = call_trap(cx, &t, [t.target])?;
    // 9. If handlerProto is not an Object and handlerProto is not null, throw a TypeError.
    if handler_proto != NULL && !is_object(handler_proto) {
        return Err(invariant(
            cx,
            &[Text(
                "'getPrototypeOf' on proxy: trap returned neither object nor null",
            )],
        ));
    }
    // 10-11. If ? IsExtensible(target) is true, return handlerProto.
    if target_extensible(cx, t.target)? {
        return Ok(handler_proto);
    }
    // 12-13. If SameValue(handlerProto, ? target.[[GetPrototypeOf]]()) is false, throw.
    let target_proto = property::try_get_prototype_of(cx, t.target)?;
    if handler_proto != target_proto {
        return Err(invariant(
            cx,
            &[Text(
                "'getPrototypeOf' on proxy: proxy target is non-extensible but the trap did \
                 not return its actual prototype",
            )],
        ));
    }
    // 14. Return handlerProto.
    Ok(handler_proto)
}

/// `p.[[SetPrototypeOf]](v)` (§10.5.2); `v` is an object or null. GC point.
pub(crate) fn set_prototype_of(cx: &mut Cx, p: u64, v: u64) -> Res<bool> {
    if guard::is_mark(handler(p)) {
        return property::try_set_prototype_of(cx, target(p), v);
    }
    let t = trap(cx, p, TrapName::SetPrototypeOf)?;
    // 7. If trap is undefined, return ? target.[[SetPrototypeOf]](V).
    if t.none() {
        return property::try_set_prototype_of(cx, t.target, v);
    }
    // 8. Let booleanTrapResult be ToBoolean(? Call(trap, handler, « target, V »)).
    // 9. If booleanTrapResult is false, return false.
    if !to_boolean(call_trap(cx, &t, [t.target, v])?) {
        return Ok(false);
    }
    // 10-11. If ? IsExtensible(target) is true, return true.
    if target_extensible(cx, t.target)? {
        return Ok(true);
    }
    // 12-13. If SameValue(V, ? target.[[GetPrototypeOf]]()) is false, throw a TypeError.
    if property::try_get_prototype_of(cx, t.target)? != v {
        return Err(invariant(
            cx,
            &[Text(
                "'setPrototypeOf' on proxy: trap returned truish for setting a new prototype \
                 on the non-extensible proxy target",
            )],
        ));
    }
    // 14. Return true.
    Ok(true)
}

/// `p.[[IsExtensible]]()` (§10.5.3). GC point.
pub(crate) fn is_extensible(cx: &mut Cx, p: u64) -> Res<bool> {
    if guard::is_mark(handler(p)) {
        return target_extensible(cx, target(p));
    }
    let t = trap(cx, p, TrapName::IsExtensible)?;
    // 6. If trap is undefined, return ? IsExtensible(target).
    if t.none() {
        return target_extensible(cx, t.target);
    }
    // 7. Let booleanTrapResult be ToBoolean(? Call(trap, handler, « target »)).
    let result = to_boolean(call_trap(cx, &t, [t.target])?);
    // 8-9. If booleanTrapResult is not ? IsExtensible(target), throw a TypeError.
    let target_result = target_extensible(cx, t.target)?;
    if result != target_result {
        let which = if target_result { "true" } else { "false" };
        return Err(invariant(
            cx,
            &[
                Text(
                    "'isExtensible' on proxy: trap result does not reflect extensibility of \
                     proxy target (which is '",
                ),
                Text(which),
                Text("')"),
            ],
        ));
    }
    // 10. Return booleanTrapResult.
    Ok(result)
}

/// `p.[[PreventExtensions]]()` (§10.5.4). GC point.
pub(crate) fn prevent_extensions(cx: &mut Cx, p: u64) -> Res<bool> {
    if guard::is_mark(handler(p)) {
        // (V8 refuses it for an object with interceptors)
        return Ok(false);
    }
    let t = trap(cx, p, TrapName::PreventExtensions)?;
    // 6. If trap is undefined, return ? target.[[PreventExtensions]]().
    if t.none() {
        return property::try_prevent_extensions(cx, t.target);
    }
    // 7. Let booleanTrapResult be ToBoolean(? Call(trap, handler, « target »)).
    let result = to_boolean(call_trap(cx, &t, [t.target])?);
    // 8. If booleanTrapResult is true, then: if ? IsExtensible(target) is true, throw.
    if result && target_extensible(cx, t.target)? {
        return Err(invariant(
            cx,
            &[Text(
                "'preventExtensions' on proxy: trap returned truish but the proxy target is \
                 extensible",
            )],
        ));
    }
    // 9. Return booleanTrapResult.
    Ok(result)
}

/// `p.[[GetOwnProperty]](key)` (§10.5.5) as (value, attribute bits) in the stored form of
/// `property.rs` (an accessor's value is a new ACCESSOR_PAIR), or `None`. GC point.
pub(crate) fn get_own_property(cx: &mut Cx, p: u64, key: u64) -> Res<Option<(u64, i32)>> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return Ok(guard::own(cx, p, key)?.map(|d| stored(cx.rt(), &d)));
    }
    let t = trap(cx, p, TrapName::GetOwnPropertyDescriptor)?;
    // 7. If trap is undefined, return ? target.[[GetOwnProperty]](P).
    if t.none() {
        return property::own_property_stored(cx, t.target, key);
    }
    // 8. Let trapResultObj be ? Call(trap, handler, « target, P »).
    let result = call_trap(cx, &t, [t.target, key])?;
    // 9. If trapResultObj is not an Object and not undefined, throw a TypeError.
    if result != UNDEFINED && !is_object(result) {
        return Err(invariant(
            cx,
            &[
                Text(
                    "'getOwnPropertyDescriptor' on proxy: trap returned neither object nor \
                     undefined for property '",
                ),
                Key(key),
                Text("'"),
            ],
        ));
    }
    // 10. Let targetDesc be ? target.[[GetOwnProperty]](P).
    let target_desc = target_desc(cx, t.target, key)?;
    // 11. If trapResultObj is undefined, then
    if result == UNDEFINED {
        let Some(td) = target_desc else {
            // a. If targetDesc is undefined, return undefined.
            return Ok(None);
        };
        // b. If targetDesc.[[Configurable]] is false, throw a TypeError exception.
        if td.configurable == Some(false) {
            return Err(invariant(
                cx,
                &[
                    Text(
                        "'getOwnPropertyDescriptor' on proxy: trap returned undefined for property '",
                    ),
                    Key(key),
                    Text("' which is non-configurable in the proxy target"),
                ],
            ));
        }
        // c-d. If ? IsExtensible(target) is false, throw a TypeError exception.
        if !target_extensible(cx, t.target)? {
            return Err(invariant(
                cx,
                &[
                    Text(
                        "'getOwnPropertyDescriptor' on proxy: trap returned undefined for property '",
                    ),
                    Key(key),
                    Text("' which exists in the non-extensible proxy target"),
                ],
            ));
        }
        // e. Return undefined.
        return Ok(None);
    }
    // 12. Let extensibleTarget be ? IsExtensible(target).
    let extensible = target_extensible(cx, t.target)?;
    // 13-14. Let resultDesc be ? ToPropertyDescriptor(trapResultObj); complete it.
    let mut rd = to_property_descriptor(cx, result)?;
    complete(&mut rd);
    // 15-16. IsCompatiblePropertyDescriptor(extensibleTarget, resultDesc, targetDesc).
    if !is_compatible(extensible, &rd, target_desc.as_ref()) {
        return Err(invariant(
            cx,
            &[
                Text(
                    "'getOwnPropertyDescriptor' on proxy: trap returned descriptor for property '",
                ),
                Key(key),
                Text("' that is incompatible with the existing property in the proxy target"),
            ],
        ));
    }
    // 17. If resultDesc.[[Configurable]] is false, then
    if rd.configurable == Some(false) {
        // a. If targetDesc is undefined or targetDesc.[[Configurable]] is true, throw.
        match target_desc {
            None
            | Some(Desc {
                configurable: Some(true),
                ..
            }) => {
                return Err(invariant(
                    cx,
                    &[
                        Text(
                            "'getOwnPropertyDescriptor' on proxy: trap reported non-configurability for property '",
                        ),
                        Key(key),
                        Text("' which is either non-existent or configurable in the proxy target"),
                    ],
                ));
            }
            Some(td) => {
                // b. If resultDesc has a [[Writable]] field and it is false, then: if
                //    targetDesc.[[Writable]] is true, throw a TypeError exception.
                if rd.writable == Some(false) && td.writable == Some(true) {
                    return Err(invariant(
                        cx,
                        &[
                            Text(
                                "'getOwnPropertyDescriptor' on proxy: trap reported non-configurable and non-writable for property '",
                            ),
                            Key(key),
                            Text("' which is non-configurable, writable in the proxy target"),
                        ],
                    ));
                }
            }
        }
    }
    // 18. Return resultDesc, in the stored form.
    Ok(Some(stored(cx.rt(), &rd)))
}

/// A complete descriptor in the stored form of `property.rs`. GC point.
fn stored(rt: &Runtime, rd: &Desc) -> (u64, i32) {
    let ec = |d: &Desc| {
        (if d.enumerable == Some(true) {
            attr::ENUMERABLE
        } else {
            0
        }) | (if d.configurable == Some(true) {
            attr::CONFIGURABLE
        } else {
            0
        })
    };
    if rd.is_accessor() {
        let get = rd.get.unwrap_or(UNDEFINED);
        let set = rd.set.unwrap_or(UNDEFINED);
        // GC point: `get` and `set` live in Rust locals.
        let pair = crate::accessor::new_pair(rt, get, set);
        return (pair, attr::ACCESSOR | ec(rd));
    }
    let w = if rd.writable == Some(true) {
        attr::WRITABLE
    } else {
        0
    };
    (rd.value.unwrap_or(UNDEFINED), w | ec(rd))
}

/// `p.[[DefineOwnProperty]](key, desc)` (§10.5.6). GC point.
pub(crate) fn define_own_property(cx: &mut Cx, p: u64, key: u64, desc: Desc) -> Res<bool> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return guard::define(cx, p, key, desc);
    }
    let t = trap(cx, p, TrapName::DefineProperty)?;
    // 7. If trap is undefined, return ? target.[[DefineOwnProperty]](P, Desc).
    if t.none() {
        return property::define_own_property(cx, t.target, key, desc);
    }
    define_with_trap(cx, &t, key, desc)
}

/// CreateDataPropertyOrThrow on the proxy `p` (`property::define`), as V8 words its
/// rejection: the first proxy down the target chain whose handler has a `defineProperty`
/// trap answers (`Ok(Ok(result))`, and a false result gets the trap text); if none has one,
/// the first target that is not a proxy (`Ok(Err(target))`) takes the define, with its own
/// text. Each proxy on the way takes its start (`trap`) once, as the forwards of
/// `define_own_property` would. GC point.
pub(crate) fn define_by_trap(cx: &mut Cx, p: u64, key: u64, desc: Desc) -> Res<Result<bool, u64>> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return guard::define(cx, p, key, desc).map(Ok);
    }
    let mut p = p;
    loop {
        let t = trap(cx, p, TrapName::DefineProperty)?;
        if !t.none() {
            return define_with_trap(cx, &t, key, desc).map(Ok);
        }
        // 7. Trap undefined: target.[[DefineOwnProperty]](P, Desc).
        if !is_proxy(t.target) {
            return Ok(Err(t.target));
        }
        p = t.target;
    }
}

/// §10.5.6 steps 8-17: the `defineProperty` trap of `t` and the invariant checks. GC point.
fn define_with_trap(cx: &mut Cx, t: &Trap, key: u64, desc: Desc) -> Res<bool> {
    // 8. Let descObj be FromPropertyDescriptor(Desc).
    let desc_obj = from_property_descriptor(cx, &desc)?;
    // 9-10. ToBoolean(? Call(trap, handler, « target, P, descObj »)); false: return false.
    if !to_boolean(call_trap(cx, t, [t.target, key, desc_obj])?) {
        return Ok(false);
    }
    // 11. Let targetDesc be ? target.[[GetOwnProperty]](P).
    let target_desc = target_desc(cx, t.target, key)?;
    // 12. Let extensibleTarget be ? IsExtensible(target).
    let extensible = target_extensible(cx, t.target)?;
    // 13-14. settingConfigFalse: Desc has [[Configurable]] false.
    let setting_config_false = desc.configurable == Some(false);
    match target_desc {
        // 15. If targetDesc is undefined, then
        None => {
            // a. If extensibleTarget is false, throw a TypeError exception.
            if !extensible {
                return Err(invariant(
                    cx,
                    &[
                        Text(
                            "'defineProperty' on proxy: trap returned truish for adding property '",
                        ),
                        Key(key),
                        Text("'  to the non-extensible proxy target"),
                    ],
                ));
            }
            // b. If settingConfigFalse is true, throw a TypeError exception.
            if setting_config_false {
                return Err(non_configurable_define(cx, key));
            }
        }
        // 16. Else,
        Some(td) => {
            // a. If IsCompatiblePropertyDescriptor(extensibleTarget, Desc, targetDesc) is
            //    false, throw a TypeError exception.
            if !is_compatible(extensible, &desc, Some(&td)) {
                return Err(invariant(
                    cx,
                    &[
                        Text(
                            "'defineProperty' on proxy: trap returned truish for adding property '",
                        ),
                        Key(key),
                        Text(
                            "'  that is incompatible with the existing property in the proxy target",
                        ),
                    ],
                ));
            }
            // b. If settingConfigFalse is true and targetDesc.[[Configurable]] is true, throw.
            if setting_config_false && td.configurable == Some(true) {
                return Err(non_configurable_define(cx, key));
            }
            // c. If IsDataDescriptor(targetDesc) is true, targetDesc.[[Configurable]] is
            //    false, and targetDesc.[[Writable]] is true, then: if Desc has a [[Writable]]
            //    field and Desc.[[Writable]] is false, throw a TypeError exception.
            if td.is_data()
                && td.configurable == Some(false)
                && td.writable == Some(true)
                && desc.writable == Some(false)
            {
                return Err(invariant(
                    cx,
                    &[
                        Text(
                            "'defineProperty' on proxy: trap returned truish for defining non-configurable property '",
                        ),
                        Key(key),
                        Text(
                            "' which cannot be non-writable, unless there exists a corresponding non-configurable, non-writable own property of the target object.",
                        ),
                    ],
                ));
            }
        }
    }
    // 17. Return true.
    Ok(true)
}

/// The TypeError of CreateDataPropertyOrThrow on a proxy whose `defineProperty` trap returned
/// false (`property::define`; V8's text).
pub(crate) fn define_falsish(cx: &mut Cx, key: u64) -> Throw {
    invariant(
        cx,
        &[
            Text("'defineProperty' on proxy: trap returned falsish for property '"),
            Key(key),
            Text("'"),
        ],
    )
}

/// The TypeError of §10.5.6 steps 15.b and 16.b.
fn non_configurable_define(cx: &mut Cx, key: u64) -> Throw {
    invariant(
        cx,
        &[
            Text(
                "'defineProperty' on proxy: trap returned truish for defining non-configurable property '",
            ),
            Key(key),
            Text("' which is either non-existent or configurable in the proxy target"),
        ],
    )
}

/// `p.[[HasProperty]](key)` (§10.5.7). GC point.
pub(crate) fn has_property(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return guard::has(cx, p, key);
    }
    let rt = cx.rt();
    if call::human_fast_paths(rt)
        && rt.native_stack_ok()
        && FORWARD_DEPTH.with(Cell::get) < MAX_FORWARD_DEPTH
    {
        let h = handler(p);
        if h != NULL {
            let hc = object::cell(h);
            // SAFETY: `h` is a live JS object cell.
            let h_id = unsafe { hc.header() }.shape_id().get();
            let tgt = target(p);
            let tc = object::cell(tgt);
            // SAFETY: `tgt` is a live JS object cell (`h != NULL` implies non-revoked).
            let t_hdr = unsafe { tc.header() };
            let t_id = t_hdr.shape_id().get();
            let cache = rt.shape_cache.traps();
            let e = cache.has_slot(h_id, t_id, key);
            if e.handler_shape.get() == h_id
                && e.target_shape.get() == t_id
                && e.key.get() == key
                && t_hdr.kind() == kind::OBJECT.get()
                && object::rd(tc, obj::ELEMENTS) == UNDEFINED
            {
                let tp = e.trap_place.get();
                if tp == NO_TRAP {
                    let now = rt.shapes.proto_epoch.get();
                    if e.epoch_or_slot.get() == now
                        && now != shape::EPOCH_SATURATED
                        && read_place(tc, e.target_place.get()) != HOLE
                    {
                        return Ok(true);
                    }
                } else if cx.budget > 1 && direct_stack_fits(cx, e.trap_slots.get()) {
                    let trap_val = read_place(hc, tp);
                    if trap_val == e.trap_fn.get() {
                        let fi = object::function_info(trap_val);
                        if !fi.slot.is_debug_copy()
                            && (fi.records.get() == 0
                                || keyed_recorded(fi, e.epoch_or_slot.get(), key))
                            && read_place(tc, e.target_place.get()) != HOLE
                        {
                            cx.budget -= 1;
                            #[cfg(test)]
                            DIRECT_HAS.with(|n| n.set(n.get() + 1));
                            return Ok(true);
                        }
                    }
                }
            }
        }
    }
    let t = trap(cx, p, TrapName::Has)?;
    let rt = cx.rt();
    let plain_key = (is_symbol(key) && !symbol::is_private_key(key)) || string::is_atom(key);
    // 7. If trap is undefined, return ? target.[[HasProperty]](P).
    if t.none() {
        if call::human_fast_paths(rt)
            && plain_key
            && kind::cell_kind(t.target) == kind::OBJECT.get()
            && !object::has_elements_cell(t.target)
        {
            let ts = shape::shape_of(t.target);
            if !shape::is_dictionary(ts) {
                let cache = rt.shape_cache.traps();
                let t_id = rt.heap.shape_id_of(object::cell(ts)).get();
                let cached_tp = cached_trap_place(rt, t.handler, TrapName::Has);
                let target_place = match cached_tp {
                    Some((h_id, NO_TRAP, _)) => {
                        let e = cache.has_slot(h_id, t_id, key);
                        if e.handler_shape.get() == h_id
                            && e.target_shape.get() == t_id
                            && e.key.get() == key
                        {
                            Some(e.target_place.get())
                        } else {
                            crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
                                .map(|f| encode_place(ts, f.index))
                        }
                    }
                    _ => crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
                        .map(|f| encode_place(ts, f.index)),
                };
                if let Some(target_place) = target_place
                    && read_place(object::cell(t.target), target_place) != HOLE
                {
                    if let Some((h_id, NO_TRAP, epoch)) = cached_tp
                        && epoch != shape::EPOCH_SATURATED
                    {
                        let e = cache.has_slot(h_id, t_id, key);
                        e.handler_shape.set(h_id);
                        e.target_shape.set(t_id);
                        e.key.set(key);
                        e.target_place.set(target_place);
                        e.trap_place.set(NO_TRAP);
                        e.trap_fn.set(0);
                        e.epoch_or_slot.set(epoch);
                        cache.used.set(true);
                    }
                    return Ok(true);
                }
            }
        }
        return property::try_has_property(cx, t.target, key);
    }
    // PROXY-DIRECT `has(t, k) { return k in t; }`: own property on a plain OBJECT target always
    // yields `true` with no JS run and no invariant (invariants only apply to falsy results).
    if call::human_fast_paths(rt)
        && cx.budget > 1
        && plain_key
        && let Some(fi) = direct_bytecode_info(t.trap)
        && let Some(slot) = direct_has_slot(fi)
        && (fi.records.get() == 0 || keyed_recorded(fi, slot, key))
        && kind::cell_kind(t.target) == kind::OBJECT.get()
        && !object::has_elements_cell(t.target)
    {
        let slots = frame_slots(fi, 2);
        let ts = shape::shape_of(t.target);
        if direct_stack_fits(cx, slots)
            && !shape::is_dictionary(ts)
            && let Some(f) = crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
        {
            let target_place = encode_place(ts, f.index);
            if read_place(object::cell(t.target), target_place) != HOLE {
                if let Some((h_id, tp, _)) = cached_trap_place(rt, t.handler, TrapName::Has)
                    && tp != NO_TRAP
                {
                    let cache = rt.shape_cache.traps();
                    let t_id = rt.heap.shape_id_of(object::cell(ts)).get();
                    let e = cache.has_slot(h_id, t_id, key);
                    e.handler_shape.set(h_id);
                    e.target_shape.set(t_id);
                    e.key.set(key);
                    e.target_place.set(target_place);
                    e.trap_place.set(tp);
                    e.trap_fn.set(t.trap);
                    e.epoch_or_slot.set(slot);
                    e.trap_slots.set(slots);
                    cache.used.set(true);
                }
                cx.budget -= 1;
                #[cfg(test)]
                DIRECT_HAS.with(|n| n.set(n.get() + 1));
                return Ok(true);
            }
        }
    }
    // 8. Let booleanTrapResult be ToBoolean(? Call(trap, handler, « target, P »)).
    let result = to_boolean(call_trap(cx, &t, [t.target, key])?);
    // 9. If booleanTrapResult is false, then (a target without the property has no invariant)
    if !result
        && target_attrs(cx.rt(), t.target, key) != Some(None)
        && let Some(td) = target_desc(cx, t.target, key)?
    {
        // b.i. If targetDesc.[[Configurable]] is false, throw a TypeError exception.
        if td.configurable == Some(false) {
            return Err(invariant(
                cx,
                &[
                    Text("'has' on proxy: trap returned falsish for property '"),
                    Key(key),
                    Text("' which exists in the proxy target as non-configurable"),
                ],
            ));
        }
        // b.ii-iii. If ? IsExtensible(target) is false, throw a TypeError exception.
        if !target_extensible(cx, t.target)? {
            return Err(invariant(
                cx,
                &[
                    Text("'has' on proxy: trap returned falsish for property '"),
                    Key(key),
                    Text("' but the proxy target is not extensible"),
                ],
            ));
        }
    }
    // 10. Return booleanTrapResult.
    Ok(result)
}

/// `p.[[Get]](key, receiver)` (§10.5.8). GC point.
pub(crate) fn get(cx: &mut Cx, p: u64, key: u64, receiver: u64) -> Res<u64> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return Ok(guard::get(cx, p, key, receiver)?.unwrap_or(UNDEFINED));
    }
    let rt = cx.rt();
    // Direct cache for no-trap forwarding and verified `get(t, k) { return t[k]; }` traps on an
    // own data property of a plain OBJECT target: runs no JS, allocates nothing, and satisfies
    // §10.5.8 step 10 (`SameValue(v, v)` is always true).
    if call::human_fast_paths(rt)
        && rt.native_stack_ok()
        && FORWARD_DEPTH.with(Cell::get) < MAX_FORWARD_DEPTH
    {
        let h = handler(p);
        if h != NULL {
            let hc = object::cell(h);
            // SAFETY: `h` is a live JS object cell.
            let h_id = unsafe { hc.header() }.shape_id().get();
            let tgt = target(p);
            let tc = object::cell(tgt);
            // SAFETY: `tgt` is a live JS object cell (`h != NULL` implies non-revoked).
            let t_hdr = unsafe { tc.header() };
            let t_id = t_hdr.shape_id().get();
            let cache = rt.shape_cache.traps();
            let e = cache.get_slot(h_id, t_id, key);
            if e.handler_shape.get() == h_id
                && e.target_shape.get() == t_id
                && e.key.get() == key
                && t_hdr.kind() == kind::OBJECT.get()
                && object::rd(tc, obj::ELEMENTS) == UNDEFINED
            {
                let tp = e.trap_place.get();
                if tp == NO_TRAP {
                    let now = rt.shapes.proto_epoch.get();
                    if e.epoch_or_slot.get() == now && now != shape::EPOCH_SATURATED {
                        let v = read_place(tc, e.target_place.get());
                        if v != HOLE {
                            return Ok(v);
                        }
                    }
                } else if cx.budget > 1 && direct_stack_fits(cx, e.trap_slots.get()) {
                    let trap_val = read_place(hc, tp);
                    if trap_val == e.trap_fn.get() {
                        let fi = object::function_info(trap_val);
                        if !fi.slot.is_debug_copy()
                            && (fi.records.get() == 0
                                || keyed_recorded(fi, e.epoch_or_slot.get(), key))
                        {
                            let v = read_place(tc, e.target_place.get());
                            if v != HOLE {
                                cx.budget -= 1;
                                #[cfg(test)]
                                DIRECT_GETS.with(|n| n.set(n.get() + 1));
                                return Ok(v);
                            }
                        }
                    }
                }
            }
        }
    }
    let t = trap(cx, p, TrapName::Get)?;
    let rt = cx.rt();
    let plain_key = (is_symbol(key) && !symbol::is_private_key(key)) || string::is_atom(key);
    // 7. If trap is undefined, return ? target.[[Get]](P, Receiver).
    if t.none() {
        if call::human_fast_paths(rt)
            && plain_key
            && kind::cell_kind(t.target) == kind::OBJECT.get()
            && !object::has_elements_cell(t.target)
        {
            let ts = shape::shape_of(t.target);
            if !shape::is_dictionary(ts) {
                let cache = rt.shape_cache.traps();
                let t_id = rt.heap.shape_id_of(object::cell(ts)).get();
                let cached_tp = cached_trap_place(rt, t.handler, TrapName::Get);
                let target_place = match cached_tp {
                    Some((h_id, NO_TRAP, _)) => {
                        let e = cache.get_slot(h_id, t_id, key);
                        if e.handler_shape.get() == h_id
                            && e.target_shape.get() == t_id
                            && e.key.get() == key
                        {
                            Some(e.target_place.get())
                        } else {
                            crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
                                .filter(|f| !f.details.is_accessor())
                                .map(|f| encode_place(ts, f.index))
                        }
                    }
                    _ => crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
                        .filter(|f| !f.details.is_accessor())
                        .map(|f| encode_place(ts, f.index)),
                };
                if let Some(target_place) = target_place {
                    let v = read_place(object::cell(t.target), target_place);
                    if v != HOLE {
                        if let Some((h_id, NO_TRAP, epoch)) = cached_tp
                            && epoch != shape::EPOCH_SATURATED
                        {
                            let e = cache.get_slot(h_id, t_id, key);
                            e.handler_shape.set(h_id);
                            e.target_shape.set(t_id);
                            e.key.set(key);
                            e.target_place.set(target_place);
                            e.trap_place.set(NO_TRAP);
                            e.trap_fn.set(0);
                            e.epoch_or_slot.set(epoch);
                            cache.used.set(true);
                        }
                        return Ok(v);
                    }
                }
            }
        }
        return property::get_with_receiver(cx, t.target, key, receiver);
    }
    // PROXY-DIRECT `get(t, k) { return t[k]; }`.
    if call::human_fast_paths(rt)
        && cx.budget > 1
        && plain_key
        && let Some(fi) = direct_bytecode_info(t.trap)
        && let Some(slot) = direct_get_slot(fi)
        && (fi.records.get() == 0 || keyed_recorded(fi, slot, key))
        && kind::cell_kind(t.target) == kind::OBJECT.get()
        && !object::has_elements_cell(t.target)
    {
        let slots = frame_slots(fi, 3);
        let ts = shape::shape_of(t.target);
        if direct_stack_fits(cx, slots)
            && !shape::is_dictionary(ts)
            && let Some(f) = crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
            && !f.details.is_accessor()
        {
            let target_place = encode_place(ts, f.index);
            let v = read_place(object::cell(t.target), target_place);
            if v != HOLE {
                if let Some((h_id, tp, _)) = cached_trap_place(rt, t.handler, TrapName::Get)
                    && tp != NO_TRAP
                {
                    let cache = rt.shape_cache.traps();
                    let t_id = rt.heap.shape_id_of(object::cell(ts)).get();
                    let e = cache.get_slot(h_id, t_id, key);
                    e.handler_shape.set(h_id);
                    e.target_shape.set(t_id);
                    e.key.set(key);
                    e.target_place.set(target_place);
                    e.trap_place.set(tp);
                    e.trap_fn.set(t.trap);
                    e.epoch_or_slot.set(slot);
                    e.trap_slots.set(slots);
                    cache.used.set(true);
                }
                cx.budget -= 1;
                #[cfg(test)]
                DIRECT_GETS.with(|n| n.set(n.get() + 1));
                return Ok(v);
            }
        }
    }
    // 8. Let trapResult be ? Call(trap, handler, « target, P, Receiver »).
    let result = call_trap(cx, &t, [t.target, key, receiver])?;
    if any_value_ok(target_attrs(cx.rt(), t.target, key)) {
        return Ok(result);
    }
    // 9. Let targetDesc be ? target.[[GetOwnProperty]](P).
    // 10. If targetDesc is not undefined and targetDesc.[[Configurable]] is false, then
    if let Some(td) = target_desc(cx, t.target, key)?
        && td.configurable == Some(false)
    {
        // a. A non-writable data property: SameValue(trapResult, targetDesc.[[Value]]).
        if td.is_data() && td.writable == Some(false) {
            let v = td.value.unwrap_or(UNDEFINED);
            if !property::same_value(result, v) {
                return Err(invariant(
                    cx,
                    &[
                        Text("'get' on proxy: property '"),
                        Key(key),
                        Text(
                            "' is a read-only and non-configurable data property on the proxy target but the proxy did not return its actual value (expected '",
                        ),
                        Key(v),
                        Text("' but got '"),
                        Key(result),
                        Text("')"),
                    ],
                ));
            }
        }
        // b. An accessor whose [[Get]] is undefined: trapResult must be undefined.
        if td.is_accessor() && td.get.unwrap_or(UNDEFINED) == UNDEFINED && result != UNDEFINED {
            return Err(invariant(
                cx,
                &[
                    Text("'get' on proxy: property '"),
                    Key(key),
                    Text(
                        "' is a non-configurable accessor property on the proxy target and does not have a getter function, but the trap did not return 'undefined' (got '",
                    ),
                    Key(result),
                    Text("')"),
                ],
            ));
        }
    }
    // 11. Return trapResult.
    Ok(result)
}

/// `p.[[Set]](key, v, receiver)` (§10.5.9). GC point.
pub(crate) fn set(cx: &mut Cx, p: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    debug_assert!(is_property_key(key));
    debug_assert_ne!(v, HOLE);
    if guard::is_mark(handler(p)) {
        return guard::set(cx, p, key, v, receiver);
    }
    let rt = cx.rt();
    // Direct cache for verified `set(t, k, v) { t[k] = v; return true; }` on an own writable data
    // property of a plain OBJECT target: runs no JS, updates the field in place (preserving
    // CONSTREP via `table_fits` on a previously generalized field), and satisfies §10.5.9 step 11.
    if call::human_fast_paths(rt)
        && rt.native_stack_ok()
        && FORWARD_DEPTH.with(Cell::get) < MAX_FORWARD_DEPTH
        && cx.budget > 1
    {
        let h = handler(p);
        if h != NULL {
            let hc = object::cell(h);
            // SAFETY: `h` is a live JS object cell.
            let h_id = unsafe { hc.header() }.shape_id().get();
            let tgt = target(p);
            let tc = object::cell(tgt);
            // SAFETY: `tgt` is a live JS object cell (`h != NULL` implies non-revoked).
            let t_hdr = unsafe { tc.header() };
            let t_id = t_hdr.shape_id().get();
            let cache = rt.shape_cache.traps();
            let e = cache.set_slot(h_id, t_id, key);
            if e.handler_shape.get() == h_id
                && e.target_shape.get() == t_id
                && e.key.get() == key
                && t_hdr.kind() == kind::OBJECT.get()
                && object::rd(tc, obj::ELEMENTS) == UNDEFINED
            {
                let rep = e.rep.get();
                let int32_fit = is_int32(v) && rep != shape::rep::HEAP as u8;
                if (int32_fit || crate::field_rep::table_fits(i32::from(rep), v))
                    && direct_stack_fits(cx, e.trap_slots.get())
                {
                    let trap_val = read_place(hc, e.trap_place.get());
                    if trap_val == e.trap_fn.get() {
                        let fi = object::function_info(trap_val);
                        if !fi.slot.is_debug_copy()
                            && (fi.records.get() == 0 || keyed_recorded(fi, e.slot.get(), key))
                        {
                            // Overwriting an own writable data property needs no prior read (even if
                            // lazy/HOLE, matching `props::own_store_if_writable`); an int32 needs no
                            // write barrier (E1).
                            let tp = e.target_place.get();
                            if int32_fit {
                                init_place(tc, tp, v);
                            } else {
                                write_place(&rt.heap, tc, tp, v);
                            }
                            cx.budget -= 1;
                            #[cfg(test)]
                            DIRECT_SETS.with(|n| n.set(n.get() + 1));
                            return Ok(true);
                        }
                    }
                }
            }
        }
    }
    let t = trap(cx, p, TrapName::Set)?;
    // 7. If trap is undefined, return ? target.[[Set]](P, V, Receiver).
    if t.none() {
        return property::set_with_receiver(cx, t.target, key, v, receiver);
    }
    // PROXY-DIRECT `set(t, k, v) { t[k] = v; return true; }`.
    let rt = cx.rt();
    let plain_key = (is_symbol(key) && !symbol::is_private_key(key)) || string::is_atom(key);
    if call::human_fast_paths(rt)
        && cx.budget > 1
        && plain_key
        && let Some(fi) = direct_bytecode_info(t.trap)
        && let Some(slot) = direct_set_slot(fi)
        && (fi.records.get() == 0 || keyed_recorded(fi, slot, key))
        && kind::cell_kind(t.target) == kind::OBJECT.get()
        && !object::has_elements_cell(t.target)
    {
        let slots = frame_slots(fi, 4);
        let ts = shape::shape_of(t.target);
        if direct_stack_fits(cx, slots)
            && !shape::is_dictionary(ts)
            && let Some(f) = crate::shape_cache::lookup(rt, ts, key, Probe::Bits)
            // WRITABLE is set only on writable data properties (never on accessors).
            && f.details.attrs() & attr::WRITABLE != 0
        {
            let target_place = encode_place(ts, f.index);
            let tc = object::cell(t.target);
            if read_place(tc, target_place) != HOLE {
                // Clears CONST and widens rep to fit `v`, then stores `v`.
                crate::field_rep::before_field_store(rt, ts, f.index, v);
                write_place(&rt.heap, tc, target_place, v);
                if let Some((h_id, tp, _)) = cached_trap_place(rt, t.handler, TrapName::Set)
                    && tp != NO_TRAP
                {
                    let rep = shape::details_at(ts, f.index).rep() as u8;
                    let cache = rt.shape_cache.traps();
                    let t_id = rt.heap.shape_id_of(object::cell(ts)).get();
                    let e = cache.set_slot(h_id, t_id, key);
                    e.handler_shape.set(h_id);
                    e.target_shape.set(t_id);
                    e.key.set(key);
                    e.target_place.set(target_place);
                    e.trap_place.set(tp);
                    e.trap_fn.set(t.trap);
                    e.slot.set(slot);
                    e.trap_slots.set(slots);
                    e.rep.set(rep);
                    cache.used.set(true);
                }
                cx.budget -= 1;
                #[cfg(test)]
                DIRECT_SETS.with(|n| n.set(n.get() + 1));
                return Ok(true);
            }
        }
    }
    // 8-9. ToBoolean(? Call(trap, handler, « target, P, V, Receiver »)); false: return false.
    if !to_boolean(call_trap(cx, &t, [t.target, key, v, receiver])?) {
        return Ok(false);
    }
    if any_value_ok(target_attrs(cx.rt(), t.target, key)) {
        return Ok(true);
    }
    // 10. Let targetDesc be ? target.[[GetOwnProperty]](P).
    // 11. If targetDesc is not undefined and targetDesc.[[Configurable]] is false, then
    if let Some(td) = target_desc(cx, t.target, key)?
        && td.configurable == Some(false)
    {
        // a. A non-writable data property: SameValue(V, targetDesc.[[Value]]).
        if td.is_data()
            && td.writable == Some(false)
            && !property::same_value(v, td.value.unwrap_or(UNDEFINED))
        {
            return Err(invariant(
                cx,
                &[
                    Text("'set' on proxy: trap returned truish for property '"),
                    Key(key),
                    Text(
                        "' which exists in the proxy target as a non-configurable and non-writable data property with a different value",
                    ),
                ],
            ));
        }
        // b. An accessor whose [[Set]] is undefined.
        if td.is_accessor() && td.set.unwrap_or(UNDEFINED) == UNDEFINED {
            return Err(invariant(
                cx,
                &[
                    Text("'set' on proxy: trap returned truish for property '"),
                    Key(key),
                    Text(
                        "' which exists in the proxy target as a non-configurable and non-writable accessor property without a setter",
                    ),
                ],
            ));
        }
    }
    // 12. Return true.
    Ok(true)
}

/// `p.[[Delete]](key)` (§10.5.10). GC point.
pub(crate) fn delete(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    debug_assert!(is_property_key(key));
    if guard::is_mark(handler(p)) {
        return guard::delete(cx, p, key);
    }
    let t = trap(cx, p, TrapName::DeleteProperty)?;
    // 7. If trap is undefined, return ? target.[[Delete]](P).
    if t.none() {
        return property::internal_delete(cx, t.target, key);
    }
    // 8-9. ToBoolean(? Call(trap, handler, « target, P »)); false: return false.
    if !to_boolean(call_trap(cx, &t, [t.target, key])?) {
        return Ok(false);
    }
    // 10-11. Let targetDesc be ? target.[[GetOwnProperty]](P); undefined: return true.
    let Some(td) = target_desc(cx, t.target, key)? else {
        return Ok(true);
    };
    // 12. If targetDesc.[[Configurable]] is false, throw a TypeError exception.
    if td.configurable == Some(false) {
        return Err(invariant(
            cx,
            &[
                Text("'deleteProperty' on proxy: trap returned truish for property '"),
                Key(key),
                Text("' which is non-configurable in the proxy target"),
            ],
        ));
    }
    // 13-14. If ? IsExtensible(target) is false, throw a TypeError exception.
    if !target_extensible(cx, t.target)? {
        return Err(invariant(
            cx,
            &[
                Text("'deleteProperty' on proxy: trap returned truish for property '"),
                Key(key),
                Text("' but the proxy target is non-extensible"),
            ],
        ));
    }
    // 15. Return true.
    Ok(true)
}

/// One interrupt budget unit for a loop over a list of any length (a Rust loop has no back
/// edge that polls), and a poll when it runs out. `Err` on termination.
#[inline]
fn poll(cx: &mut Cx) -> Res<()> {
    cx.budget -= 1;
    if cx.budget <= 0 && crate::interp::slow::interrupt(cx, core::ptr::null_mut()) == 0 {
        return Err(Throw);
    }
    Ok(())
}

/// LengthOfArrayLike(o) (§7.3.20): ToLength(? Get(o, "length")). GC point.
fn length_of_array_like(cx: &mut Cx, o: u64) -> Res<f64> {
    let key = cx.rt().atom(crate::runtime::Atom::Length);
    let v = property::get_from(cx, o, key)?;
    let n = to_number(cx, v)?;
    // ToLength (§7.1.20): ToIntegerOrInfinity, clamped to [0, 2^53 - 1].
    let n = if n.is_nan() { 0.0 } else { n.trunc() };
    Ok(n.clamp(0.0, 9_007_199_254_740_991.0))
}

/// `p.[[OwnPropertyKeys]]()` (§10.5.11) as a new array of keys (strings interned). GC point.
pub(crate) fn own_property_keys(cx: &mut Cx, p: u64) -> Res<u64> {
    if guard::is_mark(handler(p)) {
        return guard::keys(cx, p);
    }
    let t = trap(cx, p, TrapName::OwnKeys)?;
    // 7. If trap is undefined, return ? target.[[OwnPropertyKeys]]().
    if t.none() {
        return property::try_own_property_keys(cx, t.target);
    }
    // 8. Let trapResultArray be ? Call(trap, handler, « target »).
    let array = call_trap(cx, &t, [t.target])?;
    // 9. Let trapResult be ? CreateListFromArrayLike(trapResultArray, property-key).
    //    The list is a new array (`keys`, a Rust local: a root). Every element is read and
    //    type-checked before the duplicate check of step 10 (a later getter runs, and a
    //    later element that is not a key throws its own TypeError).
    if !is_object(array) {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "CreateListFromArrayLike called on non-object",
        ));
    }
    let len = length_of_array_like(cx, array)?;
    if len > f64::from(object::arr::MAX_LENGTH) {
        return Err(throw_error(
            cx,
            ErrorKind::RangeError,
            "Invalid array length",
        ));
    }
    let len = len as u32;
    let keys = object::new_array(cx.rt(), len as usize);
    for i in 0..len {
        poll(cx)?;
        // GC point: `array`, `keys` and the target live in Rust locals.
        let v = property::get_index(cx, array, u64::from(i))?;
        if !is_string(v) && !is_symbol(v) {
            let msg = bounded_message(&[Key(v), Text(" is not a valid property name")]);
            return Err(throw_error(cx, ErrorKind::TypeError, &msg));
        }
        // Not a GC point.
        let k = intern_key(cx.rt(), v);
        object::array_set(cx.rt(), keys, i, k);
    }
    // 10. If trapResult contains any duplicate entries, throw a TypeError exception.
    //     The keys are interned strings and symbols, so equal keys have equal bits. Sort the
    //     (content hash, index) pairs (`string::hash`, `symbol::hash`; no address goes into
    //     an order, H12-Q2). Equal keys have equal hashes, so they are in one equal-hash run.
    //     Inside a run, compare the keys by bits as an equality test only. Every step of
    //     this pass polls for interrupts (`poll`: no allocation), so it is not a GC point
    //     from the end of the loop to the check.
    //     The same sorted pairs are uncheckedResultKeys of steps 19-24 (`keys` holds the keys
    //     across the GC points below).
    let mut unchecked = UncheckedKeys::new(cx, keys, len)?;
    if unchecked.has_duplicate(cx)? {
        return Err(invariant(
            cx,
            &[Text("'ownKeys' on proxy: trap returned duplicate entries")],
        ));
    }
    // 11. Let extensibleTarget be ? IsExtensible(target).
    let extensible = target_extensible(cx, t.target)?;
    // 12. Let targetKeys be ? target.[[OwnPropertyKeys]]().
    let target_keys = property::try_own_property_keys(cx, t.target)?;
    // 14-17. targetConfigurableKeys and targetNonconfigurableKeys (indices into targetKeys).
    //       Each key is interned in place first (not a GC point), so it compares by bits
    //       with the trap result's keys; `target_keys` (a Rust local) holds them all.
    let n = object::array_len(target_keys);
    let mut configurable: Vec<u32> = Vec::new();
    let mut nonconfigurable: Vec<u32> = Vec::new();
    for j in 0..n {
        poll(cx)?;
        let k = intern_key(cx.rt(), key_list_get(target_keys, j));
        object::array_set(cx.rt(), target_keys, j, k);
        // GC point: `target_keys` holds `k`.
        match target_desc(cx, t.target, k)? {
            Some(d) if d.configurable == Some(false) => nonconfigurable.push(j),
            _ => configurable.push(j),
        }
    }
    // 18. If extensibleTarget is true and targetNonconfigurableKeys is empty, return.
    if extensible && nonconfigurable.is_empty() {
        return Ok(keys);
    }
    // 19-21. Every non-configurable key must be in the trap result (removed as it is found).
    let target_key = |j: u32| key_list_get(target_keys, j);
    for &j in &nonconfigurable {
        poll(cx)?;
        let k = target_key(j);
        if !unchecked.remove(cx, k)? {
            return Err(invariant(
                cx,
                &[
                    Text("'ownKeys' on proxy: trap result did not include '"),
                    Key(k),
                    Text("'"),
                ],
            ));
        }
    }
    // 22. If extensibleTarget is true, return trapResult.
    if extensible {
        return Ok(keys);
    }
    // 23. Every configurable key must be in the trap result too.
    for &j in &configurable {
        poll(cx)?;
        let k = target_key(j);
        if !unchecked.remove(cx, k)? {
            return Err(invariant(
                cx,
                &[
                    Text("'ownKeys' on proxy: trap result did not include '"),
                    Key(k),
                    Text("'"),
                ],
            ));
        }
    }
    // 24. If uncheckedResultKeys is not empty, throw a TypeError exception.
    if !unchecked.is_empty() {
        return Err(invariant(
            cx,
            &[Text(
                "'ownKeys' on proxy: trap returned extra keys but proxy target is non-extensible",
            )],
        ));
    }
    // 25. Return trapResult.
    std::hint::black_box(target_keys);
    Ok(keys)
}

/// Element `i` of the dense key array `keys` that `own_property_keys` made. Not a GC point.
fn key_at(keys: u64, i: u32) -> u64 {
    object::array_get(keys, i).expect("a key at each index below len")
}

/// Element `j` of the key list `list` (`property::try_own_property_keys` made it): from the
/// dense store, else from the DICTIONARY store. A list of more than `arr::MAX_LENGTH` keys is
/// DICTIONARY (a store at or past the limit moves the whole array, `object::array_set`), and
/// the dense-only `object::array_get` gives `None` at each of its indices. Every index below
/// the list length holds a key. Not a GC point.
pub(crate) fn key_list_get(list: u64, j: u32) -> u64 {
    #[cfg(test)]
    KEY_LIST_READS.with(|n| n.set(n.get() + 1));
    object::array_get(list, j)
        .or_else(|| {
            let d = crate::elements::dict_of(list)?;
            crate::elements::dict_get(d, j).map(|(k, _)| k)
        })
        .expect("a key at each index below the list length")
}

#[cfg(test)]
std::thread_local! {
    /// Tests: the [`key_list_get`] calls on this thread (the target key reads of steps 14-23).
    pub(crate) static KEY_LIST_READS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// The content hash of the interned key `k` (`symbol::hash` or `string::hash`), never an
/// address (H12-Q2). `k` is a string or a symbol. Not a GC point.
fn key_hash(k: u64) -> u32 {
    if is_symbol(k) {
        crate::symbol::hash(k)
    } else {
        crate::string::hash(k)
    }
}

/// uncheckedResultKeys of `own_property_keys` steps 19-24 (§10.5.11): the trap result's
/// (content hash, index) pairs sorted by (hash, index), and a removed flag per pair. A lookup
/// finds the run of the key's hash by a binary search, then compares the keys by bits as an
/// equality test only, so no address goes into a hash input or an order (H12-Q2). The step 10
/// duplicate check uses the same pairs. Every loop polls for interrupts (`poll`: no
/// allocation), so no method is a GC point.
struct UncheckedKeys {
    /// The dense key array (the trap result; a Rust local of the caller roots it).
    keys: u64,
    by_hash: Vec<(u32, u32)>,
    removed: Vec<bool>,
    /// The number of pairs not removed.
    left: usize,
}

impl UncheckedKeys {
    /// The sorted pairs of the first `len` keys of `keys` (interned strings and symbols).
    /// `Err` on termination.
    fn new(cx: &mut Cx, keys: u64, len: u32) -> Res<Self> {
        let mut by_hash: Vec<(u32, u32)> = Vec::with_capacity(len as usize);
        for i in 0..len {
            poll(cx)?;
            by_hash.push((key_hash(key_at(keys, i)), i));
        }
        sort_polled(cx, &mut by_hash)?;
        Ok(UncheckedKeys {
            keys,
            removed: vec![false; by_hash.len()],
            left: by_hash.len(),
            by_hash,
        })
    }

    /// Step 10: true if 2 pairs hold equal keys. Equal keys are in one equal-hash run. The
    /// scan polls once per pair and once per comparison inside a run, so one repeated key (one
    /// run of every pair) does not scan the run without a poll. `Err` on termination.
    fn has_duplicate(&self, cx: &mut Cx) -> Res<bool> {
        for (n, &(h, i)) in self.by_hash.iter().enumerate() {
            poll(cx)?;
            let k = key_at(self.keys, i);
            for &(x, j) in &self.by_hash[n + 1..] {
                if x != h {
                    break;
                }
                poll(cx)?;
                if key_at(self.keys, j) == k {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Removes the interned key `k`: true if it was in the set and not removed before. A
    /// value that is not a string or a symbol (a target key list entry that the dense read
    /// did not find gives UNDEFINED) is in no trap result: false, so the caller throws its
    /// TypeError (the base `HashSet` lookup gave false too). The scan of the equal-hash run
    /// polls once per pair. `Err` on termination.
    fn remove(&mut self, cx: &mut Cx, k: u64) -> Res<bool> {
        if !is_string(k) && !is_symbol(k) {
            return Ok(false);
        }
        let h = key_hash(k);
        let start = self.by_hash.partition_point(|&(x, _)| x < h);
        for n in start..self.by_hash.len() {
            let (x, i) = self.by_hash[n];
            if x != h {
                break;
            }
            poll(cx)?;
            if !self.removed[n] && key_at(self.keys, i) == k {
                self.removed[n] = true;
                self.left -= 1;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// True when every key is removed.
    fn is_empty(&self) -> bool {
        self.left == 0
    }
}

/// Tests: [`UncheckedKeys::remove`] of `k` from the uncheckedResultKeys of the dense key array
/// `keys` (interned strings and symbols). Not a GC point.
#[cfg(test)]
pub(crate) fn unchecked_keys_remove(cx: &mut Cx, keys: u64, k: u64) -> Res<bool> {
    let mut unchecked = UncheckedKeys::new(cx, keys, object::array_len(keys))?;
    unchecked.remove(cx, k)
}

/// Sorts `v` in place (a heapsort) and polls for interrupts once per sift (`poll`), so the
/// work between 2 polls is O(log n); a std sort has no poll. `Err` on termination. A poll
/// allocates nothing, so this is not a GC point.
fn sort_polled(cx: &mut Cx, v: &mut [(u32, u32)]) -> Res<()> {
    fn sift_down(v: &mut [(u32, u32)], mut root: usize, end: usize) {
        loop {
            let mut child = 2 * root + 1;
            if child >= end {
                return;
            }
            if child + 1 < end && v[child] < v[child + 1] {
                child += 1;
            }
            if v[root] >= v[child] {
                return;
            }
            v.swap(root, child);
            root = child;
        }
    }
    let n = v.len();
    for root in (0..n / 2).rev() {
        poll(cx)?;
        sift_down(v, root, n);
    }
    for end in (1..n).rev() {
        poll(cx)?;
        v.swap(0, end);
        sift_down(v, 0, end);
    }
    Ok(())
}

/// CreateArrayFromList(args) (§7.3.18): a new array of `args` (rooted by the caller: the VM
/// stack's scratch area). RangeError past the dense limit. GC point.
fn array_from_list(cx: &mut Cx, args: &[u64]) -> Res<u64> {
    if args.len() > object::arr::MAX_LENGTH as usize {
        return Err(throw_error(
            cx,
            ErrorKind::RangeError,
            "Invalid array length",
        ));
    }
    let rt = cx.rt();
    if args.is_empty() {
        let shape = ready::of(rt).array_shape(rt, elements::kind::PACKED_INT32);
        let word0 = Word0::pack(
            rt.heap.shape_id_of(object::cell(shape)),
            gc_state::WHITE,
            kind::ARRAY.get(),
            0,
        );
        // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
        if let Some(a) = unsafe { rt.heap.alloc_in_tlab(ARRAY_SIZE, word0) } {
            object::init(a, object::arr::LENGTH, int32_bits(0));
            return Ok(a.to_value().to_bits());
        }
        return Ok(object::new_array(rt, 0));
    }
    if args.len() <= MAX_TLAB_ARGS {
        const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
        let (mut all, mut other) = (TAG, false);
        for &v in args {
            all &= v;
            other |= v & TAG == 0;
        }
        if all == TAG || other {
            let ek = if all == TAG {
                elements::kind::PACKED_INT32
            } else {
                elements::kind::PACKED_ELEMENTS
            };
            // Look up array shape before acquiring `TlabRoom` (may GC on first use).
            let shape = ready::of(rt).array_shape(rt, ek);
            let e_size = elems::DATA + 8 * args.len();
            // SAFETY: `e_size + ARRAY_SIZE <= 1 << 13`; no other allocation while `room` is live.
            if let Some(mut room) = unsafe { rt.heap.room_in_tlab(e_size + ARRAY_SIZE) } {
                // SAFETY: exact size of an `ELEMENTS` cell of capacity `args.len()`.
                let e = unsafe { room.cell(e_size, ELEMS_WORD0) };
                object::init(e, elems::CAPACITY, int32_bits(args.len() as i32));
                // SAFETY: `args` is a live slice of valid Values; `e` is newly bumped.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        args.as_ptr(),
                        e.field::<u64>(elems::DATA),
                        args.len(),
                    );
                }
                let word0 = Word0::pack(
                    rt.heap.shape_id_of(object::cell(shape)),
                    gc_state::WHITE,
                    kind::ARRAY.get(),
                    0,
                );
                // SAFETY: exact size of a 0-field `ARRAY` cell with live `shape`.
                let a = unsafe { room.cell(ARRAY_SIZE, word0) };
                object::init(a, object::arr::LENGTH, int32_bits(args.len() as i32));
                object::init(a, obj::ELEMENTS, e.to_value().to_bits());
                return Ok(a.to_value().to_bits());
            }
        }
    }
    let a = object::new_array(rt, args.len());
    for (i, &v) in args.iter().enumerate() {
        // The capacity is `args.len()`: no growth, so no GC point inside the loop.
        object::array_set(rt, a, i as u32, v);
    }
    Ok(a)
}

/// `p.[[Call]](this, args)` (§10.5.12) of a callable proxy. `args` are rooted by the caller
/// (the VM stack's scratch area, `call::call_with`). GC point, runs JS.
pub(crate) fn call(cx: &mut Cx, p: u64, this: u64, args: &[u64]) -> Res<u64> {
    debug_assert!(kind::cell_kind(p) == kind::PROXY_CALLABLE.get());
    let rt = cx.rt();
    // Direct cache for verified `apply(t, _, args) { return t(args[0], args[1]); }` over a pure
    // 2-arg int32 leaf target: `args[0]` and `args[1]` are own properties of the freshly created
    // `argArray` (since `args.len() >= 2`), neither function can throw or observe a stack trace,
    // and `argArray` never escapes.
    if call::human_fast_paths(rt)
        && rt.native_stack_ok()
        && FORWARD_DEPTH.with(Cell::get) < MAX_FORWARD_DEPTH
        && cx.budget > 2
        && args.len() >= 2
        && args.len() <= object::arr::MAX_LENGTH as usize
        && is_int32(args[0])
        && is_int32(args[1])
    {
        let h = handler(p);
        if h != NULL {
            let hc = object::cell(h);
            // SAFETY: `h` is a live JS object cell.
            let h_id = unsafe { hc.header() }.shape_id().get();
            let tgt = target(p);
            let cache = rt.shape_cache.traps();
            let e = cache.apply_slot(h_id, tgt);
            if e.handler_shape.get() == h_id
                && e.target_fn.get() == tgt
                && direct_stack_fits(cx, e.total_slots.get())
            {
                let trap_val = read_place(hc, e.trap_place.get());
                if trap_val == e.trap_fn.get() {
                    let apply_fi = object::function_info(trap_val);
                    let target_fi = object::function_info(tgt);
                    if !apply_fi.slot.is_debug_copy()
                        && !target_fi.slot.is_debug_copy()
                        && !(crate::profile::records_now(apply_fi)
                            && crate::profile::call_window_after_unit(cx.budget - 1))
                        && let Some(res) = eval_direct_int32_binop(
                            e.op.get(),
                            int32_of(args[0]),
                            int32_of(args[1]),
                            target_fi.records.get() != 0,
                        )
                    {
                        cx.budget -= 2;
                        #[cfg(test)]
                        DIRECT_APPLIES.with(|n| n.set(n.get() + 1));
                        return Ok(int32_bits(res));
                    }
                }
            }
        }
    }
    let t = trap(cx, p, TrapName::Apply)?;
    // 7. If trap is undefined, return ? Call(target, thisArgument, argumentsList).
    if t.none() {
        return match args {
            [] => crate::abi::call_with_args(cx, t.target, this, []),
            &[a] => crate::abi::call_with_args(cx, t.target, this, [a]),
            &[a, b] => crate::abi::call_with_args(cx, t.target, this, [a, b]),
            &[a, b, c] => crate::abi::call_with_args(cx, t.target, this, [a, b, c]),
            &[a, b, c, d] => crate::abi::call_with_args(cx, t.target, this, [a, b, c, d]),
            _ => call::call_function(cx, t.target, this, args),
        };
    }
    // PROXY-DIRECT `apply(t, _, args) { return t(args[0], args[1]); }` over a pure int32 leaf.
    let rt = cx.rt();
    if call::human_fast_paths(rt)
        && cx.budget > 2
        && args.len() >= 2
        && args.len() <= object::arr::MAX_LENGTH as usize
        && is_int32(args[0])
        && is_int32(args[1])
        && let Some(apply_fi) = direct_bytecode_info(t.trap)
        && is_direct_apply2(apply_fi)
        && !(crate::profile::records_now(apply_fi)
            && crate::profile::call_window_after_unit(cx.budget - 1))
        && let Some(target_fi) = direct_bytecode_info(t.target)
        && let Some(op) = direct_int32_binop(target_fi)
        && let Some(res) = eval_direct_int32_binop(
            op,
            int32_of(args[0]),
            int32_of(args[1]),
            target_fi.records.get() != 0,
        )
    {
        let total_slots = frame_slots(apply_fi, 3) + frame_slots(target_fi, 2);
        if direct_stack_fits(cx, total_slots) {
            if let Some((h_id, tp, _)) = cached_trap_place(rt, t.handler, TrapName::Apply)
                && tp != NO_TRAP
            {
                let cache = rt.shape_cache.traps();
                let e = cache.apply_slot(h_id, t.target);
                e.handler_shape.set(h_id);
                e.trap_place.set(tp);
                e.trap_fn.set(t.trap);
                e.target_fn.set(t.target);
                e.total_slots.set(total_slots);
                e.op.set(op);
                cache.used.set(true);
            }
            cx.budget -= 2;
            #[cfg(test)]
            DIRECT_APPLIES.with(|n| n.set(n.get() + 1));
            return Ok(int32_bits(res));
        }
    }
    // 8. Let argArray be CreateArrayFromList(argumentsList).
    let arg_array = array_from_list(cx, args)?;
    // 9. Return ? Call(trap, handler, « target, thisArgument, argArray »).
    call_trap(cx, &t, [t.target, this, arg_array])
}

/// `p.[[Construct]](args, newTarget)` (§10.5.13) of a callable proxy whose target is a
/// constructor (`call::construct_with` checked IsConstructor). `args` are rooted by the
/// caller. GC point, runs JS.
pub(crate) fn construct(cx: &mut Cx, p: u64, args: &[u64], new_target: u64) -> Res<u64> {
    debug_assert!(kind::cell_kind(p) == kind::PROXY_CALLABLE.get());
    let t = trap(cx, p, TrapName::Construct)?;
    // 7. If trap is undefined, return ? Construct(target, argumentsList, newTarget).
    if t.none() {
        let argc = u32::try_from(args.len()).unwrap_or(u32::MAX);
        return call::construct_with(cx, t.target, argc, |i| args[i as usize], new_target);
    }
    // 8. Let argArray be CreateArrayFromList(argumentsList).
    let arg_array = array_from_list(cx, args)?;
    // 9. Let newObj be ? Call(trap, handler, « target, argArray, newTarget »).
    let new_obj = call_trap(cx, &t, [t.target, arg_array, new_target])?;
    // 10. If newObj is not an Object, throw a TypeError exception.
    if !is_object(new_obj) {
        return Err(invariant(
            cx,
            &[
                Text("'construct' on proxy: trap returned non-object ('"),
                Key(new_obj),
                Text("')"),
            ],
        ));
    }
    // 11. Return newObj.
    Ok(new_obj)
}

/// IsArray(v) (§7.2.2) with the Proxy step: an Array exotic object is an array; a proxy
/// answers for its target, down a chain of proxies in a loop (no Rust recursion); a revoked
/// proxy throws a TypeError (step 3.a). Any value. Not a GC point before the throw.
pub(crate) fn is_array(cx: &mut Cx, v: u64) -> Res<bool> {
    let mut v = v;
    while is_proxy(v) {
        if handler(v) == NULL {
            return Err(throw_error(
                cx,
                ErrorKind::TypeError,
                "Cannot perform 'IsArray' on a proxy that has been revoked",
            ));
        }
        v = target(v);
    }
    Ok(kind::is_array(v))
}

/// True if the handler of the proxy `p` has the trap `name` (`"set"` or `"deleteProperty"`)
/// as an own or inherited data property that holds a callable, read with no JS: a strict
/// `[[Set]]` or `[[Delete]]` that returned false asks it for its throw text ([`falsish`]),
/// after the trap ran (V8 throws in the trap step). A revoked proxy, an accessor, or a handler
/// chain that reaches a routed kind (a proxy: its answer may run JS) reads as no trap, so
/// the caller keeps its own text. GC point (the name's atom; the trap made it already).
pub(crate) fn has_data_trap(rt: &Runtime, p: u64, name: &str) -> bool {
    let key = crate::atoms::intern_str(rt, name);
    let how = crate::key::probe(key);
    let mut h = handler(p);
    while is_object(h) && !crate::exotic::is_routed(kind::cell_kind(h)) {
        if crate::exotic::own_attrs(rt, h, key, how).is_some() {
            return false;
        }
        if let Some((v, a)) = crate::props::own_get_with(rt, h, key, how) {
            return a & attr::ACCESSOR == 0 && is_callable(v);
        }
        h = object::proto_of(h);
    }
    false
}

/// True if a strict `delete o[key]` that returned false got that false from a
/// `deleteProperty` trap: of the proxy `o` or of a proxy down its target chain, which a proxy
/// with no trap forwards to ([`has_data_trap`]; bounded as `property::MAX_PROXY_HOPS`).
/// GC point (as [`has_data_trap`]).
pub(crate) fn delete_trap_said_false(rt: &Runtime, o: u64) -> bool {
    let mut o = o;
    for _ in 0..property::MAX_PROXY_HOPS {
        if !is_proxy(o) {
            return false;
        }
        if has_data_trap(rt, o, "deleteProperty") {
            return true;
        }
        o = target(o);
    }
    false
}

/// The TypeError of a strict `[[Set]]` or `[[Delete]]` whose trap `name` returned false
/// (V8's text: "'set' on proxy: trap returned falsish for property 'k'").
pub(crate) fn falsish(cx: &mut Cx, name: &str, key: u64) -> Throw {
    invariant(
        cx,
        &[
            Text("'"),
            Text(name),
            Text("' on proxy: trap returned falsish for property '"),
            Key(key),
            Text("'"),
        ],
    )
}
