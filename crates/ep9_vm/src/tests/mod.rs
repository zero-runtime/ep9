//! Interpreter tests. Programs are hand-assembled with the `ep9_bytecode` builder (no
//! BytecodeGen here). `run_all` runs a program under every dispatch expansion, with and
//! without GC stress (a collection before every allocation, then the heap verifier), and
//! checks that all runs agree.
//!
//! This file is frozen after the week-4 scaffold and again after M2-P0, which declared the
//! month-2 modules (`abi_index`, `class_fields`, `eval`, `generator`, `isolate_api`, `jobs`,
//! `native` (feature `spike-native`), `slots`, `with_stmt`): each area adds its tests to its own module below, and host
//! functions for tests live in `support.rs`. M3-P0 declared the month-3 modules (`arguments`,
//! `async_fn`, `async_gen`, `facts_export`, `layout3`, `module`, `ordered_table`, `realm`,
//! `time`); `layout3` holds the OBJECT_LAYOUT 3 tests, the others are empty until their
//! owners fill them. M4-P0 declared the month-4 modules (`construct`, `instance_ic`, `keyed`,
//! `layout4`, `literal_site`, `profile`, `proxy`, `regexp`, `stub_cache`, `validity`,
//! `weakref`); `layout4` holds the OBJECT_LAYOUT 4 and IC_LAYOUT 2 tests, the others are empty
//! until their owners fill them. M5-P0 declared the month-5 modules (`deopt`, `elements`,
//! `exec`, `external_ref`, `field_rep`, `fuse`, `layout5`, `slack`); `layout5` holds the
//! OBJECT_LAYOUT 5, IC_LAYOUT 3 and VM_LAYOUT 1 tests and `exec` the C-23 tests. M6-P0
//! declared the month-6 modules (`accessor_ic`, `dict`, `ic_ops`, `layout6`, `select`);
//! `layout6` holds the OBJECT_LAYOUT 6, IC_LAYOUT 4 and VM_LAYOUT 1 tests, the others are empty
//! until their owners fill them.

#![allow(clippy::unwrap_used)]

mod abi;
mod abi_index;
mod accessor_ic;
mod accessors;
mod arguments;
mod async_fn;
mod async_gen;
mod at_once;
mod basic;
mod bigint;
mod builtins;
mod calls;
mod class_fields;
mod construct;
mod deopt;
mod dict;
mod elements;
mod eval;
mod eval_text;
mod exceptions;
mod exec;
mod external_ref;
mod facts_export;
mod feedback;
mod field_rep;
mod fuse;
mod gc;
mod generator;
mod host_roots;
mod ic;
mod ic_ops;
mod instance_ic;
mod interp;
mod isolate_api;
mod iter;
mod jobs;
mod joins;
mod keyed;
mod layout3;
mod layout4;
mod layout5;
mod layout6;
mod literal_site;
mod module;
mod names_above;
#[cfg(feature = "spike-native")]
mod native;
mod objects;
mod ordered_table;
mod profile;
mod promise_cells;
mod proxy;
mod realm;
mod regexp;
mod select;
mod shapes;
mod slack;
mod slots;
mod strings;
mod stub_cache;
mod support;
mod symbols;
mod time;
mod unit_loader;
mod validity;
mod weakref;
mod with_stmt;
mod wrappers;

// OBJECT_LAYOUT 9 (TypedArray TA-0): after the list, so no cited line above moves.
mod layout9;
// TypedArray TA-1 (TA-VM): the buffer and view core.
mod array_buffer;
mod typed_array;
// Form D keep-calls (M9-P1 X86-KEEPCALL): after the list, so no cited line above moves.
mod keepcall;
// FORIN-DEDUPE (oxc-perf b): the for-in key list and its seen test; after the list, so no
// cited line above moves.
mod for_in;
// STR-SEARCH-SIMD (oxc-perf wave 2): the code-unit search bodies and the Cx searches; after
// the list, so no cited line above moves.
mod string_search;
// W3-JSON-QUOTE (oxc-perf wave 3): the JSON quote bodies and the JSON text; after the list,
// so no cited line above moves.
mod json_quote;
mod star_dst; // STAR-DST probe (ABI 7, T3): the fused Star opcodes run as their pairs
// TO-BOOL' (SET-16 car 2): the ToBoolean truth table; after the list, so no cited line moves.
mod to_bool;
// A1 EVAL-LAZY: lazy eval units (`lazy_eval.rs`); after the list, so no cited line
// above moves.
mod eval_lazy;
// Its stage 2, the functions that compile alone.
mod eval_fragments;
// The direct paths of spread calls, constructs, rest arrays and closures.
mod spread;
// What `join` reads to leave out a long run of holes.
mod join_holes;
// The Rust memory of an isolate, for the test of the startup snapshot.
pub(crate) mod rust_memory;

