//! Shared parts of the translator tests: the VM layout of a request (from `ep9_vm::layout`
//! and the Value encoding), a request for a function of a compiled unit, the JS corpus, and
//! the 2 finalizer envs (the inline table slot of entry i is `CX_RT_INLINE + 8i`, K4).
#![allow(dead_code)]

use ep9_baseline::{
    Arch, CompileRequest, Control, DataReg, RtEntries, TestControls, ValueBits, VmLayout,
};
use ep9_bytecode::{Function, VerifiedUnit};
use ep9_masm::{JitEnv, UnitEnv};
use ep9_vm::Value;
use ep9_vm::layout as l;

/// The VM layout of this build.
pub fn layout() -> VmLayout {
    let rt = |off: usize| (off / 8) as u32;
    VmLayout {
        cx_budget: l::CX_BUDGET as u32,
        cx_native_limit: l::CX_NATIVE_LIMIT as u32,
        cx_out_fp: l::CX_OUT_FP as u32,
        cx_out_pc: l::CX_OUT_PC as u32,
        cx_out_acc: l::CX_OUT_ACC as u32,
        cx_unit_data: l::CX_UNIT_DATA as u32,
        cx_table: l::CX_TABLE as u32,
        cx_tier_ops: l::CX_TIER_OPS as u32,
        fp_function_info: l::FP_FUNCTION_INFO as i32,
        fp_callee: l::FP_CALLEE as i32,
        fp_new_target: l::FP_NEW_TARGET as i32,
        fp_caller_fp: l::FP_CALLER_FP as i32,
        fp_return_pc: l::FP_RETURN_PC as i32,
        header_words: l::FRAME_HEADER_WORDS as u32,
        fi_vector: l::FI_VECTOR as u32,
        fi_code: l::FI_CODE as u32,
        native_word_offset: l::NATIVE_WORD_OFFSET,
        rt: RtEntries {
            poll: rt(l::RT_POLL),
            call_any: rt(l::RT_CALL_ANY),
            stack_overflow: rt(l::RT_STACK_OVERFLOW),
            throw: rt(l::RT_THROW),
            unwind: rt(l::RT_UNWIND),
            step1: rt(l::RT_STEP1),
            run_t0: rt(l::RT_RUN_T0),
            record_call: rt(l::RT_RECORD_CALL),
            poll_loop: rt(l::RT_POLL_LOOP),
            family_number: rt(l::RT_FAMILY_NUMBER),
            family_access: rt(l::RT_FAMILY_ACCESS),
            construct: rt(l::RT_CONSTRUCT),
            unwind_frame: rt(l::RT_UNWIND_FRAME),
            call_push: rt(l::RT_CALL_PUSH),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: l::HOLE,
            int32_tag: Value::int32(0).to_bits(),
        },
    }
}

/// A request for `f` (flags 0, a vector, no debug, form N, no count, no test control).
pub fn request<'a>(f: &'a Function, arch: Arch, data: DataReg) -> CompileRequest<'a> {
    CompileRequest {
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        register_count: f.register_count,
        parameter_count: f.parameter_count,
        flags: 0,
        has_vector: true,
        debug: false,
        arch,
        control: Control::Nested,
        data,
        count: false,
        layout: layout(),
        tests: TestControls::default(),
    }
}

/// Compiles `src` as a sloppy script.
pub fn unit(src: &str) -> VerifiedUnit {
    ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("the corpus compiles: {e:?}"))
}

/// The JS corpus of the translator tests: every class, every seam, try and catch, loops,
/// generators (their bodies translate; a generator function is refused only by its flags).
pub const CORPUS: &[&str] = &[
    "function add(a, b) { return a + b; } add(1, 2);",
    "function sum(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + i; } return s; } sum(10);",
    "function f(x) { if (x) { return 1; } else if (x === null) { return 2; } return x ?? 3; } f(0);",
    "function g(o) { return o.a + o['b'] + o.c.d; } g({a: 1, b: 2, c: {d: 3}});",
    "function t(x) { try { if (x) throw new Error('e'); return 1; } catch (e) { return 2; } finally { x = 0; } } t(1);",
    "function r() { throw 1; } try { r(); } catch (e) {}",
    "function c(f, a) { return f(a) + f.call(null, a) + new Array(a).length; } c(x => x * 2, 3);",
    "function s(x) { switch (x) { case 0: return 'a'; case 1: return 'b'; case 2: return 'c'; default: return 'd'; } } s(1);",
    "function fi(o) { let k = []; for (const p in o) k.push(p); for (const v of [1, 2]) k.push(v); return k; } fi({a: 1});",
    "function* gen() { yield 1; yield 2; } [...gen()];",
    "function sp(...a) { return Math.max(...a); } sp(1, 2, 3);",
    "class A { constructor(x) { this.x = x; } get y() { return this.x; } m() { return this.y + 1; } } new A(1).m();",
    "function cl() { let n = 0; return () => ++n; } cl()();",
    "function tb(x) { while (x) { x = x - 1; } do { x++; } while (x < 3); return typeof x + `${x}`; } tb(5);",
    "var gl = 1; function gg() { gl = gl + 1; return gl; } gg();",
    "function big(a) { let x = a | 0; x = x * 3 - 1; x = x / 2; x = x % 5; x = x << 2; x = x >> 1; x = x >>> 0; x = ~x; x = -x; x = x & 7; x = x ^ 3; return x; } big(9);",
    "function cmp(a, b) { return [a < b, a > b, a <= b, a >= b, a == b, a != b, a === b, a !== b, a instanceof Object, 'x' in {x: 1}]; } cmp(1, 2);",
    "function del(o) { delete o.x; return o; } del({x: 1});",
    "function re() { return /a+/g.test('aa'); } re();",
    "function d(a = 1, {b} = {b: 2}) { return a + b + arguments.length; } d();",
    INT32,
];

/// The int32 script of the run tests of `ep9_tier` (T1 S6).
pub const INT32: &str = include_str!("../../../ep9_tier/tests/js/int32.js");

/// The table slot of entry `id` (K4).
fn slot(id: u32) -> Option<i64> {
    ((id as usize) < l::RT_INLINE_CAP).then(|| (l::CX_RT_INLINE + 8 * id as usize) as i64)
}

/// The unit env of the round trip: table slots only, no pads (the form of the S4b text:
/// `check_pads` has no proof for a `blr` after the enter seam writes x28; route
/// UNIT-PADS-WIRING, O-11).
pub struct Unit;

impl UnitEnv for Unit {
    fn stub_link(&self, _: u32) -> Option<u32> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        slot(id)
    }
    fn link_word(&self, _: u32) -> Option<u32> {
        None
    }
    fn ic_word(&self, _: u32) -> Option<u32> {
        None
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_slot(&self) -> i64 {
        0
    }
}

/// The JIT env: code at `at`, table slots only.
pub struct Jit {
    pub at: u64,
}

impl JitEnv for Jit {
    fn code_address(&self) -> u64 {
        self.at
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        slot(id)
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, _: u32) -> Option<u64> {
        None
    }
}
