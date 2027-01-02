//! The machine code as a value that can run: the one file of this crate with unsafe code.
//!
//! ```text
//! Text --finalize--> bytes --Arena::install--> address --register unwind data--> Code
//! Code::run:  registers = -1, the record -> the code -> an Outcome, or None (RETRY)
//! host:       what the code asks for while it runs (a poll, more stack, a vector scan, ..)
//! drop:       the unwind data goes first, then the block is free
//! ```
//!
//! | Unsafe | Why it is right |
//! |---|---|
//! | the unwind registration | the data is made with the prologue and the epilogue of the text |
//! | the call of the code | the text is whole and executable, and has the signature |
//! | the record in `host` | the code passes the record that `run` gave it, while `run` waits |

use std::cell::RefCell;
use std::rc::Rc;

use ep9_masm::{JitEnv, finalize_jit};
use ep9_rx1::interpreter::native::{self, Ops, Scanned};
use ep9_rx1::interpreter::{KEEP_BYTES, Outcome};
use ep9_rx1::{Limits, Subject};

use crate::arena::{Arena, Block};
use crate::frame::{
    Call, FALSE_FACT, INTERRUPTED, MATCH, NO_MATCH, RETRY, ROOM_ENTRIES, TICKS, WORDS,
};
use crate::lower::{Refusal, lower};
use crate::masm::{Ask, Near, Text};

#[cfg(target_arch = "aarch64")]
use crate::a64::{A64 as Host64, cfi};
#[cfg(target_arch = "x86_64")]
use crate::x64::X64 as Host64;
#[cfg(all(target_arch = "x86_64", unix))]
use crate::x64::cfi;

#[cfg(unix)]
type Registration = ep9_platform::unwind::EhFrameRegistration;
#[cfg(windows)]
type Registration = ep9_platform::unwind::FunctionTableRegistration;

/// The entries of a new backtrack stack.
const FIRST_ENTRIES: usize = 1024;

/// Why a program has no code now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoCode {
    /// It never will.
    Never,
    /// The system said no: later it may work.
    Now,
    /// The code memory of the isolate is full.
    Full,
}

impl From<Refusal> for NoCode {
    fn from(_: Refusal) -> NoCode {
        NoCode::Never
    }
}

/// The machine code of one program for one form of subjects.
pub(crate) struct Code {
    /// `None` only while it drops: it goes before the block.
    unwind: Option<Registration>,
    block: Option<Block>,
    arena: Rc<RefCell<Arena>>,
    entry: usize,
    /// The register count of the program.
    registers: usize,
    /// First register that needs `-1` initialization before a run.
    clear_from: usize,
    /// Exclusive end of registers that need `-1` initialization before a run.
    clear_to: usize,
    one_byte: bool,
    /// Direct leaf calling convention (no `Call` record, no `Host`).
    leaf: bool,
    /// Needs `call.unit` populated before entry.
    entry_unit: bool,
    /// Uses the backtrack stack.
    uses_stack: bool,
}

impl Drop for Code {
    fn drop(&mut self) {
        self.unwind = None;
        if let Some(block) = self.block.take() {
            self.arena.borrow_mut().free(block);
        }
    }
}

/// No relocation of the text names a thing outside it.
struct Alone;

impl JitEnv for Alone {
    fn code_address(&self) -> u64 {
        0
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, _: u32) -> Option<u64> {
        None
    }
}

/// The upper half of an address, in place.
const HIGH: usize = !0xffff_ffff;

impl Code {
    /// Makes the code of `ops` in `arena`. The second value: the checks of reads that the facts of
    /// the program do not prove.
    pub(crate) fn make(ops: &Ops, arena: &Rc<RefCell<Arena>>) -> Result<(Code, usize), NoCode> {
        let (text, checks) = lower(Host64::new(ops.one_byte), ops)?;
        let code = finalize_jit(&text.desc, &Alone).map_err(|_| NoCode::Never)?;
        let (bytes, unwind_at) = with_unwind_info(code.text, text.leaf);
        let (block, entry) = {
            let mut arena = arena.borrow_mut();
            let done = arena.install(&bytes);
            done.map_err(|_| match arena.is_full() {
                true => NoCode::Full,
                false => NoCode::Now,
            })?
        };
        let mut code = Code {
            unwind: None,
            block: Some(block),
            arena: Rc::clone(arena),
            entry,
            registers: ops.registers as usize,
            clear_from: text.clear_from,
            clear_to: text.clear_to,
            one_byte: ops.one_byte,
            leaf: text.leaf,
            entry_unit: text.entry_unit,
            uses_stack: text.uses_stack,
        };
        // The stack holds the low half of each place in the code.
        if (entry ^ (entry + bytes.len() - 1)) & HIGH != 0 {
            return Err(NoCode::Now);
        }
        let unwind = register(entry, &text, bytes.len(), unwind_at).map_err(|_| NoCode::Never)?;
        code.unwind = Some(unwind);
        Ok((code, checks))
    }

