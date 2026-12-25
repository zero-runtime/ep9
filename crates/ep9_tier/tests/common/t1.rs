//! The T1 hook of the translator run tests (`tests/t1_run.rs`; the T1 S4 design section 18 row
//! 4): at each offer under `TierStart::FirstEntry` it fills a `CompileRequest` from the
//! `FunctionRef` and `ep9_vm::layout`, translates it with `ep9_baseline`, finalizes the text
//! with `finalize_jit` at the address that the code space reserved, maps the unwind rows to the
//! host unwind form, and publishes it through `ep9_tier::publish` (the D6 order). A refusal
//! goes to `TierCx::refuse` with its cause. The hook is test code; the library hook is
//! `ep9_tier::exec_options` (`src/t1.rs`), which `ep9 --force-tier=baseline` installs.
//!
//! The plan of a thread says which function ids to compile, the control form (form N, or form
//! T of the CALL car: it runs only under `Dispatch::Sibling`, and Windows keeps form N), and the
//! test controls: the R1 leave offset and a VM layout change (the negative control: code made
//! with another int32 tag gives another result, so a result shows which tier ran).

use std::cell::RefCell;

use ep9_baseline::ops::{PolyFacts, SmiField, UnwindReg, UnwindRow};
use ep9_baseline::{
    Arch, CallFrameFacts, CallSiteFacts, CompileRequest, Control, DataReg, GeneratorFacts,
    HeapFacts, IcFacts, LengthFacts, ModuleFacts, NumberFacts, ProtoFacts, RtEntries, StoreFacts,
    TestControls, ValueBits, VmLayout, translate,
};
use ep9_masm::{JitEnv, finalize_jit};
use ep9_tier::{Held, UnwindSpec};
use ep9_vm::layout as l;
use ep9_vm::tier::{CodeForm, FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState};
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Value};

/// The host target.
#[cfg(target_arch = "aarch64")]
pub const HOST: Arch = Arch::A64;
/// The host target.
#[cfg(target_arch = "x86_64")]
pub const HOST: Arch = Arch::X64;

/// What the hook compiles on this thread.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// Compile only this function id (`None`: every function).
    pub only: Option<u32>,
    /// Never compile this function id (it stays T0).
    pub skip: Option<u32>,
    /// Rule R1: leave for T0 at this bytecode offset of the compiled functions.
    pub leave_at: Option<u32>,
    /// `leave_at` is for this function id only; the other functions get their whole code
    /// (`None`: for each compiled function).
    pub leave_in: Option<u32>,
    /// The negative control: an int32 tag with these low bits set (0: the real layout).
    pub tag_bits: u32,
    /// The second negative control: `true` and `false` of the T1 code change places, so a
    /// compare that T1 code answers itself gives the other boolean (a miss gives T0's).
    pub flip_bool: bool,
    /// The negative control of the inline named load: bytes added to the field offset (8: the
    /// next field), so a load that the inline path answers gives the field after the right one.
    pub ic_bias: u32,
    /// The negative control of the head 2 loads and stores: bytes added to the offset of the
    /// slot, the element or the constant.
    pub slot_bias: u32,
    /// The negative control of the barrier of the inline named store: the test is left out.
    pub drop_barrier: bool,
    /// The code counts each instruction (`Cx.tier_ops`). The library code does not, and only
    /// code that does not count has a compare that jumps for the `JumpIf` after it.
    pub count: bool,
    /// The control form of the code (default: form N). Windows makes form N for either.
    pub control: Control,
    /// Another number of the sites with an inline path (`IcFacts::sites_max`): the named accesses
    /// after them are the call of the shared routine.
    pub sites_max: Option<u32>,
    /// Another number of the sites with a cold block of their own (`SharedFacts::own_sites`).
    pub own_sites: Option<u32>,
    /// The request says that strict code is sloppy: the text then has the guard of a receiver that is
    /// no cell (`ep9_baseline` `templates/block.rs`), and a number can meet it.
    pub as_sloppy: bool,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan {
            only: None,
            skip: None,
            leave_at: None,
            leave_in: None,
            tag_bits: 0,
            flip_bool: false,
            ic_bias: 0,
            slot_bias: 0,
            drop_barrier: false,
            count: true,
            control: Control::Nested,
            sites_max: None,
            own_sites: None,
            as_sloppy: false,
        }
    }
}

