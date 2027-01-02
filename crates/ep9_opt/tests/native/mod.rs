//! Runs a product on this CPU. It makes the memory that the code reads (the isolate, one VM frame, the
//! cells of a small heap) and the runtime table, all in Rust, with no VM.
//!
//! ```text
//!  arena (1 MiB, aligned to its size, so that the shape cage is the arena)
//!    ISOLATE   the words of CxFacts, the runtime table, the T0 table, the address of the World
//!    FRAME     one VM frame around its frame pointer
//!    INFO      the FunctionInfo ; FEEDBACK ; POOL: the constants ; BYTES: the bytecode
//!    SHAPES ; CELLS: the arrays, the object, the contexts
//!
//!  eval(graph) ──> World as its Host ──> End, events, cells ─┐
//!  machine code ─> the runtime table ─> World ─> the same ───┴─> compare
//! ```
//!
//! Form N is called as a function. Form T is called with the arguments of a T0 handler, and it leaves by a
//! jump to a handler of the T0 table with the return address that it got: so here a handler is a function
//! that says where the code went, and its result is the result of the call.
//!
//! `whole.rs` runs the code of JS functions: there the small T0 of `common` is behind the table
//! (`mirror.rs`).
//!
//! The two runs get the same world: the step of T0, the calls and the polls are functions of the seed,
//! the instruction and the number of events so far.

// Each test file uses a part of it.
#![allow(dead_code)]

pub mod mirror;
pub mod world;

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ptr::NonNull;

use ep9_masm::{Arch, CodeDesc, JitEnv, finalize_jit};
use ep9_opt::ir::eval::{Slots, T0};
use ep9_opt::ir::{FloatCall, Repr};
use ep9_opt::request::Control;
use ep9_platform::jit::{OwnedCodeMemory, WxMode};
use ep9_platform::unwind::native_return_addresses;
use ep9_platform::va::CodeRange;

use crate::common::reader::{At, Value};
use crate::common::{NATIVE_WORD, V};
use world::{LAYOUT, World};

/// The CPU of this process.
#[cfg(target_arch = "aarch64")]
pub const HOST: Arch = Arch::A64;
#[cfg(target_arch = "x86_64")]
pub const HOST: Arch = Arch::X64;

const SIZE: usize = 1 << 20;
const ISOLATE: usize = 0x1_0000;
const HEAP: usize = 0x1_4000;
const FRAME: usize = 0x2_0000;
const INFO: usize = 0x2_4000;
const FEEDBACK: usize = 0x2_6000;
const POOL: usize = 0x2_7000;
/// The frame pointer of the caller.
const CALLER: usize = 0x1_8000;
/// The bytecode, then the byte of the `Exit` stub and the byte of the caller.
const BYTES: usize = 0x6_0000;
const EXIT: usize = 0x8_0000;
const RETURN: usize = 0x8_0008;
/// The two last bytes: no bytecode has them.
const EXIT_BYTE: u8 = 0xe0;
const RETURN_BYTE: u8 = 0xe1;
/// The word of the isolate with the address of the [`World`].
const WORLD: u32 = 4088;
/// The most frames of a walk of the native stack.
const WALK: usize = 256;
/// What the function returns when T0 finished it.
pub const FINISHED: u64 = 0x7777_0000;

/// The memory of the isolate, the frame and the cells.
pub struct Arena(NonNull<u8>);

impl Arena {
    /// The bytes of one shape. A shape id is an offset in the arena.
    pub const SHAPES: usize = 0x3_0000;
    pub const CELLS: usize = 0x4_0000;
    pub const CELLS_END: usize = 0x5_0000;

    const LAYOUT: Layout = match Layout::from_size_align(SIZE, SIZE) {
        Ok(l) => l,
        Err(_) => panic!(),
    };

    pub fn new() -> Arena {
        // SAFETY: the size is not 0.
        let p = unsafe { alloc_zeroed(Arena::LAYOUT) };
        let arena = Arena(NonNull::new(p).expect("1 MiB"));
        for at in BYTES..EXIT {
            arena.set_byte(at, (at * 7 % usize::from(EXIT_BYTE)) as u8);
        }
        arena.set_byte(EXIT, EXIT_BYTE);
        arena.set_byte(RETURN, RETURN_BYTE);
        let info = |o: u32| INFO + o as usize;
        let (f, base) = (&LAYOUT.function, arena.base());
        arena.set_word(info(f.vector), base + FEEDBACK as u64);
        arena.set_word(info(f.code), base + BYTES as u64);
        arena.set_word(info(f.consts), base + POOL as u64);
        arena
    }

