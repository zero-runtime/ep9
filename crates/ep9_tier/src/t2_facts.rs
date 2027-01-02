//! What T2 code knows of the VM (`ep9_opt::OptLayout`), from `ep9_vm::layout`, and its unwind rows as those of
//! T1.
//!
//! 2 programs make T2 text: this crate for the JIT, and `ep9c` for a unit file, which takes this file as a module
//! of its own (`#[path]`), as `facts.rs` for T1. So there is 1 list of facts and 1 place that hands the offset of
//! a native word to T2 code (H25). This file names nothing of the JIT.

use ep9_baseline::ops::{UnwindReg, UnwindRow};
use ep9_opt::OptLayout;
use ep9_opt::request::{
    ArrayFacts, ContextFacts, CxFacts, FeedbackFacts, FrameFacts, FunctionFacts, GetterFacts,
    ObjectFacts, RtFacts, RuntimeFacts, TlabFacts, ValueBits, ViewFacts,
};
use ep9_vm::Value;
use ep9_vm::layout;

/// The unwind rows of T2 as those of T1. On Windows the codes behind the frame register say nothing that the
/// unwinder needs, and their place can be too far from the start for a code: they go.
pub(crate) fn rows(rows: &[ep9_opt::product::UnwindRow]) -> Vec<UnwindRow> {
    use ep9_opt::product::{UnwindReg as R, UnwindRow as Row};
    let reg = |r: R| match r {
        R::X26 => UnwindReg::X26,
        R::X27 => UnwindReg::X27,
        R::X28 => UnwindReg::X28,
        R::X29 => UnwindReg::X29,
        R::X30 => UnwindReg::X30,
        R::Sp => UnwindReg::Sp,
        R::Rbp => UnwindReg::Rbp,
        R::R13 => UnwindReg::R13,
        R::R14 => UnwindReg::R14,
        R::R15 => UnwindReg::R15,
        R::Rsp => UnwindReg::Rsp,
    };
    let mut framed = false;
    let mut out = Vec::with_capacity(rows.len());
    for &row in rows {
        out.push(match row {
            Row::Cfa { at, reg: r, off } => {
                let reg = reg(r);
                UnwindRow::Cfa { at, reg, off }
            }
            Row::Saved { at, reg: r, off } => {
                let reg = reg(r);
                UnwindRow::Saved { at, reg, off }
            }
            Row::Restored { at, reg: r } => UnwindRow::Restored { at, reg: reg(r) },
            Row::Remember { at } => UnwindRow::Remember { at },
            Row::RestoreState { at } => UnwindRow::RestoreState { at },
            Row::Push { .. } | Row::Alloc { .. } if framed => continue,
            Row::Push { at, reg: r } => UnwindRow::Push { at, reg: reg(r) },
            Row::Alloc { at, size } => UnwindRow::Alloc { at, size },
            Row::Frame { at, reg: r, off } => {
                framed = true;
                let reg = reg(r);
                UnwindRow::Frame { at, reg, off }
            }
        });
    }
    out
}

