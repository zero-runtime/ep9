// The llvm-mc input of the ep9_masm AArch64 encoder golden (H38 R8). One instruction per
// line, in the order of the cases of tests/enc_a64.rs. scripts/masm-golden.sh makes
// a64-enc.txt from this file. A branch to ".+N" or ".-N" is a distance; "." is the 0 field
// of a relocated branch.
movz x0, #0x1234
movz x0, #0xffff, lsl #48
movz xzr, #1, lsl #16
movk x16, #0xbeef, lsl #16
movk x17, #0x1, lsl #32
movn x0, #0
movn x9, #0x8000, lsl #48
mov x0, x1
mov x0, xzr
mov x29, sp
mov sp, x29
mov x28, x0
add x0, x1, #1
add sp, sp, #16
add x0, sp, #4095, lsl #12
sub sp, sp, #4095
sub x26, x29, #72
adds x0, x1, #0
adds xzr, sp, #8
subs x3, x4, #4095
cmp x0, #1
cmp sp, #0x10, lsl #12
add x0, x1, x2
add x0, x1, x2, lsl #3
add x30, xzr, x29, lsr #63
sub x0, x1, x2, asr #1
sub x16, x16, x17
adds x0, x0, x1
subs x5, x6, x7, lsl #63
cmp x0, x1
cmp x0, x1, lsl #2
and x0, x1, x2
and x0, x1, x2, lsr #4
orr x3, x4, x5
orr x0, xzr, x1, asr #3
eor x10, x11, x12
eor x0, x0, x0, lsl #1
ands x0, x1, x2
ands xzr, x1, x2, asr #7
tst x0, x1
tst x28, x27, lsl #32
lsl x0, x1, #3
lsl x0, x1, #63
lsl x0, x1, #0
lsr x0, x1, #1
lsr x0, x1, #63
lsr xzr, x30, #32
asr x0, x1, #1
asr x0, x1, #63
asr x9, x9, #48
ldr x16, [x28]
ldr x16, [x28, #8]
ldr x16, [x28, #32760]
ldr x0, [sp, #16]
ldr xzr, [x1, #24]
str x0, [x29, #8]
str xzr, [sp]
str x30, [x27, #32760]
ldur x0, [x29, #-72]
ldur x1, [x29, #-256]
ldur x2, [sp, #255]
ldur x3, [x4, #-8]
stur x0, [x29, #-72]
stur xzr, [x26, #-16]
stur x5, [sp, #1]
ldp x29, x30, [sp]
ldp x29, x30, [sp], #16
ldp x29, x30, [sp, #-512]!
ldp x0, x1, [x2, #504]
ldp x0, xzr, [sp, #-8]
stp x29, x30, [sp, #-16]!
stp x28, xzr, [sp, #504]
stp x26, x27, [sp], #-512
stp x0, x0, [x1, #8]
stp xzr, xzr, [sp, #-512]
b .
b .+8
b .-4
b .+134217724
b .-134217728
bl .
bl .+0x1000
bl .-134217728
b.eq .
b.ne .+1048572
b.hs .-1048576
b.lo .+8
b.mi .+12
b.pl .-16
b.vs .+20
b.vc .-24
b.hi .+28
b.ls .-32
b.ge .+36
b.lt .-40
b.gt .+44
b.le .-48
b.al .+52
cbz x0, .
cbz x3, .-1048576
cbz xzr, .+1048572
cbnz x0, .
cbnz x28, .+64
tbz x0, #0, .
tbz x0, #3, .+32764
tbz x30, #31, .-4
tbz x1, #32, .+8
tbnz x0, #0, .
tbnz x5, #63, .-32768
tbnz x7, #48, .+32764
br x16
br x17
blr x16
blr x30
ret
bti c
nop
brk #0
brk #0xf000
brk #0xffff
adr x3, .
adr x3, .+8
adr x0, .-4
adr x16, .+1048575
adr x30, .-1048576
adr x1, .+3
udf #0xfb
bti jc
ldrb w16, [x1]
ldrb w0, [sp, #4095]
ldrb w17, [x28, #1]
fmov d0, x17
fmov d31, xzr
fmov x12, d2
fmov x0, d0
scvtf d1, w0
scvtf d2, w17
fcvtzs w17, d0
fcvtzs w0, d2
fadd d0, d1, d2
fsub d2, d0, d1
fmul d0, d0, d1
fdiv d1, d2, d0
fcmp d0, d1
fcmp d2, d2
smull x17, w9, w0
smull x0, w30, wzr
tst x10, #0x4
tst x0, #0x1
tst x9, #0x8000000000000000
tst x9, #0x80000000
// the short forms of T1 (S6 head 3b)
and x0, x1, #0xff
and sp, x30, #0xfffffffffffffff0
orr x0, x1, #0xfffe000000000000
orr x9, xzr, #0x5555555555555555
eor x16, x10, #0xfffe000000000001
eor x3, x4, #0x1c1c1c1c1c1c1c1c
ands x17, x16, #0xfffe00000000000f
ands x0, x1, #0xe001e001e001e001
tst x9, #0xfffe000000000003
tst x28, #0xffffffff
cmp w0, w1
cmp w30, wzr
cmp w9, #4095
cmp wsp, #1, lsl #12
adds w0, w9, w10
adds w0, w9, #7
subs w17, w0, w30
subs w0, w0, #4095, lsl #12
lsl w0, w1, #0
lsl w0, w1, #31
lsr w16, w9, #5
asr w16, w9, #31
lsr w16, w17, w9
add x16, x10, w9, uxtw #3
add x0, sp, w30, uxtw
cbz w0, .
cbz w30, .+1048572
cbnz w16, .-8
ldr x0, [x1, x2]
ldr x16, [sp, x30]
str xzr, [x9, x17]
ldrh w0, [x1]
ldrh w30, [sp, #8190]
ldr w4, [x10, #4]
ldr wzr, [sp, #16380]
str w9, [x7]
str wzr, [x7, #16380]
ldurb w4, [x10, #-1]
ldurb w30, [sp, #255]
ldurh w4, [x10, #-256]
ldur w4, [x10, #3]
ldur w4, [sp, #-4]
ldr w9, [x5, #-4]!
ldr w30, [sp, #255]!
str w9, [x5], #4
str wzr, [sp], #-256
ldrb w4, [x1, x2]
ldrb w30, [sp, xzr]
ldrh w4, [x1, x2, lsl #1]
ldrh w30, [sp, x17, lsl #1]
ldr w4, [x1, x2]
ldr wzr, [sp, x30]
mov w9, w0
add w9, w2, w10
sub w9, w3, w30
add w2, w2, #1
add w9, w2, #4095, lsl #12
sub w2, w2, #4095
and w9, w4, w10
tst w4, w30
and w9, w4, #0x7f
and w9, w4, #0xffdfffdf
and wsp, w30, #0xdfdfdfdf
tst w8, #0xf
tst w30, #0x80000001
ucvtf d1, w0
ucvtf d2, w17