    pub fn base(&self) -> u64 {
        self.0.as_ptr() as u64
    }

    fn at(&self, offset: usize, len: usize) -> *mut u8 {
        assert!(
            offset + len <= SIZE && offset.is_multiple_of(len),
            "{offset:#x}"
        );
        // SAFETY: the offset is in the allocation.
        unsafe { self.0.as_ptr().add(offset) }
    }

    pub fn word(&self, offset: usize) -> u64 {
        // SAFETY: `at` checked the place. Only this thread and the code that it runs use the arena, and
        // no reference to its bytes is ever made.
        unsafe { self.at(offset, 8).cast::<u64>().read() }
    }

    pub fn set_word(&self, offset: usize, v: u64) {
        // SAFETY: as in `word`.
        unsafe { self.at(offset, 8).cast::<u64>().write(v) }
    }

    pub fn half(&self, offset: usize) -> u32 {
        // SAFETY: as in `word`.
        unsafe { self.at(offset, 4).cast::<u32>().read() }
    }

    pub fn set_half(&self, offset: usize, v: u32) {
        // SAFETY: as in `word`.
        unsafe { self.at(offset, 4).cast::<u32>().write(v) }
    }

    pub fn byte(&self, offset: usize) -> u8 {
        // SAFETY: as in `word`.
        unsafe { self.at(offset, 1).read() }
    }

    pub fn set_byte(&self, offset: usize, v: u8) {
        // SAFETY: as in `word`.
        unsafe { self.at(offset, 1).write(v) }
    }

    /// The offset of the address `v` in the arena.
    pub fn offset(&self, v: u64) -> usize {
        v.wrapping_sub(self.base()) as usize
    }

    fn cx(&self, o: u32) -> u64 {
        self.word(ISOLATE + o as usize)
    }

    fn set_cx(&self, o: u32, v: u64) {
        self.set_word(ISOLATE + o as usize, v);
    }

    /// The word at `o` of the frame.
    pub fn frame(&self, o: i32) -> u64 {
        self.word((FRAME as i64 + i64::from(o)) as usize)
    }

    pub fn set_frame(&self, o: i32, v: u64) {
        self.set_word((FRAME as i64 + i64::from(o)) as usize, v);
    }

    /// The native words of the frame header.
    pub fn set_header(&self) {
        let native = |at: usize| (self.base() + at as u64) | NATIVE_WORD;
        let f = &LAYOUT.frame;
        self.set_frame(f.function_info, native(INFO));
        self.set_frame(f.return_pc, native(RETURN));
        self.set_frame(f.caller_fp, native(CALLER));
    }

    /// The offset of feedback word `w`.
    pub fn feedback(w: u32) -> usize {
        FEEDBACK + (LAYOUT.feedback.slots + 8 * w) as usize
    }

    /// The offset of constant `i`.
    pub fn constant(i: u32) -> usize {
        POOL + 8 * i as usize
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        // SAFETY: `new` made it with this layout.
        unsafe { dealloc(self.0.as_ptr(), Arena::LAYOUT) }
    }
}

struct Env<'a> {
    text: u64,
    cells: &'a [u64],
}

impl JitEnv for Env<'_> {
    fn code_address(&self) -> u64 {
        self.text
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        Some(i64::from(LAYOUT.cx.rt_inline) + 8 * i64::from(id))
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_offset(&self, index: u32) -> Option<i64> {
        Some(i64::from(LAYOUT.feedback.slots) + 8 * i64::from(index))
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, index: u32) -> Option<u64> {
        self.cells.get(index as usize).copied()
    }
}

/// The text of a product, in memory that can run.
pub struct Code {
    mem: OwnedCodeMemory<'static>,
    text: Vec<u8>,
}

impl Code {
    pub fn new(desc: &CodeDesc) -> Code {
        Code::with(desc, &[], &[])
    }

    /// The text, and `tail` at the next multiple of 4.
    pub fn with_tail(desc: &CodeDesc, tail: &[u8]) -> Code {
        Code::with(desc, tail, &[])
    }

