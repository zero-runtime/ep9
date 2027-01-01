//! Windows x64: the unwinder of the system reads form T text. Each test puts texts into a code
//! space (no isolate, so nothing runs them), writes a native stack by hand as the code has it at a
//! place, and asks `RtlVirtualUnwind` for 1 step. The answer must be the frame that entered the text.
//! The unwind info is the one that the library makes (`ep9_tier::unwind_spec`), not a copy.
//!
//! ```text
//!   S + 0    the return address of the frame that entered the text
//!   S - 8    its rbp  <- rbp
//!   S - 16   its r13
//!   S - 24   its r14
//!   S - 32   its r15
//!   S - 40   8 bytes  <- rsp in the body (a shared routine: 8 lower, with its return address)
//! ```
//!
//! | Test | Places |
//! |---|---|
//! | `the_unwind_info_is_the_record_with_rbp_as_its_base` | the bytes behind each text |
//! | `each_place_of_the_entry_and_of_a_pad_unwinds` | the 8 places between the instructions of the record of the entry seam, and the 2 of each resume pad P (no text has one now) |
//! | `each_call_of_the_text_unwinds` | each table call: its return address and the call itself, in the main text and in the cold blocks |
//! | `each_place_of_a_leave_unwinds` | the 6 places of the epilogue of each leave |
//! | `a_shared_routine_unwinds` | every byte of access and generator shared routines unwinds in 2 steps (leaf pop into body or cold block, then enclosing frame) restoring all nonvolatile registers (`rbp`, `r13` to `r15`, `rsp`, `rip`) in both form T and form N; stripping `UnwindRow::Leaf` breaks `r13` to `r15` |
#![cfg(all(feature = "jit", windows, target_arch = "x86_64"))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use std::ops::Range;

use ep9_baseline::ops::UnwindRow;
use ep9_baseline::{CompileRequest, Control, DataReg, TestControls, Translation, translate};
use ep9_masm::finalize_jit;
use ep9_platform::CodeRange;
use ep9_platform::unwind::{FrameRegisters, unwind_step};
use ep9_tier::CodeSpace;

/// A program with each kind of access and of generator step, so that its text has shared routines,
/// routines of the generator steps and cold blocks.
const ACCESS: &str = "var g = 1;
    function get(o, k) { g = g + o.a; try { o.b = o.c + o[k]; } catch (e) { return e; } return o.b * 1.5; }
    function calls(f, o) { let s = 0; for (let i = 0; i < 9; i++) s += f(i) + o.m(i) + new f(i).x; return s; }
    function* gen(a, b) { let c = a; for (;;) { c += yield c; yield* b; } }
    async function wait(a, b) { for (const x of a) b += await x; return b; }
    get({}, 'a'); calls(x => x, {}); gen(1, []); wait([], 1);";

/// A text in the code space.
struct Text {
    t: Translation,
    bytes: Vec<u8>,
    at: usize,
    what: String,
}

impl Text {
    /// The pads P.
    fn pads(&self) -> Vec<usize> {
        let row = |r: &UnwindRow| match *r {
            UnwindRow::Pad { at, .. } => Some(at as usize),
            _ => None,
        };
        self.t.unwind.iter().filter_map(row).collect()
    }

    /// The leaf routine range, if any.
    fn leaf(&self) -> Option<Range<usize>> {
        self.t.unwind.iter().find_map(|r| match *r {
            UnwindRow::Leaf { at, end } => Some(at as usize..end as usize),
            _ => None,
        })
    }
}

