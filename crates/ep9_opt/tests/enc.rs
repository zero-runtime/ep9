//! The encodings that `ep9_masm` lacks, against `llvm-mc`. Case i has the text of instruction line i of
//! `golden/<arch>-enc.s` and the bytes of data line i of `golden/<arch>-enc.txt`. The bytes of the `.txt`
//! files come from `llvm-mc` and never from this crate: `EP9_BLESS=1` writes them.
//!
//! The compare with the golden bytes always runs. The compare with the tool runs where there is one: in
//! `$LLVM_BIN`, in the path, or in the prefix that `brew` names.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ep9_opt::mach::{Fp, Gp};

const fn g(n: u8) -> Gp {
    Gp(n)
}

const fn d(n: u8) -> Fp {
    Fp(n)
}

fn a64() -> Vec<(&'static str, Vec<u8>)> {
    use ep9_masm::enc::a64::Cond;
    use ep9_opt::mach::enc_a64::*;
    const SP: Gp = Gp(31);
    let cases = [
        ("csel x0, x1, x2, eq", csel(g(0), g(1), g(2), Cond::Eq)),
        ("csel x15, x30, x9, vs", csel(g(15), g(30), g(9), Cond::Vs)),
        ("cset w0, eq", cset_w(g(0), Cond::Eq)),
        ("cset w17, lt", cset_w(g(17), Cond::Lt)),
        ("cset w9, mi", cset_w(g(9), Cond::Mi)),
        ("lsl w0, w1, w2", lslv_w(g(0), g(1), g(2))),
        ("lsl x0, x1, x2", lslv(g(0), g(1), g(2))),
        ("lsl x17, x17, x9", lslv(g(17), g(17), g(9))),
        ("asr w15, w14, w13", asrv_w(g(15), g(14), g(13))),
        ("sdiv w0, w1, w2", sdiv_w(g(0), g(1), g(2))),
        ("msub w0, w1, w2, w3", msub_w(g(0), g(1), g(2), g(3))),
        (
            "msub w16, w17, w15, w30",
            msub_w(g(16), g(17), g(15), g(30)),
        ),
        ("mul w0, w1, w2", mul_w(g(0), g(1), g(2))),
        ("neg w0, w1", neg_w(g(0), g(1))),
        ("negs w9, w10", negs_w(g(9), g(10))),
        ("mov w0, w1", mov_w(g(0), g(1))),
        ("and w0, w1, w2", and_w(g(0), g(1), g(2))),
        ("orr w0, w1, w2", orr_w(g(0), g(1), g(2))),
        ("eor w10, w11, w12", eor_w(g(10), g(11), g(12))),
        ("ldr w0, [x1]", ldr_w(g(0), g(1), 0)),
        ("ldr w9, [x16, #16380]", ldr_w(g(9), g(16), 16380)),
        ("ldr w9, [sp, #4]", ldr_w(g(9), SP, 4)),
        ("str w0, [x1, #8]", str_w(g(0), g(1), 8)),
        ("ldr x0, [x1, w2, uxtw #3]", ldr_uxtw(g(0), g(1), g(2))),
        (
            "str x15, [x16, w17, uxtw #3]",
            str_uxtw(g(15), g(16), g(17)),
        ),
        ("ldr d0, [x1]", ldr_d(d(0), g(1), 0)),
        ("ldr d31, [sp, #32760]", ldr_d(d(31), SP, 32760)),
        ("str d16, [x26, #40]", str_d(d(16), g(26), 40)),
        ("ldur d1, [x26, #-72]", ldur_d(d(1), g(26), -72)),
        ("stur d23, [x26, #-256]", stur_d(d(23), g(26), -256)),
        ("ldur d2, [x0, #255]", ldur_d(d(2), g(0), 255)),
        ("ldr d0, [x1, w2, uxtw #3]", ldr_d_uxtw(d(0), g(1), g(2))),
        (
            "str d17, [x16, w3, uxtw #3]",
            str_d_uxtw(d(17), g(16), g(3)),
        ),
        ("stp d0, d1, [sp]", stp_d(d(0), d(1), SP, 0)),
        ("stp d22, d23, [sp, #112]", stp_d(d(22), d(23), SP, 112)),
        ("stp d2, d3, [x9, #-512]", stp_d(d(2), d(3), g(9), -512)),
        ("dup v2.2d, x0", dup_2d(d(2), g(0))),
        ("stp q2, q2, [x26]", stp_q(d(2), g(26), 0)),
        ("stp q2, q2, [x26, #1008]", stp_q(d(2), g(26), 1008)),
        ("stp q2, q2, [x12], #32", stp_q_post(d(2), g(12))),
        ("str q2, [x26, #1024]", str_q(d(2), g(26), 1024)),
        ("ret x9", ret_to(g(9))),
        ("fneg d0, d1", fneg(d(0), d(1))),
        ("fmov d30, d7", fmov(d(30), d(7))),
        ("fcmp d5, #0.0", fcmp_zero(d(5))),
        ("fcvtzs x0, d1", fcvtzs_x(g(0), d(1))),
        ("fcvtzs x16, d31", fcvtzs_x(g(16), d(31))),
        ("sxtw x0, w1", sxtw(g(0), g(1))),
        ("ldr x0, #0", ldr_literal(g(0))),
        ("ldr x17, #0", ldr_literal(g(17))),
        ("fsqrt d0, d1", fsqrt(d(0), d(1))),
        ("fabs d31, d2", fabs(d(31), d(2))),
        ("frintm d0, d17", frintm(d(0), d(17))),
        ("frintp d30, d3", frintp(d(30), d(3))),
        ("frintz d4, d5", frintz(d(4), d(5))),
        ("fcvt s31, d1", fcvt_sd(d(31), d(1))),
        ("fcvt d1, s31", fcvt_ds(d(1), d(31))),
        ("fmin d0, d1, d2", fmin(d(0), d(1), d(2))),
        ("fmax d16, d23, d7", fmax(d(16), d(23), d(7))),
        ("clz w0, w1", clz_w(g(0), g(1))),
        ("clz w15, w16", clz_w(g(15), g(16))),
        ("ldrb w0, [x1, w2, uxtw]", ldrb_uxtw(g(0), g(1), g(2))),
        ("ldrsb w15, [x9, w3, uxtw]", ldrsb_uxtw(g(15), g(9), g(3))),
        ("ldrh w0, [x1, w2, uxtw #1]", ldrh_uxtw(g(0), g(1), g(2))),
        (
            "ldrsh w15, [x9, w3, uxtw #1]",
            ldrsh_uxtw(g(15), g(9), g(3)),
        ),
        ("ldr w0, [x1, w2, uxtw #2]", ldr_w_uxtw(g(0), g(1), g(2))),
        (
            "ldr s1, [x15, w14, uxtw #2]",
            ldr_s_uxtw(d(1), g(15), g(14)),
        ),
        ("strb w0, [x1, w2, uxtw]", strb_uxtw(g(0), g(1), g(2))),
        ("strh w15, [x9, w3, uxtw #1]", strh_uxtw(g(15), g(9), g(3))),
        ("str w0, [x1, w2, uxtw #2]", str_w_uxtw(g(0), g(1), g(2))),
        (
            "str s31, [x15, w14, uxtw #2]",
            str_s_uxtw(d(31), g(15), g(14)),
        ),
        ("fcvtns w0, d1", fcvtns_w(g(0), d(1))),
        ("fcvtns w15, d23", fcvtns_w(g(15), d(23))),
        ("ucvtf d0, w1", ucvtf_dw(d(0), g(1))),
        ("ucvtf d23, w15", ucvtf_dw(d(23), g(15))),
        ("udiv x0, x16, x17", udiv(g(0), g(16), g(17))),
        ("umulh x16, x16, x9", umulh(g(16), g(16), g(9))),
        ("add x0, x1, w2, sxtw #3", add_sxtw(g(0), g(1), g(2), 3)),
        ("ldr q31, [x16, #16]", ldr_q(d(31), g(16), 16)),
        ("fmul v30.2d, v30.2d, v0.2d", fmul_2d(d(30), d(30), d(0))),
        ("fadd v30.2d, v30.2d, v31.2d", fadd_2d(d(30), d(30), d(31))),
        ("fsub v30.2d, v30.2d, v31.2d", fsub_2d(d(30), d(30), d(31))),
        ("dup v30.2d, v0.d[0]", dup_2d_v(d(30), d(0))),
        ("fcmeq v30.2d, v2.2d, v2.2d", fcmeq_2d(d(30), d(2), d(2))),
        (
            "and v30.16b, v30.16b, v31.16b",
            and_16b(d(30), d(30), d(31)),
        ),
        (
            "eor v30.16b, v30.16b, v31.16b",
            eor_16b(d(30), d(30), d(31)),
        ),
        (
            "ext v31.16b, v30.16b, v30.16b, #8",
            ext_16b(d(31), d(30), d(30), 8),
        ),
        ("uaddlp v31.8h, v31.16b", uaddlp_8h(d(31), d(31))),
        ("uadalp v30.4s, v31.8h", uadalp_4s(d(30), d(31))),
        ("uaddlv d30, v30.4s", uaddlv_4s(d(30), d(30))),
        ("fmov x16, d30", fmov_xd(g(16), d(30))),
        ("mov x17, v30.d[1]", umov_d1(g(17), d(30))),
        ("umov w16, v30.b[0]", umov_b0(g(16), d(30))),
        ("scvtf d30, x16", scvtf_dx(d(30), g(16))),
    ];
    cases
        .into_iter()
        .map(|(text, word)| (text, word.expect(text).to_le_bytes().to_vec()))
        .collect()
}

