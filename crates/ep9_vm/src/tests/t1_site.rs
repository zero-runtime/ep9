//! Tests of the RuntimeTable entry 26 `call_site`, the call of a site of T1 text (`t1_call.rs`). Every
//! test name starts with `t1_site_`. The caller frame, its call instructions and the callees are those of
//! `t1_frame.rs`; [`site`] is the text of a site, so each call goes through the assembly.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_site_is_the_frame_of_the_t0_push` | a callee with form T code and one in T0, 0 to 3 arguments, 0 to 3 formals, 6 receivers, sloppy and strict: each word is the one of entry 22, the arguments too; the registers at the target; the assembly pushes every one but a wrapper object for `this`; the last frame that fits, and 1 slot too few |
//! | `t1_site_every_other_call_is_the_one_of_entry_22` | each reason to leave the assembly: no function, a host function, bound functions, a class, a callee with no vector, another realm, a wrapper object: the result or the state, the budget and the exception are those of entry 22, with 1 realm and with 2 |
//! | `t1_site_a_forwarded_call_is_the_one_of_entry_22` | `f.call(this, ..)` and `f.apply(this, ..)` for each kind of `f`, 3 receivers and budgets at the edges: the result or the state is the one of entry 22, and entry 22 makes only the calls that nothing else can |
//! | `t1_site_the_list_of_apply_goes_into_the_frame` | `f.apply(this, list)` for 14 kinds of list, from none to 256 elements, with holes, doubles and no list at all: as above |
//! | `t1_site_a_bound_builtin_is_the_one_of_entry_22` | bound host functions, bound `call` and bound `apply`, 0 to 3 bound arguments, budgets at the edges and a full stack: as above, and a refused call takes no unit of its own |
//! | `t1_site_the_unit_and_the_window_are_those_of_t0` | budgets at the edges: the unit, the poll and the record of the call are those of entry 22 |
//! | `t1_site_a_second_realm_brings_its_test` | the table word before and after the second realm, a callee of each realm and bound functions of them |
//! | `t1_site_the_push_word_follows_the_slot` | the push word after each install (form N code has none), each uninstall and the vector |
//! | `t1_site_the_unwinder_of_windows_knows_the_entries` | Windows: the unwinder finds the caller of T1 text from each place of the entries 26 and 27 where the native stack moves |
//! | `t1_site_the_unwinder_of_linux_knows_the_entries` | Linux: each piece of the assembly has unwind data of its own, also the way in through 1 jump (`tier::FarJumps`) |
//! | (`t1_frame.rs`) | the host functions, the leaf forms and the bound functions with arguments also run through [`site`] |