/// The text of each function of the run tests in `control` form, registered in `space`.
/// `drop_leaf`: drop `UnwindRow::Leaf` (negative test: what happens without leaf gaps).
fn texts_for(space: &mut CodeSpace, control: Control, drop_leaf: bool) -> Vec<Text> {
    let mut out = Vec::new();
    for src in t1::SCRIPTS.iter().chain([&ACCESS]) {
        let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
            .expect("the script compiles");
        for (i, f) in unit.functions.iter().enumerate() {
            let what = format!("function {i} of {src:.60}");
            let mut t = translate(&CompileRequest {
                bytecode: &f.bytecode,
                handlers: &f.handlers,
                constants: &f.constants,
                register_count: f.register_count,
                parameter_count: f.parameter_count,
                flags: 0,
                has_vector: true,
                debug: false,
                arch: t1::HOST,
                control,
                data: DataReg::Vector,
                count: false,
                layout: t1::layout(),
                tests: TestControls::default(),
            })
            .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            if drop_leaf {
                t.unwind.retain(|r| !matches!(r, UnwindRow::Leaf { .. }));
            }
            // SAFETY: the object gets the text of `t` below. With `drop_leaf` the leaf gap is
            // omitted intentionally: only `unwind_step` reads such an info, on a stack of this file.
            let info = unsafe { t1::unwind_spec(&t) };
            let r = space.reserve(t.desc.text.len(), info).expect("room");
            let at = r.addr();
            let bytes = finalize_jit(&t.desc, &t1::Env { at: at as u64 })
                .expect("finalize_jit")
                .text;
            let range = r
                .write(&bytes)
                .expect("write and close")
                .register_unwind()
                .expect("register the unwind info")
                .range();
            assert_eq!(range, at..at + bytes.len());
            out.push(Text { t, bytes, at, what });
        }
    }
    out
}

/// The form T text of each function of the run tests, registered in `space`.
fn texts(space: &mut CodeSpace, drop_leaf: bool) -> Vec<Text> {
    texts_for(space, Control::Threaded, drop_leaf)
}

fn space() -> CodeSpace {
    let range = CodeRange::process().expect("the process code range");
    CodeSpace::new(range.alloc(1 << 20).expect("a chunk")).expect("a code space")
}

/// The frame that entered the text, as the step must give it: nothing reads these numbers as
/// addresses.
const CALLER: [usize; 5] = [
    0xca11_0001,
    0xca11_0002,
    0xca11_0003,
    0xca11_0004,
    0xca11_0005,
];

/// A native stack with the whole record. The words below it are never a right answer.
struct Stack {
    words: Vec<usize>,
}

/// The word of the return address (`S`).
const TOP: usize = 32;

impl Stack {
    fn new() -> Stack {
        let mut words: Vec<usize> = (0..64).map(|i| 0xbad0_0000 + i).collect();
        let [rip, rbp, r13, r14, r15] = CALLER;
        words[TOP] = rip;
        words[TOP - 1] = rbp;
        words[TOP - 2] = r13;
        words[TOP - 3] = r14;
        words[TOP - 4] = r15;
        Stack { words }
    }

    fn at(&self, below: usize) -> usize {
        self.words.as_ptr() as usize + 8 * TOP - below
    }

    /// The registers at `rip` in the body: the record is there, and r13 to r15 are those of the code.
    fn body(&self, rip: usize) -> FrameRegisters {
        FrameRegisters {
            rip,
            rsp: self.at(40),
            rbp: self.at(8),
            r13: 0xbad1,
            r14: 0xbad2,
            r15: 0xbad3,
        }
    }

    /// The registers at the entry of the text.
    fn entry(&self, rip: usize) -> FrameRegisters {
        let [_, rbp, r13, r14, r15] = CALLER;
        FrameRegisters {
            rip,
            rsp: self.at(0),
            rbp,
            r13,
            r14,
            r15,
        }
    }

    /// What the step gives: the frame that entered the text, behind its return address.
    fn caller(&self) -> FrameRegisters {
        FrameRegisters {
            rsp: self.at(0) + 8,
            ..self.entry(CALLER[0])
        }
    }
}

/// 1 step of the unwinder.
fn step(at: FrameRegisters) -> FrameRegisters {
    // SAFETY: the codes of a text of this file (and the leaf rule) read at most 7 words from
    // `at.rsp` and 2 from `at.rbp`, when that is the frame register: both are in the 64 words of a
    // live `Stack` then.
    unsafe { unwind_step(at) }
}