/// The control form that the hook makes for `asked`: form N on Windows (the VM refuses form T
/// there: one prolog per range in the Win64 unwind info), else `asked`.
pub fn control_here(asked: Control) -> Control {
    if cfg!(windows) {
        Control::Nested
    } else {
        asked
    }
}

/// One offer the hook took.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The function id in its unit.
    pub function_id: u32,
    /// The bytecode length of the function.
    pub len: u32,
    /// The code range, or the refusal, or the publish error.
    pub result: Result<core::ops::Range<usize>, String>,
}

thread_local! {
    static PLAN: RefCell<Option<Plan>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// Sets the plan of this thread (`None`: the hook does nothing).
pub fn plan(p: Option<Plan>) {
    PLAN.with(|x| *x.borrow_mut() = p);
    SEEN.with(|s| s.borrow_mut().clear());
}

/// What the hook did on this thread since the last [`plan`].
pub fn seen() -> Vec<Seen> {
    SEEN.with(|s| s.borrow().clone())
}

/// The hook table.
pub static HOOKS: TierHooks = TierHooks {
    on_hot,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// The limits of the library producer (`src/t1.rs`).
const IC_CELL_MAX: u32 = (8 * 4095 - l::FEEDBACK_SLOTS) / 8;
const IC_SITES_MAX: u32 = 256;
/// The sites of 1 kind of a function with a cold block of their own (`SharedFacts::own_sites`): a
/// tuning number.
const OWN_SITES: u32 = 16;

/// The VM layout of this build (the facts the translator bakes in).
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
            slots: l::ACCESS_SLOTS as u32,
            initializer: ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u32,
        },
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

/// The JIT env of T1 code: the table slot of entry i is `CX_RT_INLINE + 8i` (K4).
struct Env {
    at: u64,
}

impl JitEnv for Env {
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
        ((id as usize) < l::RT_INLINE_CAP).then(|| (l::CX_RT_INLINE + 8 * id as usize) as i64)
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

/// The unwind info of the T1 record rows, in the host form.
pub fn unwind_spec(rows: &[UnwindRow]) -> UnwindSpec {
    #[cfg(unix)]
    {
        use ep9_platform::unwind::cfi::CfiProgram;
        let dwarf = |r: UnwindReg| -> u16 {
            match r {
                UnwindReg::X26 => 26,
                UnwindReg::X27 => 27,
                UnwindReg::X28 => 28,
                UnwindReg::X29 => 29,
                UnwindReg::X30 => 30,
                UnwindReg::Sp => 31,
                UnwindReg::Rbp => 6,
                UnwindReg::R13 => 13,
                UnwindReg::R14 => 14,
                UnwindReg::R15 => 15,
                UnwindReg::Rsp => 7,
            }
        };
        let unit: u32 = if HOST == Arch::A64 { 4 } else { 1 };
        let mut p = CfiProgram::new();
        let mut pc = 0u32;
        for row in rows {
            let at = match *row {
                UnwindRow::Cfa { at, .. }
                | UnwindRow::Saved { at, .. }
                | UnwindRow::Restored { at, .. }
                | UnwindRow::Remember { at }
                | UnwindRow::RestoreState { at } => at,
                UnwindRow::Push { .. } | UnwindRow::Alloc { .. } => continue,
            };
            if at > pc {
                p.advance_loc((at - pc) / unit);
                pc = at;
            }
            match *row {
                UnwindRow::Cfa { reg, off, .. } => {
                    p.def_cfa(dwarf(reg), u64::from(off));
                }
                UnwindRow::Saved { reg, off, .. } => {
                    p.offset(dwarf(reg), u64::from(off / 8));
                }
                UnwindRow::Restored { reg, .. } => {
                    p.restore(dwarf(reg));
                }
                UnwindRow::Remember { .. } => {
                    p.remember_state();
                }
                UnwindRow::RestoreState { .. } => {
                    p.restore_state();
                }
                UnwindRow::Push { .. } | UnwindRow::Alloc { .. } => {}
            }
        }
        // SAFETY: the rows follow the enter seam's record and the return seam's epilogue at
        // each instruction boundary (`ep9_baseline::ops`, `enter_record`, `leave_record`); the
        // body and the cold blocks run with the whole record (after the restore of the state).
        unsafe { UnwindSpec::cfi(p) }
    }
    #[cfg(windows)]
    {
        use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
        let mut b = UnwindInfoBuilder::new();
        for row in rows {
            match *row {
                UnwindRow::Push { at, reg: r } => {
                    let n = match r {
                        UnwindReg::Rbp => reg::RBP,
                        UnwindReg::R13 => reg::R13,
                        UnwindReg::R14 => reg::R14,
                        UnwindReg::R15 => reg::R15,
                        other => panic!("no Win64 push of {other:?}"),
                    };
                    b.push_nonvol(u8::try_from(at).expect("a short prolog"), n);
                }
                UnwindRow::Alloc { at, size } => {
                    b.alloc(u8::try_from(at).expect("a short prolog"), size);
                }
                _ => {}
            }
        }
        // SAFETY: the codes follow the prolog of the enter seam (push rbp, mov rbp rsp, 3
        // pushes, sub rsp 8); the epilogue has the form the Win64 unwinder reads from the bytes.
        unsafe { UnwindSpec::win64(b.encode()) }
    }
}

fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _: HotReason) {
    let Some(plan) = PLAN.with(|p| *p.borrow()) else {
        return;
    };
    // One compile per function: an installed or refused function stays as it is, and a
    // function with no vector waits for the offer of its vector.
    if plan.only.is_some_and(|id| id != f.function_id())
        || plan.skip == Some(f.function_id())
        || f.tier().state() != TierState::Idle
        || !f.has_vector()
    {
        return;
    }
    let mut lay = layout();
    lay.values.int32_tag |= u64::from(plan.tag_bits);
    if plan.flip_bool {
        std::mem::swap(&mut lay.values.true_, &mut lay.values.false_);
    }
    lay.ic.sites_max = plan.sites_max.unwrap_or(lay.ic.sites_max);
    lay.shared.own_sites = plan.own_sites.unwrap_or(lay.shared.own_sites);
    let control = control_here(plan.control);
    let req = CompileRequest {
        bytecode: f.bytecode(),
        handlers: f.handlers(),
        constants: f.constants(),
        register_count: f.register_count(),
        parameter_count: f.parameter_count(),
        flags: if plan.as_sloppy {
            f.flags() & !ep9_baseline::request::flags::STRICT
        } else {
            f.flags()
        },
        has_vector: f.has_vector(),
        debug: false,
        arch: HOST,
        control,
        data: DataReg::Vector,
        count: plan.count,
        layout: lay,
        tests: TestControls {
            leave_at: plan
                .leave_at
                .filter(|_| plan.leave_in.is_none_or(|id| id == f.function_id())),
            ic_bias: plan.ic_bias,
            slot_bias: plan.slot_bias,
            drop_barrier: plan.drop_barrier,
        },
    };
    let result = match translate(&req) {
        Err(e) => {
            cx.refuse(f, e.cause());
            Err(format!("refused {e:?}"))
        }
        Ok(t) => {
            let mut held = Held::take(cx).expect("the tier state");
            let unwound = {
                let r = held
                    .space()
                    .reserve(t.desc.text.len(), unwind_spec(&t.unwind))
                    .expect("reserve");
                let code = finalize_jit(
                    &t.desc,
                    &Env {
                        at: r.addr() as u64,
                    },
                )
                .expect("finalize_jit");
                r.write(&code.text)
                    .expect("write and close")
                    .register_unwind()
                    .expect("register the unwind info")
            };
            let form = match control {
                Control::Nested => CodeForm::Nested,
                Control::Threaded => CodeForm::Threaded,
            };
            // SAFETY: the translator's code has the ABI of its control form (form N: the
            // NativeEntry ABI; form T: the T0 handler ABI, it leaves by jumps through
            // `Cx.table`), runs the bytecode of `f` (every instruction through its template, a
            // table entry or the leave to T0) and follows the RuntimeTable rules (each table
            // call passes its own cx, frame and offset; no Value in a caller-saved register
            // across a call, H38 R2). Its space is in the isolate's tier state, which goes back
            // into the slot below.
            let r = unsafe { ep9_tier::publish_form(unwound, cx, f, "ep9 t1", form, |_, _| {}) };
            held.count(&r);
            let out = r.map(|p| p.range()).map_err(|e| format!("{e:?}"));
            held.put_back(cx);
            out
        }
    };
    SEEN.with(|s| {
        s.borrow_mut().push(Seen {
            function_id: f.function_id(),
            len: f.bytecode().len() as u32,
            result,
        })
    });
}

/// An isolate with the jit preset and [`HOOKS`] under `TierStart::FirstEntry` (each function
/// has a vector at its first call, and the hook sees that call).
pub fn isolate() -> Isolate {
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate")
}

/// [`isolate`] with the dispatch expansion `dispatch` (form T code runs only under
/// `Dispatch::Sibling`: the match loop runs the bytecode of a form T callee, D4).
#[allow(dead_code)] // t1_run.rs uses the default dispatch
pub fn isolate_with(dispatch: Dispatch) -> Isolate {
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    let config = IsolateConfig {
        dispatch,
        ..IsolateConfig::default()
    };
    Isolate::new_with(config, exec).expect("an isolate")
}

/// [`isolate`] with the dispatch expansion, the type feedback mode, and GC stress (a collection
/// before each allocation, then the heap check).
#[allow(dead_code)] // t1_ic.rs
pub fn isolate_of(dispatch: Dispatch, feedback: Feedback, gc_stress: bool) -> Isolate {
    let exec = ExecOptions::jit()
        .feedback(feedback)
        .tier_hooks(&HOOKS, TierStart::FirstEntry);
    let mut config = IsolateConfig {
        dispatch,
        ..IsolateConfig::default()
    };
    if gc_stress {
        config.heap.gc_stress = 1;
        config.heap.verify_after_gc = true;
    }
    Isolate::new_with(config, exec).expect("an isolate")
}

/// An isolate with no hook: T0 only.
pub fn t0_isolate() -> Isolate {
    Isolate::new_with(IsolateConfig::default(), ExecOptions::jit()).expect("an isolate")
}

/// Whether the handlers of `Dispatch::Sibling` are tail calls in this build. In a build with no
/// optimization they are plain calls: each instruction that T0 runs takes native stack until its run
/// ends, so a loop that T0 runs with no end stops the process (`interp/dsl.rs`,
/// `debug_native_stack_check`). Measured: the native stack that 4 rounds of a T0 loop take.
#[allow(dead_code)] // not every test file of the harness uses it
pub fn sibling_is_a_tail_call() -> bool {
    use ep9_vm::{Args, Cx, JsResult, Local};
    use std::cell::Cell;
    std::thread_local! {
        /// The address of a local of the last `here`, and its distance to the one before.
        static AT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }
    #[inline(never)]
    fn here<'s>(_: &mut Cx<'s>, x: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
        let local = 0u64;
        let at = std::hint::black_box(&raw const local).addr();
        AT.with(|c| c.set((at, c.get().0.abs_diff(at))));
        Ok(x)
    }
    let config = IsolateConfig {
        dispatch: Dispatch::Sibling,
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, ExecOptions::jit()).expect("an isolate");
    iso.register_host_function("here", 0, here);
    let loops = "here(); let n = 0; for (let i = 0; i < 4; i++) n += i; here(); n;";
    assert_eq!(run(&mut iso, loops), Ok(Some(6)));
    AT.with(|c| c.get().1 < 1 << 10)
}

