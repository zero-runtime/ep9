//! The VM: isolate, realm, v0 objects and strings, the T0 interpreter, frames and calls,
//! dispatch slots and the pc-to-code registry (H14, H15).
//!
//! ```text
//! Isolate (isolate.rs) ── Runtime (runtime.rs): heap, VM stack, realm roots, units
//!    │                       ├─ object.rs / property.rs / conv.rs   v0 object model (no shapes)
//!    │                       │    kinds.rs (kind ids v1), string.rs, props.rs, key.rs
//!    │                       ├─ unit.rs, function_info.rs           loaded units, FunctionInfo
//!    │                       └─ realm.rs, natives.rs                N realms, intrinsics, globals,
//!    │                                                              host fns
//!    └─ Cx (interp/mod.rs): dispatch table @0 ── interp/dsl.rs + ops.rs + slow/
//!                              frames and calls: frame.rs, call.rs   errors: error.rs
//! ```
//!
//! Week-4 modules (stubs until their owners fill them): shape.rs, atoms.rs, symbol.rs,
//! wrapper.rs, bound.rs, accessor.rs, exotic.rs, ic.rs, feedback.rs. The builtin ABI v1 (H20)
//! is [`abi`]: `Cx`, `Local`, `Args`, ObjectOps. Builtin tables (H20): [`BuiltinTable`],
//! [`BuiltinModule`], [`BuiltinDef`], [`PropDef`], with the ids [`BuiltinId`] and
//! [`IntrinsicId`]; realm init walks the VM's table (`natives.rs`), then
//! [`IsolateConfig::builtins`]. Contract versions: [`versions`].
//!
//! Jobs and promises (P4-PROMISE): the microtask queue and the Promise records are in jobs.rs,
//! the promise operations are `Cx` methods in `abi/jobs.rs`, the tests are in `tests/jobs.rs`.
//!
//! Realms (M3-P1 REALMS, H22): an isolate holds N realms. Each is a REALM record (realm.rs);
//! the current realm's values are the roots, and a cross-realm call switches them
//! (`realm::switch`, V8-A10). The embedder API is in `abi/realm.rs` (`Cx::create_realm`,
//! `Cx::with_realm`, `Cx::evaluate_script_in`). Async functions (M3-P1 ASYNC): the state is a
//! GENERATOR object in `MODE_ASYNC_FUNCTION` if the body has an await point; the ids 32-35
//! are in `interp/slow/async_fn.rs`. Each resume after `await` is one promise reaction job
//! (`generator::resume_async_function`), so an `await` adds no native recursion.
//!
//! Month-3 modules (OBJECT_LAYOUT 3). Built in M3-P1: ordered_table.rs (the Map, Set, WeakMap
//! and WeakSet tables, B-COLLECTIONS), `abi/collections.rs`, `abi/time.rs` (the clock and
//! LocalTZA, B-DATE) and `abi/realm.rs`. M3-P0 stubs until their owners fill them:
//! arguments.rs (arguments objects, M3-P2 VM-ARGS), module.rs (module records and namespaces,
//! M3-P2 MODULE), facts_export.rs (the facts exporter, M3-P3 FACTS-EXPORT).
//!
//! Month-4 modules (M4-P0 stubs, OBJECT_LAYOUT 4 and IC_LAYOUT 2; plan v9 §2.5). Each is
//! empty or a hook that changes nothing until its owner fills it: validity.rs (validity cells,
//! M4-P1 VALIDITY), profile.rs (T0 recording and the IC_LAYOUT 2 slot table, M4-P1 PROFILE),
//! literal_site.rs and construct_ic.rs (allocation sites, M4-P1 OBJ-ALLOC), keyed_ic.rs (keyed
//! access, M4-P3 KEYED), instance_ic.rs and stub_cache.rs (M4-P3 IC2), regexp.rs and
//! `abi/regexp.rs` (M4-P2 RX0A, M4-P3 REGEXP1), proxy.rs (M4-P4 PROXY1), weakref.rs and
//! `abi/weakref.rs` (M4-P4 WEAKREF). `interp/ops.rs` calls the hooks (it has no owner after
//! M4-P0).
//!
//! Month-5 modules (M5-P0, plan v10 §2.4; OBJECT_LAYOUT 5, IC_LAYOUT 3, VM_LAYOUT 1):
//! [`layout`] (the layout facts native code bakes in, C-18; ungated since M5-P0) and exec.rs
//! ([`ExecOptions`], [`Isolate::new_with`] and [`build_info`], C-23). Filled in M5-P1:
//! deopt.rs (the deopt core and its side table, SPIKEC-5), fuse.rs (the fuse registry, FR0;
//! hook `shape::note_change`), elements.rs (elements kinds step 1, ELEM1; M5-P2 ELEM2 adds
//! DICTIONARY). Filled in M5-P2: slack.rs (the in-object capacity of `new F`, SLACK; hook
//! `call::ordinary_create_from_constructor` -> `slack::instance_capacity`), field_rep.rs (field
//! representation and const bits, CONSTREP; hooks in the `props` field stores and the store
//! IC hits). The month-5 stub left (marked on its first line) changes nothing until its owner
//! fills it: external_ref.rs (`ExternalRef<T>`, M5-P3 M1A-CODE).
//!
//! ADRs: H14 frames and dispatch (docs/adr/H14-frames-and-dispatch.md), H15 interpreter
//! dispatch, H10 rooting, H06 values.
#![cfg_attr(feature = "become", feature(explicit_tail_calls))]
#![cfg_attr(feature = "become", allow(incomplete_features))]

