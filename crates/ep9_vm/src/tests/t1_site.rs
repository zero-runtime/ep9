//! Tests of the RuntimeTable entry 26 `call_site`, the call of a site of T1 text (`t1_call.rs`). Every
//! test name starts with `t1_site_`. The caller frame, its call instructions and the callees are those of
//! `t1_frame.rs`; [`site`] is the text of a site, so each call goes through the assembly.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_site_is_the_frame_of_the_t0_push` | a callee with form T code and one in T0, 0 to 3 arguments, 0 to 3 formals, 6 receivers, sloppy and strict: each word is the one of entry 22, the arguments too; the registers at the target; the assembly pushes every one but a wrapper object for `this`; the last frame that fits, and 1 slot too few |
//! | `t1_site_every_other_call_is_the_one_of_entry_22` | each reason to leave the assembly: no function, a host function, bound functions, a class, a callee with no vector, another realm, a wrapper object: the result or the state, the budget and the exception are those of entry 22, with 1 realm and with 2 |
//! | `t1_site_a_forwarded_call_is_the_one_of_entry_22` | `f.call(this, ..)` and `f.apply(this, ..)` for each kind of `f`, 3 receivers and budgets at the edges: the result or the state is the one of entry 22, and [`crate::t1_call`] forwards those that it can |
//! | `t1_site_the_unit_and_the_window_are_those_of_t0` | budgets at the edges: the unit, the poll and the record of the call are those of entry 22 |
//! | `t1_site_a_second_realm_brings_its_test` | the table word before and after the second realm, and a callee of each realm |
//! | `t1_site_the_push_word_follows_the_slot` | the push word after each install (form N code has none), each uninstall and the vector |
//! | (`t1_frame.rs`) | the host functions, the leaf forms and the bound functions with arguments also run through [`site`] |

use super::t1_frame::{
    CALLEES, MARK, MARKER, QUIET, Site, State, TEXT, call_count, call_push, global, prepare,
    program, setup, setup_with, sites, state, top,
};
use super::t1_lean::guarded_for;
use ep9_bytecode::Opcode;

use crate::Isolate;
use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::{HEADER, NULL, UNDEFINED, int32_bits, native_of, slot};
use crate::function_info::push_word;
use crate::interp::{BUDGET, Cx};
use crate::layout::{self, NativeCx};
use crate::native::install_code_form;
use crate::object::{function_info, is_object};
use crate::profile::CALL_WINDOW;
use crate::tier::CodeForm;

/// The registers of a site at its table call, then those at its target.
#[repr(C)]
struct Regs {
    cx: *mut NativeCx,
    fp: *mut u64,
    /// The place of the new frame (T1).
    place: *mut u64,
    callee: u64,
    /// The accumulator: the receiver, then that of the target.
    acc: u64,
    entry: usize,
    off: u32,
    limit: u32,
    target: usize,
    info: usize,
    t0: usize,
    /// The marker R.
    marker: usize,
}

/// The text of a site from its table call on, with a pad P that gives the registers back.
///
/// # Safety
/// `r` is the state of a site ([`crate::t1_call::call_site`]).
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn run(r: *mut Regs) {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "stp x29, x30, [sp, #-112]!",
        ".cfi_def_cfa_offset 112",
        ".cfi_offset x29, -112",
        ".cfi_offset x30, -104",
        "mov x29, sp",
        "stp x19, x20, [sp, #16]",
        "stp x21, x22, [sp, #32]",
        "stp x23, x24, [sp, #48]",
        "stp x25, x26, [sp, #64]",
        "stp x27, x28, [sp, #80]",
        "mov x19, x0",
        "ldp x28, x26, [x19]",
        "ldp x10, x13, [x19, #16]",
        "ldp x0, x16, [x19, #32]",
        "ldp w2, w3, [x19, #48]",
        "blr x16",
        "b 2f",
        "1:",
        ".byte 0xfb, 0, 0, 0",
        "2:",
        "str x0, [x19, #32]",
        "stp x16, x11, [x19, #56]",
        "adr x8, 1b",
        "stp x9, x8, [x19, #72]",
        "str x26, [x19, #8]",
        "ldp x19, x20, [sp, #16]",
        "ldp x21, x22, [sp, #32]",
        "ldp x23, x24, [sp, #48]",
        "ldp x25, x26, [sp, #64]",
        "ldp x27, x28, [sp, #80]",
        "ldp x29, x30, [sp], #112",
        "ret",
        ".cfi_endproc",
    )
}

