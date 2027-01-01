//! What T1 text knows of the VM (`ep9_baseline::VmLayout`), from `ep9_vm::layout`, and the 3 limits of its size.
//!
//! 2 programs make T1 text: this crate for the JIT, and `ep9c` for a unit file. `ep9c` has no JIT, so it does
//! not link this crate: it takes this file and `steps.rs` as modules of its own (`#[path]`). So there is 1 list of
//! facts and 1 place that hands the offset of a native word to machine code (H25). This file names nothing of
//! the JIT.

use ep9_baseline::ops::{PolyFacts, SmiField};
use ep9_baseline::{
    CallSiteFacts, GeneratorFacts, HeapFacts, IcFacts, LengthFacts, ModuleFacts, NumberFacts,
    ProtoFacts, RtEntries, SiteTexts, StoreFacts, ValueBits, VmLayout,
};
use ep9_vm::Value;
use ep9_vm::layout;

/// The last IC word in reach of the data register on both targets: an aarch64 64-bit `ldr`
/// reaches 8 x 4095 bytes.
pub(crate) const IC_CELL_MAX: u32 = (8 * 4095 - layout::FEEDBACK_SLOTS) / 8;
/// The inline sites per function that count for the cap (the named and global loads, the keyed
/// accesses and the double paths, 1 count for all of them), a tuning number: it bounds the text
/// that 1 function takes of the code chunk. It goes up only with `CHUNK_LEN`: 1,024 sites need
/// more than 512 KiB on x86-64 (the test `head_3b_the_site_cap_fits_the_code_space`).
pub(crate) const IC_SITES_MAX: u32 = 256;
/// The sites of 1 kind of a function with a cold block of their own (`SharedFacts::own_sites`): a
/// tuning number. Kept at `16`: paired 49-machine JetStream benchmarks showed lowering to `4`
/// regresses multi-site FP/array hot loops (`navier-stokes` -8.1% x64 / -3.6% arm64, `Sunspider`
/// -3.2%/-1.9%, `ML` -2.5%/-2.0%), whereas hot/cold splitting already moves these blocks out of
/// hot L1I while shared `Near::*` routines eliminate ~20% of T1 text.
pub(crate) const OWN_SITES: u32 = 16;