pub mod abi;
mod accessor;
mod arguments;
mod atoms;
mod block;
mod bound;
mod builtins;
mod call;
mod closure_site;
mod compiler;
mod construct_ic;
mod conv;
pub mod debug;
mod deopt;
mod descriptor;
mod dispatch;
mod elements;
mod error;
mod exec;
mod exotic;
mod external_ref;
mod facts_export;
mod feedback;
mod field_rep;
mod frame;
mod function_info;
mod fuse;
mod generator;
mod global;
mod guard;
mod handle_stack;
mod host;
mod ic;
mod instance_ic;
mod interp;
mod isolate;
mod jobs;
mod key;
mod keyed_ic;
mod kinds;
#[doc(hidden)]
pub mod layout;
mod literal_site;
mod lookup_cache;
mod module;
// The native entry (C-10): in every build; its spike API is behind `spike-native` (below).
mod native;
mod natives;
mod numconv;
mod object;
mod ordered_table;
mod profile;
mod property;
mod props;
mod proxy;
mod realm;
mod regexp;
mod runtime;
mod set_arm_init;
mod shape;
mod shape_cache;
mod site_text;
mod slack;
mod stack_frames;
mod string;
mod stub_cache;
mod symbol;
mod t1_call;
mod t1_step;
mod unit;
mod unit_loader;
mod validity;
pub mod versions;
mod weakref;
mod words;
mod wrapper;

// Month-6 modules (M6-P0 VM6, plan v11 §2.4 step 0; V11-A21), stubs that their owners fill:
// ic_ops.rs (`ops_of`, the CacheIR-like op lists of the T0 ICs; filled by M6-P1 CBC, read only
// by the tests until a compiled tier reads it), props_index.rs (Dictionary v1, the hash index of
// a large dictionary; hook `props::dict_find` -> `props_index::find`, built by M6-P1 DICT1) and
// select.rs (`select()`, doc 13 C-15, M6-P0 MODES6; first caller: unit_loader.rs, M7-P4).
mod ic_ops;
mod props_index;
mod select;

// BigInt values (spec-temporal B2; OBJECT_LAYOUT 7): the BIGINT cell (kind 9) and its operations.
mod bigint;

mod array_buffer; // TypedArray TA-1 (OBJECT_LAYOUT 9): ArrayBuffer and SAB data, BYTES, the BufferTable
mod typed_array; // TypedArray TA-1 (OBJECT_LAYOUT 9): the view cells and their exotic methods

#[cfg(test)]
mod tests;

pub use abi::{
    Args, ArgsBuilder, ArrayIterKind, CollectionCursor, Cx, DenseFind, DenseShift, Downcast,
    FlatStr, HostFn, IntoKey, IteratorPart, IteratorRecord, JsArray, JsFunction, JsKey, JsObject,
    JsString, JsSymbol, JsValue, Local, MatchRecord, ObjectClass, PrimitiveType, PromiseCapability,
    PromiseCombination, PromiseCombinator, PromiseEvent, PromiseHook, PromiseListState,
    PromiseRejectionOperation, PromiseRejectionTracker, PromiseState, PropertyDescriptor, Rest,
    ScratchList, SharedBlockRef, StackFrame, StackHooks, ThrownAt, ToPrimitiveHint,
};
pub use atoms::Atom;
pub use builtins::{
    BuiltinDef, BuiltinId, BuiltinKind, BuiltinModule, BuiltinTable, ConstValue, IntrinsicDef,
    IntrinsicId, IntrinsicValue, ObjectProps, PropAttrs, PropDef, PropKey, PropValue,
    WellKnownSymbol, check_tables,
};
pub use compiler::{CompileFailure, CompileResult, CompilerHooks};
pub use dispatch::{
    CodeEntry, CodeRegistry, DispatchKind, DispatchSlot, NO_CODE, RangeRegistry, RegistryError,
};
pub use ep9_value::{JsResult, Throw, Value};
pub use exec::{BuildInfo, ExecOptions, Feedback, Preset, build_info};
pub use host::{HostCx, ModuleFailure};
pub use interp::Dispatch;
pub use isolate::{
    Exception, InterruptHandle, Isolate, IsolateConfig, IsolateError, SourceLocation,
    TerminateHandle,
};
pub use runtime::ErrorKind;
pub use string::{JsStr, JsonText};
// Spike B (feature `spike-native` only): the native-entry API of `native.rs`.
#[cfg(feature = "spike-native")]
pub use native::{
    InstallError, NativeCx, NativeEntry, NativeTarget, RtCompareFn, RtFn0, RtFn1, RtFn2,
    RuntimeTable, call_from_rust, cmp, install_native, install_native_b, lookup_code,
    native_target, uninstall_native,
};

