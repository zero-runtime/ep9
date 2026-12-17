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
mov rax, -131072
shl rax, 32
mov r11d, 5
or rax, r11
# op mov_imm_int32_neg
mov r10, -131072
shl r10, 32
mov r11d, 0xffffffff
or r10, r11
# op untag_native
mov rcx, 131072
shl rcx, 32
xor r10, rcx
# op add_imm_small
add r8, 7
# op add_imm_big
add r8, 70000
# op is_int32
mov rcx, -131072
shl rcx, 32
cmp rax, rcx
{disp32} jb .Lis_int32
.Lis_int32:
# op add32_ovf
mov r11, r10
shl r11, 32
mov rcx, rax
shl rcx, 32
add r11, rcx
{disp32} jo .Ladd32_ovf
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Ladd32_ovf:
# op add32_imm_ovf
mov r11, rax
shl r11, 32
mov rcx, 1
shl rcx, 32
add r11, rcx
{disp32} jo .Ladd32_imm_ovf
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Ladd32_imm_ovf:
# op add32_imm_ovf_neg
mov r11, rax
shl r11, 32
mov rcx, -3
shl rcx, 32
add r11, rcx
{disp32} jo .Ladd32_imm_ovf_neg
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Ladd32_imm_ovf_neg:
# op cmp32
mov r11, r10
shl r11, 32
mov rcx, rax
shl rcx, 32
cmp r11, rcx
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
# op marker
sti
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
mov r11, r10
add r11, r9
mov rax, qword ptr [r11]
# op ld_ic
{disp32} mov r8, qword ptr [r14 + 48]
# op ld_ic_last
{disp32} mov r9, qword ptr [r14 + 32760]
# op is_cell
mov rcx, -131072
shl rcx, 32
mov r11d, 3
or rcx, r11
test r10, rcx
{disp32} jne .Lis_cell
.Lis_cell:
# op jz32
mov r11, r9
shl r11, 32
{disp32} je .Ljz32
.Ljz32:
# op smi_field
mov r11, r8
and r11, 15
mov r9, r8
shl r9, 32
shr r9, 36
cmp r11, 1
{disp32} je .Lsmi_field_in
cmp r11, 2
{disp32} jne .Lsmi_field
mov r10, rax
.Lsmi_field_in:
mov rax, r10
.Lsmi_field:
# op sub32_ovf
mov r11, r10
shl r11, 32
mov rcx, rax
shl rcx, 32
sub r11, rcx
{disp32} jo .Lsub32_ovf
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Lsub32_ovf:
# op bit32_and
and rax, r10
# op bit32_or
or rax, r10
# op bit32_xor
xor rax, r10
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op bit32_or_other
mov r8, r10
or r8, rax
# op bit32_imm_and
and rax, 7
mov rcx, -131072
shl rcx, 32
or rax, rcx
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
mov r11, rax
shl r11, 34
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op shl32_imm_tag_low
mov r11, rax
shl r11, 34
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
mov r11d, 2
or rcx, r11
or rax, rcx
# op sar32_imm
mov r11, rax
shl r11, 32
sar r11, 3
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op sar32_imm_zero
mov r11, rax
shl r11, 32
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op shr32_imm
mov r11, rax
shl r11, 32
shr r11, 31
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op shr32_imm_zero
mov r11, rax
shl r11, 32
cmp r11, 0
{disp32} jl .Lshr32_imm_zero
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Lshr32_imm_zero:
# op mov_keep
mov rax, 10
# op is_kind
movzx r11, byte ptr [r10 + 1]
cmp r11, 26
{disp32} jne .Lis_kind
.Lis_kind:
# op ld_elem
mov r11, rax
shl r11, 32
shr r11, 29
add r11, r10
mov r8, [r11 + 16]
# op st_elem
mov r11, r8
shl r11, 32
shr r11, 29
add r11, r10
mov [r11 + 16], rax
# op jz_bit
mov r11, r8
and r11, 4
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
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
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
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Lmul32:
# op is_cell_long
mov rcx, -131072
shl rcx, 32
mov r11d, 2
or rcx, r11
test r10, rcx
{disp32} jne .Lis_cell_long
.Lis_cell_long:
# op add32_imm_ovf_big
mov r11, rax
shl r11, 32
mov rcx, 70000
shl rcx, 32
add r11, rcx
{disp32} jo .Ladd32_imm_ovf_big
shr r11, 32
mov rax, r11
mov rcx, -131072
shl rcx, 32
or rax, rcx
.Ladd32_imm_ovf_big:
# op bit32_imm_and_all
and rax, -1
# op bit32_imm_and_long
and rax, 5
mov rcx, -131072
shl rcx, 32
or rax, rcx
# op sar32_imm_zero_move
mov r11, rax
shl r11, 32
shr r11, 32
mov r10, r11
mov rcx, -131072
shl rcx, 32
or r10, rcx
# op shr32_imm_zero_move
mov r11, rax
shl r11, 32
cmp r11, 0
{disp32} jl .Lshr32_imm_zero_move
shr r11, 32
mov r10, r11
mov rcx, -131072
shl rcx, 32
or r10, rcx
.Lshr32_imm_zero_move:
# op is_int32_pair
mov rcx, -131072
shl rcx, 32
cmp r10, rcx
{disp32} jb .Lis_int32_pair
mov rcx, -131072
shl rcx, 32
cmp rax, rcx
{disp32} jb .Lis_int32_pair
.Lis_int32_pair:
# op smi_off
mov rcx, -131072
shl rcx, 32
cmp r8, rcx
{disp32} jb .Lsmi_off
mov r9d, r8d
mov r11, r9
and r11, 15
cmp r11, 1
{disp32} jne .Lsmi_off
shr r9, 4
.Lsmi_off:
# op smi_off_out
mov rcx, -131072
shl rcx, 32
cmp r8, rcx
{disp32} jb .Lsmi_off_out
mov r9d, r8d
mov r11, r9
and r11, 15
cmp r11, 2
{disp32} jne .Lsmi_off_out
shr r9, 4
.Lsmi_off_out:
# op ld_off
mov rax, qword ptr [r10 + r9]
# op ld_off_at
mov r8, qword ptr [r10 + r9 + 8]
# op cmp32_imm
cmp r9d, 7
# op cmp32_imm_big
cmp r9d, 70000
