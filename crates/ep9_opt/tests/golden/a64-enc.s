// One instruction for each line, in the order of the cases of tests/enc.rs.
csel x0, x1, x2, eq
csel x15, x30, x9, vs
cset w0, eq
cset w17, lt
cset w9, mi
lsl w0, w1, w2
lsl x0, x1, x2
lsl x17, x17, x9
asr w15, w14, w13
sdiv w0, w1, w2
msub w0, w1, w2, w3
msub w16, w17, w15, w30
mul w0, w1, w2
neg w0, w1
negs w9, w10
mov w0, w1
and w0, w1, w2
orr w0, w1, w2
eor w10, w11, w12
ldr w0, [x1]
ldr w9, [x16, #16380]
ldr w9, [sp, #4]
str w0, [x1, #8]
ldr x0, [x1, w2, uxtw #3]
str x15, [x16, w17, uxtw #3]
ldr d0, [x1]
ldr d31, [sp, #32760]
str d16, [x26, #40]
ldur d1, [x26, #-72]
stur d23, [x26, #-256]
ldur d2, [x0, #255]
ldr d0, [x1, w2, uxtw #3]
str d17, [x16, w3, uxtw #3]
stp d0, d1, [sp]
stp d22, d23, [sp, #112]
stp d2, d3, [x9, #-512]
dup v2.2d, x0
stp q2, q2, [x26]
stp q2, q2, [x26, #1008]
stp q2, q2, [x12], #32
str q2, [x26, #1024]
ret x9
fneg d0, d1
fmov d30, d7
fcmp d5, #0.0
fcvtzs x0, d1
fcvtzs x16, d31
sxtw x0, w1
ldr x0, #0
ldr x17, #0
fsqrt d0, d1
fabs d31, d2
frintm d0, d17
frintp d30, d3
frintz d4, d5
fcvt s31, d1
fcvt d1, s31
fmin d0, d1, d2
fmax d16, d23, d7
clz w0, w1
clz w15, w16
ldrb w0, [x1, w2, uxtw]
ldrsb w15, [x9, w3, uxtw]
ldrh w0, [x1, w2, uxtw #1]
ldrsh w15, [x9, w3, uxtw #1]
ldr w0, [x1, w2, uxtw #2]
ldr s1, [x15, w14, uxtw #2]
strb w0, [x1, w2, uxtw]
strh w15, [x9, w3, uxtw #1]
str w0, [x1, w2, uxtw #2]
str s31, [x15, w14, uxtw #2]
fcvtns w0, d1
fcvtns w15, d23
ucvtf d0, w1
ucvtf d23, w15
udiv x0, x16, x17
umulh x16, x16, x9
add x0, x1, w2, sxtw #3
ldr q31, [x16, #16]
fmul v30.2d, v30.2d, v0.2d
fadd v30.2d, v30.2d, v31.2d
fsub v30.2d, v30.2d, v31.2d
dup v30.2d, v0.d[0]
fcmeq v30.2d, v2.2d, v2.2d
and v30.16b, v30.16b, v31.16b
eor v30.16b, v30.16b, v31.16b
ext v31.16b, v30.16b, v30.16b, #8
uaddlp v31.8h, v31.16b
uadalp v30.4s, v31.8h
uaddlv d30, v30.4s
fmov x16, d30
mov x17, v30.d[1]
umov w16, v30.b[0]
scvtf d30, x16