use super::t1_frame::{
    CALLEES, MARK, MARKER, QUIET, Site, State, TEXT, call_count, call_push, global, prepare,
    program, setup, setup_in, sites, state, top,
};
use super::t1_lean::guarded_for;
use ep9_bytecode::Opcode;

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
use crate::{Dispatch, Isolate};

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
    let (mut iso, fp) = setup(false, code);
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
        (thrown != 0).then(|| format!("{:?}", crate::error::describe_exception(cx, thrown)));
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
    let (mut iso, fp) = setup_in(Dispatch::Match, false, true, None);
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
            let (mut iso, fp) = setup_in(Dispatch::Match, false, code, host);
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
            record_forwarders(&mut iso, fp);
            let (mut taken, mut left) = (0, 0);
            for s in sites(fp).iter().filter(|s| s.receiver.is_some()) {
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
                                let first = s.args.first().map(|&a| (a, this));
                                let set: Vec<(isize, u64)> = first.into_iter().collect();
                                // A sloppy callee needs a wrapper; the second argument is no list.
                                let wraps = n > 0 && !strict && this == number;
                                let no_list = forwarder == fapply && n > 1;
                                let takes = !no_list
                                    && match name {
                                        // It takes 2 units.
                                        "bound" => quiet && budget > 2,
                                        "hid" => budget <= BUDGET - CALL_WINDOW,
                                        _ => k < plain && quiet && !wraps,
                                    };
                                let called = (forwarder, f);
                                if name == "bound" && takes {
                                    let mut args = vec![NULL];
                                    if forwarder == fcall {
                                        args.extend((1..n).map(|i| int32_bits(100 + i as i32)));
                                    }
                                    let frame = (budget, functions[2].1, &args[..]);
                                    bound_frame_is(&mut iso, fp, s, called, &set, frame, &what);
                                    taken += 1;
                                    continue;
                                }
                                let site_made =
                                    as_entry_22(&mut iso, fp, s, called, &set, budget, &what);
                                assert_eq!(site_made, takes, "{what}: the way");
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

/// The first run of `fcall` and `fapply` records each one as the `call` and the `apply` of its realm.
fn record_forwarders(iso: &mut Isolate, fp: *mut u64) {
    let cold = global(iso, "cold");
    let s = sites(fp);
    let first = s.iter().find(|s| s.op == Opcode::CallProperty0).unwrap();
    for name in ["fcall", "fapply"] {
        let f = global(iso, name);
        prepare(&mut iso.cx, fp, first, f, cold, QUIET);
        let _ = call(iso, fp, first, false);
    }
}

/// The call `s` of `callee` on `this`, with the registers `set`, through entry 22 and then through [`site`],
/// and whether the site made it with no entry 22.
fn both(
    iso: &mut Isolate,
    fp: *mut u64,
    s: &Site,
    (callee, this): (u64, u64),
    set: &[(isize, u64)],
    budget: i64,
) -> (Call, Call, bool) {
    let mut one = |through_site| {
        prepare(&mut iso.cx, fp, s, callee, this, budget);
        for &(register, v) in set {
            // SAFETY: a register of the live frame `fp`.
            unsafe { *fp.offset(register) = v };
        }
        crate::t1_call::OTHER_CALLS.with(|n| n.set(0));
        let mut c = call(iso, fp, s, through_site);
        // A poll gives a new budget, with the next jitter of the isolate.
        if c.1.budget > budget {
            c.1.budget = i64::MAX;
        }
        (c, crate::t1_call::OTHER_CALLS.with(|n| n.get()))
    };
    // Again while another test has the fast paths of its isolate off: then entry 22 makes each of these calls.
    let ((want, _), (got, other)) = loop {
        let (calls, on) = crate::call::with_all_fast_paths_on(|| (one(false), one(true)));
        if on {
            break calls;
        }
        std::thread::yield_now();
    };
    assert!(other <= 1, "{s:?}: entry 22 made it {other} times");
    (want, got, other == 0)
}

/// [`both`]: the result, the state, the budget and the exception are equal.
fn as_entry_22(
    iso: &mut Isolate,
    fp: *mut u64,
    s: &Site,
    callee: (u64, u64),
    set: &[(isize, u64)],
    budget: i64,
    what: &str,
) -> bool {
    let (want, mut got, site_made) = both(iso, fp, s, callee, set, budget);
    got.1 = same(fp, got.1, &want.1, true, what);
    assert_eq!(got, want, "{what}");
    site_made
}

/// `f.call(..)` or `f.apply(..)` of a bound function `f` of the sloppy function `target` with the arguments
/// `args`: the site pushes the frame of `target`, where the host function that entry 22 calls runs `target`
/// to its end. The budget is the same.
fn bound_frame_is(
    iso: &mut Isolate,
    fp: *mut u64,
    s: &Site,
    callee: (u64, u64),
    set: &[(isize, u64)],
    (budget, target, args): (i64, u64, &[u64]),
    what: &str,
) {
    let (want, got, site_made) = both(iso, fp, s, callee, set, budget);
    assert!(
        site_made && want.0 == UNDEFINED && got.0 == 0,
        "{what}: {want:?} {got:?}"
    );
    assert_eq!((got.1.budget, &got.3), (want.1.budget, &want.3), "{what}");
    let new = core::ptr::with_exposed_provenance::<u64>(got.1.out_fp);
    // SAFETY: slots of the live frame that the site pushed.
    let at = |i: isize| unsafe { *new.offset(i) };
    let global = iso.cx.global_this;
    assert_eq!(FrameRef(new.cast_mut()).caller().0, fp, "{what}");
    assert_eq!(
        [at(slot::CALLEE), at(slot::RECEIVER)],
        [target, global],
        "{what}"
    );
    assert_eq!(at(slot::ARGC), int32_bits(args.len() as i32), "{what}");
    for i in 0..function_info(target).parameter_count.max(args.len() as u32) {
        let want = args.get(i as usize).copied().unwrap_or(UNDEFINED);
        assert_eq!(at(slot::PARAM0 - i as isize), want, "{what}: argument {i}");
    }
}

#[test]
fn t1_site_the_list_of_apply_goes_into_the_frame() {
    guarded_for(60, || {
        let host = Some(&super::t1_call::HOST);
        let (mut iso, fp) = setup_in(Dispatch::Match, false, true, host);
        let [fapply, object, hid, sloppy, strict] =
            ["fapply", "O", "hid", "s1", "t3"].map(|n| global(&iso, n));
        iso.cx.feedback_threshold = u32::MAX;
        record_forwarders(&mut iso, fp);
        let keep = crate::object::new_array(&iso.rt, 0);
        let half = crate::Value::number(0.5).to_bits();
        let mut kept = 0;
        let mut list = |v: &[(u32, u64)]| {
            let a = crate::object::new_array(&iso.rt, 0);
            // The GC does not see the lists.
            crate::object::array_set(&iso.rt, keep, kept, a);
            kept += 1;
            for &(i, v) in v {
                crate::object::array_set(&iso.rt, a, i, v);
            }
            a
        };
        let many = |n: u32| {
            (0..n)
                .map(|i| (i, int32_bits(i as i32)))
                .collect::<Vec<_>>()
        };
        // The list, its length, and whether its elements can go into the frame.
        let lists = [
            ("undefined", UNDEFINED, 0, true),
            ("null", NULL, 0, true),
            ("empty", list(&[]), 0, true),
            ("1 element", list(&[(0, object)]), 1, true),
            (
                "3 elements",
                list(&[(0, half), (1, NULL), (2, object)]),
                3,
                true,
            ),
            ("1 double", list(&[(0, half)]), 1, true),
            ("2 doubles", list(&[(0, half), (1, half)]), 2, true),
            ("20 elements", list(&many(20)), 20, true),
            ("255 elements", list(&many(255)), 255, true),
            ("256 elements", list(&many(256)), 256, false),
            ("a hole", list(&[(0, half), (2, object)]), 3, false),
            ("only holes", list(&[(3, NULL)]), 4, false),
            ("an object", object, 0, false),
            ("a number", int32_bits(5), 0, false),
        ];
        let (mut taken, mut left) = (0, 0);
        for s in sites(fp) {
            // With 1 argument there is no list.
            if s.receiver.is_none() || s.args.len() < 2 {
                continue;
            }
            for (list_name, list, n, plain) in lists {
                for (name, f) in [("hid", hid), ("sloppy", sloppy), ("strict", strict)] {
                    // The words that the tests compare hold the frames of short lists only.
                    if n > 20 && f != hid {
                        continue;
                    }
                    for this in [UNDEFINED, object] {
                        for budget in [QUIET, 3, 1, 0, BUDGET] {
                            let what = format!("{name} {:?} {list_name} {this:x} {budget}", s.op);
                            let set = [(s.args[0], this), (s.args[1], list)];
                            let site_made =
                                as_entry_22(&mut iso, fp, &s, (fapply, f), &set, budget, &what);
                            let least = if f == hid { 1 } else { 2 };
                            let takes = plain && budget >= least && budget < BUDGET;
                            assert_eq!(site_made, takes, "{what}: the way");
                            taken += u32::from(takes);
                            left += u32::from(!takes);
                        }
                    }
                }
            }
        }
        core::hint::black_box(keep);
        assert!(taken > 100 && left > 100, "{taken} {left}");
    });
}

#[test]
fn t1_site_a_bound_builtin_is_the_one_of_entry_22() {
    guarded_for(60, || {
        let host = Some(&super::t1_call::HOST);
        let (mut iso, fp) = setup_in(Dispatch::Match, false, true, host);
        let [fcall, fapply, object, hid, sloppy, strict, class, cold] =
            ["fcall", "fapply", "O", "hid", "s1", "t2", "C", "cold"].map(|n| global(&iso, n));
        iso.cx.feedback_threshold = u32::MAX;
        record_forwarders(&mut iso, fp);
        let keep = crate::object::new_array(&iso.rt, 0);
        let mut kept = 0;
        let mut bind = |target, this, args: &[u64]| {
            let b = crate::bound::new_bound_function(&mut iso.cx, target, this, args).unwrap();
            // The GC does not see the list.
            crate::object::array_set(&iso.rt, keep, kept, b);
            kept += 1;
            b
        };
        let number = int32_bits(7);
        let inner = bind(strict, NULL, &[]);
        let mut callees = Vec::new();
        for first in [UNDEFINED, object, number] {
            for n in [0, 1, 3] {
                let args = &[first, NULL, object][..n];
                for (name, target, this, plain) in [
                    ("hid", hid, object, true),
                    ("hid of a function", hid, strict, true),
                    ("call of hid", fcall, hid, true),
                    ("call of a strict function", fcall, strict, true),
                    ("call of a sloppy function", fcall, sloppy, true),
                    ("call of a class", fcall, class, false),
                    ("call of a function with no vector", fcall, cold, false),
                    ("call of a bound function", fcall, inner, false),
                    ("call of call", fcall, fcall, false),
                    ("call of no function", fcall, number, false),
                    ("apply of hid", fapply, hid, false),
                    ("apply of a function", fapply, strict, false),
                ] {
                    callees.push((name, bind(target, this, args), n, first, plain));
                }
            }
        }
        let (mut taken, mut left) = (0, 0);
        let whole = iso.cx.stack_limit;
        for s in sites(fp) {
            for &(name, callee, n, first, plain) in &callees {
                // The `this` of the callee of `call`: a sloppy one needs a wrapper for a number. (The
                // arguments of a site are numbers.)
                let this = if n > 0 { first } else { number };
                let wraps =
                    name == "call of a sloppy function" && this == number && n + s.args.len() > 0;
                for budget in [
                    QUIET,
                    4,
                    3,
                    2,
                    1,
                    0,
                    BUDGET - CALL_WINDOW + 1,
                    BUDGET - CALL_WINDOW,
                ] {
                    let what = format!("{name} {n} {first:x} {:?} {} {budget}", s.op, s.args.len());
                    let site_made =
                        as_entry_22(&mut iso, fp, &s, (callee, object), &[], budget, &what);
                    let takes = plain && !wraps && (3..=BUDGET - CALL_WINDOW).contains(&budget);
                    assert_eq!(site_made, takes, "{what}: the way");
                    taken += u32::from(takes);
                    left += u32::from(!takes);
                }
                // The stack ends before, in and after the frames.
                for room in 0..24 {
                    iso.cx.stack_limit = top(fp).wrapping_add(room);
                    let what = format!("{name} {n} {first:x} {s:?}, {room} slots");
                    as_entry_22(&mut iso, fp, &s, (callee, object), &[], QUIET, &what);
                    iso.cx.stack_limit = whole;
                }
            }
        }
        core::hint::black_box(keep);
        assert!(taken > 300 && left > 1000, "{taken} {left}");
    });
}

#[test]
fn t1_site_the_unit_and_the_window_are_those_of_t0() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(true, true);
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
        let (mut iso, fp) = setup_in(Dispatch::Match, false, true, None);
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
        let mut bind = |target, args: &[u64]| {
            crate::bound::new_bound_function(&mut iso.cx, target, NULL, args).unwrap()
        };
        let bound = bind(f, &[]);
        // The assembly takes a function of the current realm, and a bound one with such a target.
        let callees = [
            ("this realm", f, true),
            ("another realm", other, false),
            ("bound", bound, true),
            ("bound, another realm", bind(other, &[]), false),
            ("bound with an argument", bind(f, &[NULL]), false),
            ("bound twice", bind(bound, &[]), false),
        ];
        for s in sites(fp) {
            for (name, callee, fast) in callees {
                let what = format!("{s:?} {name}");
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                let want = call(&mut iso, fp, &s, false);
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                let mut got = call(&mut iso, fp, &s, true);
                got.1 = same(fp, got.1, &want.1, false, &what);
                assert_eq!(got, want, "{what}");
                prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
                assert_eq!(site(&mut iso.cx, fp, &s).1, fast, "{what}");
            }
        }
    });
}