    /// Runs the code on `subject` from `start`, and after a match from where `each` says
    /// ([`native::Seat::exec`]). `None`: the interpreter must run the last exec. `ops` is the program
    /// that the code was made of.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(crate) fn run(
        &self,
        ops: &Ops,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        limits: Limits,
        poll: &mut dyn FnMut() -> bool,
        each: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome> {
        let length = subject.len();
        assert!(length < i32::MAX as usize, "a short subject");
        let (units, one_byte) = match subject {
            Subject::Latin1(s) => (s.as_ptr(), true),
            Subject::Utf16(s) => (s.as_ptr().cast::<u8>(), false),
        };
        assert_eq!(one_byte, self.one_byte, "the code is for this unit type");
        if self.leaf {
            return self.run_leaf(units, length, start, registers, stack, limits, each);
        }
        let mut room = 0usize;
        if self.uses_stack {
            if stack.is_empty() {
                first_stack(stack);
            }
            // Fewer in a test with a low cap.
            let entries = stack.len().min(limits.stack_entries);
            room = entries.checked_sub(ROOM_ENTRIES)?;
        }
        let entries = if self.uses_stack {
            stack.len().min(limits.stack_entries)
        } else {
            0
        };
        let mut state = Host {
            ops,
            subject,
            stack,
            entries,
            limit: limits.stack_entries,
            registers: self.registers,
            poll,
        };
        let base = if self.uses_stack {
            state.stack.as_mut_ptr()
        } else {
            core::ptr::null_mut()
        };
        let mut call = Call {
            subject: units,
            registers: core::ptr::null_mut(),
            stack: base,
            room: base.wrapping_add(room),
            stack_base: base,
            words: WORDS.as_ptr(),
            high: (self.entry & HIGH) as u64,
            resume: 0,
            position: 0,
            length: length as u32,
            unit: 0,
            ticks: TICKS,
            host,
            state: (&raw mut state).cast(),
        };
        // SAFETY: `entry` is the first byte of a text that `make` wrote whole, closed and gave its
        // unwind data; `self` keeps its block. The text is a function with this signature: it keeps
        // the registers that the C ABI asks for (the prologue and the epilogue of the backend).
        let code: unsafe extern "C" fn(*mut Call) -> u32 =
            unsafe { core::mem::transmute(self.entry as *const ()) };
        let mut start = start;
        let end = loop {
            assert!(start <= length, "a start in the subject");
            if self.entry_unit {
                // The unit before the start, '\n' at 0 (as the interpreter).
                call.unit = match subject {
                    Subject::Latin1(s) => u32::from(start.checked_sub(1).map_or(b'\n', |i| s[i])),
                    Subject::Utf16(s) => {
                        u32::from(start.checked_sub(1).map_or(u16::from(b'\n'), |i| s[i]))
                    }
                };
            }
            call.position = start as u32;
            prepare_registers(registers, self.registers, self.clear_from, self.clear_to);
            call.registers = registers.as_mut_ptr();
            // SAFETY: what the code reads and writes is alive and long enough until it returns:
            // `length` units of `subject`, `self.registers` registers, the stack up to `entries` (it
            // asks `host` for more), the record. Each read of the subject is proven or checked, and
            // each register number is below the count (`crate::lower`). `ops` is the program of the
            // code, so an index that it gives to `host` is one of `ops`; a wrong one would panic
            // there.
            let end = unsafe { code(&raw mut call) };
            debug_assert_ne!(end, FALSE_FACT, "a fact about the position does not hold");
            if end != MATCH {
                break end;
            }
            let Some(next) = each(registers) else {
                break end;
            };
            start = next;
            call.stack = call.stack_base;
            call.ticks = TICKS;
        };
        if state.stack.capacity() * size_of::<i32>() > KEEP_BYTES {
            drop_stack(state.stack);
        }
        match end {
            NO_MATCH => Some(Outcome::NoMatch),
            MATCH => Some(Outcome::Match),
            INTERRUPTED => Some(Outcome::Interrupted),
            _ => None,
        }
    }