fn x64() -> Vec<(&'static str, Vec<u8>)> {
    use ep9_masm::enc::x64::Cond;
    use ep9_opt::mach::enc_x64::Place::{Base, Index, Scaled};
    use ep9_opt::mach::enc_x64::*;
    let cases = [
        (
            "movsd xmm0, qword ptr [rax]",
            movsd_load(d(0), Base(g(0), 0)),
        ),
        (
            "movsd xmm0, qword ptr [rbp]",
            movsd_load(d(0), Base(g(5), 0)),
        ),
        (
            "movsd xmm0, qword ptr [r13 - 72]",
            movsd_load(d(0), Base(g(13), -72)),
        ),
        (
            "movsd xmm0, qword ptr [rsp + 8]",
            movsd_load(d(0), Base(g(4), 8)),
        ),
        (
            "movsd xmm0, qword ptr [r12]",
            movsd_load(d(0), Base(g(12), 0)),
        ),
        (
            "movsd xmm0, qword ptr [r8 + 4096]",
            movsd_load(d(0), Base(g(8), 4096)),
        ),
        (
            "movsd xmm0, qword ptr [rax + 8*rcx + 16]",
            movsd_load(d(0), Index(g(0), g(1), 16)),
        ),
        (
            "movsd xmm0, qword ptr [r13 + 8*r9]",
            movsd_load(d(0), Index(g(13), g(9), 0)),
        ),
        (
            "movsd xmm0, qword ptr [r8 + 8*r10 - 8]",
            movsd_load(d(0), Index(g(8), g(10), -8)),
        ),
        (
            "movsd xmm0, qword ptr [rbp + 8*rax + 1024]",
            movsd_load(d(0), Index(g(5), g(0), 1024)),
        ),
        (
            "movsd xmm0, qword ptr [r12 + 8*r15 + 16]",
            movsd_load(d(0), Index(g(12), g(15), 16)),
        ),
        (
            "movsd qword ptr [r13 + 40], xmm13",
            movsd_store(Base(g(13), 40), d(13)),
        ),
        (
            "mov r9, qword ptr [r13 + 40]",
            mov_load(g(9), Base(g(13), 40)),
        ),
        (
            "mov qword ptr [r13 + 40], rsi",
            mov_store(Base(g(13), 40), g(6)),
        ),
        (
            "mov dword ptr [r13 + 40], r10d",
            mov_store32(Base(g(13), 40), g(10)),
        ),
        (
            "movsd qword ptr [r11 + 8*rdx + 16], xmm13",
            movsd_store(Index(g(11), g(2), 16), d(13)),
        ),
        (
            "mov r9, qword ptr [r11 + 8*rdx + 16]",
            mov_load(g(9), Index(g(11), g(2), 16)),
        ),
        (
            "mov qword ptr [r11 + 8*rdx + 16], rsi",
            mov_store(Index(g(11), g(2), 16), g(6)),
        ),
        (
            "mov dword ptr [r11 + 8*rdx + 16], r10d",
            mov_store32(Index(g(11), g(2), 16), g(10)),
        ),
        (
            "mov dword ptr [rax + 8], ecx",
            mov_store32(Base(g(0), 8), g(1)),
        ),
        (
            "cmp ecx, dword ptr [rax + 24]",
            cmp_r32_m(g(1), Base(g(0), 24)),
        ),
        (
            "cmp r8d, dword ptr [r11 + 8]",
            cmp_r32_m(g(8), Base(g(11), 8)),
        ),
        ("cmp byte ptr [rax + 4], 21", cmp_m8_imm(Base(g(0), 4), 21)),
        (
            "cmp byte ptr [r11 + 4], 200",
            cmp_m8_imm(Base(g(11), 4), 200),
        ),
        (
            "movups xmmword ptr [r13], xmm2",
            movups_store(Base(g(13), 0), d(2)),
        ),
        (
            "movups xmmword ptr [r11 + 16], xmm2",
            movups_store(Base(g(11), 16), d(2)),
        ),
        (
            "movups xmmword ptr [r13 + 256], xmm2",
            movups_store(Base(g(13), 256), d(2)),
        ),
        ("punpcklqdq xmm2, xmm2", punpcklqdq(d(2), d(2))),
        ("xorpd xmm0, xmm0", xorpd(d(0), d(0))),
        ("xorpd xmm14, xmm3", xorpd(d(14), d(3))),
        ("cvttsd2si rax, xmm1", cvttsd2si_r64(g(0), d(1))),
        ("cvttsd2si r11, xmm15", cvttsd2si_r64(g(11), d(15))),
        ("sete al", setcc(Cond::E, g(0))),
        ("setl sil", setcc(Cond::L, g(6))),
        ("setnp r10b", setcc(Cond::Np, g(10))),
        ("movzx eax, al", movzx_r8(g(0), g(0))),
        ("movzx ecx, dil", movzx_r8(g(1), g(7))),
        ("movzx r9d, r10b", movzx_r8(g(9), g(10))),
        ("cmove rax, rcx", cmovcc(Cond::E, g(0), g(1))),
        ("cmovg r8, r15", cmovcc(Cond::G, g(8), g(15))),
        ("shl eax, cl", shl_cl(g(0))),
        ("shr r8d, cl", shr_cl(g(8))),
        ("sar esi, cl", sar_cl(g(6))),
        ("idiv ecx", idiv_r32(g(1))),
        ("idiv r10d", idiv_r32(g(10))),
        ("neg eax", neg_r32(g(0))),
        ("neg r9d", neg_r32(g(9))),
        ("movsxd rax, ecx", movsxd(g(0), g(1))),
        ("movsxd r11, r8d", movsxd(g(11), g(8))),
        (
            "movabs rax, 0x1122334455667788",
            movabs(g(0), 0x1122_3344_5566_7788),
        ),
        (
            "movabs r11, 0xfffe000000000000",
            movabs(g(11), 0xfffe << 48),
        ),
        ("bts rax, rcx", bts(g(0), g(1))),
        ("bts r11, r8", bts(g(11), g(8))),
        ("and eax, ecx", and_r32(g(0), g(1))),
        ("or r8d, esi", or_r32(g(8), g(6))),
        ("xor ecx, r9d", xor_r32(g(1), g(9))),
        ("or eax, 1", or_r32_ri(g(0), 1)),
        ("or eax, 1000", or_r32_ri(g(0), 1000)),
        ("sub ecx, 1", sub_r32_ri(g(1), 1)),
        ("sub r8d, 4096", sub_r32_ri(g(8), 4096)),
        ("xor edx, -1", xor_r32_ri(g(2), -1)),
        ("xor r10d, 65536", xor_r32_ri(g(10), 65536)),
        ("imul eax, ecx, 3", imul_r32_ri(g(0), g(1), 3)),
        ("imul r8d, r9d, 1000", imul_r32_ri(g(8), g(9), 1000)),
        ("cdq", Ok(cdq())),
        (
            "mov qword ptr [r13 - 24], 7",
            mov_store_imm(Base(g(13), -24), 7),
        ),
        (
            "mov qword ptr [r12 + 8], -1",
            mov_store_imm(Base(g(12), 8), -1),
        ),
        (
            "mov qword ptr [rsp + 8*r11 + 384], 65536",
            mov_store_imm(Index(g(4), g(11), 384), 65536),
        ),
        (
            "cmp r11b, byte ptr [rax + 4]",
            cmp_r8_m(g(11), Base(g(0), 4)),
        ),
        ("cmp r15b, byte ptr [r12]", cmp_r8_m(g(15), Base(g(12), 0))),
        (
            "cmp al, byte ptr [rbp + 8*rcx + 128]",
            cmp_r8_m(g(0), Index(g(5), g(1), 128)),
        ),
        ("sqrtsd xmm0, xmm1", sqrtsd(d(0), d(1))),
        ("sqrtsd xmm8, xmm3", sqrtsd(d(8), d(3))),
        ("andpd xmm2, xmm15", andpd(d(2), d(15))),
        ("orpd xmm15, xmm14", orpd(d(15), d(14))),
        ("minsd xmm15, xmm0", minsd(d(15), d(0))),
        ("maxsd xmm1, xmm9", maxsd(d(1), d(9))),
        ("cvtsi2sd xmm15, r11", cvtsi2sd_r64(d(15), g(11))),
        ("cvtsd2ss xmm15, xmm2", cvtsd2ss(d(15), d(2))),
        ("cvtss2sd xmm2, xmm15", cvtss2sd(d(2), d(15))),
        ("bsr r11, r11", bsr_r64(g(11), g(11))),
        ("bsr rax, rcx", bsr_r64(g(0), g(1))),
        (
            "movzx eax, byte ptr [rcx + r11]",
            movzx_load8(g(0), Scaled(g(1), g(11), 0)),
        ),
        (
            "movsx r9d, byte ptr [rbp + r11]",
            movsx_load8(g(9), Scaled(g(5), g(11), 0)),
        ),
        (
            "movzx esi, word ptr [r8 + 2*r11]",
            movzx_load16(g(6), Scaled(g(8), g(11), 1)),
        ),
        (
            "movsx r10d, word ptr [r13 + 2*rcx]",
            movsx_load16(g(10), Scaled(g(13), g(1), 1)),
        ),
        (
            "mov edx, dword ptr [rsi + 4*r11]",
            mov_load32(g(2), Scaled(g(6), g(11), 2)),
        ),
        (
            "mov byte ptr [rax + r11], cl",
            mov_store8(Scaled(g(0), g(11), 0), g(1)),
        ),
        (
            "mov byte ptr [rax + rcx], sil",
            mov_store8(Scaled(g(0), g(1), 0), g(6)),
        ),
        (
            "mov byte ptr [r9 + r11], r10b",
            mov_store8(Scaled(g(9), g(11), 0), g(10)),
        ),
        (
            "mov word ptr [rax + 2*r11], di",
            mov_store16(Scaled(g(0), g(11), 1), g(7)),
        ),
        (
            "mov word ptr [r9 + 2*r11], r8w",
            mov_store16(Scaled(g(9), g(11), 1), g(8)),
        ),
        (
            "mov dword ptr [rdi + 4*r11], r8d",
            mov_store32(Scaled(g(7), g(11), 2), g(8)),
        ),
        (
            "movss xmm0, dword ptr [rax + 4*r11]",
            movss_load(d(0), Scaled(g(0), g(11), 2)),
        ),
        (
            "movss dword ptr [r9 + 4*r11], xmm15",
            movss_store(Scaled(g(9), g(11), 2), d(15)),
        ),
        (
            "movsd xmm3, qword ptr [rdx + 8*r11]",
            movsd_load(d(3), Scaled(g(2), g(11), 3)),
        ),
        ("cvtsd2si eax, xmm15", cvtsd2si_r32(g(0), d(15))),
        ("cvtsd2si r9d, xmm1", cvtsd2si_r32(g(9), d(1))),
        ("mul r10", mul_r64(g(10))),
        ("div r11", div_r64(g(11))),
        (
            "movupd xmm0, xmmword ptr [rax + 8*rcx]",
            movupd_load(d(0), Index(g(0), g(1), 0)),
        ),
        (
            "movupd xmm8, xmmword ptr [r9 + 8*r11 + 16]",
            movupd_load(d(8), Index(g(9), g(11), 16)),
        ),
        (
            "movupd xmmword ptr [r9 + 8*r11 + 16], xmm8",
            movupd_store(Index(g(9), g(11), 16), d(8)),
        ),
        ("movapd xmm14, xmm0", movapd(d(14), d(0))),
        ("mulpd xmm14, xmm12", mulpd(d(14), d(12))),
        ("addpd xmm14, xmm12", addpd(d(14), d(12))),
        ("subpd xmm14, xmm12", subpd(d(14), d(12))),
        ("unpcklpd xmm14, xmm14", unpcklpd(d(14), d(14))),
        ("cmpunordpd xmm14, xmm0", cmpunordpd(d(14), d(0))),
        ("movmskpd r11d, xmm14", movmskpd(g(11), d(14))),
        (
            "movdqu xmm14, xmmword ptr [rax]",
            movdqu_load(d(14), Base(g(0), 0)),
        ),
        ("pxor xmm14, xmm15", pxor(d(14), d(15))),
        ("psadbw xmm14, xmm15", psadbw(d(14), d(15))),
        ("paddq xmm14, xmm15", paddq(d(14), d(15))),
        ("pshufd xmm14, xmm15, 78", pshufd(d(14), d(15), 78)),
        ("psrldq xmm14, 8", psrldq(d(14), 8)),
        ("movd r11d, xmm14", movd_to_gp(g(11), d(14))),
        ("movq r11, xmm14", movq_to_gp(g(11), d(14))),
    ];
    cases
        .into_iter()
        .map(|(text, code)| (text, code.expect(text).as_bytes().to_vec()))
        .collect()
}

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