/// The text of a site from its table call on, with a pad P that gives the registers back.
///
/// # Safety
/// `r` is the state of a site ([`crate::t1_call::call_site`]).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_test_run_site")]
unsafe extern "sysv64" fn run(r: *mut Regs) {
    core::arch::naked_asm!(
        #[cfg(windows)]
        ".seh_proc ep9_test_run_site",
        "push rbp",
        #[cfg(windows)]
        ".seh_pushreg rbp",
        "push rbx",
        #[cfg(windows)]
        ".seh_pushreg rbx",
        "push r12",
        #[cfg(windows)]
        ".seh_pushreg r12",
        "push r13",
        #[cfg(windows)]
        ".seh_pushreg r13",
        "push r14",
        #[cfg(windows)]
        ".seh_pushreg r14",
        "push r15",
        #[cfg(windows)]
        ".seh_pushreg r15",
        "sub rsp, 8",
        #[cfg(windows)]
        ".seh_stackalloc 8
         .seh_endprologue",
        "mov rbx, rdi",
        "mov r15, qword ptr [rbx]",
        "mov r13, qword ptr [rbx + 8]",
        "mov r8, qword ptr [rbx + 16]",
        "mov rsi, qword ptr [rbx + 24]",
        "mov rax, qword ptr [rbx + 32]",
        "mov r11, qword ptr [rbx + 40]",
        "mov edx, dword ptr [rbx + 48]",
        "mov ecx, dword ptr [rbx + 52]",
        "call r11",
        // 3 bytes, as the jump of a site: `jmp 2f` over the marker, and a `nop` after it.
        ".byte 0xeb, 2, 0x90",
        "1:",
        ".byte 0xfb",
        "2:",
        "mov qword ptr [rbx + 32], rax",
        "mov qword ptr [rbx + 56], r11",
        "mov qword ptr [rbx + 64], r9",
        "mov qword ptr [rbx + 72], r10",
        "lea r10, [rip + 1b]",
        "mov qword ptr [rbx + 80], r10",
        "mov qword ptr [rbx + 8], r13",
        "add rsp, 8",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
        #[cfg(windows)]
        ".seh_endproc",
    )
}

/// The entry of the call of a site in the inline table of `cx`.
fn table_word(cx: &Cx) -> usize {
    let cx = core::ptr::from_ref(cx).cast::<u8>();
    // SAFETY: a word of the inline table of a live `Cx`.
    unsafe {
        cx.add(layout::CX_RT_INLINE + layout::RT_CALL_SITE)
            .cast::<usize>()
            .read()
    }
}