    /// Runs a direct-leaf compiled program with zero `Call`/`Host` frame setup.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn run_leaf(
        &self,
        units: *const u8,
        length: usize,
        mut start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        limits: Limits,
        each: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome> {
        let stack_ptr = if self.uses_stack {
            if stack.is_empty() {
                first_stack(stack);
            }
            if stack.len().min(limits.stack_entries) < ROOM_ENTRIES {
                return None;
            }
            stack.as_mut_ptr()
        } else {
            core::ptr::null_mut()
        };
        // SAFETY: `entry` is a finalized direct-leaf function with signature
        // `(subject, pos|(len<<32), registers, stack) -> u32`, registered with matching unwind info.
        let code: unsafe extern "C" fn(*const u8, u64, *mut i32, *mut i32) -> u32 =
            unsafe { core::mem::transmute(self.entry as *const ()) };
        let len_hi = (length as u64) << 32;
        let end = loop {
            assert!(start <= length, "a start in the subject");
            prepare_registers(registers, self.registers, self.clear_from, self.clear_to);
            // SAFETY: `units` has `length` valid units, `registers` has `self.registers` entries,
            // and `stack_ptr` has at least `ROOM_ENTRIES` entries when `self.uses_stack` is true.
            let end = unsafe {
                code(
                    units,
                    (start as u64) | len_hi,
                    registers.as_mut_ptr(),
                    stack_ptr,
                )
            };
            debug_assert_ne!(end, FALSE_FACT, "a fact about the position does not hold");
            if end != MATCH {
                break end;
            }
            let Some(next) = each(registers) else {
                break end;
            };
            start = next;
        };
        if stack.capacity() * size_of::<i32>() > KEEP_BYTES {
            drop_stack(stack);
        }
        match end {
            NO_MATCH => Some(Outcome::NoMatch),
            MATCH => Some(Outcome::Match),
            _ => None,
        }
    }
}

/// Ensures `registers` has `count` initialized entries, clearing only `clear_from..clear_to`
/// to `-1` (registers outside that range are statically proven overwritten before any read or
/// `Succeed`). Avoids `Vec::extend_from_slice` (`append_elements`) on every exec.
#[inline(always)]
fn prepare_registers(registers: &mut Vec<i32>, count: usize, clear_from: usize, clear_to: usize) {
    let old = registers.len();
    if old < count {
        if registers.capacity() < count {
            grow_registers(registers, count);
        } else {
            // SAFETY: `capacity >= count`, `old < count`, and we initialize all `count - old`
            // newly exposed `i32` entries to `-1` before setting `len = count`.
            unsafe {
                let dst = registers.as_mut_ptr().add(old);
                core::ptr::write_bytes(dst, 0xff, count - old);
                registers.set_len(count);
            }
        }
        let end = clear_to.min(old);
        if clear_from < end {
            registers[clear_from..end].fill(-1);
        }
    } else {
        if old > count {
            registers.truncate(count);
        }
        if clear_from < clear_to {
            registers[clear_from..clear_to].fill(-1);
        }
    }
}

// The seldom parts of `run`, out of its way.

#[cold]
#[inline(never)]
fn grow_registers(registers: &mut Vec<i32>, count: usize) {
    registers.resize(count, -1);
}

#[cold]
#[inline(never)]
fn first_stack(stack: &mut Vec<i32>) {
    stack.resize(FIRST_ENTRIES, 0);
}

#[cold]
#[inline(never)]
fn drop_stack(stack: &mut Vec<i32>) {
    *stack = Vec::new();
}

/// The Rust side of a run.
struct Host<'a> {
    ops: &'a Ops,
    subject: Subject<'a>,
    /// The memory of the backtrack stack, and how many entries of it the run may use.
    stack: &'a mut Vec<i32>,
    entries: usize,
    limit: usize,
    /// The register count of the program.
    registers: usize,
    poll: &'a mut dyn FnMut() -> bool,
}

/// What the machine code calls. (A panic in it ends the process: it is `extern "C"`.)
extern "C" fn host(call: *mut Call, word: u32) -> u32 {
    // SAFETY: only the code that `Code::run` started calls this, with the record that `run` gave
    // it. `run` waits for the code and does not touch the record or the state meanwhile, and the
    // code holds no reference: these are the only ones.
    let (call, state) = unsafe {
        let call = &mut *call;
        let state = &mut *call.state.cast::<Host<'_>>();
        (call, state)
    };
    // A scan is what the code asks for the most, and no poll is due then.
    if call.ticks != 0
        && let Some(answer) = state.near(call, word)
    {
        return answer;
    }
    state.answer(call, Ask::from_word(word))
}