    /// The text with the addresses of the live cells.
    pub fn with_cells(desc: &CodeDesc, cells: &[u64]) -> Code {
        Code::with(desc, &[], cells)
    }

    fn with(desc: &CodeDesc, tail: &[u8], cells: &[u64]) -> Code {
        let at = desc.text.len().next_multiple_of(4);
        let len = at + tail.len();
        let range = CodeRange::process().expect("a code range");
        let chunk = range.alloc(len).expect("a chunk");
        let mut mem = OwnedCodeMemory::commit(chunk, WxMode::DEFAULT).expect("code memory");
        let text = mem.memory().exec_base() as u64;
        let code = finalize_jit(desc, &Env { text, cells }).expect("the relocations");
        let mut window = mem.open_write(0, len).expect("a window");
        window.bytes()[..code.text.len()].copy_from_slice(&code.text);
        window.bytes()[at..].copy_from_slice(tail);
        window.close().expect("executable");
        Code {
            mem,
            text: code.text,
        }
    }

    pub fn base(&self) -> u64 {
        self.mem.memory().exec_base() as u64
    }

    /// The finalized text.
    pub fn bytes(&self) -> &[u8] {
        &self.text
    }
}

#[cfg(target_arch = "x86_64")]
macro_rules! native {
    ($( fn $name:ident($($arg:ident: $ty:ty),*) -> u64 $body:block )*) => {
        $( unsafe extern "sysv64" fn $name($($arg: $ty),*) -> u64 $body )*
        type Entry = unsafe extern "sysv64" fn(u64, u64) -> u64;
        type EntryT = unsafe extern "sysv64" fn(u64, u64, u64, u64) -> u64;
    };
}
#[cfg(target_arch = "aarch64")]
macro_rules! native {
    ($( fn $name:ident($($arg:ident: $ty:ty),*) -> u64 $body:block )*) => {
        $( unsafe extern "C" fn $name($($arg: $ty),*) -> u64 $body )*
        type Entry = unsafe extern "C" fn(u64, u64) -> u64;
        type EntryT = unsafe extern "C" fn(u64, u64, u64, u64) -> u64;
    };
}

/// The world of a table call in the frame of `run`.
fn world<'a>(cx: u64, fp: u64) -> &'a mut World<'a> {
    let w = isolate(cx);
    assert_eq!(fp, w.arena.base() + FRAME as u64, "the frame register");
    if let Some(walks) = &mut w.walks {
        walks.push(native_return_addresses(WALK));
    }
    w
}

