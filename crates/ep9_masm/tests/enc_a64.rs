//! The AArch64 encoder of the T1 subset against its `llvm-mc` golden (H38 R8, infra item I1):
//! case i has the text of instruction line i of `golden/a64-enc.s` and the word of data line
//! i of `golden/a64-enc.txt` (made by `scripts/masm-golden.sh`, never by ep9 code). Then the
//! errors, and the branch and load words against the field forms of the finalizers.

use ep9_masm::Form;
use ep9_masm::enc::a64::{self, *};

const S: &str = include_str!("golden/a64-enc.s");
const TXT: &str = include_str!("golden/a64-enc.txt");

type Case = (&'static str, Result<u32, EncError>);

/// One case per instruction line of `golden/a64-enc.s`, in its order.
fn cases() -> Vec<Case> {
    use Cond::*;
    use PairMode::*;
    use Shift::*;
    let n = Shift::NONE;
    vec![
        ("movz x0, #0x1234", movz(X0, 0x1234, 0)),
        ("movz x0, #0xffff, lsl #48", movz(X0, 0xffff, 48)),
        ("movz xzr, #1, lsl #16", movz(XZR, 1, 16)),
        ("movk x16, #0xbeef, lsl #16", movk(X16, 0xbeef, 16)),
        ("movk x17, #0x1, lsl #32", movk(X17, 1, 32)),
        ("movn x0, #0", movn(X0, 0, 0)),
        ("movn x9, #0x8000, lsl #48", movn(X9, 0x8000, 48)),
        ("mov x0, x1", mov(X0, X1)),
        ("mov x0, xzr", mov(X0, XZR)),
        ("mov x29, sp", mov(FP, SP)),
        ("mov sp, x29", mov(SP, FP)),
        ("mov x28, x0", mov(X28, X0)),
        ("add x0, x1, #1", add_imm(X0, X1, 1, false)),
        ("add sp, sp, #16", add_imm(SP, SP, 16, false)),
        ("add x0, sp, #4095, lsl #12", add_imm(X0, SP, 4095, true)),
        ("sub sp, sp, #4095", sub_imm(SP, SP, 4095, false)),
        ("sub x26, x29, #72", sub_imm(X26, FP, 72, false)),
        ("adds x0, x1, #0", adds_imm(X0, X1, 0, false)),
        ("adds xzr, sp, #8", adds_imm(XZR, SP, 8, false)),
        ("subs x3, x4, #4095", subs_imm(X3, X4, 4095, false)),
        ("cmp x0, #1", cmp_imm(X0, 1, false)),
        ("cmp sp, #0x10, lsl #12", cmp_imm(SP, 0x10, true)),
        ("add x0, x1, x2", add(X0, X1, X2, n)),
        ("add x0, x1, x2, lsl #3", add(X0, X1, X2, Lsl(3))),
        ("add x30, xzr, x29, lsr #63", add(LR, XZR, FP, Lsr(63))),
        ("sub x0, x1, x2, asr #1", sub(X0, X1, X2, Asr(1))),
        ("sub x16, x16, x17", sub(X16, X16, X17, n)),
        ("adds x0, x0, x1", adds(X0, X0, X1, n)),
        ("subs x5, x6, x7, lsl #63", subs(X5, X6, X7, Lsl(63))),
        ("cmp x0, x1", cmp(X0, X1, n)),
        ("cmp x0, x1, lsl #2", cmp(X0, X1, Lsl(2))),
        ("and x0, x1, x2", and(X0, X1, X2, n)),
        ("and x0, x1, x2, lsr #4", and(X0, X1, X2, Lsr(4))),
        ("orr x3, x4, x5", orr(X3, X4, X5, n)),
        ("orr x0, xzr, x1, asr #3", orr(X0, XZR, X1, Asr(3))),
        ("eor x10, x11, x12", eor(X10, X11, X12, n)),
        ("eor x0, x0, x0, lsl #1", eor(X0, X0, X0, Lsl(1))),
        ("ands x0, x1, x2", ands(X0, X1, X2, n)),
        ("ands xzr, x1, x2, asr #7", ands(XZR, X1, X2, Asr(7))),
        ("tst x0, x1", tst(X0, X1, n)),
        ("tst x28, x27, lsl #32", tst(X28, X27, Lsl(32))),
        ("lsl x0, x1, #3", lsl_imm(X0, X1, 3)),
        ("lsl x0, x1, #63", lsl_imm(X0, X1, 63)),
        ("lsl x0, x1, #0", lsl_imm(X0, X1, 0)),
        ("lsr x0, x1, #1", lsr_imm(X0, X1, 1)),
        ("lsr x0, x1, #63", lsr_imm(X0, X1, 63)),
        ("lsr xzr, x30, #32", lsr_imm(XZR, LR, 32)),
        ("asr x0, x1, #1", asr_imm(X0, X1, 1)),
        ("asr x0, x1, #63", asr_imm(X0, X1, 63)),
        ("asr x9, x9, #48", asr_imm(X9, X9, 48)),
        ("ldr x16, [x28]", ldr(X16, X28, 0)),
        ("ldr x16, [x28, #8]", ldr(X16, X28, 8)),
        ("ldr x16, [x28, #32760]", ldr(X16, X28, 32760)),
        ("ldr x0, [sp, #16]", ldr(X0, SP, 16)),
        ("ldr xzr, [x1, #24]", ldr(XZR, X1, 24)),
        ("str x0, [x29, #8]", a64::str(X0, FP, 8)),
        ("str xzr, [sp]", a64::str(XZR, SP, 0)),
        ("str x30, [x27, #32760]", a64::str(LR, X27, 32760)),
        ("ldur x0, [x29, #-72]", ldur(X0, FP, -72)),
        ("ldur x1, [x29, #-256]", ldur(X1, FP, -256)),
        ("ldur x2, [sp, #255]", ldur(X2, SP, 255)),
        ("ldur x3, [x4, #-8]", ldur(X3, X4, -8)),
        ("stur x0, [x29, #-72]", stur(X0, FP, -72)),
        ("stur xzr, [x26, #-16]", stur(XZR, X26, -16)),
        ("stur x5, [sp, #1]", stur(X5, SP, 1)),
        ("ldp x29, x30, [sp]", ldp(FP, LR, SP, 0, Offset)),
        ("ldp x29, x30, [sp], #16", ldp(FP, LR, SP, 16, Post)),
        ("ldp x29, x30, [sp, #-512]!", ldp(FP, LR, SP, -512, Pre)),
        ("ldp x0, x1, [x2, #504]", ldp(X0, X1, X2, 504, Offset)),
        ("ldp x0, xzr, [sp, #-8]", ldp(X0, XZR, SP, -8, Offset)),
        ("stp x29, x30, [sp, #-16]!", stp(FP, LR, SP, -16, Pre)),
        ("stp x28, xzr, [sp, #504]", stp(X28, XZR, SP, 504, Offset)),
        ("stp x26, x27, [sp], #-512", stp(X26, X27, SP, -512, Post)),
        ("stp x0, x0, [x1, #8]", stp(X0, X0, X1, 8, Offset)),
        ("stp xzr, xzr, [sp, #-512]", stp(XZR, XZR, SP, -512, Offset)),
        ("b .", b(0)),
        ("b .+8", b(8)),
        ("b .-4", b(-4)),
        ("b .+134217724", b(134_217_724)),
        ("b .-134217728", b(-134_217_728)),
        ("bl .", bl(0)),
        ("bl .+0x1000", bl(0x1000)),
        ("bl .-134217728", bl(-134_217_728)),
        ("b.eq .", b_cond(Eq, 0)),
        ("b.ne .+1048572", b_cond(Ne, 1_048_572)),
        ("b.hs .-1048576", b_cond(Hs, -1_048_576)),
        ("b.lo .+8", b_cond(Lo, 8)),
        ("b.mi .+12", b_cond(Mi, 12)),
        ("b.pl .-16", b_cond(Pl, -16)),
        ("b.vs .+20", b_cond(Vs, 20)),
        ("b.vc .-24", b_cond(Vc, -24)),
        ("b.hi .+28", b_cond(Hi, 28)),
        ("b.ls .-32", b_cond(Ls, -32)),
        ("b.ge .+36", b_cond(Ge, 36)),
        ("b.lt .-40", b_cond(Lt, -40)),
        ("b.gt .+44", b_cond(Gt, 44)),
        ("b.le .-48", b_cond(Le, -48)),
        ("b.al .+52", b_cond(Al, 52)),
        ("cbz x0, .", cbz(X0, 0)),
        ("cbz x3, .-1048576", cbz(X3, -1_048_576)),
        ("cbz xzr, .+1048572", cbz(XZR, 1_048_572)),
        ("cbnz x0, .", cbnz(X0, 0)),
        ("cbnz x28, .+64", cbnz(X28, 64)),
        ("tbz x0, #0, .", tbz(X0, 0, 0)),
        ("tbz x0, #3, .+32764", tbz(X0, 3, 32764)),
        ("tbz x30, #31, .-4", tbz(LR, 31, -4)),
        ("tbz x1, #32, .+8", tbz(X1, 32, 8)),
        ("tbnz x0, #0, .", tbnz(X0, 0, 0)),
        ("tbnz x5, #63, .-32768", tbnz(X5, 63, -32768)),
        ("tbnz x7, #48, .+32764", tbnz(X7, 48, 32764)),
        ("br x16", br(X16)),
        ("br x17", br(X17)),
        ("blr x16", blr(X16)),
        ("blr x30", blr(LR)),
        ("ret", Ok(ret())),
        ("bti c", Ok(bti_c())),
        ("nop", Ok(nop())),
        ("brk #0", Ok(brk(0))),
        ("brk #0xf000", Ok(brk(0xf000))),
        ("brk #0xffff", Ok(brk(0xffff))),
        // T1 form T (the CALL car).
        ("adr x3, .", adr(X3, 0)),
        ("adr x3, .+8", adr(X3, 8)),
        ("adr x0, .-4", adr(X0, -4)),
        ("adr x16, .+1048575", adr(X16, 1_048_575)),
        ("adr x30, .-1048576", adr(LR, -1_048_576)),
        ("adr x1, .+3", adr(X1, 3)),
        ("udf #0xfb", Ok(udf(0xfb))),
        ("bti jc", Ok(bti_jc())),
        ("ldrb w16, [x1]", ldrb(X16, X1, 0)),
        ("ldrb w0, [sp, #4095]", ldrb(X0, SP, 4095)),
        ("ldrb w17, [x28, #1]", ldrb(X17, X28, 1)),
        // The number paths of T1 (S6 head 2).
        ("fmov d0, x17", fmov_dx(D0, X17)),
        ("fmov d31, xzr", fmov_dx(FReg::d(31).expect("d31"), XZR)),
        ("fmov x12, d2", fmov_xd(X12, D2)),
        ("fmov x0, d0", fmov_xd(X0, D0)),
        ("scvtf d1, w0", scvtf_dw(D1, X0)),
        ("scvtf d2, w17", scvtf_dw(D2, X17)),
        ("fcvtzs w17, d0", fcvtzs_wd(X17, D0)),
        ("fcvtzs w0, d2", fcvtzs_wd(X0, D2)),
        ("fadd d0, d1, d2", Ok(fadd(D0, D1, D2))),
        ("fsub d2, d0, d1", Ok(fsub(D2, D0, D1))),
        ("fmul d0, d0, d1", Ok(fmul(D0, D0, D1))),
        ("fdiv d1, d2, d0", Ok(fdiv(D1, D2, D0))),
        ("fcmp d0, d1", Ok(fcmp(D0, D1))),
        ("fcmp d2, d2", Ok(fcmp(D2, D2))),
        ("smull x17, w9, w0", smull(X17, X9, X0)),
        ("smull x0, w30, wzr", smull(X0, LR, XZR)),
        ("tst x10, #0x4", tst_bit(X10, 2)),
        ("tst x0, #0x1", tst_bit(X0, 0)),
        ("tst x9, #0x8000000000000000", tst_bit(X9, 63)),
        ("tst x9, #0x80000000", tst_bit(X9, 31)),
        // The short forms of T1 (S6 head 3b).
        ("and x0, x1, #0xff", and_imm(X0, X1, 0xff)),
        ("and sp, x30, #0xfffffffffffffff0", and_imm(SP, LR, !0xf)),
        (
            "orr x0, x1, #0xfffe000000000000",
            orr_imm(X0, X1, 0xfffe << 48),
        ),
        (
            "orr x9, xzr, #0x5555555555555555",
            orr_imm(X9, XZR, 0x5555_5555_5555_5555),
        ),
        (
            "eor x16, x10, #0xfffe000000000001",
            eor_imm(X16, X10, (0xfffe << 48) | 1),
        ),
        (
            "eor x3, x4, #0x1c1c1c1c1c1c1c1c",
            eor_imm(X3, X4, 0x1c1c_1c1c_1c1c_1c1c),
        ),
        (
            "ands x17, x16, #0xfffe00000000000f",
            ands_imm(X17, X16, (0xfffe << 48) | 0xf),
        ),
        (
            "ands x0, x1, #0xe001e001e001e001",
            ands_imm(X0, X1, 0xe001_e001_e001_e001),
        ),
        (
            "tst x9, #0xfffe000000000003",
            tst_imm(X9, (0xfffe << 48) | 3),
        ),
        ("tst x28, #0xffffffff", tst_imm(X28, 0xffff_ffff)),
        ("cmp w0, w1", cmp_w(X0, X1)),
        ("cmp w30, wzr", cmp_w(LR, XZR)),
        ("cmp w9, #4095", cmp_w_imm(X9, 4095, false)),
        ("cmp wsp, #1, lsl #12", cmp_w_imm(SP, 1, true)),
        ("adds w0, w9, w10", adds_w(X0, X9, X10)),
        ("adds w0, w9, #7", adds_w_imm(X0, X9, 7, false)),
        ("subs w17, w0, w30", subs_w(X17, X0, LR)),
        (
            "subs w0, w0, #4095, lsl #12",
            subs_w_imm(X0, X0, 4095, true),
        ),
        ("lsl w0, w1, #0", lsl_w_imm(X0, X1, 0)),
        ("lsl w0, w1, #31", lsl_w_imm(X0, X1, 31)),
        ("lsr w16, w9, #5", lsr_w_imm(X16, X9, 5)),
        ("asr w16, w9, #31", asr_w_imm(X16, X9, 31)),
        ("lsr w16, w17, w9", lsrv_w(X16, X17, X9)),
        ("add x16, x10, w9, uxtw #3", add_uxtw(X16, X10, X9, 3)),
        ("add x0, sp, w30, uxtw", add_uxtw(X0, SP, LR, 0)),
        ("cbz w0, .", cbz_w(X0, 0)),
        ("cbz w30, .+1048572", cbz_w(LR, 1_048_572)),
        ("cbnz w16, .-8", cbnz_w(X16, -8)),
        ("ldr x0, [x1, x2]", ldr_x(X0, X1, X2)),
        ("ldr x16, [sp, x30]", ldr_x(X16, SP, LR)),
        ("str xzr, [x9, x17]", str_x(XZR, X9, X17)),
        // The RegExp machine code (RX2).
        ("ldrh w0, [x1]", ldrh(X0, X1, 0)),
        ("ldrh w30, [sp, #8190]", ldrh(LR, SP, 8190)),
        ("ldr w4, [x10, #4]", ldr_w(X4, X10, 4)),
        ("ldr wzr, [sp, #16380]", ldr_w(XZR, SP, 16380)),
        ("str w9, [x7]", str_w(X9, X7, 0)),
        ("str wzr, [x7, #16380]", str_w(XZR, X7, 16380)),
        ("ldurb w4, [x10, #-1]", ldurb(X4, X10, -1)),
        ("ldurb w30, [sp, #255]", ldurb(LR, SP, 255)),
        ("ldurh w4, [x10, #-256]", ldurh(X4, X10, -256)),
        ("ldur w4, [x10, #3]", ldur_w(X4, X10, 3)),
        ("ldur w4, [sp, #-4]", ldur_w(X4, SP, -4)),
        ("ldr w9, [x5, #-4]!", ldr_w_pre(X9, X5, -4)),
        ("ldr w30, [sp, #255]!", ldr_w_pre(LR, SP, 255)),
        ("str w9, [x5], #4", str_w_post(X9, X5, 4)),
        ("str wzr, [sp], #-256", str_w_post(XZR, SP, -256)),
        ("ldrb w4, [x1, x2]", ldrb_x(X4, X1, X2)),
        ("ldrb w30, [sp, xzr]", ldrb_x(LR, SP, XZR)),
        ("ldrh w4, [x1, x2, lsl #1]", ldrh_x(X4, X1, X2)),
        ("ldrh w30, [sp, x17, lsl #1]", ldrh_x(LR, SP, X17)),
        ("ldr w4, [x1, x2]", ldr_w_x(X4, X1, X2)),
        ("ldr wzr, [sp, x30]", ldr_w_x(XZR, SP, LR)),
        ("mov w9, w0", mov_w(X9, X0)),
        ("add w9, w2, w10", add_w(X9, X2, X10)),
        ("sub w9, w3, w30", sub_w(X9, X3, LR)),
        ("add w2, w2, #1", add_w_imm(X2, X2, 1, false)),
        ("add w9, w2, #4095, lsl #12", add_w_imm(X9, X2, 4095, true)),
        ("sub w2, w2, #4095", sub_w_imm(X2, X2, 4095, false)),
        ("and w9, w4, w10", and_w(X9, X4, X10)),
        ("tst w4, w30", tst_w(X4, LR)),
        ("and w9, w4, #0x7f", and_w_imm(X9, X4, 0x7f)),
        ("and w9, w4, #0xffdfffdf", and_w_imm(X9, X4, 0xffdf_ffdf)),
        ("and wsp, w30, #0xdfdfdfdf", and_w_imm(SP, LR, 0xdfdf_dfdf)),
        ("tst w8, #0xf", tst_w_imm(X8, 0xf)),
        ("tst w30, #0x80000001", tst_w_imm(LR, 0x8000_0001)),
        ("ucvtf d1, w0", ucvtf_dw(D1, X0)),
        ("ucvtf d2, w17", ucvtf_dw(D2, X17)),
    ]
}

/// The instruction lines of the `.s` file and the words of the `.txt` file.
fn golden() -> (Vec<&'static str>, Vec<u32>) {
    let asm = S
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && !l.starts_with("//") && !l.starts_with('#') && !l.starts_with('.')
        })
        .collect();
    let words = TXT
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (hex, _) = l.split_once(" ; ").expect("<word> ; <text>");
            u32::from_str_radix(hex, 16).expect("one hex word")
        })
        .collect();
    (asm, words)
}