/// The call `s` as a site of T1 text makes it, with the result, the state and the return pc of
/// [`call_push`], so a test can compare the two. The bool: the assembly pushed the frame, with no Rust.
pub(super) fn site(cx: &mut Cx, fp: *mut u64, s: &Site) -> (u64, bool) {
    let argc = s.args.len();
    let place = top(fp).wrapping_add(argc + 1 + HEADER);
    let register = |r: isize| {
        // SAFETY: a register of the live frame `fp`.
        unsafe { *fp.offset(r) }
    };
    for (i, &a) in s.args.iter().enumerate() {
        // SAFETY: a slot above the top frame: the site puts argument `i` there.
        unsafe { *place.offset(slot::PARAM0 - i as isize) = register(a) };
    }
    // No Rust function of this path leaves it as it is.
    let mark = core::ptr::without_provenance_mut(8);
    cx.out_fp = mark;
    let mut r = Regs {
        cx: core::ptr::from_mut(cx).cast(),
        fp,
        place,
        callee: register(s.callee),
        acc: s.receiver.map_or(UNDEFINED, register),
        entry: table_word(cx),
        off: s.off,
        limit: push_word::limit(argc as u32),
        target: 0,
        info: 0,
        t0: 0,
        marker: 0,
    };
    // SAFETY: the state of a site for the call `s` of the live top frame `fp`.
    unsafe { run(&raw mut r) };
    let fast = cx.out_fp == mark;
    let info = |fp: *mut u64| core::ptr::from_ref(FrameRef(fp).info()).addr();
    if r.target == r.marker + layout::RESUME_DIRECT as usize {
        assert_ne!(r.acc, 0, "{s:?}: no result");
        assert_eq!((r.fp, r.info), (fp, info(fp)), "{s:?}: the state at DP");
        return (r.acc, false);
    }
    cx.out_fp = r.fp;
    cx.tier.out_acc = r.acc;
    if r.target == crate::t1_call::leave_address() {
        cx.out_pc = core::ptr::with_exposed_provenance(r.t0);
    } else {
        let fi = FrameRef(r.fp).info();
        assert_eq!(r.info, info(r.fp), "{s:?}: the state at DE");
        let direct = fi.slot.entry() + layout::DIRECT_ENTRY as usize;
        assert_eq!(r.target, direct, "{s:?}: the target");
        cx.out_pc = crate::call::start_pc(fi).expect("a stub");
    }
    if r.fp > fp {
        // SAFETY: a header slot of the new frame.
        unsafe {
            let pc = r.fp.offset(slot::RETURN_PC);
            assert_eq!(*pc, native_of(r.marker as *const u8), "{s:?}: R");
            *pc = native_of(MARKER.as_ptr());
        }
    }
    (0, fast)
}

/// `got` with the slots past the new frame, where the fill of the registers may write undefined, and the
/// receiver, if each way made a wrapper object of its own, as in `want`.
fn same(fp: *mut u64, mut got: State, want: &State, wrapper: bool, what: &str) -> State {
    if want.out_fp > fp.addr() {
        let new = core::ptr::with_exposed_provenance_mut::<u64>(want.out_fp);
        let word = (want.out_fp - top(fp).addr()) / 8;
        let end = word + FrameRef(new).info().register_count as usize;
        for (g, w) in got.words[end..].iter_mut().zip(&want.words[end..]) {
            assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
            *g = *w;
        }
        let at = word.strict_add_signed(slot::RECEIVER);
        let (g, w) = (&mut got.words[at], want.words[at]);
        if *g != w && wrapper {
            assert!(is_object(*g) && is_object(w), "{what}: the wrappers");
            *g = w;
        }
    } else {
        // The dead words of a frame that is gone.
        got.words.clone_from(&want.words);
    }
    got
}

#[test]
fn t1_site_is_the_frame_of_the_t0_push() {
    guarded_for(60, || {
        for code in [true, false] {
            frames_equal(code);
        }
    });
}