/// The instruction lines of a `.s` file.
fn lines(arch: &str) -> Vec<String> {
    let s = std::fs::read_to_string(golden(&format!("{arch}-enc.s"))).expect("the .s file");
    s.lines()
        .filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('.'))
        .map(str::to_string)
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    let bytes: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    bytes.join(" ")
}

fn llvm_mc() -> Option<PathBuf> {
    let runs = |p: &Path| {
        let mut c = Command::new(p);
        c.arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c.status().is_ok_and(|s| s.success())
    };
    let bin = std::env::var_os("LLVM_BIN").map(|d| PathBuf::from(d).join("llvm-mc"));
    let brew = || {
        let out = Command::new("brew")
            .args(["--prefix", "llvm"])
            .output()
            .ok()?;
        let prefix = String::from_utf8(out.stdout).ok()?;
        Some(PathBuf::from(prefix.trim()).join("bin/llvm-mc"))
    };
    bin.into_iter()
        .chain([PathBuf::from("llvm-mc")])
        .find(|p| runs(p))
        .or_else(|| brew().filter(|p| runs(p)))
}

/// The bytes that `llvm-mc` gives for each instruction of a file, as hex.
fn assemble(tool: &Path, arch: &str, file: &Path) -> Vec<String> {
    let triple = match arch {
        "a64" => "aarch64-unknown-linux-gnu",
        _ => "x86_64-unknown-linux-gnu",
    };
    let out = Command::new(tool)
        .args(["-triple", triple, "-show-encoding"])
        .arg(file)
        .output()
        .expect("llvm-mc runs");
    let text = String::from_utf8(out.stdout).expect("text");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines()
        .filter_map(|l| l.split_once("encoding: [")?.1.split_once(']'))
        .map(|(bytes, _)| bytes.replace("0x", "").replace(',', " "))
        .collect()
}