/// Runs `src` as a script: its completion value as an int32, or the message of the uncaught
/// exception.
pub fn run(iso: &mut Isolate, src: &str) -> Result<Option<i32>, String> {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
        .map_err(|e| e.message)
}

/// The scripts of the run tests (`t1_run.rs`, `t1_form.rs`): each completion is an int32.
#[allow(dead_code)] // not every test file of the harness uses them
pub const SCRIPTS: &[&str] = &[
    // Constants, moves, Add, Inc, TestLessThan, JumpLoop, Return.
    "function sum(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + i; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = r + sum(100); r;",
    // The jumps on true, false, null, undefined and ToBoolean, with their step misses.
    "function f(x) { if (x) { return 1; } if (x === null) { return 2; } const y = x ?? 5; return y === 5 ? 3 : 4; }
     let r = 0; for (const v of [0, 1, null, undefined, '', 'a', 2.5, NaN]) r = r * 4 + f(v); r;",
    // Class F: property loads and stores, globals, keyed loads.
    "var gl = 1; function g(o) { gl = gl + 1; o.e = gl; return o.a + o['b'] + o.c.d + o.e; }
     let r = 0; for (let k = 0; k < 4; k++) r = r + g({a: 1, b: 2, c: {d: 3}}); r;",
    // The call seam (Call*, Construct) and the callees' own code.
    "function P(x) { this.x = x; } function add1(a) { return a + 1; }
     function c(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + add1(i) + new P(i).x; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = r + c(10); r;",
    // Closures: context slots, the current function.
    "function cl() { let n = 0; return () => ++n; }
     let r = 0; for (let k = 0; k < 3; k++) { const f = cl(); f(); f(); r = r + f(); } r;",
    // Throws: a handler in the frame, a handler in the T0 caller, finally.
    "function t(x) { try { if (x) throw x; return 1; } catch (e) { return e + 10; } finally { x = 0; } }
     function u(x) { if (x > 1) throw x; return x; }
     let r = 0; for (let k = 0; k < 4; k++) { r = r + t(k); try { r = r + u(k); } catch (e) { r = r + e * 100; } } r;",
    // Class S: switch, spread, for-in, typeof.
    "function s(x) { switch (x) { case 0: return 1; case 1: return 2; default: return 3; } }
     function sp(...a) { let n = 0; for (const v of a) n = n + v; return n; }
     function fi(o) { let n = 0; for (const p in o) n = n + p.length; return n + (typeof o === 'object' ? 1 : 0); }
     let r = 0; for (let k = 0; k < 3; k++) r = r + s(k) + sp(1, k, 2) + sp(...[k, 3]) + fi({ab: 1, c: 2}); r;",
    // The int32 misses: an Add that overflows, doubles, a compare of doubles.
    "function ov(a) { return a + 2147483647; } function dbl(a) { return (a + 0.5) * 2; }
     function lt(a, b) { return a < b ? 1 : 0; }
     let r = 0; for (let k = 0; k < 3; k++) { r = r + (ov(k) - 2147483647) + dbl(k) + lt(k + 0.5, 1.5); } r | 0;",
    // A long loop: the budget runs out at the JumpLoop (the poll seam).
    "function long(n) { let s = 0; let i = 0; while (i < n) { s = (s + i) | 0; i++; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = (r + long(200000)) | 0; r;",
    // Recursion: T1 code calls itself.
    "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
     let r = 0; for (let k = 0; k < 3; k++) r = r + fib(15); r;",
];
