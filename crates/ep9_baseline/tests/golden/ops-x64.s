# The llvm-mc input of the ep9_baseline x86-64 op golden (H38 R8; the T1 S4 design section 8).
# One group per op case of tests/ops_golden.rs, in its order: a "# op <name>" line, the
# instruction lines of the case, and the labels that the case binds after its last
# instruction. scripts/t1-ops-golden.sh makes ops-x64.txt from this file. The table slot of
# entry i is 2192 + 8i (the test env). {disp32} forces the rel32 and disp32 forms that the
# encoder writes.
.intel_syntax noprefix
# op ld_slot_pos
mov r10, qword ptr [r13 + 24]
# op ld_slot_neg
mov rax, qword ptr [r13 - 80]
# op ld_slot_far
mov r8, qword ptr [r13 + 40000]
# op ld_slot_far_neg
mov r9, qword ptr [r13 - 320]
# op st_slot_pos
mov qword ptr [r13 + 16], rax
# op st_slot_neg
mov qword ptr [r13 - 72], r10
# op ld_cx
mov rax, qword ptr [r15 + 2144]
# op ld_fp
mov r10, qword ptr [r13 - 32]
# op ld_reg
mov r8, qword ptr [r8 + 8]
# op st_cx
mov qword ptr [r15 + 160], r10
# op ld_data_reg
mov r14, qword ptr [r10 + 168]
# op ld_data_data
mov r14, qword ptr [r14 + 24]
# op mov
mov r10, rax
# op mov_fp
mov r8, r13
# op mov_imm_small
mov rax, 10
# op mov_imm_int32
mov eax, 0xbfffc000
rol rax, 35
# op mov_imm_int32_neg
mov r10, -131072
shl r10, 32
mov r11d, 0xffffffff
or r10, r11
# op untag_native
btc r10, 49
# op add_imm_small
add r8, 7
# op add_imm_big
add r8, 70000
# op is_int32
mov rcx, rax
sar rcx, 49
cmp ecx, -1
{disp32} jne .Lis_int32
.Lis_int32:
# op add32_ovf
mov r11d, r10d
add r11d, eax
{disp32} jo .Ladd32_ovf
mov rax, -131072
shl rax, 32
or rax, r11
.Ladd32_ovf:
# op add32_imm_ovf
mov r11d, eax
add r11d, 1
{disp32} jo .Ladd32_imm_ovf
mov rax, -131072
shl rax, 32
or rax, r11
.Ladd32_imm_ovf:
# op add32_imm_ovf_neg
mov r11d, eax
add r11d, -3
{disp32} jo .Ladd32_imm_ovf_neg
mov rax, -131072
shl rax, 32
or rax, r11
.Ladd32_imm_ovf_neg:
# op cmp32
cmp r10d, eax
# op cmp
cmp r10, r8
# op cmp_imm_small
cmp rax, 7
# op cmp_imm_big
mov rcx, -131072
shl rcx, 32
cmp rax, rcx
# op set_bool
mov rax, 7
{disp32} jl .Lset_bool
mov rax, 6
.Lset_bool:
# op jmp
{disp32} jmp .Ljmp
.Ljmp:
# op jcc
{disp32} jne .Ljcc
.Ljcc:
# op pad
# op call_rt_acc
mov rcx, rax
mov rdi, r15
mov rsi, r13
mov edx, 40
{disp32} mov r11, qword ptr [r15 + 2304]
call r11
# op call_rt_imm
mov rcx, 5
mov rdi, r15
mov rsi, r13
mov edx, 70000
{disp32} mov r11, qword ptr [r15 + 2328]
call r11
# op call_rt_none
mov rdi, r15
mov rsi, r13
mov edx, 0
{disp32} mov r11, qword ptr [r15 + 2248]
call r11
# op budget_dec
mov r11, qword ptr [r15 + 64]
sub r11, 1
mov qword ptr [r15 + 64], r11
{disp32} jle .Lbudget_dec
.Lbudget_dec:
# op add_counter
mov r11, qword ptr [r15 + 2168]
add r11, 1
mov qword ptr [r15 + 2168], r11
# op budget_dec_far
mov r11, qword ptr [r15 + 40000]
sub r11, 1
mov qword ptr [r15 + 40000], r11
{disp32} jle .Lbudget_dec_far
.Lbudget_dec_far:
# op add_counter_far
mov r11, qword ptr [r15 + 300]
add r11, 1
mov qword ptr [r15 + 300], r11
# op native_stack_check
mov r11, qword ptr [r15 + 40]
cmp rsp, r11
{disp32} jbe .Lnative_stack_check
.Lnative_stack_check:
# op enter_record
push rbp
mov rbp, rsp
push r13
push r14
push r15
sub rsp, 8
mov r15, rdi
mov r13, rsi
# op leave_record
add rsp, 8
pop r15
pop r14
pop r13
pop rbp
ret
# op call_rt_construct
mov rcx, rax
mov rdi, r15
mov rsi, r13
mov edx, 40
{disp32} mov r11, qword ptr [r15 + 2352]
call r11
# op call_rt_unwind_frame
mov rdi, r15
mov rsi, r13
mov edx, 0
{disp32} mov r11, qword ptr [r15 + 2360]
call r11
# op resume_point
sti
{disp8} nop dword ptr [rax + rax]
# op addr
lea r10, [rip + .Laddr]
.Laddr:
# op pad_jc
endbr64
# op enter_record_t
push rbp
mov rbp, rsp
push r13
push r14
push r15
sub rsp, 8
mov r15, rdi
mov r13, rdx
mov rax, rcx
# op leave_t
mov rcx, rax
mov rsi, r10
mov rdx, r8
mov rdi, r15
movzx r11, byte ptr [rsi]
shl r11, 3
add r11, rdi
mov r11, qword ptr [r11]
add rsp, 8
pop r15
pop r14
pop r13
pop rbp
jmp r11
# op call_rt_call_push
mov rcx, r10
mov rdi, r15
mov rsi, r13
mov edx, 40
{disp32} mov r11, qword ptr [r15 + 2368]
call r11
# op ld_at
mov rax, qword ptr [r10 + r9]
# op ld_ic
{disp32} mov r8, qword ptr [r14 + 48]
# op ld_ic_last
{disp32} mov r9, qword ptr [r14 + 32760]
# op is_cell
mov rcx, r10
rol rcx, 15
test ecx, 0x1ffff
{disp32} jne .Lis_cell
.Lis_cell:
# op jz32
test r9d, r9d
{disp32} je .Ljz32
.Ljz32:
# op smi_field
mov r11d, r8d
and r11d, 15
mov r9d, r8d
shr r9d, 4
cmp r11d, 1
{disp32} je .Lsmi_field_in
cmp r11d, 2
{disp32} jne .Lsmi_field
mov r10, rax
.Lsmi_field_in:
mov rax, r10
.Lsmi_field:
# op sub32_ovf
mov r11d, r10d
sub r11d, eax
{disp32} jo .Lsub32_ovf
mov rax, -131072
shl rax, 32
or rax, r11
.Lsub32_ovf:
# op bit32_and
and rax, r10
# op bit32_or
or rax, r10
# op bit32_xor
mov r11d, r10d
xor rax, r11
# op bit32_or_other
mov r8, r10
or r8, rax
# op bit32_imm_and
mov r11d, eax
and r11d, -8
xor rax, r11
# op bit32_imm_and_neg
and rax, -8
# op bit32_imm_or
or rax, 5
# op bit32_imm_or_neg
mov ecx, 0xfffffffe
or rax, rcx
# op bit32_imm_or_zero
# op bit32_imm_or_zero_move
mov r10, rax
# op bit32_imm_xor
xor rax, 3
# op bit32_imm_not
mov ecx, 0xffffffff
xor rax, rcx
# op shl32_imm
mov r11d, eax
shl r11d, 2
mov rax, -131072
shl rax, 32
or rax, r11
# op shl32_imm_tag_low
mov r11d, eax
shl r11d, 2
mov rax, r11
mov ecx, 0xbfff8000
rol rcx, 34
or rax, rcx
# op sar32_imm
mov r11d, eax
sar r11d, 3
mov rax, -131072
shl rax, 32
or rax, r11
# op sar32_imm_zero
# op shr32_imm
mov r11d, eax
shr r11d, 31
mov rax, -131072
shl rax, 32
or rax, r11
# op shr32_imm_zero
test eax, eax
{disp32} js .Lshr32_imm_zero
.Lshr32_imm_zero:
# op mov_keep
mov rax, 10
# op is_kind
movzx r11, byte ptr [r10 + 1]
cmp r11, 26
{disp32} jne .Lis_kind
.Lis_kind:
# op ld_elem
mov r11d, eax
mov r8, qword ptr [r10 + r11*8 + 16]
# op st_elem
mov r11d, r8d
mov qword ptr [r10 + r11*8 + 16], rax
# op jz_bit
test r8d, 4
{disp32} je .Ljz_bit
.Ljz_bit:
# op num_to_f
mov rcx, -131072
shl rcx, 32
mov r11, r10
add r11, rcx
{disp32} jae .Lnum_to_f_miss
movq xmm0, r11
cmp r10, rcx
{disp32} jb .Lnum_to_f_done
cvtsi2sd xmm0, r10d
.Lnum_to_f_done:
.Lnum_to_f_miss:
# op raw_to_f
movq xmm1, r8
# op f_to_raw
movq r8, xmm0
ucomisd xmm0, xmm0
{disp32} jnp .Lf_to_raw
mov r8, 0x7ff80000
shl r8, 32
.Lf_to_raw:
# op f_op_add
addsd xmm0, xmm1
# op f_op_sub
subsd xmm0, xmm1
# op f_op_mul
mulsd xmm0, xmm1
# op f_op_div
divsd xmm1, xmm0
# op box_f
cvttsd2si r11d, xmm0
cvtsi2sd xmm2, r11d
movq rcx, xmm2
movq rax, xmm0
cmp rax, rcx
{disp32} je .Lbox_f_int
ucomisd xmm0, xmm0
{disp32} jp .Lbox_f_nan
mov rcx, 131072
shl rcx, 32
add rax, rcx
{disp32} jmp .Lbox_f
.Lbox_f_int:
mov rax, -131072
shl rax, 32
or rax, r11
{disp32} jmp .Lbox_f
.Lbox_f_nan:
mov rax, 0x7ffa0000
shl rax, 32
{disp32} jmp .Lbox_f
.Lbox_f:
# op f_jcc_lt
ucomisd xmm1, xmm0
{disp32} ja .Lf_jcc_lt
.Lf_jcc_lt:
# op f_jcc_le
ucomisd xmm1, xmm0
{disp32} jae .Lf_jcc_le
.Lf_jcc_le:
# op f_jcc_gt
ucomisd xmm0, xmm1
{disp32} ja .Lf_jcc_gt
.Lf_jcc_gt:
# op f_jcc_ge
ucomisd xmm0, xmm1
{disp32} jae .Lf_jcc_ge
.Lf_jcc_ge:
# op f_jcc_eq
ucomisd xmm0, xmm1
{disp32} jp .Lf_jcc_eq_no
{disp32} je .Lf_jcc_eq
.Lf_jcc_eq_no:
.Lf_jcc_eq:
# op mul32
mov r11, r10
imul r11d, eax
{disp32} jo .Lmul32
test r11, r11
{disp32} jne .Lmul32_ok
mov rcx, r10
or rcx, rax
shl rcx, 32
{disp32} js .Lmul32
.Lmul32_ok:
mov rax, -131072
shl rax, 32
or rax, r11
.Lmul32:
# op is_cell_long
mov rcx, r10
rol rcx, 15
test ecx, 0x17fff
{disp32} jne .Lis_cell_long
.Lis_cell_long:
# op add32_imm_ovf_big
mov r11d, eax
add r11d, 70000
{disp32} jo .Ladd32_imm_ovf_big
mov rax, -131072
shl rax, 32
or rax, r11
.Ladd32_imm_ovf_big:
# op bit32_imm_and_all
# op bit32_imm_and_long
mov r11d, eax
and r11d, -6
xor rax, r11
# op sar32_imm_zero_move
mov r10, rax
# op shr32_imm_zero_move
test eax, eax
{disp32} js .Lshr32_imm_zero_move
mov r10, rax
.Lshr32_imm_zero_move:
# op is_int32_pair
mov rcx, r10
and rcx, rax
sar rcx, 49
cmp ecx, -1
{disp32} jne .Lis_int32_pair
.Lis_int32_pair:
# op smi_off
mov r9, r8
rol r9, 15
xor r9, 0xffff
test r9d, 0x7ffff
{disp32} jne .Lsmi_off
shr r9, 19
.Lsmi_off:
# op smi_off_out
mov r9, r8
rol r9, 15
xor r9, 0x17fff
test r9d, 0x7ffff
{disp32} jne .Lsmi_off_out
shr r9, 19
.Lsmi_off_out:
# op ld_off
mov rax, qword ptr [r10 + r9]
# op ld_off_at
mov r8, qword ptr [r10 + r9 + 8]
# op cmp32_imm
cmp r9d, 7
# op cmp32_imm_big
cmp r9d, 70000
# op is_int32_tag_low
mov ecx, 0xbfff8000
rol rcx, 34
cmp rax, rcx
{disp32} jb .Lis_int32_tag_low
.Lis_int32_tag_low:
# op smi_off_tag_low
mov ecx, 0xbfff8000
rol rcx, 34
cmp r8, rcx
{disp32} jb .Lsmi_off_tag_low
mov r9d, r8d
mov r11, r9
and r11, 15
cmp r11, 1
{disp32} jne .Lsmi_off_tag_low
shr r9, 4
.Lsmi_off_tag_low:
# op is_int32_pair_tag_low
mov ecx, 0xbfff8000
rol rcx, 34
cmp r10, rcx
{disp32} jb .Lis_int32_pair_tag_low
mov ecx, 0xbfff8000
rol rcx, 34
cmp rax, rcx
{disp32} jb .Lis_int32_pair_tag_low
.Lis_int32_pair_tag_low:
# op jz
test rax, rax
{disp32} je .Ljz
.Ljz:
# op jnz
test rax, rax
{disp32} jne .Ljnz
.Ljnz:
# op set_off
mov edx, 40
# op set_off_big
mov edx, 70000
# op call_rt_off
mov rcx, rax
mov rdi, r15
mov rsi, r13
{disp32} mov r11, qword ptr [r15 + 2248]
call r11
# op call_rt_off_none
mov rdi, r15
mov rsi, r13
{disp32} mov r11, qword ptr [r15 + 2248]
call r11
# op is_no_number
mov r11, rax
shr r11, 49
{disp32} jne .Lis_no_number
.Lis_no_number:
# op kind_in
bt r9d, r8d
{disp32} jae .Lkind_in
.Lkind_in:
# op barrier
mov r11, qword ptr [r15 + 408]
movzx r11, byte ptr [r11]
movzx rcx, byte ptr [r10 + 4]
cmp r11d, ecx
{disp32} jae .Lbarrier
.Lbarrier:
# op st_field
mov r11d, r8d
shr r11d, 4
mov qword ptr [r10 + r11], rax
# op st_field_at
mov r11d, r8d
shr r11d, 4
mov qword ptr [r10 + r11 + 8], rax
# op poly_case
lea rcx, [r8 + 64]
.Lnext:
mov r11d, dword ptr [r8 + 8]
add r8, 16
cmp r11d, r9d
{disp32} je .Lhit
cmp r8, rcx
{disp32} jne .Lnext
{disp32} jmp .Lpoly_case
.Lhit:
mov r8, qword ptr [r8]
.Lpoly_case:
# op is_string
movzx r11, byte ptr [r10 + 1]
sub r11, 1
cmp r11, 7
{disp32} jae .Lis_string
.Lis_string:
# op ld_len
mov r11d, dword ptr [r10 + 8]
mov rax, -131072
shl rax, 32
or rax, r11
# op set_fp
mov r13, r8
# op jmp_at
lea r11, [r10 + 48]
jmp r11
# op jmp_at_acc
lea r11, [rax + 4095]
jmp r11
# op kind_outside
movzx r11, byte ptr [rax + 5]
sub r11, 16
cmp r11, 48
{disp32} jae .Lkind_outside
.Lkind_outside:
# op near_call
call .Lnear_call
.Lnear_call:
# op near_pad
# op near_ret_hit
cmp eax, eax
ret
# op near_ret_miss
test r13, r13
ret
# op st32
mov dword ptr [r10], esi
# op shape_of
mov r11, r10
shr r11, 36
shl r11, 36
mov r9d, dword ptr [r10]
or r9, r11
# op rep_in
mov r11d, dword ptr [rsi + 48]
and r11d, 4095
shl r11, 4
mov rcx, qword ptr [rsi + 24]
mov r11, qword ptr [rcx + r11 + 24]
shr r11d, 4
and r11d, 7
or r11, 16
bt r9d, r11d
{disp32} jae .Lrep_in
.Lrep_in:
# op has_room
mov r11d, dword ptr [r8 + 8]
shl r11d, 3
add r11d, 16
mov ecx, r9d
shr ecx, 4
cmp ecx, r11d
{disp32} jae .Lhas_room
.Lhas_room:
# op stub_case
mov r11d, r9d
shr r11d, 11
xor r11, r9
shr r11d, 3
mov ecx, r8d
shr ecx, 11
xor rcx, r8
shr ecx, 3
add r11d, ecx
and r11d, 2047
shl r11d, 5
mov rsi, qword ptr [r15 + 3200]
add rsi, r11
cmp r8, qword ptr [rsi + 8]
{disp32} jne .Lstub_case
cmp r9d, dword ptr [rsi]
{disp32} jne .Lstub_case
cmp dword ptr [rsi + 4], 4
{disp32} jne .Lstub_case
mov rsi, qword ptr [rsi + 16]
.Lstub_case:
# op stub_victim
shl rsi, 32
mov r9d, r9d
or r9, rsi
mov r11d, r9d
shr r11d, 3
mov ecx, r8d
shr ecx, 3
shl rcx, 11
xor r11, rcx
mov rcx, r11
shr rcx, 32
xor r11, rcx
mov rcx, r11
mov rsi, r11
shr rcx, 10
shr rsi, 20
xor r11, rcx
xor r11, rsi
and r11d, 1023
shl r11d, 5
mov rsi, qword ptr [r15 + 3200]
add rsi, r11
cmp r8, qword ptr [rsi + 98312]
{disp32} jne .Lstub_victim
cmp r9, qword ptr [rsi + 98304]
{disp32} jne .Lstub_victim
mov rsi, qword ptr [rsi + 98320]
.Lstub_victim:
# op bits32
mov esi, r9d
shr esi, 12
and esi, 255
# op bits32_low
mov r9d, r9d
and r9d, 15
# op bits32_top
mov r9d, r8d
shr r9d, 28
# op shift32_left
mov ecx, eax
mov r11d, r10d
shl r11d, cl
mov rax, -131072
shl rax, 32
or rax, r11
# op shift32_right
mov ecx, eax
mov r11d, r10d
sar r11d, cl
mov rax, -131072
shl rax, 32
or rax, r11
# op shift32_right_logical
mov ecx, eax
mov r11d, r10d
shr r11d, cl
test r11d, r11d
{disp32} js .Lshift32_right_logical
mov rax, -131072
shl rax, 32
or rax, r11
.Lshift32_right_logical:
# op f_to_int32
cvttsd2si r11, xmm0
cmp r11, 1
{disp32} jo .Lf_to_int32
mov r11d, r11d
mov rax, -131072
shl rax, 32
or rax, r11
.Lf_to_int32:
# op f_to_int32_f1
cvttsd2si r11, xmm1
cmp r11, 1
{disp32} jo .Lf_to_int32_f1
mov r11d, r11d
mov r10, -131072
shl r10, 32
or r10, r11
.Lf_to_int32_f1:
# op int_to_f
cvtsi2sd xmm0, r10d
# op int_to_f_unsigned
mov r11d, eax
cvtsi2sd xmm1, r11
# op budget_loop
.Lbudget_loop_head:
sub qword ptr [r15 + 64], 1
{disp32} jg .Lbudget_loop_head
{disp32} jmp .Lbudget_loop
.Lbudget_loop:
# op budget_loop_not_bound
sub qword ptr [r15 + 64], 1
{disp32} jg .Lbudget_loop_not_bound
{disp32} jmp .Lbudget_loop_not_bound
.Lbudget_loop_not_bound:
# op pair_to_f
mov rcx, -131072
shl rcx, 32
mov r11, r10
add r11, rcx
{disp32} jae .Lpair_to_f
movq xmm0, r11
cmp r10, rcx
{disp32} jb .Lpair_to_f_a
cvtsi2sd xmm0, r10d
.Lpair_to_f_a:
mov r11, rax
add r11, rcx
{disp32} jae .Lpair_to_f
movq xmm1, r11
cmp rax, rcx
{disp32} jb .Lpair_to_f_b
cvtsi2sd xmm1, eax
.Lpair_to_f_b:
.Lpair_to_f:
# op box_wide
mov rcx, 131072
shl rcx, 32
movq rax, xmm0
add rax, rcx
# op box_num
cvttsd2si r11d, xmm0
cvtsi2sd xmm2, r11d
ucomisd xmm0, xmm2
{disp32} jp .Lbox_num_nan
{disp32} je .Lbox_num_zero
.Lbox_num_double:
mov rcx, 131072
shl rcx, 32
movq rax, xmm0
add rax, rcx
{disp32} jmp .Lbox_num
.Lbox_num_zero:
test r11d, r11d
{disp32} jne .Lbox_num_int
movq rcx, xmm0
test rcx, rcx
{disp32} jne .Lbox_num_double
.Lbox_num_int:
mov rax, -131072
shl rax, 32
or rax, r11
{disp32} jmp .Lbox_num
.Lbox_num_nan:
mov rax, 0x7ffa0000
shl rax, 32
{disp32} jmp .Lbox_num
.Lbox_num:
# op rem32
mov r11d, eax
mov eax, r10d
xor edx, edx
idiv r11d
mov r11d, edx
mov rax, -131072
shl rax, 32
or rax, r11
# op rem32_acc
mov r11d, r8d
xor edx, edx
idiv r11d
mov r11d, edx
mov rax, -131072
shl rax, 32
or rax, r11
# op div32
xorps xmm0, xmm0
cvtsi2sd xmm0, r10d
xorps xmm1, xmm1
cvtsi2sd xmm1, eax
divsd xmm0, xmm1
cvttsd2si r11d, xmm0
cvtsi2sd xmm2, r11d
ucomisd xmm0, xmm2
{disp32} jp .Ldiv32
{disp32} jne .Ldiv32
test r11d, r11d
{disp32} jne .Ldiv32_int
movq rcx, xmm0
test rcx, rcx
{disp32} jne .Ldiv32
.Ldiv32_int:
mov rax, -131072
shl rax, 32
or rax, r11
.Ldiv32:
# op tst32_imm
test r10d, 16
# op tst32_imm_long
test r10d, 5
# op kind_below
movzx r11, byte ptr [rax + 5]
cmp r11, 16
{disp32} jb .Lkind_below
.Lkind_below:
# op add_off
add r10, rdx