#[path = "../../../ep9_bytecode/tests/common/mod.rs"]
pub(crate) mod common;

use ep9_bytecode::{
    CodeKind, FeedbackSlot, FeedbackSlotKind, FunctionBuilder, FunctionCode, FunctionFlags,
    FunctionId, FunctionKind, FunctionMeta, Register, RegisterList, ScopeFlags, ScopeId, ScopeKind,
    UnitBuilder, UnitOptions, UnitString, VariableMode, VerifiedUnit,
};
use ep9_heap::HeapConfig;

use crate::{Dispatch, Exception, Isolate, IsolateConfig};

pub(crate) use support::{print, take_output};

pub(crate) fn opts() -> UnitOptions {
    UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: true,
    }
}

/// A unit from `src` and its functions in id order (function 0 is the script).
pub(crate) fn unit(src: &str, fns: Vec<FunctionCode>) -> VerifiedUnit {
    unit_with_scopes(src, vec![], fns)
}

/// A scope for `unit_with_scopes`: kind, outer scope and slot names with modes.
pub(crate) type ScopeDef = (ScopeKind, Option<u32>, Vec<(&'static str, VariableMode)>);

/// A unit with scope descriptors (scope ids in list order; every scope needs a context).
pub(crate) fn unit_with_scopes(
    src: &str,
    scopes: Vec<ScopeDef>,
    fns: Vec<FunctionCode>,
) -> VerifiedUnit {
    let mut u = UnitBuilder::new(src, opts());
    for (kind, outer, slots) in scopes {
        let flags = if kind == ScopeKind::Script {
            ScopeFlags::default()
        } else {
            ScopeFlags::NEEDS_CONTEXT
        };
        let slots = slots
            .into_iter()
            .map(|(n, m)| (UnitString::new(n), m))
            .collect();
        u.add_scope(kind, flags, outer.map(ScopeId), slots);
    }
    for (i, f) in fns.into_iter().enumerate() {
        u.set_function(FunctionId(i as u32), f);
    }
    u.finish().unwrap()
}

/// Byte offset of `needle` in `src` (positions for location tests).
pub(crate) fn pos(src: &str, needle: &str) -> u32 {
    src.find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in source")) as u32
}

/// Metadata of a normal (sloppy) function `name` with `params` parameters, child of `parent`,
/// over source bytes `start..end`.
pub(crate) fn meta(name: &str, params: u32, parent: u32, start: u32, end: u32) -> FunctionMeta {
    FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS,
        name: Some(UnitString::new(name)),
        parent: Some(FunctionId(parent)),
        outer_scope: None,
        source_start: start,
        source_end: end,
        parameter_count: params,
        length: params,
    }
}

/// A function builder with a few registers and feedback slots that tests use everywhere.
pub(crate) struct Asm {
    pub b: FunctionBuilder,
    /// Scratch registers for `print_acc` and calls.
    pub f: Register,
    pub a: RegisterList,
    pub call: FeedbackSlot,
    pub bin: FeedbackSlot,
    pub cmp: FeedbackSlot,
    pub load: FeedbackSlot,
    pub store: FeedbackSlot,
    pub named: FeedbackSlot,
    pub set_named: FeedbackSlot,
    pub keyed: FeedbackSlot,
    pub set_keyed: FeedbackSlot,
    pub closure: FeedbackSlot,
    pub lit: FeedbackSlot,
    pub loop_: FeedbackSlot,
}

impl Asm {
    pub fn new(m: FunctionMeta) -> Asm {
        let mut b = FunctionBuilder::new(m);
        let f = b.new_register();
        let a = b.new_register_list(3);
        Asm {
            call: b.feedback_slot(FeedbackSlotKind::Call),
            bin: b.feedback_slot(FeedbackSlotKind::BinaryOp),
            cmp: b.feedback_slot(FeedbackSlotKind::CompareOp),
            load: b.feedback_slot(FeedbackSlotKind::LoadGlobal),
            store: b.feedback_slot(FeedbackSlotKind::StoreGlobal),
            named: b.feedback_slot(FeedbackSlotKind::LoadNamed),
            set_named: b.feedback_slot(FeedbackSlotKind::StoreNamed),
            keyed: b.feedback_slot(FeedbackSlotKind::LoadKeyed),
            set_keyed: b.feedback_slot(FeedbackSlotKind::StoreKeyed),
            closure: b.feedback_slot(FeedbackSlotKind::CreateClosure),
            lit: b.feedback_slot(FeedbackSlotKind::Literal),
            loop_: b.feedback_slot(FeedbackSlotKind::JumpLoop),
            b,
            f,
            a,
        }
    }

    /// The script entry function (sloppy).
    pub fn script(src_len: usize) -> Asm {
        Asm::new(FunctionMeta::entry(CodeKind::Script, false, src_len as u32))
    }

    /// `acc = globalThis[name]` (ReferenceError if missing).
    pub fn lda_global(&mut self, name: &str) -> &mut Self {
        let k = self.b.string_constant(name);
        self.b.lda_global(k, self.load);
        self
    }

    /// `globalThis[name] = acc`.
    pub fn sta_global(&mut self, name: &str) -> &mut Self {
        let k = self.b.string_constant(name);
        self.b.sta_global(k, self.store);
        self
    }

    pub fn lda_str(&mut self, s: &str) -> &mut Self {
        let k = self.b.string_constant(s);
        self.b.lda_constant(k);
        self
    }

    pub fn lda_num(&mut self, d: f64) -> &mut Self {
        let k = self.b.number_constant(d);
        self.b.lda_constant(k);
        self
    }

    /// `print(acc)`. Clobbers `f`, `a[0]` and the accumulator.
    pub fn print_acc(&mut self) -> &mut Self {
        let (f, a0) = (self.f, self.a.get(0));
        self.b.star(a0);
        self.lda_global("print");
        self.b.star(f);
        self.b.call_undefined_receiver1(f, a0, self.call);
        self
    }

    /// `acc = obj.name`.
    pub fn get_named(&mut self, obj: Register, name: &str) -> &mut Self {
        let k = self.b.string_constant(name);
        self.b.get_named_property(obj, k, self.named);
        self
    }

    /// `obj.name = acc`.
    pub fn set_named(&mut self, obj: Register, name: &str) -> &mut Self {
        let k = self.b.string_constant(name);
        self.b.set_named_property(obj, k, self.set_named);
        self
    }

    /// `acc = new Ctor(args)` for the global constructor `ctor` with the arguments in
    /// `args` (clobbers `f`).
    pub fn construct_global(&mut self, ctor: &str, args: RegisterList) -> &mut Self {
        let f = self.f;
        self.lda_global(ctor);
        self.b.star(f);
        self.b.construct(f, args, args.len(), self.call);
        self
    }

    pub fn finish(self) -> FunctionCode {
        self.b.finish().unwrap()
    }
}

/// What one run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub result: Result<String, Exception>,
    pub output: Vec<String>,
}