// JSON-OBJECT-BUILD (`abi/json_object.rs`): the key tree and the values of a JSON.parse. Here, so no
// cited line above moves.
pub use abi::{JsonNode, JsonObjects, JsonValues};
// JSON-SIMD-READ (`string/json_scan.rs`): how a JSON.parse reads its text.
pub use string::json_scan::{JsonScalar, JsonScan, JsonUnit, JsonVector, json_vector};

/// Facts for tests and tools (not a stable API).
#[doc(hidden)]
pub mod internals {
    /// FASTDIFF (route P0-FASTHITS): the hit count of each Switch human fast path on this
    /// thread since the last call (then 0), by its FASTDIFF row name. Feature `fastdiff-hits`.
    #[cfg(feature = "fastdiff-hits")]
    pub fn take_fastdiff_hits() -> Vec<(&'static str, u64)> {
        crate::call::fast_hits::take()
    }
    /// FASTDIFF: counts a hit of the row `regexp-batch` (`batch`) or `regexp-direct`, whose code
    /// is in `ep9_builtins` (`regexp/fast.rs`). Nothing without the feature `fastdiff-hits`.
    #[inline(always)]
    pub fn count_regexp_hit(batch: bool) {
        #[cfg(feature = "fastdiff-hits")]
        crate::call::fast_hits::hit(35 + usize::from(batch));
        #[cfg(not(feature = "fastdiff-hits"))]
        let _ = batch;
    }
    /// Opcodes with a cold block in the interpreter DSL.
    pub const COLD_OPCODES: usize = crate::interp::ops::COLD_COUNT;
    /// Per threaded expansion: 1 per opcode and cold block, `Exit`, `BadOpcode`, `ConstructReturn`,
    /// `EnterNative`, `ResumeNative` (the `cargo xtask disasm-check --expect` value).
    pub const THREADED_HANDLERS: usize = ep9_bytecode::OPCODE_COUNT + COLD_OPCODES + 5;
    /// The VM's own builtin table (block 0): for its id golden
    /// (`crates/ep9_vm/tests/golden/vm-builtin-ids.txt`) and table checks.
    pub static VM_BUILTINS: &crate::BuiltinTable = &crate::natives::VM_TABLE;
    /// The host function of `String.prototype.charCodeAt` (`BuiltinId` 6.2). The builtin
    /// table of `ep9_builtins` names this const. Its code uses `internals` here and for the
    /// counter `count_regexp_hit` only. The reason here: the arm of `CallProperty1` knows
    /// the builtin by its function pointer (M15-P1 CHARCODE), so the body is in this crate
    /// (`abi::strings::char_code_at`, not public), and `abi` gets no new public name (H20
    /// "Public paths"). The table gets only the pointer: the builtin body reaches the VM only
    /// through `Cx`, as before.
    #[doc(hidden)]
    pub const STRING_CHAR_CODE_AT: crate::HostFn = crate::abi::strings::char_code_at;
    /// The leaf forms (`leaf.rs`) that a builtin table gives its builtins
    /// (`BuiltinTable::with_leaves`): a call instruction answers such a builtin with no host
    /// frame when nothing can see the difference.
    #[doc(hidden)]
    pub use crate::leaf::{DateField, Leaf, Short, ShortList, forms as leaf};
    /// The internal slots of a RegExp String Iterator: the builtin and its leaf forms share them.
    #[doc(hidden)]
    pub use crate::regexp::match_all::iterator as regexp_iterator;
    /// The addresses of the VM stack of `iso`: its slots and then the ones past its end that a call
    /// site may write. For the test that puts a page with no access there
    /// (`crates/ep9_tier/tests/t1_stack_end.rs`).
    #[doc(hidden)]
    pub fn vm_stack_addresses(iso: &crate::Isolate) -> core::ops::Range<usize> {
        iso.rt.stack().addresses()
    }

