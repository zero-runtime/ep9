//! Shared parts of the translator tests: the VM layout of a request (from `ep9_vm::layout`
//! and the Value encoding), a request for a function of a compiled unit, the JS corpus, and
//! the 2 finalizer envs (the inline table slot of entry i is `CX_RT_INLINE + 8i`, K4).
#![allow(dead_code)]

#[path = "../../../ep9_tier/src/steps.rs"]
mod steps;

use ep9_baseline::ops::{PolyFacts, SmiField};
use ep9_baseline::{
    Arch, CallFrameFacts, CallSiteFacts, CompileRequest, Control, DataReg, GeneratorFacts,
    HeapFacts, IcFacts, LengthFacts, ModuleFacts, NumberFacts, ProtoFacts, RtEntries, StoreFacts,
    TestControls, ValueBits, VmLayout,
};
use ep9_bytecode::{Function, VerifiedUnit};
use ep9_masm::{JitEnv, UnitEnv};
use ep9_vm::Value;
use ep9_vm::layout as l;

/// The limits of the library producer (`ep9_tier::t1`): the last IC word in reach of an aarch64
/// `ldr` through the data register, and the inline sites per function.
pub const IC_CELL_MAX: u32 = (32_760 - l::FEEDBACK_SLOTS) / 8;
/// See [`IC_CELL_MAX`].
pub const IC_SITES_MAX: u32 = 256;
/// The sites of 1 kind of a function with a cold block of their own (`SharedFacts::own_sites`): a
/// tuning number.
pub const OWN_SITES: u32 = 16;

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
        cx_rt_inline: l::CX_RT_INLINE as u32,
        cx_far_exit: 0,
        cx_tier_ops: l::CX_TIER_OPS as u32,
        fp_function_info: l::FP_FUNCTION_INFO as i32,
        fp_callee: l::FP_CALLEE as i32,
        fp_new_target: l::FP_NEW_TARGET as i32,
        fp_caller_fp: l::FP_CALLER_FP as i32,
        fp_return_pc: l::FP_RETURN_PC as i32,
        fp_receiver: l::FP_RECEIVER as i32,
        header_words: l::FRAME_HEADER_WORDS as u32,
        fi_vector: l::FI_VECTOR as u32,
        fi_code: l::FI_CODE as u32,
        fi_slot_form: l::FI_SLOT_FORM as u32,
        slot_form_threaded: l::SLOT_FORM_THREADED,
        fi_slot_entry: l::FI_SLOT_ENTRY as u32,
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
            access_push: rt(l::RT_ACCESS_PUSH),
            construct_frame: rt(l::RT_CONSTRUCT_FRAME),
            call_site: rt(l::RT_CALL_SITE),
            resume_site: rt(l::RT_RESUME_SITE),
            access_frame: rt(l::RT_ACCESS_FRAME),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: l::HOLE,
            int32_tag: Value::int32(0).to_bits(),
            // Bit 0 is free: a cell address is 8-byte aligned. With it the mask is 1 run of ones.
            not_cell_mask: Value::int32(1).to_bits() | Value::NULL.to_bits(),
        },
        ic: IcFacts {
            shape_id_off: l::SHAPE_ID_BYTE,
            field: SmiField {
                kind_mask: l::SMI_KIND_MASK as u32,
                shift: l::SMI_SHIFT,
                in_object: l::SMI_FIELD_IN_OBJECT as u32,
                out_of_line: l::SMI_FIELD_OUT_OF_LINE as u32,
            },
            object_slots: l::OBJECT_SLOTS,
            proto: Some(ProtoFacts {
                kind: l::IC_HANDLER_KIND,
                cell: l::IC_HANDLER_CELL,
                holder: l::IC_HANDLER_REF,
                location: l::IC_HANDLER_LOCATION,
                proto_load: l::IC_HANDLER_PROTO_LOAD as u32,
                state: l::VALIDITY_STATE,
                valid: l::VALIDITY_VALID,
            }),
            cell_max: IC_CELL_MAX,
            sites_max: IC_SITES_MAX,
            poly: PolyFacts {
                cases: l::POLY_CASES,
                size: l::POLY_CASE_SIZE,
                handler: l::POLY_HANDLER,
                count: l::POLY_COUNT,
            },
        },
        heap: HeapFacts {
            fi_consts: l::FI_CONSTS as u32,
            fp_context: l::FP_CONTEXT as i32,
            kind_off: l::KIND_BYTE,
            kind_context: l::KIND_CONTEXT,
            context_previous: l::CONTEXT_PREVIOUS,
            context_length: l::CONTEXT_LENGTH,
            context_slots: l::CONTEXT_SLOTS,
            kind_array: l::KIND_ARRAY,
            array_length: l::ARRAY_LENGTH,
            array_elements: l::ARRAY_ELEMENTS,
            kind_elements: l::KIND_ELEMENTS,
            elements_capacity: l::ELEMENTS_CAPACITY,
            elements_data: l::ELEMENTS_DATA,
            cx_global: l::CX_GLOBAL_THIS as u32,
            cx_realm: l::CX_REALM as u32,
            realm_lexical: l::REALM_GLOBAL_LEXICAL,
            global_handler: l::IC_HANDLER_GLOBAL as u32,
            kind_object: l::KIND_OBJECT,
            kind_object_last: l::KIND_OBJECT_LAST,
            kind_elements_double: l::KIND_ELEMENTS_DOUBLE,
            double_hole: l::ELEMENTS_DOUBLE_HOLE,
            window_floor: l::PROFILE_WINDOW_FLOOR as u64,
            shape_counts: l::SHAPE_COUNTS,
            shape_elements_kind_shift: l::SHAPE_ELEMENTS_KIND_SHIFT,
            kind_symbol: l::KIND_SYMBOL,
            kind_bigint: l::KIND_BIGINT,
            kind_function: l::KIND_FUNCTION,
            kind_bound_function: l::KIND_BOUND_FUNCTION,
            kind_proxy_callable: l::KIND_PROXY_CALLABLE,
        },
        number: NumberFacts {
            double_offset: Value::number(0.5).to_bits() - 0.5f64.to_bits(),
            nan: Value::number(f64::NAN).to_bits(),
            binary_hint: l::BINARY_HINT_NUMBER,
            compare_hint: l::COMPARE_HINT_NUMBER,
            nullish_hint: l::COMPARE_HINT_NULLISH,
            receiver_hint: l::COMPARE_HINT_RECEIVER,
            boolean_hint: l::COMPARE_HINT_BOOLEAN,
            symbol_hint: l::COMPARE_HINT_SYMBOL,
            other_hint: l::COMPARE_HINT_OTHER,
            overflow_hint: l::BINARY_HINT_INT32_OVERFLOW,
        },
        length: LengthFacts {
            array: l::SMI_ARRAY_LENGTH as u32,
            string: l::SMI_STRING_LENGTH as u32,
            string_length: l::STRING_CELL_LENGTH,
            kind_last: l::KIND_STRING_LAST,
            bigint_length: l::BIGINT_CELL_LENGTH,
        },
        store: StoreFacts {
            int32: l::SMI_FIELD_INT32_IN_OBJECT as u32,
            number: l::SMI_FIELD_NUMBER_IN_OBJECT as u32,
            heap: l::SMI_FIELD_HEAP_IN_OBJECT as u32,
            heap_word: l::CX_HEAP as u32,
            gc_state: l::GC_STATE_BYTE,
        },
        access: ep9_baseline::AccessFacts {
            pushed: l::ACCESS_PUSHED,
            entered: l::ACCESS_ENTERED,
            slots: l::ACCESS_SLOTS as u32,
            initializer: ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u32,
            offset_slot: (l::FP_BYTECODE_OFFSET / 8) as i32,
        },
        steps: steps::facts(),
        construct: ep9_baseline::ConstructFacts {
            slot: l::CONSTRUCT_FRAME_SLOT,
            stub: l::CONSTRUCT_FRAME_STUB as u32,
            kind_function: l::KIND_FUNCTION,
        },
        call_frame: CallFrameFacts {
            callee: l::CALL_FRAME_CALLEE,
            argc: l::CALL_FRAME_ARGC,
            registers: l::CALL_FRAME_REGISTERS,
            t0: l::CALL_FRAME_T0,
        },
        call_site: CallSiteFacts {
            argc_shift: l::CALL_SITE_ARGC_SHIFT,
            low_bits: l::CALL_SITE_LOW_BITS,
        },
        generator: GeneratorFacts {
            kind: l::KIND_GENERATOR,
            state_off: l::GEN_STATE,
            executing: Value::int32(l::GEN_STATE_EXECUTING).to_bits(),
            mode_off: l::GEN_MODE,
            async_function: Value::int32(l::GEN_MODE_ASYNC_FUNCTION).to_bits(),
            function_off: l::GEN_FUNCTION,
            context_off: l::GEN_CONTEXT,
            regs_off: l::GEN_REGS,
            resume_mode_off: l::GEN_RESUME_MODE,
            async_off: l::GEN_ASYNC,
            regs_data: l::ELEMENTS_DATA,
        },
        module: ModuleFacts {
            kind: l::KIND_MODULE,
            environment: l::MODULE_ENVIRONMENT,
            env_cells: l::MODULE_ENV_CELLS,
        },
        shared: ep9_baseline::SharedFacts {
            own_sites: OWN_SITES,
            kind_poly: l::KIND_POLY_IC,
            missing: l::IC_HANDLER_MISSING as u32,
            dictionary_holder: l::IC_HANDLER_PROTO_DICT_LOAD as u32,
            add: l::IC_HANDLER_ADD as u32,
            slots_capacity: l::SLOTS_CAPACITY,
            slots_data: l::SLOTS_DATA,
            last_field: ep9_baseline::ops::LastField {
                counts: l::SHAPE_COUNTS,
                count_mask: l::SHAPE_COUNT_MASK,
                descriptors: l::SHAPE_DESCRIPTORS,
                entry_shift: l::DESCRIPTOR_SIZE_LOG2,
                last: l::DESCRIPTORS_DETAILS - (1 << l::DESCRIPTOR_SIZE_LOG2),
                rep_shift: l::DETAILS_REP_SHIFT,
                set_shift: 16,
            },
            reps: ep9_baseline::RepSets {
                int32: l::REPS_INT32,
                number: l::REPS_NUMBER,
                heap: l::REPS_HEAP,
            },
            shape_cage: l::SHAPE_CAGE_ALIGN,
            shape_flags: l::SHAPE_FLAGS,
            frozen_bit: l::SHAPE_FLAG_FROZEN.trailing_zeros(),
            instance: ep9_baseline::InstanceFacts {
                cell: l::INSTANCEOF_CELL,
                shape: l::INSTANCEOF_SHAPE,
                field: l::INSTANCEOF_FIELD,
                function_fields: l::FUNCTION_FIELDS,
                capacity_shift: l::SHAPE_CAPACITY_SHIFT,
                capacity_bits: l::SHAPE_CAPACITY_BITS,
                shape_proto: l::SHAPE_PROTO,
                kind_proxy: l::KIND_PROXY,
            },
            string: ep9_baseline::StringFacts {
                flags_word: l::FLAGS_BYTE & !3,
                atom_bit: 8 * (l::FLAGS_BYTE & 3) + l::FLAG_ATOM_BIT,
                atom_hint: l::COMPARE_HINT_ATOM,
                string_hint: l::COMPARE_HINT_STRING,
            },
            stub: ep9_baseline::StubFacts {
                loads: l::CX_STUB_LOADS as u32,
                stores: l::CX_STUB_STORES as u32,
                entries_log2: l::STUB_ENTRIES_LOG2,
                entry_log2: l::STUB_ENTRY_LOG2,
                loads_victim: l::STUB_VICTIM_LOADS as u32,
                stores_victim: l::STUB_VICTIM_STORES as u32,
                victim_log2: l::STUB_VICTIM_LOG2,
                load: l::STUB_OP_LOAD,
                store: l::STUB_OP_STORE,
                define: l::STUB_OP_DEFINE,
                symbol_load: l::STUB_OP_SYMBOL_LOAD,
                name_load: ep9_vm::tier::STUB_OP_NAME_LOAD,
                symbol_store: l::STUB_OP_SYMBOL_STORE,
                symbol_define: l::STUB_OP_SYMBOL_DEFINE,
                mega: l::IC_MEGA as u32,
                symbol_bit: l::KEYED_SYMBOL_BIT,
                name_bit: ep9_vm::tier::KEYED_NAME_BIT,
                object_bit: l::KEYED_OBJECT_BIT,
                private_flags: l::DEFINE_PRIVATE_FLAGS,
            },
        },
    }
}