impl Host<'_> {
    /// The answer to a plain scan or skip; `None` for all else.
    #[inline(always)]
    fn near(&mut self, call: &mut Call, word: u32) -> Option<u32> {
        let at = call.position as i32;
        match Ask::from_word_near(word)? {
            Near::Scan(i) => {
                let end = native::scan(self.ops, i, self.subject, at, self.poll);
                Some(ended(call, end))
            }
            Near::Skip(i) => Some(moved(
                call,
                native::skip(self.ops, i, self.subject, at, self.poll),
            )),
        }
    }

    /// The answer: a code of [`crate::frame`]. [`MATCH`] is yes, [`NO_MATCH`] is no.
    #[inline(never)]
    fn answer(&mut self, call: &mut Call, ask: Ask) -> u32 {
        if call.ticks == 0 {
            if (self.poll)() {
                return INTERRUPTED;
            }
            call.ticks = TICKS;
        }
        let at = call.position as i32;
        let (ops, subject) = (self.ops, self.subject);
        match ask {
            Ask::Poll => MATCH,
            Ask::Grow => self.grow(call),
            Ask::Scan(i) | Ask::ScanMasked(i) => {
                let scan = match ask {
                    Ask::Scan(_) => native::scan,
                    _ => native::scan_masked,
                };
                ended(call, scan(ops, i, subject, at, self.poll))
            }
            Ask::Skip(i) | Ask::SkipBack(i) => {
                let skip = match ask {
                    Ask::Skip(_) => native::skip,
                    _ => native::skip_back,
                };
                moved(call, skip(ops, i, subject, at, self.poll))
            }
            Ask::BackRef { r, case, backward } => {
                let r = usize::from(r);
                assert!(r + 1 < self.registers, "a register of the program");
                // SAFETY: `call.registers` is the first of `self.registers` registers, which only
                // the code writes, and it waits for this answer.
                let span = unsafe { (*call.registers.add(r), *call.registers.add(r + 1)) };
                match native::back_ref(subject, span, case, backward, at) {
                    Some(position) => {
                        call.position = position as u32;
                        MATCH
                    }
                    None => NO_MATCH,
                }
            }
        }
    }

    /// Twice the entries, up to the cap of the interpreter. Near the cap the interpreter takes
    /// over: it knows the exact push that is one too many.
    fn grow(&mut self, call: &mut Call) -> u32 {
        let used = (call.stack as usize - call.stack_base as usize) / size_of::<i32>();
        let entries = (self.entries * 2).min(self.limit);
        if used + ROOM_ENTRIES >= entries {
            return RETRY;
        }
        if self.stack.len() < entries {
            self.stack.resize(entries, 0);
        }
        self.entries = entries;
        let base = self.stack.as_mut_ptr();
        call.stack_base = base;
        call.stack = base.wrapping_add(used);
        call.room = base.wrapping_add(entries - ROOM_ENTRIES);
        MATCH
    }
}

/// The answer after a scan. (`None`: the poll said true.)
#[inline(always)]
fn ended(call: &mut Call, end: Option<Scanned>) -> u32 {
    let Some(end) = end else {
        return INTERRUPTED;
    };
    (call.position, call.unit) = (end.position as u32, end.unit);
    if end.hit { MATCH } else { NO_MATCH }
}

/// The answer after a skip.
#[inline(always)]
fn moved(call: &mut Call, position: Option<i32>) -> u32 {
    let Some(position) = position else {
        return INTERRUPTED;
    };
    call.position = position as u32;
    MATCH
}

/// The object of this text, and the offset of the unwind data that is part of it on Windows (at the
/// end, else).
fn with_unwind_info(text: Vec<u8>, leaf: bool) -> (Vec<u8>, usize) {
    #[cfg(windows)]
    {
        let mut object = text;
        let at = object.len().next_multiple_of(4);
        object.resize(at, 0xcc);
        object.extend_from_slice(&crate::x64::unwind_info(leaf));
        (object, at)
    }
    #[cfg(not(windows))]
    {
        let _ = leaf;
        let at = text.len();
        (text, at)
    }
}

/// Tells the system unwinder about the text at `entry`.
#[cfg(unix)]
fn register(entry: usize, text: &Text, _: usize, _: usize) -> std::io::Result<Registration> {
    use ep9_platform::unwind::cfi::{Cie, EhFrameBuilder};
    let mut section = EhFrameBuilder::new(&Cie::host());
    section.add_fde(entry, text.code, &cfi(text.epilogue, text.leaf));
    // SAFETY: the FDE covers the code of the text at `entry`, which is written and closed, and its
    // rules are those of the prologue and the epilogue of the backend. The text stays as it is
    // until `Code` drops, and that drops the registration first; no exec of it runs then, so no
    // thread walks through it. Blocks do not overlap, so neither do the spans.
    unsafe { Registration::register(section.finish()) }
}

/// Tells the system unwinder about the text at `entry`.
#[cfg(windows)]
fn register(entry: usize, text: &Text, len: usize, at: usize) -> std::io::Result<Registration> {
    let function = ep9_platform::unwind::win64::RuntimeFunction {
        begin: 0,
        end: text.code as u32,
        unwind_info: at as u32,
    };
    // SAFETY: the UNWIND_INFO at `at` is that of the prologue of the backend, and it is part of the
    // object. Both stay as they are until `Code` drops, and that drops the registration first; no
    // exec of it runs then. Blocks do not overlap, so no other table covers this range.
    unsafe { Registration::register(entry..entry + len, Box::new([function])) }
}