/// The world of a table call or a T0 handler. `cx` must be that of `run`.
fn isolate<'a>(cx: u64) -> &'a mut World<'a> {
    // SAFETY: `run` wrote the address of the world that it holds by `&mut` and does not touch before the
    // code is back. A wrong `cx` in the code would be found by the assert or end the test here.
    let w = unsafe { &mut *((cx + u64::from(WORLD)) as *const *mut World<'a>).read() };
    assert_eq!(cx, w.arena.base() + ISOLATE as u64, "the isolate register");
    w
}

native! {
    fn rt_step(cx: u64, fp: u64, off: u64, acc: u64) -> u64 {
        world(cx, fp).native_step(off as u32, acc)
    }
    fn rt_call(cx: u64, fp: u64, off: u64, new_target: u64) -> u64 {
        // A `Construct` has its new.target in the accumulator, and this is a plain `new`.
        world(cx, fp).native_call(off as u32, new_target)
    }
    fn rt_unwind(cx: u64, fp: u64, _off: u64) -> u64 {
        world(cx, fp).native_unwind(Control::Threaded)
    }
    fn rt_unwind_frame(cx: u64, fp: u64, _off: u64) -> u64 {
        world(cx, fp).native_unwind(Control::Nested)
    }
    fn rt_poll(cx: u64, fp: u64, off: u64, slot: u64) -> u64 {
        let bit = LAYOUT.runtime.poll_bit;
        assert_eq!(slot & bit, bit, "the poll of optimized text");
        world(cx, fp).native_poll(off as u32, slot & !bit)
    }
    fn rt_run_t0(cx: u64, fp: u64, _off: u64, acc: u64) -> u64 {
        world(cx, fp).native_run(acc)
    }
    fn rt_overflow(cx: u64, fp: u64, off: u64) -> u64 {
        let w = world(cx, fp);
        assert_eq!(off, 0);
        w.overflows += 1;
        w.thrown = Some(T0::Gone);
        0
    }
    fn rt_deopt(cx: u64, fp: u64, pc: u64, dump: u64, native_fp: u64) -> u64 {
        world(cx, fp).native_deopt(pc as u32, dump, native_fp)
    }
    fn rt_new(cx: u64, fp: u64, _off: u64, shape: u64) -> u64 {
        let w = world(cx, fp);
        w.slow_news += 1;
        let m = w.mirror.as_mut().expect("the mirror");
        m.new_object(&w.arena, shape as u32)
    }
    fn rt_code_unit(cx: u64, fp: u64, _off: u64, text: u64, index: u64) -> u64 {
        let w = world(cx, fp);
        let m = w.mirror.as_mut().expect("the mirror");
        u64::from(m.code_unit(&w.arena, text, index as i32))
    }
    fn rt_math(_cx: u64, _fp: u64, f: u64, x: u64, y: u64) -> u64 {
        let all = FloatCall::ALL.iter().map(|f| f.1);
        let f = all.chain([FloatCall::Mod]).find(|&n| n as u64 == f);
        let v = crate::common::t0::called(f.expect("a function"), f64::from_bits(x), f64::from_bits(y));
        (if v.is_nan() { f64::NAN } else { v }).to_bits()
    }
    fn rt_bad(_cx: u64, _fp: u64) -> u64 {
        panic!("an entry that the code must not call")
    }
    fn t0_any(cx: u64, pc: u64, fp: u64, acc: u64) -> u64 {
        let w = isolate(cx);
        let at = w.arena.offset(pc);
        assert!((BYTES..EXIT).contains(&at), "a bytecode address");
        world(cx, fp).native_t0(Some((at - BYTES) as u32), acc)
    }
    fn t0_exit(cx: u64, pc: u64, fp: u64, acc: u64) -> u64 {
        let w = world(cx, fp);
        assert_eq!(w.arena.offset(pc), EXIT);
        w.native_t0(None, acc)
    }
    fn t0_return(cx: u64, pc: u64, fp: u64, acc: u64) -> u64 {
        let w = isolate(cx);
        assert_eq!((w.arena.offset(pc), w.arena.offset(fp)), (RETURN, CALLER));
        assert!(w.returned.is_none());
        w.returned = Some(acc);
        FINISHED
    }
}

/// What a run of the machine code gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    Return(u64),
    /// T0 went on; [`World::left`] says from where.
    Left,
}

