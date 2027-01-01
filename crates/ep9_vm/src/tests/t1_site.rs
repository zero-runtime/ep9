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
    CALLEES, MARK, MARKER, QUIET, Site, State, call_count, call_push, global, prepare, program,
    setup, setup_in, sites, state, top,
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

/// The registers of a site at its call, then those at the place where the call goes on.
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
    /// The address of the jump there ([`code`], [`leave`]), and 0 for the return address.
    target: usize,
    info: usize,
    t0: usize,
    /// The marker R.
    marker: usize,
    /// The data register behind the return address.
    data: u64,
    /// [`land`], for x86-64.
    land: usize,
    /// T0 and T2 at the call, and the data register.
    first: u64,
    third: u64,
    vector: u64,
}

/// The size of each code in [`strip`].
const CODE: usize = 64;

/// The address of the fake form T code `i` (0 to 15). A jump to its direct entry goes to [`land`].
pub(super) fn code(i: usize) -> usize {
    assert!(i < 16);
    // The entry itself has no work here: a test starts no code from T0.
    strip as *const () as usize + CODE * i
}

/// The codes of [`code`]: each one has no work up to its end.
///
/// # Safety
/// Only [`run`] comes here, by the entry that it calls.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn strip() {
    core::arch::naked_asm!(
        ".rept 16",
        ".rept 15",
        "nop",
        ".endr",
        "b {land}",
        ".endr",
        land = sym land,
    )
}

/// The codes of [`code`]: each one has no work up to its end.
///
/// # Safety
/// Only [`run`] comes here, by the entry that it calls.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "sysv64" fn strip() {
    core::arch::naked_asm!(
        ".rept 16",
        ".rept 61",
        "nop",
        ".endr",
        // `jmp qword ptr [rbx + 96]`.
        ".byte 0xff, 0x63, 96",
        ".endr",
    )
}

/// The place of the leave to T0 in the `Cx` word that the assembly reads.
///
/// # Safety
/// As [`strip`].
#[unsafe(naked)]
unsafe extern "C" fn leave() {
    #[cfg(target_arch = "aarch64")]
    core::arch::naked_asm!("b {land}", land = sym land);
    #[cfg(target_arch = "x86_64")]
    core::arch::naked_asm!("jmp {land}", land = sym land)
}

/// The end of [`run`]: the registers go back, and it returns.
///
/// # Safety
/// The stack is that of [`run`], and x19 (rbx) is its argument.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn land() {
    core::arch::naked_asm!(
        "str x0, [x19, #32]",
        "stp x16, x11, [x19, #56]",
        "str x9, [x19, #72]",
        "str x27, [x19, #88]",
        "str x26, [x19, #8]",
        "ldp x19, x20, [sp, #16]",
        "ldp x21, x22, [sp, #32]",
        "ldp x23, x24, [sp, #48]",
        "ldp x25, x26, [sp, #64]",
        "ldp x27, x28, [sp, #80]",
        "ldp x29, x30, [sp], #112",
        "ret",
    )
}

/// The end of [`run`]: the registers go back, and it returns.
///
/// # Safety
/// The stack is that of [`run`], and x19 (rbx) is its argument.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "sysv64" fn land() {
    core::arch::naked_asm!(
        "mov qword ptr [rbx + 32], rax",
        "mov qword ptr [rbx + 56], r11",
        "mov qword ptr [rbx + 64], r9",
        "mov qword ptr [rbx + 72], r10",
        "mov qword ptr [rbx + 88], r14",
        "mov qword ptr [rbx + 8], r13",
        "add rsp, 8",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
    )
}

/// The text of a site from its call on.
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
        "adr x8, 1f",
        "str x8, [x19, #80]",
        "ldp x28, x26, [x19]",
        "ldp x10, x13, [x19, #16]",
        "ldp x0, x16, [x19, #32]",
        "ldp w2, w3, [x19, #48]",
        "ldp x9, x11, [x19, #104]",
        "ldr x27, [x19, #120]",
        "blr x16",
        "1:",
        "ldr x27, [x15, #{vector}]",
        "mov x11, x15",
        "mov x16, #0",
        "b {land}",
        ".cfi_endproc",
        vector = const core::mem::offset_of!(crate::unit::FunctionInfo, vector),
        land = sym land,
    )
}