# op lea_slot
lea r8, [r13 + 112]
# op lea_slot_far
lea r8, [r13 + 4800]
# op ld_pair
mov r8, qword ptr [r13 - 64]
mov r10, qword ptr [r13 - 56]
# op ld_pair_base
mov r10, qword ptr [r8 - 56]
mov r8, qword ptr [r8 - 64]
# op ld_pair_far
mov r10, qword ptr [r13 + 1024]
mov r9, qword ptr [r13 + 1032]
# op ld_pair_far_base
mov r10, qword ptr [r8 + 1032]
mov r8, qword ptr [r8 + 1024]
# op st_pair
mov qword ptr [r8 - 88], r9
mov qword ptr [r8 - 80], r10
# op st_pair_far
mov qword ptr [r8 - 520], r9
mov qword ptr [r8 - 512], r10
# op call_site
mov ecx, 11
mov edx, 0xfb000028
call .Lcall_site
.Lcall_site:
# op tail_site
mov ecx, 11
{disp32} jmp qword ptr [r15 + 2400]
# op to_site
mov r9, qword ptr [r13 - 32]
btc r9, 49
mov r14, qword ptr [r9 + 24]
lea r11, [r10 + 6]
push r11
ret
# op leave_t_far
mov rcx, rax
mov rsi, r10
mov rdx, r8
mov rdi, r15
movzx r11, byte ptr [rsi]
shl r11, 3
add r11, rdi
mov r11, qword ptr [r11]
add rsp, 8
pop r15
pop r14
pop r13
pop rbp
jmp r11