pub(crate) fn config(dispatch: Dispatch, stress: bool) -> IsolateConfig {
    IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        dispatch,
        ..IsolateConfig::default()
    }
}

/// A new isolate with `print`.
pub(crate) fn isolate(config: IsolateConfig) -> Isolate {
    let mut iso = Isolate::new(config).unwrap();
    iso.register_host_function("print", 1, print);
    iso
}

/// Runs `unit` in a new isolate; checks the heap after the run.
pub(crate) fn run_in(config: IsolateConfig, unit: VerifiedUnit) -> Run {
    let mut iso = isolate(config);
    take_output();
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|v| cx.display(v)));
    let output = take_output();
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    Run { result: r, output }
}

/// Runs `f` on a thread with a big native stack. Debug builds have no tail calls, so the
/// sibling expansion grows the native stack by one frame per instruction there.
pub(crate) fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// Runs the unit from `make` under every dispatch expansion, with and without GC stress, and
/// checks that all runs agree. Returns the run.
pub(crate) fn run_all(make: fn() -> VerifiedUnit) -> Run {
    let mut first: Option<(String, Run)> = None;
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let r = on_big_stack(move || run_in(config(d, stress), make()));
            let label = format!("{} stress={stress}", d.name());
            match &first {
                None => first = Some((label, r)),
                Some((l0, r0)) => assert_eq!(&r, r0, "{label} differs from {l0}"),
            }
        }
    }
    first.unwrap().1
}

/// The result text of a run that must succeed.
pub(crate) fn ok(r: &Run) -> &str {
    match &r.result {
        Ok(s) => s,
        Err(e) => panic!("uncaught exception: {e}\n{:?}", e.stack),
    }
}