/// The body of the test above for callees with form T code (`code`) or in T0.
fn frames_equal(code: bool) {
    let Some((mut iso, fp)) = setup(false, code) else {
        return;
    };
    let object = global(&iso, "O");
    let string = iso.with_cx(|cx| cx.new_string("a string").map(|s| s.bits()));
    let half = crate::Value::number(0.5).to_bits();
    let receivers = [
        UNDEFINED,
        NULL,
        object,
        int32_bits(7),
        half,
        string.unwrap(),
    ];
    let (mut pushed, mut wrapped) = (0, 0);
    for (name, strict, formals, registers) in CALLEES {
        let f = global(&iso, name);
        for s in sites(fp) {
            for this in receivers {
                if s.receiver.is_none() && this != UNDEFINED {
                    continue;
                }
                let n = s.args.len();
                let what = format!("{name} {:?} {n} this {this:#x} {code}", s.op);
                let direct = strict || [UNDEFINED, NULL, object].contains(&this);
                let size = n.max(formals as usize) + 1 + HEADER + registers as usize;
                let cx = &mut iso.cx;
                let limit = cx.stack_limit;
                // The frame at the end of the stack, 1 slot too few, and the whole stack.
                for room in [Some(size), Some(size - 1), None] {
                    if let Some(room) = room
                        && !direct
                        && room < size
                    {
                        // The overflow and the wrapper have an order of their own, that of entry 22.
                        continue;
                    }
                    let mut one = |push: bool| {
                        prepare(cx, fp, &s, f, this, QUIET);
                        cx.stack_limit = room.map_or(limit, |n| top(fp).wrapping_add(n));
                        let (r, fast) = if push {
                            (call_push(cx, fp, &s), false)
                        } else {
                            site(cx, fp, &s)
                        };
                        cx.stack_limit = limit;
                        let thrown = cx.rt().take_pending() != 0;
                        (r, state(cx, fp), cx.tier.out_acc, thrown, fast)
                    };
                    let want = one(true);
                    let got = one(false);
                    let fits = room.is_none_or(|n| n == size);
                    assert_eq!(want.3, !fits, "{what}: {room:?}");
                    assert_eq!(got.4, direct && fits, "{what}: {room:?}: the assembly");
                    assert_eq!((got.0, got.2, got.3), (want.0, want.2, want.3), "{what}");
                    let state = same(fp, got.1, &want.1, !direct, &what);
                    assert_eq!(state, want.1, "{what}: {room:?}");
                    if fits {
                        assert_eq!(state.budget, QUIET - 1, "{what}");
                        assert_eq!(state.offset, int32_bits(s.off as i32), "{what}");
                    }
                }
                pushed += u32::from(direct);
                wrapped += u32::from(!direct);
            }
        }
    }
    assert!(pushed > 200 && wrapped > 50, "{pushed} {wrapped}");
}

/// The result, the state, the accumulator of a state, the exception, and the count of the site.
type Call = (u64, State, u64, Option<String>, i32);

/// The call `s` after [`prepare`], through [`site`] or entry 22.
fn call(iso: &mut Isolate, fp: *mut u64, s: &Site, through_site: bool) -> Call {
    let cx = &mut iso.cx;
    let r = if through_site {
        site(cx, fp, s).0
    } else {
        call_push(cx, fp, s)
    };
    let mut after = state(cx, fp);
    if r != 0 {
        (after.out_fp, after.out_pc) = (0, 0);
    }
    let acc = if r == 0 { cx.tier.out_acc } else { 0 };
    let thrown = cx.rt().take_pending();
    let thrown =
        (thrown != 0).then(|| format!("{:?}", crate::error::describe_exception(cx.rt(), thrown)));
    (r, after, acc, thrown, call_count(fp, s.off))
}

#[test]
fn t1_site_every_other_call_is_the_one_of_entry_22() {
    guarded_for(60, || {
        // With 1 realm a bound function with no bound argument has a way of its own.
        for realms in [1, 2] {
            other_calls(realms);
        }
    });
}