#[test]
fn each_case_equals_its_llvm_mc_golden_line() {
    let (asm, words) = golden();
    let cases = cases();
    // No golden line without a case, and no case without a golden line.
    assert_eq!(cases.len(), asm.len(), "cases vs .s instruction lines");
    assert_eq!(cases.len(), words.len(), "cases vs .txt data lines");
    for (i, (text, w)) in cases.iter().enumerate() {
        assert_eq!(*text, asm[i], "case {i}: the text of .s line {i}");
        let w = w.unwrap_or_else(|e| panic!("case {i} {text}: {e:?}"));
        assert_eq!(w, words[i], "case {i} {text}: {w:08x} vs {:08x}", words[i]);
    }
}

#[test]
fn sp_and_xzr_are_refused_where_number_31_means_the_other() {
    use EncError::{Sp, Zr};
    let n = Shift::NONE;
    // Number 31 is XZR here: the shifted-register forms, the transfer registers, movz, cbz.
    assert_eq!(add(X0, SP, X1, n), Err(Sp));
    assert_eq!(add(SP, X0, X1, n), Err(Sp));
    assert_eq!(cmp(X0, SP, n), Err(Sp));
    assert_eq!(orr(X0, X1, SP, n), Err(Sp));
    assert_eq!(ldr(SP, X0, 0), Err(Sp));
    assert_eq!(stur(SP, FP, -8), Err(Sp));
    assert_eq!(stp(SP, X0, X1, 0, PairMode::Offset), Err(Sp));
    assert_eq!(movz(SP, 1, 0), Err(Sp));
    assert_eq!(cbz(SP, 0), Err(Sp));
    assert_eq!(smull(X0, SP, X1), Err(Sp));
    assert_eq!(fmov_dx(D0, SP), Err(Sp));
    assert_eq!(tst_bit(SP, 0), Err(Sp));
    assert_eq!(tst_bit(X0, 64), Err(EncError::Range));
    assert_eq!(FReg::d(32), None);
    assert_eq!(tbz(SP, 1, 0), Err(Sp));
    assert_eq!(lsl_imm(SP, X0, 1), Err(Sp));
    assert_eq!(adds_imm(SP, X0, 1, false), Err(Sp));
    assert_eq!(and_imm(X0, SP, 1), Err(Sp));
    assert_eq!(ands_imm(SP, X0, 1), Err(Sp));
    assert_eq!(cmp_w(SP, X0), Err(Sp));
    assert_eq!(lsrv_w(X0, X1, SP), Err(Sp));
    assert_eq!(add_uxtw(X0, X1, SP, 0), Err(Sp));
    assert_eq!(cbz_w(SP, 0), Err(Sp));
    assert_eq!(ldr_x(X0, X1, SP), Err(Sp));
    // Number 31 is SP here: the add/sub immediate operands and every base register.
    assert_eq!(add_imm(X0, XZR, 1, false), Err(Zr));
    assert_eq!(sub_imm(XZR, X0, 1, false), Err(Zr));
    assert_eq!(cmp_imm(XZR, 1, false), Err(Zr));
    assert_eq!(ldr(X0, XZR, 0), Err(Zr));
    assert_eq!(a64::str(X0, XZR, 8), Err(Zr));
    assert_eq!(ldur(X0, XZR, -8), Err(Zr));
    assert_eq!(ldp(X0, X1, XZR, 0, PairMode::Offset), Err(Zr));
    assert_eq!(mov(SP, XZR), Err(Zr));
    assert_eq!(orr_imm(XZR, X0, 1), Err(Zr));
    assert_eq!(cmp_w_imm(XZR, 1, false), Err(Zr));
    assert_eq!(add_uxtw(X0, XZR, X1, 0), Err(Zr));
    assert_eq!(str_x(X0, XZR, X1), Err(Zr));
    // A branch register is X0-X30.
    assert_eq!(br(SP), Err(Sp));
    assert_eq!(blr(XZR), Err(Zr));
    // Reg::x makes only X0-X30.
    assert_eq!(Reg::x(30), Some(LR));
    assert_eq!(Reg::x(31), None);
    assert_eq!((XZR.code(), SP.code(), X28.code()), (31, 31, 28));
}