/// The text of a site from its call on.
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
        "lea r10, [rip + 1f]",
        "mov qword ptr [rbx + 80], r10",
        "mov r15, qword ptr [rbx]",
        "mov r13, qword ptr [rbx + 8]",
        "mov r8, qword ptr [rbx + 16]",
        "mov rsi, qword ptr [rbx + 24]",
        "mov rax, qword ptr [rbx + 32]",
        "mov r11, qword ptr [rbx + 40]",
        "mov edx, dword ptr [rbx + 48]",
        "mov ecx, dword ptr [rbx + 52]",
        "mov r10, qword ptr [rbx + 104]",
        "mov r9, qword ptr [rbx + 112]",
        "mov r14, qword ptr [rbx + 120]",
        // As in a site: the marker is the last byte of an instruction with the offset, and 5 bytes come
        // behind it.
        "or edx, 0xfb000000",
        ".byte 0xa8",
        "1:",
        ".byte 0xfb, 0x66, 0x90",
        "call r11",
        "xor r11d, r11d",
        "jmp {land}",
        #[cfg(windows)]
        ".seh_endproc",
        land = sym land,
    )
}

thread_local! {
    /// True: [`site`] goes to the text for its argument count, and false: to entry 26.
    static TEXTS: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// True: each new isolate gets a second realm ([`more_realms`]).
    static REALMS: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Runs `f` with each way into the assembly ([`TEXTS`]), with the texts also in isolates with 2 realms.
pub(super) fn each_way(f: impl Fn()) {
    for (texts, realms) in [(false, false), (true, false), (true, true)] {
        // A `tier-stats` build has no texts.
        if texts && crate::t1_call::site_text(None, false).is_empty() {
            continue;
        }
        TEXTS.with(|t| t.set(texts));
        REALMS.with(|r| r.set(realms));
        f();
    }
    REALMS.with(|r| r.set(false));
}

/// The new isolate of a test gets its second realm, if [`each_way`] asks for one.
pub(super) fn more_realms(iso: &mut Isolate) {
    if REALMS.with(|r| r.get()) {
        iso.with_cx(|cx| cx.create_realm().map(drop)).unwrap();
    }
}

/// The stack of `cx` ends at `limit`.
pub(super) fn set_limit(cx: &mut Cx, limit: *mut u64) {
    cx.stack_limit = limit;
    crate::t1_call::set_site_limit(cx);
}

/// Entry `entry` in the inline table of `cx`.
fn table_word(cx: &Cx, entry: usize) -> usize {
    let cx = core::ptr::from_ref(cx).cast::<u8>();
    // SAFETY: a word of the inline table of a live `Cx`.
    unsafe { cx.add(layout::CX_RT_INLINE + entry).cast::<usize>().read() }
}

/// The registers of a site at its call.
#[derive(Clone, Copy, Debug)]
pub(super) struct Operands {
    /// The routine: an entry of the table, or the copy of a text.
    pub entry: usize,
    pub t: [u64; 4],
    pub acc: u64,
    pub off: u32,
    pub limit: u32,
}

/// The call of the routine `o` at the frame `fp`, with the result and the state of entry 22 for the same
/// instruction ([`call_push`]). The bool: the assembly pushed the frame, with no Rust.
fn go(cx: &mut Cx, fp: *mut u64, o: Operands, what: &str) -> (u64, bool) {
    // No Rust function of this path leaves it as it is.
    let mark = core::ptr::without_provenance_mut(8);
    cx.out_fp = mark;
    let vector = FrameRef(fp).info().vector.get();
    let mut r = Regs {
        cx: core::ptr::from_mut(cx).cast(),
        fp,
        place: core::ptr::with_exposed_provenance_mut(o.t[1] as usize),
        callee: o.t[3],
        acc: o.acc,
        entry: o.entry,
        off: o.off,
        limit: o.limit,
        target: 0,
        info: 0,
        t0: 0,
        marker: 0,
        data: 0,
        land: land as *const () as usize,
        first: o.t[0],
        third: o.t[2],
        vector,
    };
    let saved = crate::t1_call::set_leave_word(cx, leave as *const () as usize);
    // SAFETY: the state of a site for the instruction at `off` of the live top frame `fp`. Each target is in
    // `strip`, or `leave`, or behind the call.
    unsafe { run(&raw mut r) };
    crate::t1_call::set_leave_word(cx, saved);
    let fast = cx.out_fp == mark;
    let info = |fp: *mut u64| core::ptr::from_ref(FrameRef(fp).info()).addr();
    if r.target == 0 {
        assert_ne!(r.acc, 0, "{what}: no result");
        assert_eq!((r.fp, r.info), (fp, info(fp)), "{what}: the way back");
        assert_eq!(r.data, vector, "{what}: the data register");
        return (r.acc, false);
    }
    cx.out_fp = r.fp;
    cx.tier.out_acc = r.acc;
    if r.target == leave as *const () as usize {
        cx.out_pc = core::ptr::with_exposed_provenance(r.t0);
    } else {
        let fi = FrameRef(r.fp).info();
        assert_eq!(r.info, info(r.fp), "{what}: the state at DE");
        let direct = fi.slot.entry() + layout::DIRECT_ENTRY as usize;
        assert_eq!(r.target, direct, "{what}: the target");
        // The text at DE writes the registers.
        for i in 0..fi.register_count as usize {
            // SAFETY: a register of the new frame.
            unsafe { *r.fp.add(i) = UNDEFINED };
        }
        cx.out_pc = crate::call::start_pc(fi).expect("a stub");
    }
    if r.fp > fp {
        // The lowest new frame: a construct has the stub frame below the one of the constructor.
        let mut low = r.fp;
        while FrameRef(low).caller().0 != fp {
            low = FrameRef(low).caller().0;
        }
        // SAFETY: a header slot of the new frame.
        unsafe {
            let pc = low.offset(slot::RETURN_PC);
            assert_eq!(*pc, native_of(r.marker as *const u8), "{what}: R");
            *pc = native_of(MARKER.as_ptr());
        }
    }
    (0, fast)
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
    write_args(fp, place, &s.args);
    let mut o = Operands {
        entry: table_word(cx, layout::RT_CALL_SITE),
        t: [
            0xbad,
            place.expose_provenance() as u64,
            0xbad,
            register(s.callee),
        ],
        acc: s.receiver.map_or(UNDEFINED, register),
        off: s.off,
        limit: push_word::limit(argc as u32),
    };
    if with_texts() {
        // Such a site sets no operand that the text knows.
        let count = Some(argc).filter(|&n| n < layout::SITE_TEXTS);
        o.entry = crate::t1_call::site_text(count, s.receiver.is_some())
            .as_ptr()
            .addr();
        if s.receiver.is_none() {
            o.acc = 0xbad;
        }
        if count.is_some() {
            o.limit = 0xbad;
        }
    }
    go(cx, fp, o, &format!("{s:?}"))
}

/// The registers `args` of `fp` go to the arguments of the frame at `place`, as a site puts them there.
fn write_args(fp: *mut u64, place: *mut u64, args: &[isize]) {
    for (i, &a) in args.iter().enumerate() {
        // SAFETY: a register of the live frame `fp`, and a slot above it.
        unsafe { *place.offset(slot::PARAM0 - i as isize) = *fp.offset(a) };
    }
}

/// True while [`each_way`] runs its function with the texts.
pub(super) fn with_texts() -> bool {
    TEXTS.with(|t| t.get())
}

/// The `Construct` `s` with the Call slot `slot` as a site makes it, with new.target in `Cx::out_acc`: as
/// [`site`].
pub(super) fn construct(cx: &mut Cx, fp: *mut u64, s: &Site, slot: u32) -> (u64, bool) {
    let argc = s.args.len();
    let place = top(fp).wrapping_add(crate::construct_ic::STUB_SLOTS + argc + 1 + HEADER);
    write_args(fp, place, &s.args);
    // SAFETY: a register of the live frame `fp`.
    let callee = unsafe { *fp.offset(s.callee) };
    let o = Operands {
        entry: if with_texts() {
            crate::t1_call::construct_text().as_ptr().addr()
        } else {
            table_word(cx, layout::RT_CONSTRUCT_SITE)
        },
        t: [
            2 * u64::from(slot),
            place.expose_provenance() as u64,
            0xbad,
            callee,
        ],
        acc: cx.tier.out_acc,
        off: s.off,
        limit: argc as u32,
    };
    go(cx, fp, o, &format!("{s:?}"))
}

/// The named access at `off` of `fp` as a site makes it: the case `h` of the receiver `o` (a site gives only a
/// handler cell), `store` a store of `acc`. As [`site`].
pub(super) fn access(
    cx: &mut Cx,
    fp: *mut u64,
    off: u32,
    store: bool,
    acc: u64,
    [h, o]: [u64; 2],
) -> (u64, bool) {
    let argc = usize::from(store);
    let place = top(fp).wrapping_add(argc * layout::ACCESS_SLOTS + argc + 1 + HEADER);
    let operands = Operands {
        entry: if with_texts() {
            crate::t1_call::access_text(store).as_ptr().addr()
        } else {
            table_word(cx, layout::RT_ACCESS_SITE)
        },
        t: [
            place.expose_provenance() as u64,
            if crate::kinds::is_cell_bits(h) { h } else { 0 },
            o,
            0xbad,
        ],
        acc,
        off,
        limit: 0xbad,
    };
    let (r, fast) = go(cx, fp, operands, &format!("the access at {off}"));
    if r != 0 && store {
        // SAFETY: a slot above the top frame.
        let kept = unsafe { *top(fp).add(layout::ACCESS_SLOTS - 1) };
        assert_eq!((r, kept), (acc, acc), "the value of a store");
    }
    (r, fast)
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
        each_way(|| {
            for code in [true, false] {
                frames_equal(code);
            }
        });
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
                        set_limit(cx, room.map_or(limit, |n| top(fp).wrapping_add(n)));
                        let (r, fast) = if push {
                            (call_push(cx, fp, &s), false)
                        } else {
                            site(cx, fp, &s)
                        };
                        set_limit(cx, limit);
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
        each_way(|| {
            for realms in [1, 2] {
                other_calls(realms);
            }
        });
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
        let at = code(CALLEES.len());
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
                    set_limit(&mut iso.cx, top(fp).wrapping_add(room));
                    let what = format!("{name} {n} {first:x} {s:?}, {room} slots");
                    as_entry_22(&mut iso, fp, &s, (callee, object), &[], QUIET, &what);
                    set_limit(&mut iso.cx, whole);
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
    guarded_for(60, || each_way(second_realm));
}

fn second_realm() {
    let (mut iso, fp) = setup_in(Dispatch::Match, false, true, None);
    let one = crate::t1_call::call_site as *const () as usize;
    let more = crate::t1_call::call_site_realms as *const () as usize;
    if !REALMS.with(|r| r.get()) {
        assert_eq!(table_word(&iso.cx, layout::RT_CALL_SITE), one);
    }
    let f = global(&iso, "s1");
    let other = iso.with_cx(|cx| {
        let b = cx.create_realm()?;
        cx.with_realm(b, |cx| cx.run_script(program(), "t1s-realm.js").map(|_| ()))?;
        cx.get(b, "s1").map(|v| v.bits())
    });
    assert_eq!(table_word(&iso.cx, layout::RT_CALL_SITE), more);
    let other = other.unwrap();
    let fi = function_info(other);
    crate::feedback::ensure(&iso.rt, 0, fi);
    let at = code(CALLEES.len());
    let (kind, form) = (DispatchKind::Baseline, CodeForm::Threaded);
    // SAFETY: nothing calls the function while it has the fake range.
    unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
    assert_ne!(fi.push.get(), push_word::NEVER, "only the realm says no");
    let mut bind = |target, args: &[u64]| {
        crate::bound::new_bound_function(&mut iso.cx, target, NULL, args).unwrap()
    };
    let bound = bind(f, &[]);
    // The assembly takes a function of the current realm, and (entry 26) a bound one with such a target.
    let callees = [
        ("this realm", f, true),
        ("another realm", other, false),
        ("bound", bound, !with_texts()),
        ("bound, another realm", bind(other, &[]), false),
        ("bound with an argument", bind(f, &[NULL]), false),
        ("bound twice", bind(bound, &[]), false),
    ];
    if with_texts() {
        // What a text leaves goes to entry 22 here, so `fast` says that the text did it.
        let word = layout::RT_CALL_SITE / size_of::<usize>();
        iso.cx.tier.rt_inline[word] = crate::t1_call::other_address();
    }
    for s in sites(fp) {
        for (name, callee, fast) in callees {
            // With 2 realms, a text leaves a frame with a missing argument to entry 26.
            let fast = fast && !(with_texts() && s.args.is_empty());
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
}

/// The arguments of the 0xFB handler, then what it leaves at the marker.
#[repr(C)]
struct Back {
    cx: *mut Cx,
    fp: *mut u64,
    acc: u64,
    handler: usize,
    info: usize,
    data: u64,
}

/// A return of T0 to T1 text: a jump to the handler `b.handler` with `(cx, R, fp, acc)`. The code at R takes the
/// native record away and gives the registers back.
///
/// # Safety
/// `b` has the 0xFB handler of the isolate `cx` and a live frame.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn return_of_t0(b: *mut Back) {
    core::arch::naked_asm!(
        "stp x29, x30, [sp, #-32]!",
        "str x19, [sp, #16]",
        "mov x19, x0",
        "ldp x0, x2, [x19]",
        "ldp x3, x16, [x19, #16]",
        "adr x1, 1f",
        "adr x30, 2f",
        "br x16",
        "1:",
        "ldr x27, [x15, #{vector}]",
        "stp x28, x26, [x19]",
        "str x0, [x19, #16]",
        "stp x15, x27, [x19, #32]",
        "ldr x28, [sp, #32]",
        "ldp x26, x27, [sp, #16]",
        "ldp x29, x30, [sp], #48",
        "ret",
        "2:",
        "ldr x19, [sp, #16]",
        "ldp x29, x30, [sp], #32",
        "ret",
        vector = const core::mem::offset_of!(crate::unit::FunctionInfo, vector),
    )
}

/// A return of T0 to T1 text: a jump to the handler `b.handler` with `(cx, R, fp, acc)`. The code at R takes the
/// native record away and gives the registers back.
///
/// # Safety
/// `b` has the 0xFB handler of the isolate `cx` and a live frame.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "sysv64" fn return_of_t0(b: *mut Back) {
    core::arch::naked_asm!(
        "push rbx",
        "mov rbx, rdi",
        "mov rdi, qword ptr [rbx]",
        "mov rdx, qword ptr [rbx + 8]",
        "mov rcx, qword ptr [rbx + 16]",
        "mov r11, qword ptr [rbx + 24]",
        "lea rsi, [rip + 1f]",
        "call 3f",
        "pop rbx",
        "ret",
        "3:",
        "jmp r11",
        "1:",
        // The marker, and what lies between it and the return address of a site.
        ".byte 0xfb, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc",
        "mov qword ptr [rbx], r15",
        "mov qword ptr [rbx + 8], r13",
        "mov qword ptr [rbx + 16], rax",
        "mov qword ptr [rbx + 32], r9",
        "mov qword ptr [rbx + 40], r14",
        "add rsp, 8",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop rbp",
        "ret",
    )
}

#[test]
fn t1_site_a_return_of_t0_has_the_registers_of_a_way_back() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(true, true);
        let info = core::ptr::from_ref(FrameRef(fp).info()).addr();
        let vector = FrameRef(fp).info().vector.get();
        let cx: *mut Cx = &mut *iso.cx;
        let mut b = Back {
            cx,
            fp,
            acc: 0x3000,
            handler: iso.cx.table[0xfb] as usize,
            info: 0,
            data: 0,
        };
        // SAFETY: the handler of this isolate, and its live top frame.
        unsafe { return_of_t0(&raw mut b) };
        assert_eq!((b.cx, b.fp, b.acc), (cx, fp, 0x3000));
        assert_eq!((b.info, b.data), (info, vector));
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
            let at = code(i);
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
        // No call covers it, but a construct pushes its frame.
        assert_eq!(class.push.get(), class.push_now());
        let registers = u64::from(8 * class.register_count);
        let word = u64::from(push_word::NO_CALL) << 32 | registers;
        assert_eq!(class.push.get(), word, "a class constructor");
        assert!(!push_word::has_call(word) && !push_word::has_call(push_word::NEVER));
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
    for (name, at) in crate::t1_call::pieces() {
        let mut bases = [0; 3];
        // SAFETY: `bases` has the 3 words that the function writes; `pc` is only compared.
        let data = unsafe { _Unwind_Find_FDE(at, &raw mut bases) };
        assert!(!data.is_null(), "{name} has no unwind data");
        assert_eq!(bases[2], at, "{name}");
    }
}