fn other_calls(realms: usize) {
    let Some((mut iso, fp)) = setup(false, true) else {
        return;
    };
    let [f, strict, object, host, class, cold] =
        ["s1", "t2", "O", "host", "C", "cold"].map(|n| global(&iso, n));
    let mut functions = vec![
        ("sloppy", f),
        ("strict", strict),
        ("host", host),
        ("a class", class),
        ("no vector", cold),
    ];
    if realms > 1 {
        let other = iso.with_cx(|cx| {
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| cx.run_script(program(), "t1s-other.js").map(|_| ()))?;
            cx.get(b, "s1").map(|v| v.bits())
        });
        let other = other.unwrap();
        // A function of the other realm with form T code.
        let fi = function_info(other);
        crate::feedback::ensure(&iso.rt, 0, fi);
        let at = core::ptr::from_ref(&TEXT[CALLEES.len()]).addr();
        let (kind, form) = (DispatchKind::Baseline, CodeForm::Threaded);
        // SAFETY: nothing calls the function while it has the fake range.
        unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
        functions.push(("another realm", other));
    }
    iso.cx.feedback_threshold = u32::MAX;
    let number = int32_bits(7);
    let mut cases: Vec<(String, u64)> = vec![
        ("undefined".into(), UNDEFINED),
        ("the number 7".into(), number),
        ("an object".into(), object),
    ];
    let keep = crate::object::new_array(&iso.rt, 0);
    let mut kept = 0;
    for (name, g) in functions {
        cases.push((name.into(), g));
        for n in [0, 1, 3] {
            for this in [UNDEFINED, object, number] {
                let args: Vec<u64> = (0..n).map(int32_bits).collect();
                let b = crate::bound::new_bound_function(&mut iso.cx, g, this, &args).unwrap();
                let twice = crate::bound::new_bound_function(&mut iso.cx, b, this, &args).unwrap();
                for (level, b) in [("bound", b), ("bound twice", twice)] {
                    // The GC does not see the list.
                    crate::object::array_set(&iso.rt, keep, kept, b);
                    kept += 1;
                    cases.push((format!("{level} {name} {n} {this:x}"), b));
                }
            }
        }
    }
    let mut thrown = 0;
    for (name, callee) in cases {
        for s in sites(fp) {
            for this in [object, number] {
                let what = format!("{name} {:?} {} {this:x}", s.op, s.args.len());
                let mut one = |through_site| {
                    prepare(&mut iso.cx, fp, &s, callee, this, QUIET);
                    call(&mut iso, fp, &s, through_site)
                };
                let want = one(false);
                let mut got = one(true);
                got.1 = same(fp, got.1, &want.1, true, &what);
                assert_eq!(got, want, "{what}");
                thrown += u32::from(want.3.is_some());
            }
        }
    }
    core::hint::black_box(keep);
    assert!(thrown > 100, "{thrown}");
}