/// The VM layout of this build (the facts the translator bakes in). The one native-code feed
/// of the native-word offset (H25 Rules; extref-lint `NATIVE_FEED`): the field init
/// `native_word_offset: layout::NATIVE_WORD_OFFSET` hands the value to the translator, which
/// decodes the frame's FunctionInfo slot with it. This function makes and decodes no word.
pub(crate) fn layout() -> VmLayout {
    let rt = |off: usize| (off / 8) as u32;
    VmLayout {
        cx_budget: layout::CX_BUDGET as u32,
        cx_native_limit: layout::CX_NATIVE_LIMIT as u32,
        cx_out_fp: layout::CX_OUT_FP as u32,
        cx_out_pc: layout::CX_OUT_PC as u32,
        cx_out_acc: layout::CX_OUT_ACC as u32,
        cx_unit_data: layout::CX_UNIT_DATA as u32,
        cx_table: layout::CX_TABLE as u32,
        cx_rt_inline: layout::CX_RT_INLINE as u32,
        cx_far_exit: 0,
        cx_tier_ops: layout::CX_TIER_OPS as u32,
        fp_function_info: layout::FP_FUNCTION_INFO as i32,
        fp_callee: layout::FP_CALLEE as i32,
        fp_new_target: layout::FP_NEW_TARGET as i32,
        fp_caller_fp: layout::FP_CALLER_FP as i32,
        fp_return_pc: layout::FP_RETURN_PC as i32,
        fp_receiver: layout::FP_RECEIVER as i32,
        header_words: layout::FRAME_HEADER_WORDS as u32,
        fi_vector: layout::FI_VECTOR as u32,
        fi_code: layout::FI_CODE as u32,
        fi_slot_form: layout::FI_SLOT_FORM as u32,
        slot_form_threaded: layout::SLOT_FORM_THREADED,
        fi_slot_entry: layout::FI_SLOT_ENTRY as u32,
        native_word_offset: layout::NATIVE_WORD_OFFSET,
        rt: RtEntries {
            poll: rt(layout::RT_POLL),
            call_any: rt(layout::RT_CALL_ANY),
            stack_overflow: rt(layout::RT_STACK_OVERFLOW),
            throw: rt(layout::RT_THROW),
            unwind: rt(layout::RT_UNWIND),
            step1: rt(layout::RT_STEP1),
            run_t0: rt(layout::RT_RUN_T0),
            record_call: rt(layout::RT_RECORD_CALL),
            poll_loop: rt(layout::RT_POLL_LOOP),
            family_number: rt(layout::RT_FAMILY_NUMBER),
            family_access: rt(layout::RT_FAMILY_ACCESS),
            construct: rt(layout::RT_CONSTRUCT),
            unwind_frame: rt(layout::RT_UNWIND_FRAME),
            call_push: rt(layout::RT_CALL_PUSH),
            access_push: rt(layout::RT_ACCESS_PUSH),
            construct_site: rt(layout::RT_CONSTRUCT_SITE),
            call_site: rt(layout::RT_CALL_SITE),
            placed_site: rt(layout::RT_PLACED_SITE),
            access_site: rt(layout::RT_ACCESS_SITE),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: layout::HOLE,
            int32_tag: Value::int32(0).to_bits(),
            // Bit 0 is free: a cell address is 8-byte aligned. With it the mask is 1 run of ones.
            not_cell_mask: Value::int32(1).to_bits() | Value::NULL.to_bits(),
        },
        ic: IcFacts {
            shape_id_off: layout::SHAPE_ID_BYTE,
            field: SmiField {
                kind_mask: layout::SMI_KIND_MASK as u32,
                shift: layout::SMI_SHIFT,
                in_object: layout::SMI_FIELD_IN_OBJECT as u32,
                out_of_line: layout::SMI_FIELD_OUT_OF_LINE as u32,
            },
            object_slots: layout::OBJECT_SLOTS,
            proto: Some(ProtoFacts {
                kind: layout::IC_HANDLER_KIND,
                cell: layout::IC_HANDLER_CELL,
                holder: layout::IC_HANDLER_REF,
                location: layout::IC_HANDLER_LOCATION,
                proto_load: layout::IC_HANDLER_PROTO_LOAD as u32,
                state: layout::VALIDITY_STATE,
                valid: layout::VALIDITY_VALID,
            }),
            cell_max: IC_CELL_MAX,
            sites_max: IC_SITES_MAX,
            poly: PolyFacts {
                cases: layout::POLY_CASES,
                size: layout::POLY_CASE_SIZE,
                handler: layout::POLY_HANDLER,
                count: layout::POLY_COUNT,
            },
        },
        heap: HeapFacts {
            fi_consts: layout::FI_CONSTS as u32,
            fp_context: layout::FP_CONTEXT as i32,
            kind_off: layout::KIND_BYTE,
            kind_context: layout::KIND_CONTEXT,
            context_previous: layout::CONTEXT_PREVIOUS,
            context_length: layout::CONTEXT_LENGTH,
            context_slots: layout::CONTEXT_SLOTS,
            kind_array: layout::KIND_ARRAY,
            array_length: layout::ARRAY_LENGTH,
            array_elements: layout::ARRAY_ELEMENTS,
            kind_elements: layout::KIND_ELEMENTS,
            elements_capacity: layout::ELEMENTS_CAPACITY,
            elements_data: layout::ELEMENTS_DATA,
            cx_global: layout::CX_GLOBAL_THIS as u32,
            cx_realm: layout::CX_REALM as u32,
            realm_lexical: layout::REALM_GLOBAL_LEXICAL,
            global_handler: layout::IC_HANDLER_GLOBAL as u32,
            kind_object: layout::KIND_OBJECT,
            kind_object_last: layout::KIND_OBJECT_LAST,
            kind_elements_double: layout::KIND_ELEMENTS_DOUBLE,
            double_hole: layout::ELEMENTS_DOUBLE_HOLE,
            window_floor: layout::PROFILE_WINDOW_FLOOR as u64,
            shape_counts: layout::SHAPE_COUNTS,
            shape_elements_kind_shift: layout::SHAPE_ELEMENTS_KIND_SHIFT,
            kind_symbol: layout::KIND_SYMBOL,
            kind_bigint: layout::KIND_BIGINT,
            kind_function: layout::KIND_FUNCTION,
            kind_bound_function: layout::KIND_BOUND_FUNCTION,
            kind_proxy_callable: layout::KIND_PROXY_CALLABLE,
        },
        number: NumberFacts {
            double_offset: Value::number(0.5).to_bits() - 0.5f64.to_bits(),
            nan: Value::number(f64::NAN).to_bits(),
            binary_hint: layout::BINARY_HINT_NUMBER,
            compare_hint: layout::COMPARE_HINT_NUMBER,
            nullish_hint: layout::COMPARE_HINT_NULLISH,
            receiver_hint: layout::COMPARE_HINT_RECEIVER,
            boolean_hint: layout::COMPARE_HINT_BOOLEAN,
            symbol_hint: layout::COMPARE_HINT_SYMBOL,
            other_hint: layout::COMPARE_HINT_OTHER,
            overflow_hint: layout::BINARY_HINT_INT32_OVERFLOW,
        },
        length: LengthFacts {
            array: layout::SMI_ARRAY_LENGTH as u32,
            string: layout::SMI_STRING_LENGTH as u32,
            string_length: layout::STRING_CELL_LENGTH,
            kind_last: layout::KIND_STRING_LAST,
            bigint_length: layout::BIGINT_CELL_LENGTH,
        },
        store: StoreFacts {
            int32: layout::SMI_FIELD_INT32_IN_OBJECT as u32,
            number: layout::SMI_FIELD_NUMBER_IN_OBJECT as u32,
            heap: layout::SMI_FIELD_HEAP_IN_OBJECT as u32,
            heap_word: layout::CX_HEAP as u32,
            gc_state: layout::GC_STATE_BYTE,
        },
        access: ep9_baseline::AccessFacts {
            slots: layout::ACCESS_SLOTS as u32,
            initializer: ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u32,
        },
        steps: crate::steps::facts(),
        construct: ep9_baseline::ConstructFacts {
            stub: layout::CONSTRUCT_FRAME_STUB as u32,
            kind_function: layout::KIND_FUNCTION,
        },
        call_site: CallSiteFacts {
            argc_shift: layout::CALL_SITE_ARGC_SHIFT,
            low_bits: layout::CALL_SITE_LOW_BITS,
        },
        generator: GeneratorFacts {
            kind: layout::KIND_GENERATOR,
            state_off: layout::GEN_STATE,
            executing: Value::int32(layout::GEN_STATE_EXECUTING).to_bits(),
            mode_off: layout::GEN_MODE,
            async_function: Value::int32(layout::GEN_MODE_ASYNC_FUNCTION).to_bits(),
            function_off: layout::GEN_FUNCTION,
            context_off: layout::GEN_CONTEXT,
            regs_off: layout::GEN_REGS,
            resume_mode_off: layout::GEN_RESUME_MODE,
            async_off: layout::GEN_ASYNC,
            regs_data: layout::ELEMENTS_DATA,
        },
        module: ModuleFacts {
            kind: layout::KIND_MODULE,
            environment: layout::MODULE_ENVIRONMENT,
            env_cells: layout::MODULE_ENV_CELLS,
        },
        shared: ep9_baseline::SharedFacts {
            own_sites: OWN_SITES,
            kind_poly: layout::KIND_POLY_IC,
            missing: layout::IC_HANDLER_MISSING as u32,
            dictionary_holder: layout::IC_HANDLER_PROTO_DICT_LOAD as u32,
            add: layout::IC_HANDLER_ADD as u32,
            slots_capacity: layout::SLOTS_CAPACITY,
            slots_data: layout::SLOTS_DATA,
            last_field: ep9_baseline::ops::LastField {
                counts: layout::SHAPE_COUNTS,
                count_mask: layout::SHAPE_COUNT_MASK,
                descriptors: layout::SHAPE_DESCRIPTORS,
                entry_shift: layout::DESCRIPTOR_SIZE_LOG2,
                last: layout::DESCRIPTORS_DETAILS - (1 << layout::DESCRIPTOR_SIZE_LOG2),
                rep_shift: layout::DETAILS_REP_SHIFT,
                set_shift: 16,
            },
            reps: ep9_baseline::RepSets {
                int32: layout::REPS_INT32,
                number: layout::REPS_NUMBER,
                heap: layout::REPS_HEAP,
            },
            shape_cage: layout::SHAPE_CAGE_ALIGN,
            shape_flags: layout::SHAPE_FLAGS,
            frozen_bit: layout::SHAPE_FLAG_FROZEN.trailing_zeros(),
            instance: ep9_baseline::InstanceFacts {
                cell: layout::INSTANCEOF_CELL,
                shape: layout::INSTANCEOF_SHAPE,
                field: layout::INSTANCEOF_FIELD,
                function_fields: layout::FUNCTION_FIELDS,
                capacity_shift: layout::SHAPE_CAPACITY_SHIFT,
                capacity_bits: layout::SHAPE_CAPACITY_BITS,
                shape_proto: layout::SHAPE_PROTO,
                kind_proxy: layout::KIND_PROXY,
            },
            string: ep9_baseline::StringFacts {
                flags_word: layout::FLAGS_BYTE & !3,
                atom_bit: 8 * (layout::FLAGS_BYTE & 3) + layout::FLAG_ATOM_BIT,
                atom_hint: layout::COMPARE_HINT_ATOM,
                string_hint: layout::COMPARE_HINT_STRING,
            },
            stub: ep9_baseline::StubFacts {
                loads: layout::CX_STUB_LOADS as u32,
                stores: layout::CX_STUB_STORES as u32,
                entries_log2: layout::STUB_ENTRIES_LOG2,
                entry_log2: layout::STUB_ENTRY_LOG2,
                loads_victim: layout::STUB_VICTIM_LOADS as u32,
                stores_victim: layout::STUB_VICTIM_STORES as u32,
                victim_log2: layout::STUB_VICTIM_LOG2,
                load: layout::STUB_OP_LOAD,
                store: layout::STUB_OP_STORE,
                define: layout::STUB_OP_DEFINE,
                symbol_load: layout::STUB_OP_SYMBOL_LOAD,
                name_load: ep9_vm::tier::STUB_OP_NAME_LOAD,
                symbol_store: layout::STUB_OP_SYMBOL_STORE,
                symbol_define: layout::STUB_OP_SYMBOL_DEFINE,
                mega: layout::IC_MEGA as u32,
                symbol_bit: layout::KEYED_SYMBOL_BIT,
                name_bit: ep9_vm::tier::KEYED_NAME_BIT,
                object_bit: layout::KEYED_OBJECT_BIT,
                private_flags: layout::DEFINE_PRIVATE_FLAGS,
            },
        },
    }
}

// The barrier test of the named store reads the threshold at the address in the `Cx.heap` word,
// with no offset (`ep9_baseline` `Ops::barrier`).
const _: () = assert!(layout::HEAP_BARRIER_THRESHOLD == 0);

// `HeapFacts` has 1 offset for both kinds of elements cell.
const _: () = assert!(
    layout::ELEMENTS_CAPACITY == layout::ELEMENTS_DOUBLE_CAPACITY
        && layout::ELEMENTS_DATA == layout::ELEMENTS_DOUBLE_DATA
);

/// The calls, the accesses and the constructs of a site for the shared routines (`ep9_vm::layout::site_text`).
pub(crate) fn site_texts() -> SiteTexts {
    SiteTexts {
        calls: core::array::from_fn(|i| {
            let count = (i < layout::SITE_TEXTS).then_some(i);
            [false, true].map(|receiver| layout::site_text(count, receiver))
        }),
        accesses: [false, true].map(layout::access_text),
        construct: layout::construct_text(),
    }
}