fn check(arch: &str, cases: &[(&str, Vec<u8>)]) {
    let source = lines(arch);
    let texts: Vec<&str> = cases.iter().map(|c| c.0).collect();
    assert_eq!(source, texts, "the .s file and the cases");
    let ours: Vec<String> = cases.iter().map(|c| hex(&c.1)).collect();
    let tool = llvm_mc();
    let file = golden(&format!("{arch}-enc.txt"));
    let assembly = golden(&format!("{arch}-enc.s"));
    if std::env::var_os("EP9_BLESS").is_some() {
        let tool = tool.as_deref().expect("llvm-mc makes the golden bytes");
        let mut text = format!(
            "# The bytes of {arch}-enc.s by llvm-mc (tests/enc.rs, EP9_BLESS=1). Do not edit.\n"
        );
        for line in assemble(tool, arch, &assembly) {
            text += &line;
            text += "\n";
        }
        std::fs::write(&file, text).expect("the golden file");
    }
    let text = std::fs::read_to_string(&file).expect("the golden file");
    let want: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(want.len(), cases.len());
    for ((text, _), (ours, want)) in cases.iter().zip(ours.iter().zip(&want)) {
        assert_eq!(ours, want, "{text}");
    }
    match tool {
        Some(tool) => assert_eq!(assemble(&tool, arch, &assembly), ours, "llvm-mc"),
        None => eprintln!("skip: no llvm-mc for {arch}; the golden bytes are compared"),
    }
}