#[test]
fn immediates_offsets_and_distances_out_of_range_are_refused() {
    use EncError::{Alignment, Range, Unpredictable};
    // imm12, the move-wide shift, the shift amounts, the bit number.
    assert_eq!(add_imm(X0, X1, 4096, false), Err(Range));
    assert_eq!(cmp_imm(X0, 0x1000, true), Err(Range));
    assert_eq!(movz(X0, 1, 8), Err(Range));
    assert_eq!(movk(X0, 1, 64), Err(Range));
    assert_eq!(add(X0, X1, X2, Shift::Lsl(64)), Err(Range));
    assert_eq!(lsl_imm(X0, X1, 64), Err(Range));
    assert_eq!(lsr_imm(X0, X1, 64), Err(Range));
    assert_eq!(asr_imm(X0, X1, 64), Err(Range));
    assert_eq!(tbz(X0, 64, 0), Err(Range));
    assert_eq!(lsl_w_imm(X0, X1, 32), Err(Range));
    assert_eq!(lsr_w_imm(X0, X1, 32), Err(Range));
    assert_eq!(asr_w_imm(X0, X1, 32), Err(Range));
    assert_eq!(add_uxtw(X0, X1, X2, 5), Err(Range));
    assert_eq!(adds_w_imm(X0, X1, 4096, false), Err(Range));
    // LDR, STR: 0 to 32,760, a multiple of 8.
    assert_eq!(ldr(X0, X1, 32768), Err(Range));
    assert_eq!(ldr(X0, X1, -8), Err(Range));
    assert_eq!(ldr(X0, X1, 4), Err(Alignment));
    assert_eq!(a64::str(X0, X1, 12), Err(Alignment));
    // The short loads and stores of RX2: the scale is the size.
    assert_eq!(ldrh(X0, X1, 8192), Err(Range));
    assert_eq!(ldrh(X0, X1, 1), Err(Alignment));
    assert_eq!(ldr_w(X0, X1, 16384), Err(Range));
    assert_eq!(str_w(X0, X1, 6), Err(Alignment));
    assert_eq!(str_w(X0, X1, -4), Err(Range));
    assert_eq!(ldurb(X0, X1, 256), Err(Range));
    assert_eq!(ldur_w(X0, X1, -257), Err(Range));
    assert_eq!(ldr_w_pre(X5, X5, -4), Err(Unpredictable));
    assert_eq!(str_w_post(X5, X5, 4), Err(Unpredictable));
    assert_eq!(and_w_imm(X0, X1, 0), Err(Range));
    assert_eq!(and_w_imm(X0, X1, u32::MAX), Err(Range));
    assert_eq!(tst_w_imm(X0, 0x1234), Err(Range));
    // LDUR, STUR: -256 to 255.
    assert_eq!(ldur(X0, FP, -257), Err(Range));
    assert_eq!(stur(X0, FP, 256), Err(Range));
    // LDP, STP: imm7, a multiple of 8.
    assert_eq!(ldp(FP, LR, SP, 512, PairMode::Offset), Err(Range));
    assert_eq!(stp(FP, LR, SP, -520, PairMode::Pre), Err(Range));
    assert_eq!(stp(FP, LR, SP, 4, PairMode::Pre), Err(Alignment));
    // The branch reach: 26, 19 and 14 bits of words.
    assert_eq!(b(134_217_728), Err(Range));
    assert_eq!(bl(-134_217_732), Err(Range));
    assert_eq!(b(2), Err(Alignment));
    assert_eq!(b_cond(Cond::Eq, 1_048_576), Err(Range));
    assert_eq!(cbz(X0, -1_048_580), Err(Range));
    assert_eq!(cbnz(X0, 6), Err(Alignment));
    assert_eq!(tbz(X0, 0, 32768), Err(Range));
    assert_eq!(tbnz(X0, 0, -32772), Err(Range));
    // CONSTRAINED UNPREDICTABLE pair forms (llvm-mc refuses them too).
    assert_eq!(ldp(X0, X0, X1, 0, PairMode::Offset), Err(Unpredictable));
    assert_eq!(ldp(X0, X1, X1, 16, PairMode::Pre), Err(Unpredictable));
    assert_eq!(stp(X0, X1, X0, 16, PairMode::Pre), Err(Unpredictable));
    assert_eq!(stp(X0, X1, X1, 16, PairMode::Post), Err(Unpredictable));
    // SP as the base and XZR as a transfer register are 2 registers.
    assert!(stp(X28, XZR, SP, -16, PairMode::Pre).is_ok());
}

