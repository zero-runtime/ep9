// One instruction for each line, in the order of the cases of tests/enc.rs.
.intel_syntax noprefix
movsd xmm0, qword ptr [rax]
movsd xmm0, qword ptr [rbp]
movsd xmm0, qword ptr [r13 - 72]
movsd xmm0, qword ptr [rsp + 8]
movsd xmm0, qword ptr [r12]
movsd xmm0, qword ptr [r8 + 4096]
movsd xmm0, qword ptr [rax + 8*rcx + 16]
movsd xmm0, qword ptr [r13 + 8*r9]
movsd xmm0, qword ptr [r8 + 8*r10 - 8]
movsd xmm0, qword ptr [rbp + 8*rax + 1024]
movsd xmm0, qword ptr [r12 + 8*r15 + 16]
movsd qword ptr [r13 + 40], xmm13
mov r9, qword ptr [r13 + 40]
mov qword ptr [r13 + 40], rsi
mov dword ptr [r13 + 40], r10d
movsd qword ptr [r11 + 8*rdx + 16], xmm13
mov r9, qword ptr [r11 + 8*rdx + 16]
mov qword ptr [r11 + 8*rdx + 16], rsi
mov dword ptr [r11 + 8*rdx + 16], r10d
mov dword ptr [rax + 8], ecx
cmp ecx, dword ptr [rax + 24]
cmp r8d, dword ptr [r11 + 8]
cmp byte ptr [rax + 4], 21
cmp byte ptr [r11 + 4], 200
movups xmmword ptr [r13], xmm2
movups xmmword ptr [r11 + 16], xmm2
movups xmmword ptr [r13 + 256], xmm2
punpcklqdq xmm2, xmm2
xorpd xmm0, xmm0
xorpd xmm14, xmm3
cvttsd2si rax, xmm1
cvttsd2si r11, xmm15
sete al
setl sil
setnp r10b
movzx eax, al
movzx ecx, dil
movzx r9d, r10b
cmove rax, rcx
cmovg r8, r15
shl eax, cl
shr r8d, cl
sar esi, cl
idiv ecx
idiv r10d
neg eax
neg r9d
movsxd rax, ecx
movsxd r11, r8d
movabs rax, 0x1122334455667788
movabs r11, 0xfffe000000000000
bts rax, rcx
bts r11, r8
and eax, ecx
or r8d, esi
xor ecx, r9d
or eax, 1
or eax, 1000
sub ecx, 1
sub r8d, 4096
xor edx, -1
xor r10d, 65536
imul eax, ecx, 3
imul r8d, r9d, 1000
cdq
mov qword ptr [r13 - 24], 7
mov qword ptr [r12 + 8], -1
mov qword ptr [rsp + 8*r11 + 384], 65536
cmp r11b, byte ptr [rax + 4]
cmp r15b, byte ptr [r12]
cmp al, byte ptr [rbp + 8*rcx + 128]
sqrtsd xmm0, xmm1
sqrtsd xmm8, xmm3
andpd xmm2, xmm15
orpd xmm15, xmm14
minsd xmm15, xmm0
maxsd xmm1, xmm9
cvtsi2sd xmm15, r11
cvtsd2ss xmm15, xmm2
cvtss2sd xmm2, xmm15
bsr r11, r11
bsr rax, rcx
movzx eax, byte ptr [rcx + r11]
movsx r9d, byte ptr [rbp + r11]
movzx esi, word ptr [r8 + 2*r11]
movsx r10d, word ptr [r13 + 2*rcx]
mov edx, dword ptr [rsi + 4*r11]
mov byte ptr [rax + r11], cl
mov byte ptr [rax + rcx], sil
mov byte ptr [r9 + r11], r10b
mov word ptr [rax + 2*r11], di
mov word ptr [r9 + 2*r11], r8w
mov dword ptr [rdi + 4*r11], r8d
movss xmm0, dword ptr [rax + 4*r11]
movss dword ptr [r9 + 4*r11], xmm15
movsd xmm3, qword ptr [rdx + 8*r11]
cvtsd2si eax, xmm15
cvtsd2si r9d, xmm1
mul r10
div r11
movupd xmm0, xmmword ptr [rax + 8*rcx]
movupd xmm8, xmmword ptr [r9 + 8*r11 + 16]
movupd xmmword ptr [r9 + 8*r11 + 16], xmm8
movapd xmm14, xmm0
mulpd xmm14, xmm12
addpd xmm14, xmm12
subpd xmm14, xmm12
unpcklpd xmm14, xmm14
cmpunordpd xmm14, xmm0
movmskpd r11d, xmm14
movdqu xmm14, xmmword ptr [rax]
pxor xmm14, xmm15
psadbw xmm14, xmm15
paddq xmm14, xmm15
pshufd xmm14, xmm15, 78
psrldq xmm14, 8
movd r11d, xmm14
movq r11, xmm14
