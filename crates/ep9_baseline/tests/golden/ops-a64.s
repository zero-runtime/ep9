// The llvm-mc input of the ep9_baseline aarch64 op golden (H38 R8; the T1 S4 design section 8).
// One group per op case of tests/ops_golden.rs, in its order: a "// op <name>" line, the
// instruction lines of the case, and the labels that the case binds after its last
// instruction. scripts/t1-ops-golden.sh makes ops-a64.txt from this file. The table slot of
// entry i is 2192 + 8i and IC word c is at 24 + 8c from the data register (the test env).
// op ld_slot_pos
ldr x9, [x26, #24]
// op ld_slot_neg
ldur x0, [x26, #-80]
// op ld_slot_far
movz x17, #0x9c40
add x17, x26, x17
ldr x10, [x17]
// op ld_slot_far_neg
movz x17, #0x140
sub x17, x26, x17
ldr x11, [x17]
// op st_slot_pos
str x0, [x26, #16]
// op st_slot_neg
stur x9, [x26, #-72]
// op ld_cx
ldr x0, [x28, #2144]
// op ld_fp
ldur x9, [x26, #-32]
// op ld_reg
ldr x10, [x10, #8]
// op st_cx
str x9, [x28, #160]
// op ld_data_reg
ldr x27, [x9, #168]
// op ld_data_data
ldr x27, [x27, #24]
// op mov
mov x9, x0
// op mov_fp
mov x10, x26
// op mov_imm_small
movz x0, #10
// op mov_imm_int32
movz x0, #5
movk x0, #0xfffe, lsl #48
// op mov_imm_int32_neg
movn x9, #0xffff, lsl #32
movk x9, #0xfffe, lsl #48
// op untag_native
eor x9, x9, #0x2000000000000
// op add_imm_small
add x10, x10, #7
// op add_imm_big
movz x17, #0x1170
movk x17, #1, lsl #16
add x10, x10, x17
// op is_int32
movz x17, #0xfffe, lsl #48
cmp x0, x17
b.lo .Lis_int32
.Lis_int32:
// op add32_ovf
adds w17, w9, w0
b.vs .Ladd32_ovf
orr x0, x17, #0xfffe000000000000
.Ladd32_ovf:
// op add32_imm_ovf
adds w17, w0, #1
b.vs .Ladd32_imm_ovf
orr x0, x17, #0xfffe000000000000
.Ladd32_imm_ovf:
// op add32_imm_ovf_neg
subs w17, w0, #3
b.vs .Ladd32_imm_ovf_neg
orr x0, x17, #0xfffe000000000000
.Ladd32_imm_ovf_neg:
// op cmp32
cmp w9, w0
// op cmp
cmp x9, x10
// op cmp_imm_small
cmp x0, #7
// op cmp_imm_big
movz x17, #0xfffe, lsl #48
cmp x0, x17
// op set_bool
movz x0, #7
b.lt .Lset_bool
movz x0, #6
.Lset_bool:
// op jmp
b .Ljmp
.Ljmp:
// op jcc
b.ne .Ljcc
.Ljcc:
// op pad
bti c
// op call_rt_acc
mov x3, x0
mov x0, x28
mov x1, x26
movz x2, #40
ldr x16, [x28, #2304]
blr x16
// op call_rt_imm
movz x3, #5
mov x0, x28
mov x1, x26
movz x2, #0x1170
movk x2, #1, lsl #16
ldr x16, [x28, #2328]
blr x16
// op call_rt_none
mov x0, x28
mov x1, x26
movz x2, #0
ldr x16, [x28, #2248]
blr x16
// op budget_dec
ldr x17, [x28, #64]
subs x17, x17, #1
str x17, [x28, #64]
b.le .Lbudget_dec
.Lbudget_dec:
// op add_counter
ldr x17, [x28, #2168]
add x17, x17, #1
str x17, [x28, #2168]
// op budget_dec_far
movz x12, #0x9c40
add x12, x28, x12
ldr x17, [x12]
subs x17, x17, #1
movz x12, #0x9c40
add x12, x28, x12
str x17, [x12]
b.le .Lbudget_dec_far
.Lbudget_dec_far:
// op add_counter_far
movz x12, #0x12c
add x12, x28, x12
ldr x17, [x12]
add x17, x17, #1
movz x12, #0x12c
add x12, x28, x12
str x17, [x12]
// op native_stack_check
ldr x16, [x28, #40]
mov x17, sp
cmp x17, x16
b.ls .Lnative_stack_check
.Lnative_stack_check:
// op enter_record
stp x29, x30, [sp, #-48]!
mov x29, sp
stp x26, x27, [sp, #16]
str x28, [sp, #32]
mov x28, x0
mov x26, x1
// op leave_record
ldp x26, x27, [sp, #16]
ldr x28, [sp, #32]
ldp x29, x30, [sp], #48
ret
// op call_rt_construct
mov x3, x0
mov x0, x28
mov x1, x26
movz x2, #40
ldr x16, [x28, #2352]
blr x16
// op call_rt_unwind_frame
mov x0, x28
mov x1, x26
movz x2, #0
ldr x16, [x28, #2360]
blr x16
// op resume_point
ldr x27, [x15, #24]
// op addr
adr x9, .Laddr
.Laddr:
// op pad_jc
bti jc
// op enter_record_t
stp x29, x30, [sp, #-48]!
mov x29, sp
stp x26, x27, [sp, #16]
str x28, [sp, #32]
mov x28, x0
mov x26, x2
mov x0, x3
// op leave_t
mov x3, x0
mov x1, x9
mov x2, x10
mov x0, x28
ldrb w17, [x1]
add x16, x0, x17, lsl #3
ldr x16, [x16]
ldp x26, x27, [sp, #16]
ldr x28, [sp, #32]
ldp x29, x30, [sp], #48
br x16
// op call_rt_call_push
mov x3, x9
mov x0, x28
mov x1, x26
movz x2, #40
ldr x16, [x28, #2368]
blr x16
// op ld_at
add x17, x9, x11
ldr x0, [x17]
// op ld_ic
ldr x10, [x27, #48]
// op ld_ic_last
ldr x11, [x27, #32760]
// op is_cell
tst x9, #0xfffe000000000003
b.ne .Lis_cell
.Lis_cell:
// op jz32
cbz w11, .Ljz32
.Ljz32:
// op smi_field
and x17, x10, #0xf
lsr w11, w10, #4
cmp x17, #1
b.eq .Lsmi_field_in
cmp x17, #2
b.ne .Lsmi_field
mov x9, x0
.Lsmi_field_in:
mov x0, x9
.Lsmi_field:
// op sub32_ovf
subs w17, w9, w0
b.vs .Lsub32_ovf
orr x0, x17, #0xfffe000000000000
.Lsub32_ovf:
// op bit32_and
and x0, x9, x0
// op bit32_or
orr x0, x9, x0
// op bit32_xor
eor x17, x9, x0
orr x0, x17, #0xfffe000000000000
// op bit32_or_other
orr x10, x9, x0
// op bit32_imm_and
and x0, x0, #0xffffffff00000007
// op bit32_imm_and_neg
and x0, x0, #0xfffffffffffffff8
// op bit32_imm_or
movz x17, #5
orr x0, x0, x17
// op bit32_imm_or_neg
orr x0, x0, #0xfffffffe
// op bit32_imm_or_zero
// op bit32_imm_or_zero_move
mov x9, x0
// op bit32_imm_xor
eor x0, x0, #0x3
// op bit32_imm_not
eor x0, x0, #0xffffffff
// op shl32_imm
lsl w17, w0, #2
orr x0, x17, #0xfffe000000000000
// op shl32_imm_tag_low
lsl w17, w0, #2
movz x12, #2
movk x12, #0xfffe, lsl #48
orr x0, x17, x12
// op sar32_imm
asr w17, w0, #3
orr x0, x17, #0xfffe000000000000
// op sar32_imm_zero
// op shr32_imm
lsr w17, w0, #31
orr x0, x17, #0xfffe000000000000
// op shr32_imm_zero
tst x0, #0x80000000
b.ne .Lshr32_imm_zero
.Lshr32_imm_zero:
// op mov_keep
movz x0, #10
// op is_kind
ldrb w17, [x9, #1]
cmp x17, #26
b.ne .Lis_kind
.Lis_kind:
// op ld_elem
add x17, x9, w0, uxtw #3
ldr x10, [x17, #16]
// op st_elem
add x17, x9, w10, uxtw #3
str x0, [x17, #16]
// op jz_bit
tst x10, #0x4
b.eq .Ljz_bit
.Ljz_bit:
// op num_to_f
movz x17, #0xfffe, lsl #48
adds x12, x9, x17
b.lo .Lnum_to_f_miss
fmov d0, x12
cmp x9, x17
b.lo .Lnum_to_f_done
scvtf d0, w9
.Lnum_to_f_done:
.Lnum_to_f_miss:
// op raw_to_f
fmov d1, x10
// op f_to_raw
fmov x10, d0
fcmp d0, d0
b.vc .Lf_to_raw
movz x10, #0x7ff8, lsl #48
.Lf_to_raw:
// op f_op_add
fadd d0, d0, d1
// op f_op_sub
fsub d0, d0, d1
// op f_op_mul
fmul d0, d0, d1
// op f_op_div
fdiv d1, d1, d0
// op box_f
fcvtzs w17, d0
scvtf d2, w17
fmov x12, d2
fmov x0, d0
cmp x0, x12
b.eq .Lbox_f_int
fcmp d0, d0
b.vs .Lbox_f_nan
movz x12, #0x2, lsl #48
add x0, x0, x12
b .Lbox_f
.Lbox_f_int:
orr x0, x17, #0xfffe000000000000
b .Lbox_f
.Lbox_f_nan:
movz x0, #0x7ffa, lsl #48
b .Lbox_f
.Lbox_f:
// op f_jcc_lt
fcmp d0, d1
b.mi .Lf_jcc_lt
.Lf_jcc_lt:
// op f_jcc_le
fcmp d0, d1
b.ls .Lf_jcc_le
.Lf_jcc_le:
// op f_jcc_gt
fcmp d0, d1
b.gt .Lf_jcc_gt
.Lf_jcc_gt:
// op f_jcc_ge
fcmp d0, d1
b.ge .Lf_jcc_ge
.Lf_jcc_ge:
// op f_jcc_eq
fcmp d0, d1
b.eq .Lf_jcc_eq
.Lf_jcc_eq:
// op mul32
smull x17, w9, w0
lsl x12, x17, #32
cmp x17, x12, asr #32
b.ne .Lmul32
cbnz x17, .Lmul32_ok
orr x17, x9, x0
tst x17, #0x80000000
b.ne .Lmul32
.Lmul32_ok:
lsr x17, x12, #32
orr x0, x17, #0xfffe000000000000
.Lmul32:
// op is_cell_long
movz x17, #2
movk x17, #0xfffe, lsl #48
tst x9, x17
b.ne .Lis_cell_long
.Lis_cell_long:
// op add32_imm_ovf_big
movz x12, #0x1170
movk x12, #1, lsl #16
adds w17, w0, w12
b.vs .Ladd32_imm_ovf_big
orr x0, x17, #0xfffe000000000000
.Ladd32_imm_ovf_big:
// op bit32_imm_and_all
// op bit32_imm_and_long
movn x17, #0xfffa
movk x17, #0, lsl #16
and x0, x0, x17
// op sar32_imm_zero_move
mov x9, x0
// op shr32_imm_zero_move
tst x0, #0x80000000
b.ne .Lshr32_imm_zero_move
mov x9, x0
.Lshr32_imm_zero_move:
// op is_int32_pair
and x17, x9, x0
movz x12, #0xfffe, lsl #48
cmp x17, x12
b.lo .Lis_int32_pair
.Lis_int32_pair:
// op smi_off
eor x11, x10, #0xfffe000000000001
tst x11, #0xfffe00000000000f
b.ne .Lsmi_off
.Lsmi_off:
// op smi_off_out
eor x11, x10, #0xfffe000000000000
eor x11, x11, #0x2
tst x11, #0xfffe00000000000f
b.ne .Lsmi_off_out
.Lsmi_off_out:
// op ld_off
add x17, x9, x11, lsr #4
ldr x0, [x17]
// op ld_off_at
add x17, x9, x11, lsr #4
ldr x10, [x17, #8]
// op cmp32_imm
cmp w11, #7
// op cmp32_imm_big
movz x17, #0x1170
movk x17, #1, lsl #16
cmp w11, w17
// op is_int32_tag_low
movz x17, #2
movk x17, #0xfffe, lsl #48
cmp x0, x17
b.lo .Lis_int32_tag_low
.Lis_int32_tag_low:
// op smi_off_tag_low
movz x17, #2
movk x17, #0xfffe, lsl #48
cmp x10, x17
b.lo .Lsmi_off_tag_low
and x17, x10, #0xf
cmp x17, #1
b.ne .Lsmi_off_tag_low
and x11, x10, #0xfffffff0
.Lsmi_off_tag_low:
// op is_int32_pair_tag_low
movz x17, #2
movk x17, #0xfffe, lsl #48
cmp x9, x17
b.lo .Lis_int32_pair_tag_low
movz x17, #2
movk x17, #0xfffe, lsl #48
cmp x0, x17
b.lo .Lis_int32_pair_tag_low
.Lis_int32_pair_tag_low:
// op jz
cbz x0, .Ljz
.Ljz:
// op jnz
cbnz x0, .Ljnz
.Ljnz:
// op set_off
movz x2, #40
// op set_off_big
movz x2, #0x1170
movk x2, #1, lsl #16
// op call_rt_off
mov x3, x0
mov x0, x28
mov x1, x26
ldr x16, [x28, #2248]
blr x16
// op call_rt_off_none
mov x0, x28
mov x1, x26
ldr x16, [x28, #2248]
blr x16
// op is_no_number
tst x0, #0xfffe000000000000
b.ne .Lis_no_number
.Lis_no_number:
// op kind_in
lsr w17, w11, w10
tst x17, #1
b.eq .Lkind_in
.Lkind_in:
// op barrier
ldr x17, [x28, #408]
ldrb w17, [x17]
ldrb w12, [x9, #4]
cmp w17, w12
b.hs .Lbarrier
.Lbarrier:
// op st_field
lsr w17, w10, #4
str x0, [x9, x17]
// op st_field_at
lsr w17, w10, #4
add x17, x17, #8
str x0, [x9, x17]
// op poly_case
add x12, x10, #64
.Lnext:
ldr x17, [x10, #8]
add x10, x10, #16
cmp w17, w11
b.eq .Lhit
cmp x10, x12
b.ne .Lnext
b .Lpoly_case
.Lhit:
ldr x10, [x10]
.Lpoly_case:
// op is_string
ldrb w17, [x9, #1]
sub x17, x17, #1
cmp x17, #7
b.hs .Lis_string
.Lis_string:
// op ld_len
ldr x17, [x9, #8]
movz x12, #0xfffe, lsl #48
add x0, x12, w17, uxtw
// op set_fp
mov x26, x10
// op jmp_at
add x16, x9, #48
br x16
// op jmp_at_acc
add x16, x0, #4095
br x16
// op kind_outside
ldrb w17, [x0, #5]
sub x17, x17, #16
cmp x17, #48
b.hs .Lkind_outside
.Lkind_outside:
// op near_call
adr x16, .Lnear_call
blr x16
.Lnear_call:
// op near_pad
bti c
// op near_ret_hit
cmp xzr, xzr
ret
// op near_ret_miss
tst x26, x26
ret
// op st32
str w13, [x9]
// op shape_of
ldr w11, [x9]
and x17, x9, #0xfffffff000000000
orr x11, x11, x17
// op rep_in
ldr x17, [x13, #48]
and x17, x17, #0xfff
ldr x12, [x13, #24]
add x12, x12, x17, lsl #4
ldr x17, [x12, #24]
lsr w17, w17, #4
and x17, x17, #7
orr x17, x17, #16
lsr w17, w11, w17
tst x17, #1
b.eq .Lrep_in
.Lrep_in:
// op has_room
ldr x17, [x10, #8]
lsl w17, w17, #3
add x17, x17, #16
lsr w12, w11, #4
cmp w12, w17
b.hs .Lhas_room
.Lhas_room:
// op stub_case
eor x17, x11, x11, lsr #11
eor x12, x10, x10, lsr #11
lsr x17, x17, #3
add x17, x17, x12, lsr #3
ldr x13, [x28, #3200]
and x17, x17, #0x7ff
add x13, x13, x17, lsl #5
ldp x17, x12, [x13]
cmp x12, x10
b.ne .Lstub_case
movz x12, #4, lsl #32
add x12, x12, w11, uxtw
cmp x17, x12
b.ne .Lstub_case
ldr x13, [x13, #16]
.Lstub_case:
// op stub_victim
lsl x13, x13, #32
add x11, x13, w11, uxtw
lsr w17, w11, #3
lsr w12, w10, #3
eor x17, x17, x12, lsl #11
eor x17, x17, x17, lsr #32
eor x12, x17, x17, lsr #10
eor x17, x12, x17, lsr #20
and x17, x17, #0x3ff
ldr x13, [x28, #3200]
add x13, x13, x17, lsl #5
add x13, x13, #24, lsl #12
ldp x17, x12, [x13]
cmp x12, x10
b.ne .Lstub_victim
cmp x17, x11
b.ne .Lstub_victim
ldr x13, [x13, #16]
.Lstub_victim:
// op bits32
lsr w13, w11, #12
and x13, x13, #0xff
// op bits32_low
lsr w11, w11, #0
and x11, x11, #0xf
// op bits32_top
lsr w11, w10, #28
// op shift32_left
lsl w17, w9, w0
orr x0, x17, #0xfffe000000000000
// op shift32_right
asr w17, w9, w0
orr x0, x17, #0xfffe000000000000
// op shift32_right_logical
lsr w17, w9, w0
tst x17, #0x80000000
b.ne .Lshift32_right_logical
orr x0, x17, #0xfffe000000000000
.Lshift32_right_logical:
// op f_to_int32
fcvtzs x17, d0
cmn x17, #1
b.vs .Lf_to_int32
cmp x17, #1
b.vs .Lf_to_int32
lsr w17, w17, #0
orr x0, x17, #0xfffe000000000000
.Lf_to_int32:
// op f_to_int32_f1
fcvtzs x17, d1
cmn x17, #1
b.vs .Lf_to_int32_f1
cmp x17, #1
b.vs .Lf_to_int32_f1
lsr w17, w17, #0
orr x9, x17, #0xfffe000000000000
.Lf_to_int32_f1:
// op int_to_f
scvtf d0, w9
// op int_to_f_unsigned
ucvtf d1, w0
// op budget_loop
.Lbudget_loop_head:
ldr x17, [x28, #64]
subs x17, x17, #1
str x17, [x28, #64]
b.gt .Lbudget_loop_head
b .Lbudget_loop
.Lbudget_loop:
// op budget_loop_not_bound
ldr x17, [x28, #64]
subs x17, x17, #1
str x17, [x28, #64]
b.le .Lbudget_loop_not_bound
b .Lbudget_loop_not_bound
.Lbudget_loop_not_bound:
// op pair_to_f
movz x17, #0xfffe, lsl #48
adds x12, x9, x17
b.lo .Lpair_to_f
fmov d0, x12
cmp x9, x17
b.lo .Lpair_to_f_a
scvtf d0, w9
.Lpair_to_f_a:
adds x12, x0, x17
b.lo .Lpair_to_f
fmov d1, x12
cmp x0, x17
b.lo .Lpair_to_f_b
scvtf d1, w0
.Lpair_to_f_b:
.Lpair_to_f:
// op box_wide
fmov x12, d0
movz x17, #0x2, lsl #48
add x0, x12, x17
// op box_num
fcvtzs w17, d0
scvtf d2, w17
fcmp d0, d2
b.eq .Lbox_num_zero
.Lbox_num_double:
fmov x12, d0
movz x17, #0x2, lsl #48
add x0, x12, x17
b .Lbox_num
.Lbox_num_zero:
cbnz x17, .Lbox_num_int
fmov x12, d0
cbnz x12, .Lbox_num_double
.Lbox_num_int:
orr x0, x17, #0xfffe000000000000
b .Lbox_num
.Lbox_num:
// op rem32
sdiv w17, w9, w0
msub w17, w17, w0, w9
orr x0, x17, #0xfffe000000000000
// op rem32_acc
sdiv w17, w0, w10
msub w17, w17, w10, w0
orr x0, x17, #0xfffe000000000000
// op div32
scvtf d0, w9
scvtf d1, w0
fdiv d0, d0, d1
fcvtzs w17, d0
scvtf d2, w17
fcmp d0, d2
b.ne .Ldiv32
cbnz x17, .Ldiv32_int
fmov x12, d0
cbnz x12, .Ldiv32
.Ldiv32_int:
orr x0, x17, #0xfffe000000000000
.Ldiv32:
// op tst32_imm
tst w9, #16
// op tst32_imm_long
mov x17, #5
tst w9, w17
// op kind_below
ldrb w17, [x0, #5]
cmp x17, #16
b.lo .Lkind_below
.Lkind_below:
// op add_off
add x9, x9, x2

// op lea_slot
add x10, x26, #112
// op lea_slot_far
movz x17, #4800
add x10, x26, x17
// op ld_pair
ldp x10, x9, [x26, #-64]
// op ld_pair_base
ldp x10, x9, [x10, #-64]
// op ld_pair_far
ldr x9, [x26, #1024]
ldr x11, [x26, #1032]
// op ld_pair_far_base
ldr x9, [x10, #1032]
ldr x10, [x10, #1024]
// op st_pair
stp x11, x9, [x10, #-88]
// op st_pair_far
movz x17, #520
sub x17, x10, x17
str x11, [x17]
movz x17, #512
sub x17, x10, x17
str x9, [x17]
// op call_site
movz x2, #40
movz x3, #11
adr x16, .Lcall_site
blr x16
ldr x27, [x15, #24]
.Lcall_site:
// op tail_site
movz x3, #11
ldr x16, [x28, #2400]
br x16
// op to_site
ldur x15, [x26, #-32]
eor x15, x15, #0x2000000000000
ret x9
// op leave_t_far
mov x3, x0
mov x1, x9
mov x2, x10
mov x0, x28
ldrb w17, [x1]
add x17, x0, x17, lsl #3
ldr x17, [x17]
ldp x26, x27, [sp, #16]
ldr x28, [sp, #32]
ldp x29, x30, [sp], #48
ldr x16, [x0, #3000]
br x16

// The characters, for-in and the steps by opcode. A key is an int32 Value: its low half counts.
// op ld_kind
ldrb w11, [x10, #5]
sub w11, w11, #34
// op ld_kind_first
ldrb w11, [x10, #5]
// op view_ld_u8
ldrb w17, [x9, w0, uxtw]
orr x0, x17, #0xfffe000000000000
// op view_ld_u16
ldrh w17, [x9, w0, uxtw #1]
orr x0, x17, #0xfffe000000000000
// op view_ld_at
add x17, x9, #16
ldrb w17, [x17, w0, uxtw]
orr x0, x17, #0xfffe000000000000
// op inc_slot
ldr x9, [x26, #32]
add x9, x9, #1
str x9, [x26, #32]
// op inc_slot_far
ldr x9, [x26, #1600]
add x9, x9, #1
str x9, [x26, #1600]
// op step_stub
mov x3, x0
mov x0, x28
mov x1, x26
ldr x16, [x28, #2424]
ldr x16, [x16, #136]
br x16

// The other forms of a site, and the registers of a new frame.
// op resume_point_data
mov x27, x15
// op call_site_known
movz x2, #40
adr x16, .Lcall_site_known
blr x16
mov x27, x15
.Lcall_site_known:
// op tail_site_known
ldr x16, [x28, #2400]
br x16
// op untag_native_fp
eor x26, x10, #0x2000000000000
// op fill_0
// op fill_1
str x0, [x26]
// op fill_2
stp x0, x0, [x26]
// op fill_3
stp x0, x0, [x26]
str x0, [x26, #16]
// op fill_4
stp x0, x0, [x26]
stp x0, x0, [x26, #16]
// op fill_6
dup v2.2d, x0
stp q2, q2, [x26]
str q2, [x26, #32]
// op fill_11
dup v2.2d, x0
stp q2, q2, [x26]
stp q2, q2, [x26, #32]
stp q2, q2, [x26, #64]
// op fill_97
mov x12, x26
movz x17, #776
add x17, x26, x17
dup v2.2d, x0
.Lfill_97:
stp q2, q2, [x12], #32
cmp x12, x17
b.lo .Lfill_97