/// Each branch and load word of the encoder passes the opcode check of its field form, and
/// the form reads back the value the encoder wrote (H34: the finalizers write these fields).
#[test]
fn branch_and_load_words_pass_the_opcode_check_of_their_form() {
    let n = |w: Result<u32, EncError>| w.expect("encodes");
    let words: [(u32, Form, i64); 9] = [
        (n(b(-8)), Form::A64Branch26, -8),
        (n(bl(134_217_724)), Form::A64Branch26, 134_217_724),
        (n(b_cond(Cond::Ne, 1_048_572)), Form::A64Branch19, 1_048_572),
        (n(cbz(X3, -1_048_576)), Form::A64Branch19, -1_048_576),
        (n(cbnz(X0, 4)), Form::A64Branch19, 4),
        (n(tbz(X1, 32, 8)), Form::A64Branch14, 8),
        (n(tbnz(X5, 63, -32768)), Form::A64Branch14, -32768),
        (n(ldr(X16, X28, 32760)), Form::A64Ldst64Imm12, 32760),
        (n(a64::str(X0, FP, 8)), Form::A64Ldst64Imm12, 8),
    ];
    for (w, form, value) in words {
        let mut text = w.to_le_bytes().to_vec();
        assert_eq!(form.read(&text, 0), value, "{w:08x} {form:?}");
        // The finalizer writes a new value into the word, and the rest of the word stays.
        assert_eq!(form.write(&mut text, 0, 0), Ok(()), "{w:08x} {form:?}");
        assert_eq!(form.read(&text, 0), 0);
        assert_eq!(form.write(&mut text, 0, value), Ok(()));
        assert_eq!(u32::from_le_bytes(text.try_into().unwrap()), w);
    }
    // A word of another instruction class is refused by the form.
    let mut text = n(ldur(X0, FP, -72)).to_le_bytes().to_vec();
    assert!(Form::A64Ldst64Imm12.write(&mut text, 0, 8).is_err());
    let mut text = n(blr(X16)).to_le_bytes().to_vec();
    assert!(Form::A64Branch26.write(&mut text, 0, 8).is_err());
}