/// A request for `f` (flags 0, a vector, no debug, form N, no count, no test control).
pub fn request<'a>(f: &'a Function, arch: Arch, data: DataReg) -> CompileRequest<'a> {
    CompileRequest {
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        constants: &f.constants,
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
    IC_STATES,
    IC_STORES,
    CONTEXT_LOADS,
    KEYED_ELEMENTS,
    NUMBER_EDGES,
    GLOBAL_LOADS,
    DIRECT_CALLS,
    ASYNC_SWITCH,
    T1_UNBLOCK,
    BIT_OPERANDS,
    OPERAND_KINDS,
    ADD_FIELDS,
    INSTANCE_OF,
    ELEMENT_SITES,
    CONSTRUCT_WAYS,
];

/// The int32 program of the e2e corpus and of the run tests of `ep9_tier` (T1 S6).
pub const INT32: &str = include_str!("../../../ep9_cli/tests/e2e/arith/int32-edges.js");
/// The named-load program of the same 2 places.
pub const IC_STATES: &str = include_str!("../../../ep9_cli/tests/e2e/objects/ic-states.js");
/// The named-store program of the same 2 places (T1 S6 head 3b).
pub const IC_STORES: &str = include_str!("../../../ep9_cli/tests/e2e/objects/ic-stores.js");
/// The program of the head 2 loads and tests with no feedback, of the same 2 places.
pub const CONTEXT_LOADS: &str = include_str!("../../../ep9_cli/tests/e2e/scope/context-loads.js");
/// The program of the head 2 keyed loads and stores, of the same 2 places.
pub const KEYED_ELEMENTS: &str =
    include_str!("../../../ep9_cli/tests/e2e/arrays/keyed-elements.js");