#[test]
fn t1_site_the_push_word_follows_the_slot() {
    guarded_for(60, || {
        let (iso, fp) = setup(false, false);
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
        let fi = function_info(global(&iso, "t2"));
        for twin in [0, core::ptr::from_ref(fi).addr()] {
            fi.set_debug_copy(twin);
            check("t2", None, "a debug copy");
            fi.install_bytecode();
            assert_ne!(fi.push.get(), push_word::NEVER, "t2 after its debug copy");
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

/// A sampled stack can start in any of the assembly. Without unwind data of its own a piece ends the walk.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn t1_site_the_unwinder_of_linux_knows_the_entries() {
    unsafe extern "C" {
        /// libgcc: the unwind data of the function at `pc`, or null. The last word of `bases` gets the start
        /// of that function.
        fn _Unwind_Find_FDE(pc: usize, bases: *mut [usize; 3]) -> *const u8;
    }
    for (name, at) in crate::t1_call::texts() {
        let mut bases = [0; 3];
        // SAFETY: `bases` has the 3 words that the function writes; `pc` is only compared.
        let data = unsafe { _Unwind_Find_FDE(at, &raw mut bases) };
        assert!(!data.is_null(), "{name} has no unwind data");
        assert_eq!(bases[2], at, "{name}");
    }
}

/// The unwind info of the assembly on Windows. The text of these 4 functions is the same in each build.
#[cfg(windows)]
#[test]
fn t1_site_the_unwinder_of_windows_knows_the_entries() {
    use ep9_platform::unwind::{FrameRegisters, unwind_step};
    // The stack at the entry of `placed_site`, or of the text: the return address, then what each push
    // writes. Nothing reads these numbers as addresses.
    const CALLER: [usize; 5] = [
        0xca11_0001,
        0xca11_0002,
        0xca11_0003,
        0xca11_0004,
        0xca11_0005,
    ];
    const TOP: usize = 24;
    let mut words: Vec<usize> = (0..48).map(|i| 0xbad0_0000 + i).collect();
    for (i, word) in CALLER.into_iter().enumerate() {
        words[TOP - i] = word;
    }
    let top = words.as_ptr() as usize + 8 * TOP;
    let [rip, rbp, r13, r14, r15] = CALLER;
    let want = FrameRegisters {
        rip,
        rsp: top + 8,
        rbp,
        r13,
        r14,
        r15,
    };
    let check = |what: &str, at: FrameRegisters| {
        // SAFETY: the unwind info of the 4 functions reads at most the 6 words from `at.rsp` on, in `words`.
        let got = unsafe { unwind_step(at) };
        assert_eq!(got, want, "{what}: {at:x?}");
    };
    let bytes = |at: usize, len: usize| {
        // SAFETY: the start of a function of this program that is longer.
        unsafe { core::slice::from_raw_parts(at as *const u8, len) }
    };
    let [placed, other, leave, resume] = crate::t1_call::stack_users();

    // push rbp; sub rsp, 32. And push rbp alone.
    assert_eq!(bytes(placed, 5), [0x55, 0x48, 0x83, 0xec, 0x20]);
    assert_eq!(bytes(other, 1), [0x55]);
    let only_rbp = |rip, below| FrameRegisters {
        rip,
        rsp: top - below,
        rbp: if below == 0 { rbp } else { 0xbad5 },
        ..want
    };
    for (at, below) in [(0, 0), (1, 8), (5, 40), (9, 40)] {
        check("placed_site", only_rbp(placed + at, below));
    }
    for (at, below) in [(0, 0), (1, 8), (6, 8)] {
        check("other_site", only_rbp(other + at, below));
    }

    // The record of T1 text: push rbp; mov rbp, rsp; push r13; push r14; push r15; sub rsp, 8.
    #[rustfmt::skip]
    let record = [0x55, 0x48, 0x89, 0xe5, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x83, 0xec, 0x08];
    assert_eq!(bytes(resume, 14), record);
    let framed = |rip, below: usize| {
        // The registers that are pushed have other values.
        let now = |pushed: usize, old| if below < pushed { old } else { 0xbad5 };
        FrameRegisters {
            rip,
            rsp: top - below,
            rbp: now(8, rbp),
            r13: now(16, r13),
            r14: now(24, r14),
            r15: now(32, r15),
        }
    };
    for (at, below) in [
        (0, 0),
        (1, 8),
        (4, 8),
        (6, 16),
        (8, 24),
        (10, 32),
        (14, 40),
        (17, 40),
    ] {
        check("resume_site", framed(resume + at, below));
    }

    // add rsp, 8; pop r15; pop r14; pop r13; pop rbp; jmp rax with REX.W.
    #[rustfmt::skip]
    let epilogue = [0x48, 0x83, 0xc4, 0x08, 0x41, 0x5f, 0x41, 0x5e, 0x41, 0x5d, 0x5d, 0x48, 0xff, 0xe0];
    let end = bytes(leave, 40)
        .windows(epilogue.len())
        .position(|w| w == epilogue)
        .expect("the epilogue");
    for at in [0, 3, end] {
        check("leave_site", framed(leave + at, 40));
    }
    for (at, below) in [(4, 32), (6, 24), (8, 16), (10, 8), (11, 0)] {
        check("leave_site", framed(leave + end + at, below));
    }

    // Pure leaf stubs (`call_site`, `bound_site`, `call_site_realms`): never move RSP, even with
    // `tier-stats` enabled, so the Win64 leaf rule unwinds every instruction back to the site.
    // All three end with `jmp {placed}; jmp {other}`.
    let leaf_at = |rip| FrameRegisters {
        rip,
        rsp: top,
        rbp,
        r13,
        r14,
        r15,
    };
    let jmp_to = |base: usize, code: &[u8], i: usize, target: usize| -> Option<usize> {
        if code.get(i) == Some(&0xe9) && i + 5 <= code.len() {
            let rel = i32::from_le_bytes(code[i + 1..i + 5].try_into().unwrap());
            if base.wrapping_add(i + 5).wrapping_add_signed(rel as isize) == target {
                return Some(i + 5);
            }
        }
        if code.get(i) == Some(&0xeb) && i + 2 <= code.len() {
            let rel = code[i + 1] as i8;
            if base.wrapping_add(i + 2).wrapping_add_signed(rel as isize) == target {
                return Some(i + 2);
            }
        }
        None
    };
    // `test r10b, 2; jne 41f; add r11, DIRECT_ENTRY; ret` (note `0xc3` is also the ModRM byte of
    // `add r11, imm8`, so match the whole 11-byte sequence).
    #[rustfmt::skip]
    let direct_ret = [
        0x41, 0xf6, 0xc2, 0x02,
        0x75, 0x05,
        0x49, 0x83, 0xc3, crate::layout::DIRECT_ENTRY as u8,
        0xc3,
    ];
    for (name, addr) in crate::t1_call::leaf_stubs() {
        let max_len = if name == "call_site_realms" { 160 } else { 640 };
        let code = bytes(addr, max_len);
        let end = (0..code.len())
            .find_map(|i| {
                let mid = jmp_to(addr, code, i, placed)?;
                jmp_to(addr, code, mid, other)
            })
            .unwrap_or_else(|| panic!("{name}: no trailing `jmp placed_site; jmp other_site`"));
        if name != "call_site_realms" {
            let ret_seq = code[..end]
                .windows(direct_ret.len())
                .position(|w| w == direct_ret)
                .unwrap_or_else(|| panic!("{name}: no direct return sequence"));
            // Followed by `41: mov r10, r11` (3 bytes), `lea r11, [rip + leave_site]` (7 bytes),
            // and `ret` (`0xc3`, 1 byte).
            assert_eq!(
                code[ret_seq + 14..ret_seq + 17],
                [0x4c, 0x8d, 0x1d],
                "{name}: expected `lea r11, [rip + leave_site]`"
            );
            assert_eq!(code[ret_seq + 21], 0xc3, "{name}: expected T0 ret");
            #[cfg(feature = "tier-stats")]
            {
                let test_t0 = [0x41, 0xf6, 0xc2, 0x02];
                let stats_test = code[..ret_seq]
                    .windows(4)
                    .position(|w| w == test_t0)
                    .unwrap_or_else(|| {
                        panic!("{name}: no tier-stats `test r10b, 2` before direct ret")
                    });
                assert!(
                    code[stats_test..ret_seq].contains(&0xf0),
                    "{name}: expected inline `lock add` for tier-stats before direct ret"
                );
            }
        }
        for off in 0..end {
            check(name, leaf_at(addr + off));
        }
    }
}

/// With `tier-stats`, the inline atomic counter in `call_site` and `bound_site` counts both
/// Direct (form T) and T0 fast pushes without moving RSP.
#[cfg(feature = "tier-stats")]
#[test]
fn t1_site_tier_stats_counts_fast_pushes() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(false, false);
        let direct_fn = global(&iso, "s1");
        let direct_fi = function_info(direct_fn);
        let at = core::ptr::from_ref(&TEXT[1]).addr();
        // SAFETY: `s1` is never jumped into here; `site` only returns its target address.
        unsafe {
            install_code_form(
                &iso.rt,
                direct_fi,
                DispatchKind::Baseline,
                CodeForm::Threaded,
                at..at + 1,
            )
        }
        .unwrap();
        let t0_fn = global(&iso, "t1");
        let bound_direct =
            crate::bound::new_bound_function(&mut iso.cx, direct_fn, NULL, &[]).unwrap();
        let bound_t0 = crate::bound::new_bound_function(&mut iso.cx, t0_fn, NULL, &[]).unwrap();
        let s = sites(fp)
            .into_iter()
            .find(|s| s.args.len() == 1)
            .expect("a 1-arg call site");
        for (callee, idx, label) in [
            (
                direct_fn,
                crate::native::CallFrame::Direct as usize,
                "call_site Direct",
            ),
            (t0_fn, crate::native::CallFrame::T0 as usize, "call_site T0"),
            (
                bound_direct,
                crate::native::CallFrame::Direct as usize,
                "bound_site Direct",
            ),
            (
                bound_t0,
                crate::native::CallFrame::T0 as usize,
                "bound_site T0",
            ),
        ] {
            let before = crate::native::call_frame_counts()[idx];
            prepare(&mut iso.cx, fp, &s, callee, UNDEFINED, QUIET);
            let (_, fast) = site(&mut iso.cx, fp, &s);
            assert!(fast, "{label}: expected assembly fast path");
            let after = crate::native::call_frame_counts()[idx];
            assert!(
                after > before,
                "{label}: count did not increment ({before} -> {after})"
            );
        }
    });
}