/// The logical immediates (S6 head 3b): the value of each `N:immr:imms` that the Arm ARM defines
/// (DecodeBitMasks) encodes to a field of the same value, there are 5,334 values, and a value
/// that is none of them is refused.
#[test]
fn head_3b_each_logical_immediate() {
    use std::collections::HashSet;
    let decode = |n: u32, immr: u32, imms: u32| -> Option<u64> {
        let len = 31 - (n << 6 | (!imms & 0x3f)).leading_zeros().min(31);
        let levels = (1u32 << len) - 1;
        if len == 0 || imms & levels == levels {
            return None;
        }
        let (size, s, r) = (1u32 << len, imms & levels, immr & levels);
        let run = (1u64 << (s + 1)) - 1;
        let mask = u64::MAX >> (64 - size);
        let e = if r == 0 {
            run
        } else {
            ((run >> r) | (run << (size - r))) & mask
        };
        Some((0..64 / size).fold(0, |v, i| v | e << (i * size)))
    };
    let field = |w: u32| ((w >> 22) & 1, (w >> 16) & 0x3f, (w >> 10) & 0x3f);
    let mut all = HashSet::new();
    for word in 0..1u32 << 13 {
        let Some(v) = decode(word >> 12, (word >> 6) & 0x3f, word & 0x3f) else {
            continue;
        };
        all.insert(v);
        let (n, immr, imms) = field(tst_imm(X0, v).unwrap_or_else(|e| panic!("{v:#x}: {e:?}")));
        assert_eq!(decode(n, immr, imms), Some(v), "{v:#x}");
    }
    assert_eq!(all.len(), 5334);
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    for i in 0..10_000u64 {
        // xorshift64; every second value is a logical immediate with 1 bit changed.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let v = if i % 2 == 0 {
            x
        } else {
            (0xfffe << 48 | 3) ^ 1 << (x % 64)
        };
        assert_eq!(tst_imm(X0, v).is_ok(), all.contains(&v), "{v:#x}");
    }
    for v in [0, u64::MAX] {
        assert_eq!(and_imm(X0, X1, v), Err(EncError::Range));
    }
}