    /// In a build with debug assertions `check` runs on this thread each time Rust starts bytecode or T1
    /// code: a call, a getter, a job. `ep9_rt` tests there that it holds no borrow (H40 rule 12); a failed test
    /// panics. In any other build this does nothing.
    #[doc(hidden)]
    pub fn set_entry_check(check: Option<fn()>) {
        crate::interp::entry_check::set(check);
    }
}

// The eval cache (route EVAL-LAZY-CACHE): `eval_cache.rs`. Declared here, after the cited lines
// above, so their line numbers stay.
mod eval_cache;
mod eval_text;

// Lazy eval units (A1 EVAL-LAZY): `lazy_eval.rs`, and the host's hooks. Here for the same reason.
mod lazy_eval;
// The leaf forms of builtins (lane host-calls). Here for the same reason.
mod leaf;
pub use compiler::{LazyCompileResult, LazyEvalHooks, LazyUnit};
// The startup snapshot (lane snapshot). Here for the same reason.
mod snapshot;
pub use snapshot::{SECTIONS as SNAPSHOT_SECTIONS, Snapshot, build_snapshot, check_snapshot};

// The tier hooks (T1 stage S4a, H38 R14): `tier.rs`, in every build. Declared here, after the
// cited lines above, so their line numbers stay.
#[doc(hidden)]
pub mod tier;

// RX1 as the RegExp backend (RX1 step 5 PR 2, H27): `regexp_rx1.rs`, only with the `rx1`
// feature on and `rx0` off (`rx0`: the RX0 override); regexp.rs names it as its `Engine` then.
// Declared here, after the cited lines above, so their line numbers stay.
#[cfg(all(feature = "rx1", not(feature = "rx0")))]
mod regexp_rx1;

// The RegExp matcher with one receiver check and one span buffer (H20 part 2,
// `abi/regexp.rs`). Here, after the cited lines above, so their line numbers stay.
pub use abi::{BatchEnd, LastMatch, MatchBatch, RegExpFast, RegExpIds, RegExpUse};
// The span that stands for undefined in `Cx::push_substrings` (H20 part 2, `abi/strings.rs`).
pub use abi::NO_SPAN;
// HOST-ROOTS and HANDLE-STACK (H20 part 2; H40 HH-1, HH-21).
pub use abi::{GlobalId, HANDLE_STACK_SLOTS, WeakId};
// The calls, the walks and the own keys of the builtin loops (H20 part 2, `abi/callback.rs`,
// `abi/walk.rs`, `abi/own.rs`).
pub use abi::{
    COLLECTION_IDS, Callback, DATE_IDS, DenseRead, LateArray, OwnKind, SetIds, SetOp, SlotsOf,
    TypedFind, Walk, WalkIds,
};
// The process state of the first isolate, for an embedder that hashes before it (`set_arm_init.rs`).
pub use set_arm_init::prepare_process;

// `require()` of an ES module (HH-4, `module.rs`).
pub use module::RequiredModule;

// The answers of the local time zone lookup, per thread: `tz_offsets.rs`, for `abi/time.rs`.
// Here, after the cited lines above, so their line numbers stay.
mod tz_offsets;

/// Tests (not a stable API): how many RegExp programs of `iso` got machine code (RX2; one with code
/// for both text forms counts twice). `None`: the isolate makes none, as each one in a build with no
/// RX2. The feature is that of `internals::take_fastdiff_hits`: the tests of `ep9_builtins` turn it
/// on. Here, after the cited lines above, so their line numbers stay.
#[doc(hidden)]
#[cfg(feature = "fastdiff-hits")]
pub fn regexp_code_made(iso: &Isolate) -> Option<u32> {
    #[cfg(all(feature = "rx1", feature = "rx2", not(feature = "rx0")))]
    return iso.rt.regexp_programs.native_stats().map(|s| s.made);
    #[cfg(not(all(feature = "rx1", feature = "rx2", not(feature = "rx0"))))]
    {
        let _ = iso;
        None
    }
}

// The table form of a class or a module of host functions (HH-10, `abi/host_class.rs`).
pub use abi::{HostDataForm, HostForm, HostKey, HostMember, HostTable, HostTableFn};
// The steps of a host flow (HH-18, `abi/host_flow.rs`).
pub use abi::HeapSizes;
pub use abi::HostStep;
pub use guard::{GlobalHooks, Guarded};
// The fields of an object behind one look at its shape (HH-10, `abi/host_props.rs`).
pub use abi::{Fields, Puts, ReadSite};
// Native code of a unit that a function gets with its feedback vector: `unit_hot.rs`,
// `abi/unit_code.rs`. Here, after the cited lines above, so their line numbers stay.
mod unit_hot;
mod unit_links;
pub use abi::UnitCode;
// The facts of a run, for an embedder that writes them (`--facts-out`).
pub use abi::export_all_facts;