#[test]
fn a64_forms() {
    check("a64", &a64());
}

#[test]
fn x64_forms() {
    check("x64", &x64());
}

/// Each form with every register in every field, and with each length of a displacement, against the tool
/// alone: there is no golden file for so many lines.
fn sweep(arch: &str, head: &str, cases: Vec<(String, Vec<u8>)>) {
    let Some(tool) = llvm_mc() else {
        eprintln!("skip: no llvm-mc for {arch}");
        return;
    };
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{arch}-sweep.s"));
    let lines: Vec<&str> = cases.iter().map(|c| &c.0[..]).collect();
    std::fs::write(&file, format!("{head}{}\n", lines.join("\n"))).expect("the source");
    let want = assemble(&tool, arch, &file);
    assert_eq!(want.len(), cases.len());
    for ((text, ours), want) in cases.iter().zip(&want) {
        assert_eq!(&hex(ours), want, "{text}");
    }
    eprintln!("{arch}: {} lines", cases.len());
}

#[test]
fn every_operand_a64() {
    use ep9_masm::enc::a64::Cond;
    use ep9_opt::mach::enc_a64::*;
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut put = |text: String, word: Result<u32, Range>| {
        let word = word.unwrap_or_else(|_| panic!("{text}"));
        out.push((text, word.to_le_bytes().to_vec()));
    };
    let conds = [
        (Cond::Eq, "eq"),
        (Cond::Ne, "ne"),
        (Cond::Hs, "hs"),
        (Cond::Lo, "lo"),
        (Cond::Mi, "mi"),
        (Cond::Pl, "pl"),
        (Cond::Vs, "vs"),
        (Cond::Vc, "vc"),
        (Cond::Hi, "hi"),
        (Cond::Ls, "ls"),
        (Cond::Ge, "ge"),
        (Cond::Lt, "lt"),
        (Cond::Gt, "gt"),
        (Cond::Le, "le"),
    ];
    for i in 0..31u8 {
        // Three fields that differ, and each takes each number.
        let (a, b, c) = (i, (i + 7) % 31, (i + 19) % 31);
        let (ga, gb, gc) = (g(a), g(b), g(c));
        let (cond, name) = conds[usize::from(i) % conds.len()];
        put(
            format!("csel x{a}, x{b}, x{c}, {name}"),
            csel(ga, gb, gc, cond),
        );
        put(format!("cset w{a}, {name}"), cset_w(ga, cond));
        type Three = fn(Gp, Gp, Gp) -> Result<u32, Range>;
        let three: [(&str, Three); 7] = [
            ("lsl", lslv_w),
            ("asr", asrv_w),
            ("sdiv", sdiv_w),
            ("mul", mul_w),
            ("and", and_w),
            ("orr", orr_w),
            ("eor", eor_w),
        ];
        for (op, f) in three {
            put(format!("{op} w{a}, w{b}, w{c}"), f(ga, gb, gc));
        }
        put(
            format!("msub w{a}, w{b}, w{c}, w{a}"),
            msub_w(ga, gb, gc, ga),
        );
        put(
            format!("msub w{c}, w{a}, w{b}, w{c}"),
            msub_w(gc, ga, gb, gc),
        );
        put(format!("neg w{a}, w{b}"), neg_w(ga, gb));
        put(format!("negs w{a}, w{b}"), negs_w(ga, gb));
        put(format!("mov w{a}, w{b}"), mov_w(ga, gb));
        put(format!("sxtw x{a}, w{b}"), sxtw(ga, gb));
        put(format!("clz w{a}, w{b}"), clz_w(ga, gb));
        put(format!("ldr x{a}, #0"), ldr_literal(ga));
        put(format!("fcvtzs x{a}, d{b}"), fcvtzs_x(ga, d(b)));
        // The base: x0 to x30, and sp in the place of x18.
        let (base, n) = if b == 18 {
            ("sp".to_string(), g(31))
        } else {
            (format!("x{b}"), gb)
        };
        for at in [0, 4, 8, 256, 16380] {
            put(format!("ldr w{a}, [{base}, #{at}]"), ldr_w(ga, n, at));
            put(format!("str w{a}, [{base}, #{at}]"), str_w(ga, n, at));
        }
        put(
            format!("ldr x{a}, [{base}, w{c}, uxtw #3]"),
            ldr_uxtw(ga, n, gc),
        );
        put(
            format!("str x{a}, [{base}, w{c}, uxtw #3]"),
            str_uxtw(ga, n, gc),
        );
        for k in [i, 31 - i] {
            let v = d(k);
            for at in [0, 8, 256, 32760] {
                put(format!("ldr d{k}, [{base}, #{at}]"), ldr_d(v, n, at));
                put(format!("str d{k}, [{base}, #{at}]"), str_d(v, n, at));
            }
            // An offset that the scaled form has would be written in that form.
            for at in [-256, -8, -1, 1, 255] {
                put(format!("ldur d{k}, [{base}, #{at}]"), ldur_d(v, n, at));
                put(format!("stur d{k}, [{base}, #{at}]"), stur_d(v, n, at));
            }
            put(
                format!("ldr d{k}, [{base}, w{c}, uxtw #3]"),
                ldr_d_uxtw(v, n, gc),
            );
            put(
                format!("str d{k}, [{base}, w{c}, uxtw #3]"),
                str_d_uxtw(v, n, gc),
            );
            for at in [-512, -8, 0, 8, 504] {
                put(
                    format!("stp d{k}, d{a}, [{base}, #{at}]"),
                    stp_d(v, d(a), n, at),
                );
            }
            put(format!("fneg d{k}, d{b}"), fneg(v, d(b)));
            put(format!("fsqrt d{k}, d{b}"), fsqrt(v, d(b)));
            put(format!("fabs d{k}, d{b}"), fabs(v, d(b)));
            put(format!("frintm d{k}, d{b}"), frintm(v, d(b)));
            put(format!("frintp d{k}, d{b}"), frintp(v, d(b)));
            put(format!("frintz d{k}, d{b}"), frintz(v, d(b)));
            put(format!("fcvt s{k}, d{b}"), fcvt_sd(v, d(b)));
            put(format!("fcvt d{k}, s{b}"), fcvt_ds(v, d(b)));
            put(format!("fmin d{k}, d{b}, d{c}"), fmin(v, d(b), d(c)));
            put(format!("fmax d{k}, d{b}, d{c}"), fmax(v, d(b), d(c)));
            put(format!("fmov d{k}, d{b}"), fmov(v, d(b)));
            put(format!("fcmp d{k}, #0.0"), fcmp_zero(v));
        }
    }
    sweep("a64", "", out);
}