#[test]
fn t1_site_a_forwarded_call_is_the_one_of_entry_22() {
    guarded_for(60, || {
        for code in [true, false] {
            let host = Some(&super::t1_call::HOST);
            let Some((mut iso, fp)) = setup_with(false, code, host) else {
                return;
            };
            let [fcall, fapply, object, hid, class, cold] =
                ["fcall", "fapply", "O", "hid", "C", "cold"].map(|n| global(&iso, n));
            let number = int32_bits(7);
            let mut functions: Vec<(&str, u64, bool)> = CALLEES
                .iter()
                .map(|&(name, strict, ..)| (name, global(&iso, name), strict))
                .collect();
            let plain = functions.len();
            let bound =
                crate::bound::new_bound_function(&mut iso.cx, functions[2].1, NULL, &[NULL]);
            let keep = crate::object::new_array(&iso.rt, 0);
            crate::object::array_set(&iso.rt, keep, 0, bound.unwrap());
            functions.extend([
                ("bound", bound.unwrap(), false),
                ("hid", hid, false),
                ("a class", class, true),
                ("no vector", cold, false),
                ("an object", object, false),
                ("a number", number, false),
                ("call", fcall, false),
            ]);
            iso.cx.feedback_threshold = u32::MAX;
            // The first run of each one records it as the one of its realm.
            let s = sites(fp);
            let first = s.iter().find(|s| s.op == Opcode::CallProperty0).unwrap();
            for f in [fcall, fapply] {
                prepare(&mut iso.cx, fp, first, f, cold, QUIET);
                let _ = call(&mut iso, fp, first, false);
            }
            let (mut taken, mut left) = (0, 0);
            for s in s.iter().filter(|s| s.receiver.is_some()) {
                for (k, &(name, f, strict)) in functions.iter().enumerate() {
                    for this in [UNDEFINED, object, number] {
                        for (budget, quiet) in [
                            (QUIET, true),
                            (2, true),
                            (1, false),
                            (BUDGET - CALL_WINDOW, true),
                            (BUDGET - CALL_WINDOW + 1, false),
                        ] {
                            for forwarder in [fcall, fapply] {
                                let n = s.args.len();
                                let what = format!("{name} {:?} {n} {this:x} at {budget}", s.op);
                                let mut one = |through_site| {
                                    prepare(&mut iso.cx, fp, s, forwarder, f, budget);
                                    if let Some(&a) = s.args.first() {
                                        // SAFETY: a register of the live frame `fp`.
                                        unsafe { *fp.offset(a) = this };
                                    }
                                    let hits = crate::call::FORWARDED_CALLS.with(|h| h.replace(0));
                                    let mut c = call(&mut iso, fp, s, through_site);
                                    let _ = hits;
                                    if c.1.budget > budget {
                                        c.1.budget = i64::MAX;
                                    }
                                    c
                                };
                                let want = one(false);
                                let mut got = one(true);
                                got.1 = same(fp, got.1, &want.1, true, &what);
                                assert_eq!(got, want, "{what}");
                                // The way of the assembly: it sets no `Cx::out_pc` for form T code.
                                let wraps = n > 0 && !strict && this == number;
                                let takes = k < plain && quiet && !wraps && forwarder == fcall;
                                taken += u32::from(takes);
                                left += u32::from(!takes);
                            }
                        }
                    }
                }
            }
            core::hint::black_box(keep);
            assert!(taken > 300 && left > 1000, "{taken} {left}");
        }
    });
}

#[test]
fn t1_site_the_unit_and_the_window_are_those_of_t0() {
    guarded_for(60, || {
        let Some((mut iso, fp)) = setup(true, true) else {
            return;
        };
        let edge = BUDGET - CALL_WINDOW;
        let f = global(&iso, "t2");
        let bind = |iso: &mut Isolate, args: &[u64]| {
            crate::bound::new_bound_function(&mut iso.cx, f, NULL, args).unwrap()
        };
        let callees = [
            f,
            global(&iso, "host"),
            bind(&mut iso, &[]),
            bind(&mut iso, &[NULL, NULL]),
        ];
        let (mut polls, mut records) = (0, 0);
        for s in sites(fp) {
            for (k, callee) in callees.into_iter().enumerate() {
                for budget in [
                    BUDGET + 64,
                    BUDGET,
                    edge + 3,
                    edge + 2,
                    edge + 1,
                    edge,
                    edge - 1,
                    4,
                    3,
                    2,
                    1,
                    0,
                    -3,
                ] {
                    let what = format!("{s:?} {k} at {budget}");
                    let mut one = |through_site| {
                        let before = call_count(fp, s.off);
                        prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, budget);
                        let mut c = call(&mut iso, fp, &s, through_site);
                        c.4 = i32::from(c.4 != before);
                        // A poll gives a new budget, with the next jitter of the isolate.
                        if c.1.budget > budget {
                            c.1.budget = i64::MAX;
                        }
                        c
                    };
                    let want = one(false);
                    let mut got = one(true);
                    got.1 = same(fp, got.1, &want.1, false, &what);
                    assert_eq!(got, want, "{what}");
                    polls += u32::from(want.1.budget == i64::MAX);
                    records += want.4;
                    // The assembly takes the calls that it can: with 1 unit, and with 2 for a bound function.
                    if k == 0 || k == 2 {
                        prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, budget);
                        let (_, fast) = site(&mut iso.cx, fp, &s);
                        let first = if k == 0 { 2 } else { 3 };
                        assert_eq!(
                            fast,
                            (first..=edge).contains(&budget),
                            "{what}: the assembly"
                        );
                    }
                }
            }
        }
        assert!(polls > 100 && records > 100, "{polls} {records}");
    });
}