/// Runs `code` in `w`, which [`World::reset`] made ready.
pub fn run(code: &Code, w: &mut World<'_>) -> Ran {
    let base = w.arena.base();
    let l = &LAYOUT;
    let table = [
        (l.rt.call_any, rt_call as *const () as u64),
        (l.rt.stack_overflow, rt_overflow as *const () as u64),
        (l.rt.unwind, rt_unwind as *const () as u64),
        (l.rt.unwind_frame, rt_unwind_frame as *const () as u64),
        (l.rt.step1, rt_step as *const () as u64),
        (l.rt.family_number, rt_step as *const () as u64),
        (l.rt.family_access, rt_step as *const () as u64),
        (l.rt.run_t0, rt_run_t0 as *const () as u64),
        (l.rt.poll_loop, rt_poll as *const () as u64),
        (l.rt.deopt_code, rt_deopt as *const () as u64),
        (l.rt.new_object, rt_new as *const () as u64),
        (l.rt.math, rt_math as *const () as u64),
        (l.rt.code_unit, rt_code_unit as *const () as u64),
    ];
    for i in 0..40 {
        let entry = table.iter().find(|e| e.0 == i);
        let f = entry.map_or(rt_bad as *const () as u64, |e| e.1);
        w.arena.set_cx(l.cx.rt_inline + 8 * i, f);
    }
    for byte in 0..=255 {
        let f = match byte {
            EXIT_BYTE => t0_exit as *const () as u64,
            RETURN_BYTE => t0_return as *const () as u64,
            _ => t0_any as *const () as u64,
        };
        w.arena.set_cx(l.cx.table + 8 * u32::from(byte), f);
    }
    w.text = code.base();
    w.arena.set_cx(l.cx.heap, base + HEAP as u64);
    let threshold = l.runtime.barrier_threshold as usize;
    w.arena.set_byte(HEAP + threshold, world::THRESHOLD);
    w.arena.set_cx(l.cx.budget, w.start as u64);
    w.arena.set_cx(l.cx.native_limit, w.stack_limit);
    w.arena.set_cx(l.cx.out_pc, 1);
    if let Some(walks) = &mut w.walks {
        walks.push(native_return_addresses(WALK));
    }
    let this = std::ptr::from_mut(w) as u64;
    w.arena.set_cx(WORLD, this);
    let entry = code.base() as *const ();
    let (cx, fp) = (base + ISOLATE as u64, base + FRAME as u64);
    // SAFETY: the bytes at `entry` are a whole function for this CPU, finalized for this address, and `code`
    // keeps them. A function of form N has the C ABI of the type (x86-64: sysv64) and keeps the
    // callee-saved registers. A function of form T has the arguments of a T0 handler, which are those of its
    // type, and it ends with a jump to a function of this type with the return address, the stack and the
    // callee-saved registers that it got. Both use the isolate and the frame of the arena, which are ready,
    // and the two tables above. `w` is not used here while the code runs.
    let result = unsafe {
        match w.control {
            Control::Nested => std::mem::transmute::<*const (), Entry>(entry)(cx, fp),
            Control::Threaded => {
                let f = std::mem::transmute::<*const (), EntryT>(entry);
                f(cx, base + BYTES as u64, fp, V.undefined)
            }
        }
    };
    if w.left.is_some() {
        assert_eq!(result, FINISHED, "the result of T0 comes back");
        assert_eq!(w.returned, None);
        return Ran::Left;
    }
    match (w.control, w.returned.take()) {
        (Control::Nested, None) => Ran::Return(result),
        (Control::Threaded, Some(v)) => {
            assert_eq!(result, FINISHED, "the result of T0 comes back");
            Ran::Return(v)
        }
        (_, end) => panic!("the way out is not that of the form: {end:?}"),
    }
}