/// The VM facts of T2 code. It has the second feed of the offset of a native word into native code
/// (`FrameFacts::native_word_offset`; H25 Rules, extref-lint `NATIVE_FEED`): the entry decodes the FunctionInfo
/// word of the frame with it, and the return the 2 words of the caller. This function makes and decodes no word.
pub(crate) fn layout() -> OptLayout {
    let rt = |off: usize| (off / 8) as u32;
    OptLayout {
        cx: CxFacts {
            budget: layout::CX_BUDGET as u32,
            native_limit: layout::CX_NATIVE_LIMIT as u32,
            stack_limit: layout::CX_STACK_LIMIT as u32,
            out_fp: layout::CX_OUT_FP as u32,
            out_pc: layout::CX_OUT_PC as u32,
            out_acc: layout::CX_OUT_ACC as u32,
            table: layout::CX_TABLE as u32,
            rt_inline: layout::CX_RT_INLINE as u32,
            heap: layout::CX_HEAP as u32,
            global_this: layout::CX_GLOBAL_THIS as u32,
            realm: layout::CX_REALM as u32,
            roots: layout::CX_ROOTS as u32,
        },
        frame: FrameFacts {
            caller_fp: layout::FP_CALLER_FP as i32,
            return_pc: layout::FP_RETURN_PC as i32,
            callee: layout::FP_CALLEE as i32,
            argc: layout::FP_ARGC as i32,
            function_info: layout::FP_FUNCTION_INFO as i32,
            new_target: layout::FP_NEW_TARGET as i32,
            context: layout::FP_CONTEXT as i32,
            bytecode_offset: layout::FP_BYTECODE_OFFSET as i32,
            receiver: layout::FP_RECEIVER as i32,
            header_words: layout::FRAME_HEADER_WORDS as u32,
            native_word_offset: layout::NATIVE_WORD_OFFSET,
        },
        function: FunctionFacts {
            vector: layout::FI_VECTOR as u32,
            code: layout::FI_CODE as u32,
            consts: layout::FI_CONSTS as u32,
            flag_generator: layout::FI_FLAG_GENERATOR,
            flag_async: layout::FI_FLAG_ASYNC,
            flag_async_generator: layout::FI_FLAG_ASYNC_GENERATOR,
            flag_class_constructor: layout::FI_FLAG_CLASS_CONSTRUCTOR,
            flag_strict: layout::FI_FLAG_STRICT,
            size: layout::FI_SIZE as u32,
            slot_entry: layout::FI_SLOT_ENTRY as u32,
            push: layout::FI_PUSH_BITS as u32,
            push_t0: layout::PUSH_T0,
            direct_entry: layout::DIRECT_ENTRY,
        },
        rt: RtFacts {
            call_any: rt(layout::RT_CALL_ANY),
            stack_overflow: rt(layout::RT_STACK_OVERFLOW),
            unwind: rt(layout::RT_UNWIND),
            unwind_frame: rt(layout::RT_UNWIND_FRAME),
            step1: rt(layout::RT_STEP1),
            family_number: rt(layout::RT_FAMILY_NUMBER),
            family_access: rt(layout::RT_FAMILY_ACCESS),
            run_t0: rt(layout::RT_RUN_T0),
            poll_loop: rt(layout::RT_POLL_LOOP),
            deopt_code: rt(layout::RT_DEOPT_CODE),
            call_site: rt(layout::RT_CALL_SITE),
            construct_site: rt(layout::RT_CONSTRUCT_SITE),
            new_object: rt(layout::RT_NEW_OBJECT),
            math: rt(layout::RT_MATH),
            code_unit: rt(layout::RT_CODE_UNIT),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: layout::HOLE,
            int32_tag: Value::int32(0).to_bits(),
            // As in `t1::layout`: 1 run of ones.
            not_cell_mask: Value::int32(1).to_bits() | Value::NULL.to_bits(),
            double_offset: Value::number(0.5).to_bits() - 0.5f64.to_bits(),
            nan: Value::number(f64::NAN).to_bits(),
        },
        object: ObjectFacts {
            shape_id: layout::SHAPE_ID_BYTE,
            kind: layout::KIND_BYTE,
            gc_state: layout::GC_STATE_BYTE,
            slots: layout::OBJECT_SLOTS,
            cage_align: layout::SHAPE_CAGE_ALIGN,
            shape_counts: layout::SHAPE_COUNTS,
            shape_kind_shift: layout::SHAPE_ELEMENTS_KIND_SHIFT,
            shape_flags: layout::SHAPE_FLAGS,
            frozen: layout::SHAPE_FLAG_FROZEN,
            fields: layout::OBJECT_FIELDS,
            slots_data: layout::SLOTS_DATA,
            slots_kind: layout::KIND_SLOTS,
            slots_capacity: layout::SLOTS_CAPACITY,
            string_last: layout::KIND_STRING_LAST,
            first_object: layout::KIND_OBJECT,
            function_context: layout::FUNCTION_CONTEXT as u32,
            function_info: layout::FUNCTION_INFO as u32,
            function_kind: layout::KIND_FUNCTION,
            iterator_kind: layout::KIND_ITERATOR,
            iterator_object: layout::ITERATOR_OBJECT as u32,
            iterator_next: layout::ITERATOR_NEXT as u32,
            iterator_gives: layout::ITERATOR_GIVES as u32,
            string_length: layout::STRING_CELL_LENGTH,
            string_wide: layout::KIND_SEQ_UTF16,
            string_slice: layout::KIND_SLICED,
            string_linked: layout::KIND_THIN,
            string_first: layout::STRING_FIRST,
            string_data: layout::STRING_DATA,
            bigint: layout::KIND_BIGINT,
            bigint_length: layout::BIGINT_CELL_LENGTH,
            validity_state: layout::VALIDITY_STATE,
            validity_valid: layout::VALIDITY_VALID,
            realm_lexical: layout::REALM_GLOBAL_LEXICAL,
        },
        tlab: TlabFacts {
            cursor: layout::HEAP_TLAB_CURSOR as u32,
            limit: layout::HEAP_TLAB_LIMIT as u32,
            page: layout::HEAP_PAGE_LOG2,
            bits: layout::HEAP_VO_BITS as u32,
            header: layout::NEW_OBJECT_HEADER,
        },
        array: ArrayFacts {
            kind: layout::KIND_ARRAY,
            length: layout::ARRAY_LENGTH,
            elements: layout::ARRAY_ELEMENTS,
            kind_values: layout::KIND_ELEMENTS,
            kind_doubles: layout::KIND_ELEMENTS_DOUBLE,
            capacity: layout::ELEMENTS_CAPACITY,
            data: layout::ELEMENTS_DATA,
            double_hole: layout::ELEMENTS_DOUBLE_HOLE,
            extensible_bit: layout::SHAPE_EXTENSIBLE_BIT,
            prototype: layout::HEADER_PROTOTYPE,
            fuses: layout::ROOTS_FUSES,
            no_elements: layout::FUSE_NO_ELEMENTS,
            intact: layout::FUSE_INTACT,
        },
        view: ViewFacts {
            first: layout::KIND_FIRST_VIEW,
            last: layout::KIND_LAST_VIEW,
            buffer: layout::VIEW_BUFFER,
            data: layout::VIEW_DATA,
            length: layout::VIEW_LENGTH,
            fixed: layout::ELEMENTS_KIND_TYPED_FIXED,
            buffer_class: layout::SLOT_OBJECT_CLASS,
            shared: layout::CLASS_SHARED_BUFFER,
        },
        getter: GetterFacts {
            handler: layout::KIND_IC_HANDLER,
            sort: layout::IC_HANDLER_KIND,
            getter: layout::IC_HANDLER_GETTER,
            valid: layout::IC_HANDLER_CELL,
            holder: layout::IC_HANDLER_REF,
            location: layout::IC_HANDLER_LOCATION,
            get: layout::ACCESSOR_PAIR_GETTER,
            function: layout::KIND_FUNCTION,
            info: layout::FUNCTION_INFO as u32,
            id: layout::FI_FUNCTION_ID as u32,
            builtin: layout::FUNCTION_ID_BUILTIN,
            view_length: layout::BUILTIN_TYPED_ARRAY_LENGTH,
        },
        context: ContextFacts {
            kind: layout::KIND_CONTEXT,
            previous: layout::CONTEXT_PREVIOUS,
            length: layout::CONTEXT_LENGTH,
            slots: layout::CONTEXT_SLOTS,
        },
        feedback: FeedbackFacts {
            slots: layout::FEEDBACK_SLOTS,
            slot_size: layout::FEEDBACK_SLOT_SIZE,
            key: layout::FEEDBACK_KEY,
            value: layout::FEEDBACK_VALUE,
            kind_mask: layout::SMI_KIND_MASK,
            shift: layout::SMI_SHIFT,
            in_object: layout::SMI_FIELD_IN_OBJECT,
            out_of_line: layout::SMI_FIELD_OUT_OF_LINE,
            array_length: layout::SMI_ARRAY_LENGTH,
            store_int32: layout::SMI_FIELD_INT32_IN_OBJECT,
            store_number: layout::SMI_FIELD_NUMBER_IN_OBJECT,
            store_heap: layout::SMI_FIELD_HEAP_IN_OBJECT,
        },
        runtime: RuntimeFacts {
            poll_bit: layout::POLL_OPTIMIZED,
            barrier_threshold: layout::HEAP_BARRIER_THRESHOLD as u32,
            dump_bytes: layout::DUMP_BYTES,
            site_argc_shift: layout::CALL_SITE_ARGC_SHIFT,
            site_low_bits: layout::CALL_SITE_LOW_BITS,
            construct_stub: layout::CONSTRUCT_FRAME_STUB as u32,
            inline_room: layout::INLINE_ROOM,
        },
        construct_text: layout::construct_text(),
    }
}