/// The program of the head 2 number paths, of the same 2 places.
pub const NUMBER_EDGES: &str = include_str!("../../../ep9_cli/tests/e2e/arith/number-edges.js");
/// The program of the head 2 global loads, of the same 2 places.
pub const GLOBAL_LOADS: &str = include_str!("../../../ep9_cli/tests/e2e/scope/global-loads.js");

/// The program of the head 3 calls and constructs, of the same 2 places.
pub const DIRECT_CALLS: &str = include_str!("../../../ep9_cli/tests/e2e/functions/direct-calls.js");

/// Async functions and `SwitchOnSmi` / `SwitchOnGeneratorState` program.
pub const ASYNC_SWITCH: &str = include_str!("../../../ep9_cli/tests/e2e/async/async-switch.js");

/// T1 Core Unblock program (class constructors, truthy, TestTypeOf, TestEqualStrict, context ops,
/// non-int32 SetKeyedProperty).
pub const T1_UNBLOCK: &str = include_str!("../../../ep9_cli/tests/e2e/scope/t1-core-unblock.js");

/// The programs of the shared routines (`templates/shared.rs`), of the e2e corpus and of
/// `t1_shared.rs` of `ep9_cli`: ToInt32, shifts by a register and products with a constant.
pub const BIT_OPERANDS: &str = include_str!("../../../ep9_cli/tests/e2e/arith/bit-operands.js");
/// `/` and `%` on int32 operands at their edges.
pub const INT32_DIVIDE: &str = include_str!("../../../ep9_cli/tests/e2e/arith/int32-divide.js");
/// ToBoolean of each kind of value.
pub const TRUTH_VALUES: &str = include_str!("../../../ep9_cli/tests/e2e/conv/truth-values.js");
/// Equality tests with every kind of operand.
pub const OPERAND_KINDS: &str =
    include_str!("../../../ep9_cli/tests/e2e/equality/operand-kinds.js");
