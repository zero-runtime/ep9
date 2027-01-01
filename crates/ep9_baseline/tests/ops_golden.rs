//! The op set against its `llvm-mc` golden (H38 R8; the T1 S4 design section 8: 1 golden per
//! op and arch). Case `name` emits one op with fixed operands, binds the case label after it,
//! and is finalized by `finalize_jit` at address 0 (the table slot of entry i is 2192 + 8i; IC
//! word c is at 24 + 8c from the data register).
//! Its bytes must be the encodings of the `op name` group of `golden/ops-<arch>.s`, from
//! `golden/ops-<arch>.txt` (made by `scripts/t1-ops-golden.sh`, never by ep9 code).

use ep9_baseline::ops::{
    self, Arg, Base, Bit, Cc, F, FOp, LastField, Native, NumberBits, OpError, OpResult, Ops,
    PolyFacts, R, Raw, ShiftOp, SmiField, StubCase,
};
use ep9_masm::{Arch, JitEnv, Label, finalize_jit};

const A64_S: &str = include_str!("golden/ops-a64.s");
const A64_TXT: &str = include_str!("golden/ops-a64.txt");
const X64_S: &str = include_str!("golden/ops-x64.s");
const X64_TXT: &str = include_str!("golden/ops-x64.txt");

/// The int32 tag of the cases.
const TAG: u64 = 0xfffe_0000_0000_0000;
/// The mask of the bits that a cell Value has not (`NUMBER_TAG | OTHER_TAG`, and bit 0).
const NOT_CELL: u64 = 0xfffe_0000_0000_0003;
/// The smi field handler form of the cases (IC_LAYOUT).
const FIELD: SmiField = SmiField {
    kind_mask: 15,
    shift: 4,
    in_object: 1,
    out_of_line: 2,
};
/// The number bits of the cases (the Value encoding).
const NUMBER: NumberBits = NumberBits {
    tag: TAG,
    offset: 1 << 49,
    nan: 0x7ffa << 48,
};
/// The stub cache entries of the cases.
const STUB: StubCase = StubCase {
    table: 3200,
    entries_log2: 11,
    entry_log2: 5,
    op: 4,
    victim: 3 << 15,
    victim_log2: 10,
};
/// The last field of a shape in the cases (OBJECT_LAYOUT).
const LAST_FIELD: LastField = LastField {
    counts: 48,
    count_mask: 0xfff,
    descriptors: 24,
    entry_shift: 4,
    last: 24,
    rep_shift: 4,
    set_shift: 16,
};
/// The table slot base of the cases (the inline table offset of VM_LAYOUT 2).
const SLOT_BASE: i64 = 2192;