# The characters, for-in and the steps by opcode. A key is an int32 Value: its low half counts.
# op ld_kind
movzx r9, byte ptr [r8 + 5]
sub r9, 34
# op ld_kind_first
movzx r9, byte ptr [r8 + 5]
# op view_ld_u8
mov r11d, eax
movzx r11d, byte ptr [r10 + r11]
mov rax, -131072
shl rax, 32
or rax, r11
# op view_ld_u16
mov r11d, eax
movzx r11d, word ptr [r10 + 2*r11]
mov rax, -131072
shl rax, 32
or rax, r11
# op view_ld_at
mov r11d, eax
movzx r11d, byte ptr [r10 + r11 + 16]
mov rax, -131072
shl rax, 32
or rax, r11
# op inc_slot
add qword ptr [r13 + 32], 1
# op inc_slot_far
add qword ptr [r13 + 1600], 1
# op step_stub
mov rcx, rax
mov rdi, r15
mov rsi, r13
mov r11, qword ptr [r15 + 2424]
{disp32} jmp qword ptr [r11 + 136]

# The other forms of a site, and the registers of a new frame.
# op resume_point_data
sti
{disp8} nop dword ptr [rax + rax]
# op call_site_known
mov edx, 0xfb000028
call .Lcall_site_known
.Lcall_site_known:
# op tail_site_known
{disp32} jmp qword ptr [r15 + 2400]
# op untag_native_fp
mov r13, r8
btc r13, 49
# op fill_0
# op fill_1
mov qword ptr [r13], rax
# op fill_2
mov qword ptr [r13], rax
mov qword ptr [r13 + 8], rax
# op fill_3
mov qword ptr [r13], rax
mov qword ptr [r13 + 8], rax
mov qword ptr [r13 + 16], rax
# op fill_4
movq xmm2, rax
punpcklqdq xmm2, xmm2
{disp8} movups xmmword ptr [r13], xmm2
movups xmmword ptr [r13 + 16], xmm2
# op fill_6
movq xmm2, rax
punpcklqdq xmm2, xmm2
{disp8} movups xmmword ptr [r13], xmm2
movups xmmword ptr [r13 + 16], xmm2
movups xmmword ptr [r13 + 32], xmm2
# op fill_11
movq xmm2, rax
punpcklqdq xmm2, xmm2
{disp8} movups xmmword ptr [r13], xmm2
movups xmmword ptr [r13 + 16], xmm2
movups xmmword ptr [r13 + 32], xmm2
movups xmmword ptr [r13 + 48], xmm2
movups xmmword ptr [r13 + 64], xmm2
movups xmmword ptr [r13 + 80], xmm2
# op fill_97
movq xmm2, rax
punpcklqdq xmm2, xmm2
mov r11, r13
lea rcx, [r13 + 776]
.Lfill_97:
movups xmmword ptr [r11], xmm2
movups xmmword ptr [r11 + 16], xmm2
add r11, 32
cmp r11, rcx
{disp32} jb .Lfill_97