/// Named stores that add a field.
pub const ADD_FIELDS: &str = include_str!("../../../ep9_cli/tests/e2e/objects/add-fields.js");
/// `instanceof`.
pub const INSTANCE_OF: &str =
    include_str!("../../../ep9_cli/tests/e2e/objects/instance-of-sites.js");
/// Keyed stores at sites with many shapes, and TypedArrays.
pub const ELEMENT_SITES: &str = include_str!("../../../ep9_cli/tests/e2e/arrays/element-sites.js");
/// `new` and `super(...)`.
pub const CONSTRUCT_WAYS: &str =
    include_str!("../../../ep9_cli/tests/e2e/classes/construct-ways.js");

/// The table slot of entry `id` (K4).
fn slot(id: u32) -> Option<i64> {
    ((id as usize) < l::RT_INLINE_CAP).then(|| (l::CX_RT_INLINE + 8 * id as usize) as i64)
}

/// The unit env of the round trip: table slots and IC words only, no pads (the form of the S4b text:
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
    /// IC word `c` is data word `c + 3`: the offset of the FEEDBACK cell form, so the unit text
    /// is the JIT text.
    fn ic_word(&self, c: u32) -> Option<u32> {
        Some(l::FEEDBACK_SLOTS / 8 + c)
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_slot(&self) -> i64 {
        0
    }
}

/// The JIT env: code at `at`, table slots and the IC words of the data register only.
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
    fn ic_offset(&self, c: u32) -> Option<i64> {
        Some(i64::from(l::FEEDBACK_SLOTS) + 8 * i64::from(c))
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
