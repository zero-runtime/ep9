# The llvm-mc input of the ep9_masm x86-64 encoder golden (H38 R8). One instruction per line,
# in the order of the cases of src/enc/x64.rs. scripts/masm-golden.sh makes x64-enc.txt from
# this file. A rel32 to "ext" (an undefined symbol) is the 0 field of a relocated branch; a
# label on the line of its own branch gives a distance; {disp32} forces the rel32 or disp32
# form that the encoder writes (llvm-mc picks a rel8 or disp8 without it).
.intel_syntax noprefix
push rbp
push rax
push r12
push r15
pop rbp
pop rdi
pop r13
pop r15
mov rbp, rsp
mov rsp, rbp
mov r13, rdi
mov rax, r8
mov r15, r14
mov rax, qword ptr [rbp - 8]
mov rax, qword ptr [rbp]
mov rax, qword ptr [r13]
mov rax, qword ptr [r13 + 0x7f]
mov rax, qword ptr [rsp]
mov rcx, qword ptr [rsp + 8]
mov rax, qword ptr [r12 + 16]
mov r11, qword ptr [rcx + 0x1000]
mov r9, qword ptr [rax - 0x80]
mov r9, qword ptr [rax + 0x80]
mov r8, qword ptr [r15 - 0x81]
mov rdx, qword ptr [rbx]
mov qword ptr [r13 - 8], rax
mov qword ptr [rsp + 8], r10
mov qword ptr [rbx], rcx
mov qword ptr [r12], r12
mov qword ptr [rbp + 0x12345678], rsi
{disp32} mov r11, qword ptr [r15 + 8]
{disp32} mov r11, qword ptr [r15]
{disp32} mov rax, qword ptr [r12]
{disp32} mov rcx, qword ptr [rsp + 0x7fffffff]
{disp32} mov r10, qword ptr [rbp - 0x100]
{disp32} mov rdi, qword ptr [r13 - 0x80000000]
mov rax, 5
mov r10, -1
mov rcx, 0x7fffffff
mov r15, -0x80000000
mov eax, 5
mov edi, 0
mov r8d, 0xffffffff
mov r15d, 0x12345678
lea rsp, [rbp - 8]
lea rax, [r12 + 0x100]
lea r11, [rsp]
lea rdi, [r13]
add rax, rcx
add r8, r9
sub r8, r9
sub rsp, rax
and rdx, r15
or rax, rax
xor r12, rbx
cmp rsi, rdi
cmp r13, r14
test rax, rcx
test r9, rcx
add rax, 5
add rax, 0x12345
add rcx, 0x12345
add r15, -0x80
add rax, -0x81
sub rsp, 8
sub rax, 0x1000
sub r12, 0x80
and rcx, -1
and rax, 0x12345
and r9, 0x7fffffff
or r8, 1
or rax, 0x100
xor rax, -0x80
xor r10, 0x1000
cmp rax, 0x7fffffff
cmp r15, -0x81
cmp rbx, 0
cmp rax, 1
shl rax, 1
shl r11, 3
shl rcx, 0
shl rdx, 63
shr rax, 63
shr r9, 1
sar r11, 63
sar rcx, 1
sar rax, 32
j0: {disp32} jmp j0 + 0x100
j1: {disp32} jmp j1 - 0x1000
j2: {disp32} jmp j2 + 5
j3: {disp32} jmp j3 + 0x80000004
j4: {disp32} jmp j4 - 0x7ffffffb
jmp ext
jo ext
jno ext
jb ext
jae ext
je ext
jne ext
jbe ext
ja ext
js ext
jns ext
jp ext
jnp ext
jl ext
jge ext
jle ext
jg ext
cc0: {disp32} je cc0 - 0x80
cc1: {disp32} jne cc1 + 0x1006
cc2: {disp32} jl cc2 + 6
c0: call c0 + 0x12345
c1: call c1 - 0x10
call ext
call r11
call rax
call r8
jmp rax
jmp r10
jmp r15
ret
nop
int3
ud2
lea rcx, [rip + 0x10]
lea rax, [rip - 0x80]
lea r11, [rip + 0x7fffffff]
lea r9, [rip]
movzx r11, byte ptr [rsi]
movzx rax, byte ptr [r13 + 8]
movzx rcx, byte ptr [rsp + 0x100]
movzx r12, byte ptr [r12 - 1]
sti
endbr64
movq xmm0, r11
movq xmm2, rax
movq rcx, xmm0
movq r11, xmm1
movq r8, xmm9
cvtsi2sd xmm0, r10d
cvtsi2sd xmm1, eax
cvttsd2si r11d, xmm0
cvttsd2si ecx, xmm2
addsd xmm0, xmm1
mulsd xmm1, xmm0
subsd xmm0, xmm1
divsd xmm2, xmm1
addsd xmm8, xmm1
movapd xmm2, xmm0
ucomisd xmm0, xmm1
ucomisd xmm0, xmm0
imul r11d, eax
imul eax, ecx
imul ecx, r10d
# the short forms of T1 (S6 head 3b)
mov eax, r9d
mov ecx, edx
add r11d, eax
add ecx, edx
sub eax, r8d
cmp eax, ecx
cmp r9d, r10d
test eax, eax
test r8d, ecx
bt eax, ecx
bt r11d, r9d
add eax, 0x12345
add r9d, -1
add ecx, -0x80000000
and ecx, 15
and r10d, 0x1000
cmp eax, 7
cmp eax, 0x100
cmp r11d, 0x7fffffff
test eax, 2
test r9d, 0x10000
test edx, 1
shl eax, 1
shl r11d, 31
shr ecx, 4
shr r9d, 1
sar eax, 0
sar r10d, 12
mov rax, qword ptr [rcx + rdx]
mov r11, qword ptr [r13 + r9*8]
mov rax, qword ptr [rbp + rax*4 - 8]
mov rcx, qword ptr [rsp + r12*2 + 0x100]
mov qword ptr [r10 + r11], rax
mov qword ptr [rax + rcx*8 + 16], r8
lea rax, [rcx + r9*8 + 24]
mov eax, dword ptr [rcx + 4]
mov r11d, dword ptr [r12]
mov ecx, dword ptr [r13 + 0x100]
rol rcx, 15
rol r9, 1
btc r10, 49
btc rax, 63
movzx edx, byte ptr [r8 + r9]
movzx edx, byte ptr [r8 + r9 - 1]
movzx r12d, byte ptr [rcx + rdx]
movzx eax, byte ptr [r13 + rax + 0x100]
movzx edx, word ptr [r8 + r9*2 + 6]
movzx ecx, word ptr [rbp + rcx*2]
mov edx, dword ptr [r8 + r9 + 4]
mov eax, dword ptr [rcx + rdx*2]
mov r15d, dword ptr [rsp + r12*4 - 0x81]
cmp byte ptr [rax + rcx], 0
cmp byte ptr [r13 + r9 + 8], -1
mov dword ptr [r10], eax
mov dword ptr [r11 + 0x100], r9d
mov dword ptr [rsp + 4], ecx
mov dword ptr [rbp], ecx
mov dword ptr [r11 + 8], -1
mov dword ptr [rcx], 0x12345678
mov qword ptr [r11 + 8], -1
mov qword ptr [rax], 0x7fffffff
cmp r10, qword ptr [rbx + 40]
cmp rax, qword ptr [r12]
cmp r9d, dword ptr [r10 - 4]
cmp ecx, dword ptr [rbx]
cmp dword ptr [r11 + 0x80], 5
cmp dword ptr [rcx + 4], 0x1000
add dword ptr [r11 + 16], 1
add dword ptr [rbx], -0x81
cvtsi2sd xmm0, r11
cvtsi2sd xmm2, rax
sub qword ptr [r15 + 64], 1
sub qword ptr [rbx + 0x80], -128
rex64 jmp rax
rex64 jmp rdi