#[test]
fn the_unwind_info_is_the_record_with_rbp_as_its_base() {
    let mut space = space();
    let texts = texts(&mut space, false);
    assert!(texts.len() > 20);
    // One table covers the chunk, so its offsets count from the chunk, where the first text begins.
    let chunk = texts[0].at;
    let mut with_a_pad = 0;
    let mut with_a_leaf = 0;
    for x in &texts {
        let at = (x.at + x.bytes.len()).next_multiple_of(4);
        // SAFETY: the object of the text ends with its unwind info, and `space` is alive.
        let info = unsafe { (at as *const [u8; 16]).read_unaligned() };
        // Version 1; a prologue of 18 bytes; 6 codes; rbp + 0. Then the codes, the last first.
        let want = [
            0x01, 0x12, 0x06, 0x05, // the header
            0x12, 0x02, // 18: sub rsp, 8
            0x0e, 0xf0, 0x0c, 0xe0, 0x0a, 0xd0, // 14, 12, 10: the pushes of r15, r14, r13
            0x08, 0x03, // 8: rbp is the frame register
            0x05, 0x50, // 5: push rbp
        ];
        assert_eq!(info, want, "{}", x.what);
        // With a pad P or a leaf routine range: the chained info names the entry ending at the
        // first special range (pad or leaf).
        let pad = x.pads().first().copied();
        let leaf = x.leaf().map(|r| r.start);
        with_a_pad += usize::from(pad.is_some());
        with_a_leaf += usize::from(leaf.is_some());
        let Some(first_end) = [pad, leaf].into_iter().flatten().min() else {
            continue;
        };
        // SAFETY: as above; the object of a text with a pad or leaf has 16 bytes more.
        let info = unsafe { ((at + 16) as *const [u32; 4]).read_unaligned() };
        let from = x.at - chunk;
        let want = [
            0x0500_0021,
            from as u32,
            (from + first_end) as u32,
            (at - chunk) as u32,
        ];
        assert_eq!(info, want, "{}", x.what);
    }
    // T0 comes back into a text with the native record made, so no text has a pad.
    assert_eq!(with_a_pad, 0);
    assert!(with_a_leaf > 3, "{with_a_leaf} leaves");
}

#[test]
fn each_place_of_the_entry_and_of_a_pad_unwinds() {
    let mut space = space();
    let stack = Stack::new();
    let texts = texts(&mut space, false);
    // The handler of 0xFB jumps to P with the state of an entry.
    let entries = |x: &Text| [vec![0], x.pads()].concat();
    let from = texts
        .iter()
        .flat_map(|x| entries(x).into_iter().map(move |p| (x, p)));
    let mut seen = 0;
    for (x, p) in from {
        let entry = |off: usize| stack.entry(x.at + p + off);
        // endbr64; push rbp; mov rbp, rsp; push r13; push r14; push r15; sub rsp, 8.
        let framed = |off, below| FrameRegisters {
            rsp: stack.at(below),
            rbp: stack.at(8),
            ..entry(off)
        };
        let places = [
            entry(0),
            entry(4),
            FrameRegisters {
                rsp: stack.at(8),
                ..entry(5)
            },
            framed(8, 8),
            framed(10, 16),
            framed(12, 24),
            framed(14, 32),
            framed(18, 40),
        ];
        // A pad P is `endbr64` and a jump to entry 27, which has unwind info of its own.
        let n = if p == 0 { places.len() } else { 2 };
        for at in places.into_iter().take(n) {
            assert_eq!(step(at), stack.caller(), "{} P {p} {at:x?}", x.what);
        }
        seen += 1;
    }
    assert_eq!(seen, texts.len(), "entries and pads");
}

#[test]
fn each_call_of_the_text_unwinds() {
    let mut space = space();
    let stack = Stack::new();
    let (mut main, mut cold) = (0, 0);
    for x in &texts(&mut space, false) {
        let [routines, cold_from] = x.t.share.routines;
        for c in &x.t.calls {
            for off in [c.ret, c.ret - 3] {
                let at = stack.body(x.at + off as usize);
                assert_eq!(step(at), stack.caller(), "{} at {off}", x.what);
            }
            main += usize::from(c.ret <= routines);
            cold += usize::from(c.ret > cold_from);
        }
    }
    assert!(main > 50 && cold > 50, "{main} {cold}");
}

#[test]
fn each_place_of_a_leave_unwinds() {
    let mut space = space();
    let stack = Stack::new();
    let mut leaves = 0;
    for x in &texts(&mut space, false) {
        for row in &x.t.unwind {
            let UnwindRow::RestoreState { at: end } = *row else {
                continue;
            };
            // The end of a pad P restores the state too.
            let pad = |r: &UnwindRow| matches!(*r, UnwindRow::Pad { end: p, .. } if p == end);
            if x.t.unwind.iter().any(pad) {
                continue;
            }
            // add rsp, 8; pop r15; pop r14; pop r13; pop rbp; jmp r11.
            let from = x.at + end as usize - 14;
            let mut at = stack.body(from);
            let mut places = vec![at];
            let mut go = |off, below, set: fn(&mut FrameRegisters)| {
                at.rip = from + off;
                at.rsp = stack.at(below);
                set(&mut at);
                places.push(at);
            };
            go(4, 32, |_| {});
            go(6, 24, |r| r.r15 = CALLER[4]);
            go(8, 16, |r| r.r14 = CALLER[3]);
            go(10, 8, |r| r.r13 = CALLER[2]);
            go(11, 0, |r| r.rbp = CALLER[1]);
            for at in places {
                assert_eq!(step(at), stack.caller(), "{} from {at:x?}", x.what);
            }
            leaves += 1;
        }
    }
    assert!(leaves > 20, "{leaves}");
}