type Case = (&'static str, fn(&mut dyn Ops, Label) -> OpResult);

fn cases() -> Vec<Case> {
    vec![
        ("ld_slot_pos", |o, _| o.ld_slot(R::T0, 3)),
        ("ld_slot_neg", |o, _| o.ld_slot(R::Acc, -10)),
        ("ld_slot_far", |o, _| o.ld_slot(R::T1, 5000)),
        ("ld_slot_far_neg", |o, _| o.ld_slot(R::T2, -40)),
        ("st_slot_pos", |o, _| o.st_slot(R::Acc, 2)),
        ("st_slot_neg", |o, _| o.st_slot(R::T0, -9)),
        ("ld_cx", |o, _| o.ld(R::Acc, Base::Cx, 2144)),
        ("ld_fp", |o, _| o.ld(R::T0, Base::Fp, -32)),
        ("ld_reg", |o, _| o.ld(R::T1, Base::R(R::T1), 8)),
        ("st_cx", |o, _| o.st(R::T0, Base::Cx, 160)),
        ("ld_data_reg", |o, _| o.ld_data(Base::R(R::T0), 168)),
        ("ld_data_data", |o, _| o.ld_data(Base::Data, 24)),
        ("mov", |o, _| o.mov(R::T0, R::Acc)),
        ("mov_fp", |o, _| o.mov_fp(R::T1)),
        ("mov_imm_small", |o, _| o.mov_imm(R::Acc, 10)),
        ("mov_imm_int32", |o, _| o.mov_imm(R::Acc, TAG | 5)),
        ("mov_imm_int32_neg", |o, _| {
            o.mov_imm(R::T0, TAG | 0xffff_ffff)
        }),
        ("untag_native", |o, _| o.untag_native(R::T0.into(), 1 << 49)),
        ("add_imm_small", |o, _| o.add_imm(R::T1, 7)),
        ("add_imm_big", |o, _| o.add_imm(R::T1, 70000)),
        ("is_int32", |o, l| o.is_int32(R::Acc, TAG, l)),
        ("add32_ovf", |o, l| {
            o.add32_ovf(R::Acc, R::T0, R::Acc, TAG, l)
        }),
        ("add32_imm_ovf", |o, l| {
            o.add32_imm_ovf(R::Acc, R::Acc, 1, TAG, l)
        }),
        ("add32_imm_ovf_neg", |o, l| {
            o.add32_imm_ovf(R::Acc, R::Acc, -3, TAG, l)
        }),
        ("cmp32", |o, _| o.cmp32(R::T0, R::Acc)),
        ("cmp", |o, _| o.cmp(R::T0, R::T1)),
        ("cmp_imm_small", |o, _| o.cmp_imm(R::Acc, 7)),
        ("cmp_imm_big", |o, _| o.cmp_imm(R::Acc, TAG)),
        ("set_bool", |o, _| o.set_bool(R::Acc, Cc::Lt, 7, 6)),
        ("jmp", |o, l| o.jmp(l)),
        ("jcc", |o, l| o.jcc(Cc::Ne, l)),
        ("pad", |o, _| o.pad()),
        ("call_rt_acc", |o, _| {
            o.call_rt(14, 40, Arg::R(R::Acc)).map(drop)
        }),
        ("call_rt_imm", |o, _| {
            o.call_rt(17, 70000, Arg::Imm(5)).map(drop)
        }),
        ("call_rt_none", |o, _| o.call_rt(7, 0, Arg::None).map(drop)),
        ("budget_dec", |o, l| o.budget_dec(64, l)),
        ("add_counter", |o, _| o.add_counter(2168)),
        // Displacements that fit no aarch64 `ldr` / `str` immediate form (the address goes
        // into a scratch register): the store must write the value, not the address.
        ("budget_dec_far", |o, l| o.budget_dec(40000, l)),
        ("add_counter_far", |o, _| o.add_counter(300)),
        ("native_stack_check", |o, l| o.native_stack_check(40, l)),
        ("enter_record", |o, _| o.enter_record().map(drop)),
        ("leave_record", |o, _| o.leave_record().map(drop)),
        // The construct seam (entry 20) and the throw seam (entry 21).
        ("call_rt_construct", |o, _| {
            o.call_rt(20, 40, Arg::R(R::Acc)).map(drop)
        }),
        ("call_rt_unwind_frame", |o, _| {
            o.call_rt(21, 0, Arg::None).map(drop)
        }),
        // Form T (the CALL car): the way back with the marker R, its address, the pad, the record with the
        // handler arguments, the leave by a jump, and the call seam (entry 22).
        ("resume_point", |o, _| {
            let pad = o.asm().new_label();
            o.resume_point(pad, Some(24))
        }),
        ("addr", |o, l| o.addr(R::T0, l)),
        ("pad_jc", |o, _| o.pad_jc()),
        ("enter_record_t", |o, _| o.enter_record_t().map(drop)),
        ("leave_t", |o, _| o.leave_t(R::T0, R::T1, 0, 0).map(drop)),
        ("call_rt_call_push", |o, _| {
            o.call_rt(22, 40, Arg::R(R::T0)).map(drop)
        }),
        // T1 S6: the named load through the data register.
        ("ld_at", |o, _| o.ld_at(R::Acc, R::T0, R::T2)),
        ("ld_ic", |o, _| o.ld_ic(R::T1, 3)),
        ("ld_ic_last", |o, _| o.ld_ic(R::T2, 4092)),
        ("is_cell", |o, l| o.is_cell(R::T0, NOT_CELL, l)),
        ("jz32", |o, l| o.jz32(R::T2, l)),
        // The out-of-line arm is 1 move here, so the 2 labels are 2 places.
        ("smi_field", |o, l| {
            let in_object = o.asm().new_label();
            o.smi_field(R::T2, R::T1, FIELD, in_object, l)?;
            o.mov(R::T0, R::Acc)?;
            o.bind(in_object)?;
            o.mov(R::Acc, R::T0)
        }),
        // T1 S6: the int32 operators.
        ("sub32_ovf", |o, l| {
            o.sub32_ovf(R::Acc, R::T0, R::Acc, TAG, l)
        }),
        ("bit32_and", |o, _| {
            o.bit32(Bit::And, R::Acc, R::T0, R::Acc, TAG)
        }),
        ("bit32_or", |o, _| {
            o.bit32(Bit::Or, R::Acc, R::T0, R::Acc, TAG)
        }),
        ("bit32_xor", |o, _| {
            o.bit32(Bit::Xor, R::Acc, R::T0, R::Acc, TAG)
        }),
        ("bit32_or_other", |o, _| {
            o.bit32(Bit::Or, R::T1, R::T0, R::Acc, TAG)
        }),
        ("bit32_imm_and", |o, _| {
            o.bit32_imm(Bit::And, R::Acc, R::Acc, 7, TAG)
        }),
        ("bit32_imm_and_neg", |o, _| {
            o.bit32_imm(Bit::And, R::Acc, R::Acc, -8, TAG)
        }),
        ("bit32_imm_or", |o, _| {
            o.bit32_imm(Bit::Or, R::Acc, R::Acc, 5, TAG)
        }),
        ("bit32_imm_or_neg", |o, _| {
            o.bit32_imm(Bit::Or, R::Acc, R::Acc, -2, TAG)
        }),
        ("bit32_imm_or_zero", |o, _| {
            o.bit32_imm(Bit::Or, R::Acc, R::Acc, 0, TAG)
        }),
        ("bit32_imm_or_zero_move", |o, _| {
            o.bit32_imm(Bit::Or, R::T0, R::Acc, 0, TAG)
        }),
        ("bit32_imm_xor", |o, _| {
            o.bit32_imm(Bit::Xor, R::Acc, R::Acc, 3, TAG)
        }),
        ("bit32_imm_not", |o, _| {
            o.bit32_imm(Bit::Xor, R::Acc, R::Acc, -1, TAG)
        }),
        ("shl32_imm", |o, _| o.shl32_imm(R::Acc, R::Acc, 2, TAG)),
        // A tag with low bits (the changed tag of the run tests): making it must not change the
        // int32 that the op boxes.
        ("shl32_imm_tag_low", |o, _| {
            o.shl32_imm(R::Acc, R::Acc, 2, TAG | 2)
        }),
        ("sar32_imm", |o, _| o.sar32_imm(R::Acc, R::Acc, 3, TAG)),
        ("sar32_imm_zero", |o, _| o.sar32_imm(R::Acc, R::Acc, 0, TAG)),
        ("shr32_imm", |o, l| o.shr32_imm(R::Acc, R::Acc, 31, TAG, l)),
        ("shr32_imm_zero", |o, l| {
            o.shr32_imm(R::Acc, R::Acc, 0, TAG, l)
        }),
        ("mov_keep", |o, _| o.mov_keep(R::Acc, 10)),
        // T1 S6 head 2.
        ("is_kind", |o, l| o.is_kind(R::T0, 1, 26, l)),
        ("ld_elem", |o, _| o.ld_elem(R::T1, R::T0, R::Acc, 16)),
        ("st_elem", |o, _| o.st_elem(R::Acc, R::T0, R::T1, 16)),
        ("jz_bit", |o, l| o.jz_bit(R::T1, 2, l)),
        ("num_to_f", |o, l| o.num_to_f(F::F0, R::T0, 1 << 49, l)),
        ("raw_to_f", |o, _| o.raw_to_f(F::F1, R::T1)),
        ("f_to_raw", |o, _| o.f_to_raw(R::T1, F::F0, 0x7ff8 << 48)),
        ("f_op_add", |o, _| o.f_op(FOp::Add, F::F0, F::F1)),
        ("f_op_sub", |o, _| o.f_op(FOp::Sub, F::F0, F::F1)),
        ("f_op_mul", |o, _| o.f_op(FOp::Mul, F::F0, F::F1)),
        ("f_op_div", |o, _| o.f_op(FOp::Div, F::F1, F::F0)),
        ("box_f", |o, l| o.box_f(R::Acc, F::F0, NUMBER, l)),
        ("f_jcc_lt", |o, l| o.f_jcc(Cc::Lt, F::F0, F::F1, l)),
        ("f_jcc_le", |o, l| o.f_jcc(Cc::Le, F::F0, F::F1, l)),
        ("f_jcc_gt", |o, l| o.f_jcc(Cc::Gt, F::F0, F::F1, l)),
        ("f_jcc_ge", |o, l| o.f_jcc(Cc::Ge, F::F0, F::F1, l)),
        ("f_jcc_eq", |o, l| o.f_jcc(Cc::Eq, F::F0, F::F1, l)),
        ("mul32", |o, l| o.mul32(R::Acc, R::T0, R::Acc, TAG, l)),
        // T1 S6 head 3b: the short forms, and the long form of an immediate that has none.
        ("is_cell_long", |o, l| o.is_cell(R::T0, TAG | 2, l)),
        ("add32_imm_ovf_big", |o, l| {
            o.add32_imm_ovf(R::Acc, R::Acc, 70000, TAG, l)
        }),
        ("bit32_imm_and_all", |o, _| {
            o.bit32_imm(Bit::And, R::Acc, R::Acc, -1, TAG)
        }),
        ("bit32_imm_and_long", |o, _| {
            o.bit32_imm(Bit::And, R::Acc, R::Acc, 5, TAG)
        }),
        ("sar32_imm_zero_move", |o, _| {
            o.sar32_imm(R::T0, R::Acc, 0, TAG)
        }),
        ("shr32_imm_zero_move", |o, l| {
            o.shr32_imm(R::T0, R::Acc, 0, TAG, l)
        }),
        ("is_int32_pair", |o, l| {
            o.is_int32_pair(R::T0, R::Acc, TAG, l)
        }),
        ("smi_off", |o, l| {
            o.smi_off(R::T2, R::T1, FIELD.in_object, FIELD, TAG, l)
        }),
        ("smi_off_out", |o, l| {
            o.smi_off(R::T2, R::T1, FIELD.out_of_line, FIELD, TAG, l)
        }),
        ("ld_off", |o, _| o.ld_off(R::Acc, R::T0, R::T2, FIELD, 0)),
        ("ld_off_at", |o, _| o.ld_off(R::T1, R::T0, R::T2, FIELD, 8)),
        ("cmp32_imm", |o, _| o.cmp32_imm(R::T2, 7)),
        ("cmp32_imm_big", |o, _| o.cmp32_imm(R::T2, 70000)),
        // The tag of the run tests that change it.
        ("is_int32_tag_low", |o, l| o.is_int32(R::Acc, TAG | 2, l)),
        ("smi_off_tag_low", |o, l| {
            o.smi_off(R::T2, R::T1, FIELD.in_object, FIELD, TAG | 2, l)
        }),
        ("is_int32_pair_tag_low", |o, l| {
            o.is_int32_pair(R::T0, R::Acc, TAG | 2, l)
        }),
        // The shared tail of a step result 0.
        ("jz", |o, l| o.jz(R::Acc, l)),
        ("jnz", |o, l| o.jnz(R::Acc, l)),
        ("set_off", |o, _| o.set_off(40)),
        ("set_off_big", |o, _| o.set_off(70000)),
        ("call_rt_off", |o, _| {
            o.call_rt_off(7, Arg::R(R::Acc)).map(drop)
        }),
        ("call_rt_off_none", |o, _| {
            o.call_rt_off(7, Arg::None).map(drop)
        }),
        // The named store.
        ("is_no_number", |o, l| o.is_no_number(R::Acc, 1 << 49, l)),
        ("kind_in", |o, l| o.kind_in(R::T1, R::T2, l)),
        ("barrier", |o, l| o.barrier(R::T0, 408, 4, l)),
        ("st_field", |o, _| {
            o.st_field(R::Acc, R::T0, R::T1, FIELD, 0)
        }),
        ("st_field_at", |o, _| {
            o.st_field(R::Acc, R::T0, R::T1, FIELD, 8)
        }),
        ("poly_case", |o, l| {
            let p = PolyFacts {
                cases: 8,
                size: 16,
                handler: 8,
                count: 4,
            };
            o.poly_case(R::T1, R::T2, p, l)
        }),
        ("is_string", |o, l| o.is_string(R::T0, 1, 7, l)),
        ("ld_len", |o, _| o.ld_len(R::Acc, R::T0, 8, TAG)),
        // T1 S6 head 3: the jumps between 2 texts of form T.
        ("set_fp", |o, _| o.set_fp(R::T1)),
        ("jmp_at", |o, _| o.jmp_at(R::T0, 48)),
        ("jmp_at_acc", |o, _| o.jmp_at(R::Acc, 4095)),
        ("kind_outside", |o, l| o.kind_outside(R::Acc, 5, 16, 63, l)),
        // The shared routines.
        ("near_call", |o, l| o.near_call(l)),
        ("near_pad", |o, _| o.near_pad()),
        ("near_ret_hit", |o, _| o.near_ret(true)),
        ("near_ret_miss", |o, _| o.near_ret(false)),
        ("st32", |o, _| o.st32(R::T3, R::T0)),
        ("shape_of", |o, _| o.shape_of(R::T2, R::T0, 64 << 30)),
        ("rep_in", |o, l| o.rep_in(R::T3, R::T2, LAST_FIELD, l)),
        ("has_room", |o, l| o.has_room(R::T1, R::T2, FIELD, 8, 16, l)),
        ("stub_case", |o, l| {
            o.stub_case(R::T3, R::T2, R::T1, STUB, l)
        }),
        ("stub_victim", |o, l| {
            o.stub_victim(R::T3, R::T2, R::T1, STUB, l)
        }),
        ("bits32", |o, _| o.bits32(R::T3, R::T2, 12, 8)),
        ("bits32_low", |o, _| o.bits32(R::T2, R::T2, 0, 4)),
        ("bits32_top", |o, _| o.bits32(R::T2, R::T1, 28, 4)),
        ("shift32_left", |o, l| {
            o.shift32(ShiftOp::Left, R::Acc, R::T0, R::Acc, TAG, l)
        }),
        ("shift32_right", |o, l| {
            o.shift32(ShiftOp::Right, R::Acc, R::T0, R::Acc, TAG, l)
        }),
        ("shift32_right_logical", |o, l| {
            o.shift32(ShiftOp::RightLogical, R::Acc, R::T0, R::Acc, TAG, l)
        }),
        ("f_to_int32", |o, l| o.f_to_int32(R::Acc, F::F0, TAG, l)),
        ("f_to_int32_f1", |o, l| o.f_to_int32(R::T0, F::F1, TAG, l)),
        ("int_to_f", |o, _| o.int_to_f(F::F0, R::T0, false)),
        ("int_to_f_unsigned", |o, _| o.int_to_f(F::F1, R::Acc, true)),
        ("budget_loop", |o, l| {
            let head = o.asm().new_label();
            o.bind(head)?;
            o.budget_loop(64, head, l)
        }),
        ("budget_loop_not_bound", |o, l| o.budget_loop(64, l, l)),
        ("pair_to_f", |o, l| o.pair_to_f(R::T0, R::Acc, 1 << 49, l)),
        ("box_wide", |o, _| o.box_wide(R::Acc, F::F0, 1 << 49)),
        ("box_num", |o, l| o.box_num(R::Acc, F::F0, NUMBER, l)),
        // `Mod`, `ModSmi`, `Div`, `DivSmi` on 2 int32.
        ("rem32", |o, _| o.rem32(R::Acc, R::T0, R::Acc, TAG)),
        ("rem32_acc", |o, _| o.rem32(R::Acc, R::Acc, R::T1, TAG)),
        ("div32", |o, l| o.div32(R::Acc, R::T0, R::Acc, TAG, l)),
        // The truth tests, and the shared leave.
        ("tst32_imm", |o, _| o.tst32_imm(R::T0, 16)),
        ("tst32_imm_long", |o, _| o.tst32_imm(R::T0, 5)),
        ("kind_below", |o, l| o.kind_below(R::Acc, 5, 16, l)),
        ("add_off", |o, _| o.add_off(R::T0)),
        // The call of a site, and the return to it: it goes on at R + SITE_MARK, there is no pad.
        ("lea_slot", |o, _| o.lea_slot(R::T1, 14)),
        ("lea_slot_far", |o, _| o.lea_slot(R::T1, 600)),
        ("ld_pair", |o, _| o.ld_pair(R::T1, R::T0, Base::Fp, -64)),
        ("ld_pair_base", |o, _| {
            o.ld_pair(R::T1, R::T0, Base::R(R::T1), -64)
        }),
        ("ld_pair_far", |o, _| {
            o.ld_pair(R::T0, R::T2, Base::Fp, 1024)
        }),
        ("ld_pair_far_base", |o, _| {
            o.ld_pair(R::T1, R::T0, Base::R(R::T1), 1024)
        }),
        ("st_pair", |o, _| {
            o.st_pair(R::T2, R::T0, Base::R(R::T1), -88)
        }),
        ("st_pair_far", |o, _| {
            o.st_pair(R::T2, R::T0, Base::R(R::T1), -520)
        }),
        ("call_site", |o, l| {
            o.call_site(l, 40, Some(11), Some(24)).map(drop)
        }),
        ("tail_site", |o, _| o.tail_site(2400, Some(11))),
        ("to_site", |o, _| {
            o.untag_native(Native::Info(-32), 1 << 49)?;
            o.to_site(R::T0, 24)
        }),
        // The exit through the shared jump out of the code range (aarch64).
        ("leave_t_far", |o, _| {
            o.leave_t(R::T0, R::T1, 0, 3000).map(drop)
        }),
        // The characters, for-in and the steps by opcode.
        ("ld_kind", |o, _| o.ld_kind(R::T2, R::T1, 5, 34)),
        ("ld_kind_first", |o, _| o.ld_kind(R::T2, R::T1, 5, 0)),
        ("view_ld_u8", |o, _| {
            o.view_ld(Raw::U8, R::Acc, R::T0, R::Acc, 0, TAG)
        }),
        ("view_ld_u16", |o, _| {
            o.view_ld(Raw::U16, R::Acc, R::T0, R::Acc, 0, TAG)
        }),
        ("view_ld_at", |o, _| {
            o.view_ld(Raw::U8, R::Acc, R::T0, R::Acc, 16, TAG)
        }),
        ("inc_slot", |o, _| o.inc_slot(4)),
        ("inc_slot_far", |o, _| o.inc_slot(200)),
        ("step_stub", |o, _| o.step_stub(2424, 17)),
        // The other forms of a site, and the registers of a new frame.
        ("resume_point_data", |o, _| {
            let pad = o.asm().new_label();
            o.resume_point(pad, None)
        }),
        ("call_site_known", |o, l| {
            o.call_site(l, 40, None, None).map(drop)
        }),
        ("tail_site_known", |o, _| o.tail_site(2400, None)),
        ("untag_native_fp", |o, _| {
            o.untag_native(Native::ToFp(R::T1), 1 << 49)
        }),
        ("fill_0", |o, _| o.fill(0)),
        ("fill_1", |o, _| o.fill(1)),
        ("fill_2", |o, _| o.fill(2)),
        ("fill_3", |o, _| o.fill(3)),
        ("fill_4", |o, _| o.fill(4)),
        ("fill_6", |o, _| o.fill(6)),
        ("fill_11", |o, _| o.fill(11)),
        ("fill_97", |o, _| o.fill(97)),
    ]
}

/// Resolves Local labels, the table slots and the IC words of the data register only.
struct Env;

impl JitEnv for Env {
    fn code_address(&self) -> u64 {
        0
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        Some(SLOT_BASE + 8 * i64::from(id))
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_offset(&self, index: u32) -> Option<i64> {
        Some(24 + 8 * i64::from(index))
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

/// The groups of a `.s` file: (name, its instruction lines).
fn groups(s: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in s.lines().map(str::trim) {
        if let Some(name) = line
            .strip_prefix("// op ")
            .or_else(|| line.strip_prefix("# op "))
        {
            out.push((name.to_owned(), Vec::new()));
        } else if line.is_empty()
            || line.starts_with("//")
            || line.starts_with('#')
            || line.starts_with('.')
        {
            continue;
        } else {
            out.last_mut()
                .expect("an instruction line before the first group")
                .1
                .push(line.to_owned());
        }
    }
    out
}

/// The encodings of the data lines of a `.txt` file, as bytes in text order.
fn encodings(arch: Arch, txt: &str) -> Vec<Vec<u8>> {
    txt.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let enc = l.split(" ; ").next().expect("an encoding");
            match arch {
                Arch::A64 => u32::from_str_radix(enc, 16)
                    .expect("a hex word")
                    .to_le_bytes()
                    .to_vec(),
                Arch::X64 => enc
                    .split(' ')
                    .map(|b| u8::from_str_radix(b, 16).expect("a hex byte"))
                    .collect(),
            }
        })
        .collect()
}

fn check(arch: Arch, s: &str, txt: &str) {
    let groups = groups(s);
    let enc = encodings(arch, txt);
    let n: usize = groups.iter().map(|g| g.1.len()).sum();
    assert_eq!(n, enc.len(), "{arch:?}: .s lines and .txt lines");
    let cases = cases();
    assert_eq!(
        groups.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(),
        cases.iter().map(|c| c.0).collect::<Vec<_>>(),
        "{arch:?}: the groups of the .s file are the cases, in order"
    );
    let mut at = 0;
    for ((name, lines), (_, case)) in groups.iter().zip(&cases) {
        let mut want: Vec<u8> = enc[at..at + lines.len()].concat();
        at += lines.len();
        if cfg!(windows) && arch == Arch::X64 && name.starts_with("leave_t") {
            // The jump of the leave has REX.W there (`ops/x64.rs`): 49 for 41, and nothing else.
            let rex = want.len() - 3;
            assert_eq!(want[rex..], [0x41, 0xff, 0xe3]);
            want[rex] |= 8;
        }
        let mut o = ops::new(arch);
        let l = o.asm().new_label();
        case(o.as_mut(), l).unwrap_or_else(|e| panic!("{arch:?} {name}: {e:?}"));
        o.bind(l).expect("bind");
        let desc = o.into_asm().finish().expect("finish");
        let text = finalize_jit(&desc, &Env)
            .unwrap_or_else(|e| panic!("{arch:?} {name}: {e:?}"))
            .text;
        assert_eq!(
            text, want,
            "{arch:?} op {name}: the bytes are not the golden of {lines:?}"
        );
    }
}

#[test]
fn a64_ops_match_the_llvm_golden() {
    check(Arch::A64, A64_S, A64_TXT);
}

#[test]
fn x64_ops_match_the_llvm_golden() {
    check(Arch::X64, X64_S, X64_TXT);
}

/// T1 S6 head 3: the distance to the direct pad DE is the length of the enter seam, with
/// a limit offset of a short and of a long displacement on x86-64; and a marker lies `site_mark` before the
/// return address of its call.
#[test]
fn the_direct_offsets_are_the_lengths_of_the_seams() {
    for arch in [Arch::A64, Arch::X64] {
        for limit in [0, 120, 128, 4096] {
            let mut o = ops::new(arch);
            let l = o.asm().new_label();
            o.pad_jc().expect("pad");
            o.enter_record_t().expect("record");
            o.native_stack_check(limit, l).expect("check");
            o.ld(R::T2, Base::Fp, -32).expect("the info");
            o.untag_native(R::T2.into(), 1 << 49).expect("the info");
            o.mov_imm(R::Acc, 10).expect("undefined");
            let k = o.asm().offset();
            assert_eq!(o.direct_entry_off(limit), k, "{arch:?}: DE, limit {limit}");
        }
        let mut o = ops::new(arch);
        let to = o.asm().new_label();
        let ret = o.call_site(to, 40, None, Some(24)).expect("a call");
        let r = ret - o.site_mark();
        o.bind(to).expect("bind");
        let text = finalize_jit(&o.into_asm().finish().expect("finish"), &Env)
            .expect("finalize")
            .text;
        assert_eq!(
            text[r as usize],
            ops::STUB_RESUME,
            "{arch:?}: the first byte of R"
        );
    }
}

/// H38 R15: the one op with a free base that stores refuses the data register and emits
/// nothing; the shift ops refuse a count past 31, `mov_keep` an immediate past 31 bits, `jmp_at` a
/// distance past 4095, `shape_of` a cage that a ShapeId leaves, and `bits32` bits past
/// 31.
#[test]
fn the_ops_refuse_what_they_cannot_do() {
    for arch in [Arch::A64, Arch::X64] {
        let mut o = ops::new(arch);
        let l = o.asm().new_label();
        for r in [R::Acc, R::T0, R::T1, R::T2] {
            assert_eq!(o.st(r, Base::Data, 24), Err(OpError::StoreToData));
        }
        assert_eq!(
            o.shl32_imm(R::Acc, R::Acc, 32, TAG),
            Err(OpError::Range),
            "{arch:?}"
        );
        assert_eq!(o.mov_keep(R::Acc, TAG), Err(OpError::Range), "{arch:?}");
        assert_eq!(o.jmp_at(R::T0, 4096), Err(OpError::Range), "{arch:?}");
        assert_eq!(
            o.kind_outside(R::Acc, 5, 64, 16, l),
            Err(OpError::Range),
            "{arch:?}"
        );
        for cage in [1 << 31, (1 << 32) + 1] {
            let r = o.shape_of(R::T2, R::T0, cage);
            assert_eq!(r, Err(OpError::Range), "{arch:?} {cage}");
        }
        for (from, width) in [(0, 0), (28, 5), (32, 1)] {
            let r = o.bits32(R::T2, R::T0, from, width);
            assert_eq!(r, Err(OpError::Range), "{arch:?} {from} {width}");
        }
        assert_eq!(o.asm().offset(), 0, "{arch:?}: a refused op emits nothing");
        o.sar32_imm(R::Acc, R::Acc, 31, TAG).expect("count 31");
        o.shr32_imm(R::Acc, R::Acc, 31, TAG, l).expect("count 31");
    }
}