const R64: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];
const R32: [&str; 16] = [
    "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "r8d", "r9d", "r10d", "r11d", "r12d",
    "r13d", "r14d", "r15d",
];
const R8: [&str; 16] = [
    "al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil", "r8b", "r9b", "r10b", "r11b", "r12b",
    "r13b", "r14b", "r15b",
];

#[test]
fn every_operand_x64() {
    use ep9_masm::enc::x64::Cond;
    use ep9_opt::mach::enc_x64::*;
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut put = |text: String, code: Result<Code, Range>| {
        let code = code.unwrap_or_else(|_| panic!("{text}"));
        out.push((text, code.as_bytes().to_vec()));
    };
    let conds = [
        (Cond::O, "o"),
        (Cond::No, "no"),
        (Cond::B, "b"),
        (Cond::Ae, "ae"),
        (Cond::E, "e"),
        (Cond::Ne, "ne"),
        (Cond::Be, "be"),
        (Cond::A, "a"),
        (Cond::S, "s"),
        (Cond::Ns, "ns"),
        (Cond::P, "p"),
        (Cond::Np, "np"),
        (Cond::L, "l"),
        (Cond::Ge, "ge"),
        (Cond::Le, "le"),
        (Cond::G, "g"),
    ];
    let mut places = Vec::new();
    for base in 0..16u8 {
        for disp in [
            0,
            1,
            8,
            127,
            128,
            4096,
            i32::MAX,
            -1,
            -8,
            -128,
            -129,
            i32::MIN,
        ] {
            let b = R64[usize::from(base)];
            places.push((format!("[{b} {disp:+}]"), Place::Base(g(base), disp)));
            // Each index but rsp. The step of 5 gives each pair once for some displacement.
            let index = (base * 3 + (disp & 15) as u8 * 5 + 1) % 16;
            if index != 4 {
                let i = R64[usize::from(index)];
                let place = Place::Index(g(base), g(index), disp);
                places.push((format!("[{b} + 8*{i} {disp:+}]"), place));
            }
        }
    }
    for (k, (text, m)) in places.iter().enumerate() {
        // The register field goes through all numbers for each kind of place.
        for n in [k % 16, (k / 16 + 8) % 16] {
            let (r, v) = (g(n as u8), d(n as u8));
            let (q, w, b) = (R64[n], R32[n], R8[n]);
            put(format!("movsd xmm{n}, qword ptr {text}"), movsd_load(v, *m));
            put(
                format!("movsd qword ptr {text}, xmm{n}"),
                movsd_store(*m, v),
            );
            put(format!("mov {q}, qword ptr {text}"), mov_load(r, *m));
            put(format!("mov qword ptr {text}, {q}"), mov_store(*m, r));
            put(format!("mov dword ptr {text}, {w}"), mov_store32(*m, r));
            if (4..8).contains(&n) {
                // spl to dil need a REX byte that the form does not write.
                assert!(cmp_r8_m(r, *m).is_err());
            } else {
                put(format!("cmp {b}, byte ptr {text}"), cmp_r8_m(r, *m));
            }
            put(format!("cmp {w}, dword ptr {text}"), cmp_r32_m(r, *m));
        }
        for imm in [0, 200] {
            put(format!("cmp byte ptr {text}, {imm}"), cmp_m8_imm(*m, imm));
        }
        for imm in [0, -1, i32::MAX, i32::MIN] {
            let text = format!("mov qword ptr {text}, {imm}");
            put(text, mov_store_imm(*m, imm));
        }
    }
    for a in 0..16usize {
        let ra = g(a as u8);
        let (qa, wa, ba) = (R64[a], R32[a], R8[a]);
        for b in 0..16usize {
            let rb = g(b as u8);
            let (qb, wb, bb) = (R64[b], R32[b], R8[b]);
            let (cond, name) = conds[(a + b) % 16];
            put(
                format!("xorpd xmm{a}, xmm{b}"),
                xorpd(d(a as u8), d(b as u8)),
            );
            put(
                format!("cvttsd2si {qa}, xmm{b}"),
                cvttsd2si_r64(ra, d(b as u8)),
            );
            put(format!("movzx {wa}, {bb}"), movzx_r8(ra, rb));
            let (xa, xb) = (d(a as u8), d(b as u8));
            put(format!("sqrtsd xmm{a}, xmm{b}"), sqrtsd(xa, xb));
            put(format!("andpd xmm{a}, xmm{b}"), andpd(xa, xb));
            put(format!("orpd xmm{a}, xmm{b}"), orpd(xa, xb));
            put(format!("minsd xmm{a}, xmm{b}"), minsd(xa, xb));
            put(format!("maxsd xmm{a}, xmm{b}"), maxsd(xa, xb));
            put(format!("cvtsi2sd xmm{a}, {qb}"), cvtsi2sd_r64(xa, rb));
            put(format!("cvtsd2ss xmm{a}, xmm{b}"), cvtsd2ss(xa, xb));
            put(format!("cvtss2sd xmm{a}, xmm{b}"), cvtss2sd(xa, xb));
            put(format!("bsr {qa}, {qb}"), bsr_r64(ra, rb));
            put(format!("cmov{name} {qa}, {qb}"), cmovcc(cond, ra, rb));
            put(format!("movsxd {qa}, {wb}"), movsxd(ra, rb));
            put(format!("and {wa}, {wb}"), and_r32(ra, rb));
            put(format!("or {wa}, {wb}"), or_r32(ra, rb));
            put(format!("xor {wa}, {wb}"), xor_r32(ra, rb));
            for imm in [1, -1, 127, 128, -128, -129, i32::MAX] {
                put(format!("imul {wa}, {wb}, {imm}"), imul_r32_ri(ra, rb, imm));
            }
        }
        for (cond, name) in conds {
            put(format!("set{name} {ba}"), setcc(cond, ra));
        }
        put(format!("shl {wa}, cl"), shl_cl(ra));
        put(format!("shr {wa}, cl"), shr_cl(ra));
        put(format!("sar {wa}, cl"), sar_cl(ra));
        put(format!("idiv {wa}"), idiv_r32(ra));
        put(format!("neg {wa}"), neg_r32(ra));
        for imm in [0x1122_3344_5566_7788, u64::MAX >> 1, 0xfffe << 48 | 5] {
            put(format!("movabs {qa}, {imm:#x}"), movabs(ra, imm));
        }
        for imm in [1, -1, 127, 128, -128, -129, i32::MAX, i32::MIN] {
            put(format!("or {wa}, {imm}"), or_r32_ri(ra, imm));
            put(format!("sub {wa}, {imm}"), sub_r32_ri(ra, imm));
            put(format!("xor {wa}, {imm}"), xor_r32_ri(ra, imm));
        }
    }
    sweep("x64", ".intel_syntax noprefix\n", out);
}

/// An operand that does not fit gives an error and no wrong word.
#[test]
fn operands_out_of_range() {
    use ep9_opt::mach::{enc_a64 as a, enc_x64 as x};
    let al = ep9_masm::enc::a64::Cond::Al;
    let bad = [
        a::mul_w(g(31), g(0), g(0)),
        a::ldr_w(g(0), g(1), 2),
        a::ldr_w(g(0), g(1), 16384),
        a::ldr_w(g(0), g(32), 0),
        a::ldr_d(d(32), g(1), 0),
        a::str_d(d(0), g(1), 4),
        a::ldur_d(d(0), g(1), 256),
        a::stur_d(d(0), g(1), -257),
        a::stp_d(d(0), d(1), g(1), 512),
        a::stp_d(d(0), d(1), g(1), 4),
        a::cset_w(g(0), al),
    ];
    assert!(bad.iter().all(Result::is_err), "{bad:?}");
    assert!(x::mov_load(g(0), x::Place::Index(g(0), g(4), 0)).is_err());
    assert!(x::mov_load(g(16), x::Place::Base(g(0), 0)).is_err());
    assert!(x::movabs(g(16), 0).is_err());
    assert!(x::shl_cl(g(20)).is_err());
}