#[test]
fn a_shared_routine_unwinds() {
    let mut space = space();
    let mut stack = Stack::new();
    let in_routine = |stack: &Stack, rip| FrameRegisters {
        rsp: stack.at(48),
        ..stack.body(rip)
    };
    for control in [Control::Threaded, Control::Nested] {
        let mut seen = [0; 2];
        let mut cold_backs = 0;
        let texts_c = texts_for(&mut space, control, false);
        let ranges = |x: &Text| [x.t.share.routines, x.t.share.generator_routines];
        let all = texts_c
            .iter()
            .flat_map(|x| ranges(x).into_iter().enumerate().map(move |r| (x, r)));
        for (x, (kind, range)) in all {
            let [start, end] = range.map(|o| o as usize);
            if start == end {
                continue;
            }
            // `ret`, or the jump of `Near::Call` to entry 26: `jmp qword ptr [r15 + disp32]`.
            let jump = x.bytes[end - 7..end - 4] == [0x41, 0xff, 0xa7];
            assert!(x.bytes[end - 1] == 0xc3 || jump, "{}", x.what);
            let leaf = x.leaf().expect("leaf row for shared routines");
            assert!(
                leaf.start <= start && end <= leaf.end,
                "{}: {start}..{end} outside {leaf:?}",
                x.what
            );
            // Return addresses in both the main body and (when present) the cold blocks after the
            // leaf routines: both unwind in step 2 with every caller register intact.
            let body_back =
                x.t.calls
                    .iter()
                    .find(|c| (c.ret as usize) < leaf.start)
                    .map_or(x.at + 18, |c| x.at + c.ret as usize);
            let cold_back =
                x.t.calls
                    .iter()
                    .find(|c| (c.ret as usize) >= leaf.end)
                    .map(|c| x.at + c.ret as usize);
            let mut backs = vec![body_back];
            if let Some(cb) = cold_back {
                backs.push(cb);
                cold_backs += 1;
            }
            for back in backs {
                // The return address of the `near_call` of the routine.
                stack.words[TOP - 6] = back;
                for off in start..end {
                    let at = in_routine(&stack, x.at + off);
                    // Step 1 (Win64 leaf rule): pops `back` into the body/cold block, keeping rbp
                    // and r13-r15 untouched.
                    let step1 = step(at);
                    let want1 = FrameRegisters {
                        rip: back,
                        rsp: stack.at(40),
                        ..at
                    };
                    assert_eq!(step1, want1, "{control:?} {} step 1 at {off}", x.what);
                    // Step 2 (enclosing frame): restores ALL caller registers (rip, rsp, rbp,
                    // r13, r14, r15) identically.
                    let step2 = step(step1);
                    assert_eq!(
                        step2,
                        stack.caller(),
                        "{control:?} {} step 2 at {off}",
                        x.what
                    );
                }
            }
            seen[kind] += 1;
        }
        assert!(
            seen[0] > 3 && seen[1] > 1 && cold_backs > 3,
            "{control:?}: {seen:?} texts with routines, {cold_backs} cold backs"
        );
    }

    // Negative control: without `UnwindRow::Leaf`, the routine sits inside the enclosing
    // RUNTIME_FUNCTION and reads r13 to r15 one word too low.
    stack.words[TOP - 6] = 0xca11_0006;
    let mut bad = 0;
    for x in &texts(&mut space, true) {
        let [start, end] = x.t.share.routines.map(|o| o as usize);
        if start != end {
            let got = step(in_routine(&stack, x.at + start));
            assert_eq!(
                (got.r13, got.r14, got.r15),
                (CALLER[3], CALLER[4], stack.words[TOP - 5]),
                "{}",
                x.what
            );
            assert_ne!(got, stack.caller(), "{}", x.what);
            bad += 1;
        }
    }
    assert!(bad > 3, "{bad}");
}