// Car 3 NL-1 stage 1 (the vector word, `ic::entry_fi`): at the file end, so no cited line
// above moves.
mod nl1;

// LIST-FIT of the car 3 read head (`interp/slow/call.rs` `list_fit_arm`): at the file end.
mod list_fit;

// ERR-STACK-LINES (`LoadedUnit::line_column` keeps the unit's line table): at the file end.
mod err_stack_lines;

// JSON-STRINGIFY-FAST (`abi/json.rs` `Cx::json_members`): at the file end.
mod json_members;

// JSON-PARSE-FAST (`abi/json_parse.rs`): at the file end, so no cited line above moves.
mod json_parse;

// JSON-PARSE-FAST and JSON-PLAIN: `abi/json_object.rs` and the kept text buffer.
mod json_object;

// RX-GLUE-FAST: the RegExp glue (regexp.rs, abi/regexp.rs part 2). At the file end.
mod regexp_glue;

// T1 stage S4a: the tier hooks and the VM_LAYOUT 2 words (tier.rs). At the file end.
mod tier;

// T1 stage S4b PR 4a: the step entry and RuntimeTable entries 14-19 (t1_step.rs). At the file end.
mod t1_step;

// JSON-KEY-FAST (`shape_cache/json.rs`, `abi/json.rs`): at the file end.
mod json_shapes;

// E8 PRIVATE-NAME-IC: the private cases of the stub cache (ic/private.rs). At the file end.
mod private_ic;

// The results that the VM keeps for the next pattern operation (regexp/results.rs).
mod regexp_results;
// RX1 step 5 PR 2: RX1 as the RegExp backend (regexp_rx1.rs, `rx1` on, `rx0` off). At the file end.
#[cfg(all(feature = "rx1", not(feature = "rx0")))]
mod regexp_rx1;

// T1 entries 20 construct and 21 unwind_frame (t1_entries.rs). At the file end.
mod t1_entries;

// The T1 CALL car: the code form, the stub bytes 0xFD and 0xFB, entry 22 (t1_call.rs). At the
// file end.
mod t1_call;

// T1 S6 head 2: the lean steps behind entries 14, 18 and 19 (t1_lean.rs). At the file end.
mod t1_lean;

// T1 S6 head 3: entry 23 `call_frame`, the direct call (t1_frame.rs). At the file end.
mod t1_frame;

// Entry 26 `call_site`, the call of a site of T1 text (t1_site.rs).
mod t1_site;
mod t1_site_construct;

// QUIET-GC: the GC between two jobs of a checkpoint (`abi/jobs.rs`). At the file end.
mod jobs_quiet;
// The layout facts of the T1 shared routines, on live cells (layout_shared.rs). At the file end.
mod layout_shared;
// The fast bodies of the hot T0 handlers against the generic operations. At the file end.
mod handlers;

// NAME-LOOKUP-CACHE (`lookup_cache.rs`): at the file end, so no cited line above moves.
mod lookup_cache;
// RX2: machine code for the programs of RX1 (regexp_rx1.rs `exec_native`). At the file end.
#[cfg(all(feature = "rx1", feature = "rx2", not(feature = "rx0")))]
mod regexp_rx2;
// The budget GC at an interrupt poll (`interp/stack_clear.rs`). At the file end.
mod gc_at_poll;
// The `Star` that the dispatch before it runs (star_ahead.rs). At the file end.
mod star_ahead;
// The layout facts of the stub cache for T1 text, on a live isolate (layout_stub.rs).
mod layout_stub;

// JSON-SIMD-READ (`string/json_scan.rs`): at the file end.
mod json_scan;

// The `Return` that the dispatch before it runs (return_ahead.rs). At the file end.
mod return_ahead;
// The first steps for an int32 compare with a branch and for an Array element (short_steps.rs).
mod short_steps;
// The short call path of T0 (call_short.rs).
mod call_short;

// T1-ACCESS-FRAME: entries 32 `access_site` and 28 `access_frame` against entry 24 (t1_access_frame.rs). At the file end.
mod t1_access_frame;

// The frames of an error as data (`stack_frames.rs`, `abi/stack.rs`). At the file end.
mod stack_frames;

// OBJECTS-FAST: refits (`shape/refit.rs`, `props/refit.rs`). At the file end.
mod refits;

// The waits of the flows of host steps (`abi/host_flow.rs`). At the file end.
mod host_flow;