/// The unwind info of the assembly on Windows. The start of these functions is the same in each build.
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
        // SAFETY: the unwind info of these functions reads at most the 6 words from `at.rsp` on, in `words`.
        let got = unsafe { unwind_step(at) };
        assert_eq!(got, want, "{what}: {at:x?}");
    };
    let bytes = |at: usize, len: usize| {
        // SAFETY: the start of a function of this program that is longer.
        unsafe { core::slice::from_raw_parts(at as *const u8, len) }
    };
    let [placed, other, access, construct, getter, leave, resume] = crate::t1_call::stack_users();

    // push rbp; sub rsp, 32. And push rbp alone.
    let room = [("placed_site", placed), ("getter_site", getter)];
    for (name, at) in room {
        assert_eq!(bytes(at, 5), [0x55, 0x48, 0x83, 0xec, 0x20], "{name}");
    }
    let rust = [
        ("other_site", other),
        ("access_site", access),
        ("construct_site", construct),
    ];
    for (name, at) in rust {
        // push rbp; and edx, 0xffffff.
        assert_eq!(
            bytes(at, 7),
            [0x55, 0x81, 0xe2, 0xff, 0xff, 0xff, 0],
            "{name}"
        );
    }
    let only_rbp = |rip, below| FrameRegisters {
        rip,
        rsp: top - below,
        rbp: if below == 0 { rbp } else { 0xbad5 },
        ..want
    };
    for (name, start) in room {
        for (at, below) in [(0, 0), (1, 8), (5, 40), (9, 40)] {
            check(name, only_rbp(start + at, below));
        }
    }
    for (name, start) in rust {
        for (at, below) in [(0, 0), (1, 8), (7, 8)] {
            check(name, only_rbp(start + at, below));
        }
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
    // `tier-stats` enabled, so the Win64 leaf rule unwinds each instruction but the last one of a way out back
    // to the site.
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
    // The ways out of a frame: the return address of the site goes, then the jump to the callee. Between the 2
    // instructions the leaf rule reads the word above it.
    #[rustfmt::skip]
    let out = [0x48, 0x83, 0xc4, 0x08, 0x41, 0xff, 0xe3];
    for (name, addr) in crate::t1_call::leaf_stubs() {
        let max_len = if name == "call_site_realms" { 160 } else { 640 };
        let code = bytes(addr, max_len);
        let end = (0..code.len())
            .find_map(|i| {
                let mid = jmp_to(addr, code, i, placed)?;
                jmp_to(addr, code, mid, other)
            })
            .unwrap_or_else(|| panic!("{name}: no trailing `jmp placed_site; jmp other_site`"));
        let outs: Vec<usize> = code[..end]
            .windows(out.len())
            .enumerate()
            .filter_map(|(i, w)| (w == out).then_some(i + 4))
            .collect();
        // One to form T code, one to T0.
        let ways = if name == "call_site_realms" { 0 } else { 2 };
        assert_eq!(outs.len(), ways, "{name}");
        #[cfg(feature = "tier-stats")]
        if let Some(&first) = outs.first() {
            // `lock add`: the count of the frame, before the jumps.
            assert!(code[..first].contains(&0xf0), "{name}");
        }
        for off in (0..end).filter(|off| !outs.contains(off)) {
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
        let at = code(1);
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