#[test]
fn t1_site_a_second_realm_brings_its_test() {
    guarded_for(60, || {
        let Some((mut iso, fp)) = setup(false, true) else {
            return;
        };
        let one = crate::t1_call::call_site as *const () as usize;
        let more = crate::t1_call::call_site_realms as *const () as usize;
        assert_eq!(table_word(&iso.cx), one);
        let f = global(&iso, "s1");
        let other = iso.with_cx(|cx| {
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| cx.run_script(program(), "t1s-realm.js").map(|_| ()))?;
            cx.get(b, "s1").map(|v| v.bits())
        });
        assert_eq!(table_word(&iso.cx), more);
        let other = other.unwrap();
        let fi = function_info(other);
        crate::feedback::ensure(&iso.rt, 0, fi);
        let at = core::ptr::from_ref(&TEXT[CALLEES.len()]).addr();
        let (kind, form) = (DispatchKind::Baseline, CodeForm::Threaded);
        // SAFETY: nothing calls the function while it has the fake range.
        unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
        assert_ne!(fi.push.get(), push_word::NEVER, "only the realm says no");
        for s in sites(fp) {
            for (callee, same_realm) in [(f, true), (other, false)] {
                let what = format!("{s:?} {same_realm}");
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                let want = call(&mut iso, fp, &s, false);
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                let mut got = call(&mut iso, fp, &s, true);
                got.1 = same(fp, got.1, &want.1, false, &what);
                assert_eq!(got, want, "{what}");
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                assert_eq!(site(&mut iso.cx, fp, &s).1, same_realm, "{what}");
            }
        }
    });
}

#[test]
fn t1_site_the_push_word_follows_the_slot() {
    guarded_for(60, || {
        let Some((iso, fp)) = setup(false, false) else {
            return;
        };
        let check = |name: &str, want: Option<u32>, what: &str| {
            let fi = function_info(global(&iso, name));
            assert_eq!(fi.push.get(), fi.push_now(), "{name}: {what}");
            let word = want.map_or(push_word::NEVER, |low| {
                let call = fi.parameter_count << 2 | low;
                u64::from(call) << 32 | u64::from(8 * fi.register_count)
            });
            assert_eq!(fi.push.get(), word, "{name}: {what}");
        };
        let t0 = push_word::T0;
        for (i, (name, strict, ..)) in CALLEES.into_iter().enumerate() {
            let sloppy = if strict { 0 } else { push_word::SLOPPY };
            check(name, Some(t0 | sloppy), "in T0 with a vector");
            let fi = function_info(global(&iso, name));
            let at = core::ptr::from_ref(&TEXT[i]).addr();
            for (form, want) in [(CodeForm::Threaded, Some(sloppy)), (CodeForm::Nested, None)] {
                let kind = DispatchKind::Baseline;
                // SAFETY: nothing calls the function while it has the fake range.
                unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
                check(name, want, &format!("{form:?} code"));
                crate::native::uninstall_code(&iso.rt, fi).expect("uninstall");
                check(name, Some(t0 | sloppy), "in T0 again");
            }
        }
        check("host", None, "a host function");
        check("cold", None, "no vector");
        let cold = function_info(global(&iso, "cold"));
        crate::feedback::ensure(&iso.rt, 0, cold);
        check("cold", Some(t0 | push_word::SLOPPY), "its vector");
        let class = function_info(global(&iso, "C"));
        crate::feedback::ensure(&iso.rt, 0, class);
        check("C", None, "a class constructor");
        // The largest limit of a call that a push word may not cover: 1 argument less.
        let t2 = function_info(global(&iso, "t2")).push.get() >> 32;
        assert!(t2 as u32 <= push_word::limit(2) && t2 as u32 > push_word::limit(1));
        assert!((push_word::NEVER >> 32) as u32 > push_word::limit(255));
        let _ = fp;
    });
}