impl World<'_> {
    /// The slots of the frame.
    fn slots(&self) -> Slots {
        let at = |r| self.arena.frame(LAYOUT.frame.slot(r));
        use ep9_bytecode::Register as R;
        Slots {
            receiver: at(R::RECEIVER),
            params: (0..self.params).map(|k| at(R::parameter(k))).collect(),
            locals: (0..self.locals).map(|i| at(R::local(i))).collect(),
        }
    }

    pub fn set_slots(&self, s: &Slots) {
        use ep9_bytecode::Register as R;
        let set = |r, v| self.arena.set_frame(LAYOUT.frame.slot(r), v);
        set(R::RECEIVER, s.receiver);
        for (k, &v) in s.params.iter().enumerate() {
            set(R::parameter(k as u32), v);
        }
        for (i, &v) in s.locals.iter().enumerate() {
            set(R::local(i as u32), v);
        }
    }

    /// The state that a table call gives when it returns 0.
    fn publish(&mut self, t: T0) -> u64 {
        let fp = self.arena.base() + FRAME as u64;
        let (at, acc) = match t {
            T0::Next(v) => return v,
            T0::At { bc, acc } => (BYTES + bc as usize, acc),
            T0::Gone => (EXIT, 0),
        };
        assert!(at <= EXIT, "the bytecode is longer than its place");
        let pc = self.arena.base() + at as u64;
        self.arena.set_cx(LAYOUT.cx.out_fp, fp);
        self.arena.set_cx(LAYOUT.cx.out_pc, pc);
        self.arena.set_cx(LAYOUT.cx.out_acc, acc);
        0
    }

    fn native_step(&mut self, bc: u32, acc: u64) -> u64 {
        let mut slots = self.slots();
        let t = self.t0(bc, acc, &mut slots);
        self.set_slots(&slots);
        if self.control == Control::Threaded && t == T0::Gone {
            // An error inside the entry: the state is the `Exit` stub with accumulator 0
            // (`native::step_exit`), and the unwind entry goes on from this frame.
            self.thrown = Some(t);
        }
        self.publish(t)
    }

    fn native_call(&mut self, bc: u32, acc: u64) -> u64 {
        let mut slots = self.slots();
        match self.t0(bc, acc, &mut slots) {
            T0::Next(v) => v,
            t => {
                // A call that throws gives 0 only; the unwind entry finds the handler.
                self.thrown = Some(t);
                0
            }
        }
    }

    fn native_poll(&mut self, bc: u32, slot: u64) -> u64 {
        match &self.mirror {
            Some(m) => m.poll(&self.arena, slot, &self.slots()),
            None => assert_eq!(slot, 7),
        }
        self.polls.push((bc, self.slots()));
        self.arena.set_cx(LAYOUT.cx.budget, self.start as u64);
        if self.poll_event(bc) {
            V.true_
        } else {
            self.thrown = Some(T0::Gone);
            0
        }
    }

    fn native_unwind(&mut self, form: Control) -> u64 {
        assert_eq!(form, self.control, "the unwind entry of the other form");
        let t = self.thrown.take().expect("something threw");
        let acc = match t {
            T0::At { acc, .. } => acc,
            _ => 0,
        };
        self.publish(t);
        acc
    }

    fn native_run(&mut self, acc: u64) -> u64 {
        assert_eq!(
            self.arena.cx(LAYOUT.cx.out_fp),
            self.arena.base() + FRAME as u64
        );
        assert_eq!(self.control, Control::Nested);
        let at = self.arena.offset(self.arena.cx(LAYOUT.cx.out_pc));
        self.native_t0((at != EXIT).then(|| (at - BYTES) as u32), acc)
    }

    /// T0 goes on at `bc`, or the frame ended.
    fn native_t0(&mut self, bc: Option<u32>, acc: u64) -> u64 {
        assert!(self.left.is_none(), "T0 goes on only once");
        assert!(self.thrown.is_none(), "no unwind entry saw the error");
        self.left = Some((bc, acc, self.slots()));
        FINISHED
    }

    /// The deopt entry: the values of the record of `pc` go to the frame.
    fn native_deopt(&mut self, pc: u32, dump: u64, native_fp: u64) -> u64 {
        let read = |p: u64| {
            assert!(p.is_multiple_of(8));
            // SAFETY: `dump` and `native_fp` are in the native frame of the code that called this, and the
            // record names only words of the two dumps and of its spill area.
            unsafe { (p as *const u64).read() }
        };
        assert_eq!(native_fp % 16, 0, "the stack at the call");
        assert_eq!(dump, native_fp + 128);
        assert_eq!(read(dump + 31 * 8), self.text, "word 31 is the text start");
        let index = self.records.iter().position(|r| r.pc == pc);
        let index = index.expect("the record of the stub");
        let r = self.records[index].clone();
        let of = |w: &Self, v: &Value| {
            let bits = match v.at {
                At::Dump(n) => read(dump + 8 * u64::from(n)),
                At::Stack(o) => read(native_fp + u64::from(o)),
                At::Const(bits) => bits,
                At::Frame(o) => w.arena.frame(o),
                At::Object(_) => unreachable!("made below"),
            };
            match v.repr {
                Repr::Tagged => bits,
                Repr::Int32 => V.int32(bits as i32),
                Repr::Bool => V.boolean(bits as u32 != 0),
                _ => V.number(f64::from_bits(bits)),
            }
        };
        let mut made = Vec::new();
        for o in &r.objects {
            assert_eq!(o.shape & 1, 0, "no links here");
            let m = self.mirror.as_mut().expect("the mirror");
            let new = m.new_object(&self.arena, (o.shape >> 1) as u32);
            for (at, v) in &o.fields {
                // SAFETY: a field of the new object of the arena.
                unsafe { ((new + u64::from(*at)) as *mut u64).write(of(self, v)) };
            }
            made.push(new);
        }
        // Every value first: a write may go to a slot that a later value reads.
        let values = r.values.iter().map(|v| match v.at {
            At::Object(i) => made[i as usize],
            _ => of(self, v),
        });
        let values: Vec<u64> = values.collect();
        let mut acc = None;
        for (v, bits) in r.values.iter().zip(values) {
            match v.target {
                Some(r) => self.arena.set_frame(LAYOUT.frame.slot(r), bits),
                None => acc = Some(bits),
            }
        }
        self.exit = Some((index as u32, acc));
        self.publish(T0::At {
            bc: r.bytecode,
            acc: 0,
        });
        acc.unwrap_or(V.undefined)
    }
}
