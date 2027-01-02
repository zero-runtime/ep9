//! T1 code that ends (H38-Q4): what the tier manager asks before it gives code memory back. It
//! owns the memory and picks the code (`ep9_tier`, `end.rs`); this file says what the code is in
//! use for, and puts a function back on T0.
//!
//! ```text
//! a look    TierCx::look      the hotness of each function with code starts at 0 again, so a
//!                             later sample shows that the function ran
//! a round   TierCx::round     it catches the registers and the stack pointer first
//!             Round::uses     the pieces of code: ran since the last look? held?
//!             Round::end      a piece that is not held: the slot goes back to T0
//!             Round::unused   a chunk that nothing names any more: its memory can go
//! ```
//!
//! | What can hold an address of T1 code | How a round finds it |
//! |---|---|
//! | the dispatch slot, the registry, the deopt records | [`Round::end`] takes them out (`native::uninstall_code`) |
//! | a VM frame: the function that runs, the return pc of a frame that T1 code pushed | the walk over the frames: exact |
//! | the native stack: a return address, a slot entry or a return pc in a local of Rust | the scan of the stack with the callee-saved registers: conservative, a word that only looks like an address holds the code too |
//! | a local of Rust that holds the function: it asked the slot, and it enters the code later (`construct_native_cold` runs the getter of `new.target.prototype` between the two) | the same scan: a word that points into a FunctionInfo holds its code |
//! | a waiting generator or async function, a feedback vector, an inline cache | nothing: they hold no code address, and a resume reads the slot |
//! | the place where a named access or a construct goes on after its callee (`t1_call.rs`) | the 2 rows above: it is the return pc of the frame of the callee, or a return address on the native stack |
//! | the slots that a debugger keeps aside while a client is connected (`debug/park.rs`) | no round runs then (no sample calls a hook), and the disconnect puts them back |
//!
//! The scan starts at the caller of [`TierCx::round`], so the round does not see its own addresses.
//!
//! Code that is held is not touched at all, so a live frame of T1 code keeps its slot and its
//! registry entry. All of this runs in one hook call. A hook runs no JS, so what it found stays true
//! until it returns. [`Round::unused`] does not trust the round: it looks at the holders again.
//!
//! The contract of `TierCx::install` and `TierCx::register_form` says that code stays mapped and
//! unchanged while the isolate lives. This is its one exception: the manager may unmap a chunk in the
//! round in which [`Round::unused`] says true for it.

use core::marker::PhantomData;
use core::ops::Range;

use ep9_platform::StackBounds;

use super::{CAUSE_SHIFT, FunctionRef, HOTNESS_MAX, TierCx, TierState, TierWord};
use crate::dispatch::{CodeEntry, CodeRegistry as _, DispatchKind};
use crate::error::FrameRef;
use crate::external_ref::ExternalRef;
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

/// The cause bits of a function with `n` ends ([`TierWord::ends`]): `ENDED + n`, with `n` up to
/// [`ENDS_MAX`]. A tier manager refuses with causes below it.
pub const ENDED: u8 = 56;
/// The highest count of [`TierWord::ends`].
pub const ENDS_MAX: u32 = 7;
const _: () = assert!(ENDED as u32 + ENDS_MAX == super::CAUSE_MAX as u32);

impl TierWord {
    /// How often the code of the function ended ([`Round::end`]) or was made and found no room
    /// ([`TierCx::later`]), at most [`ENDS_MAX`]; 1 at least after an ask that found no room. It stays when
    /// the function gets code again.
    pub const fn ends(self) -> u32 {
        self.cause().saturating_sub(ENDED) as u32
    }

    /// The word of a function with no code that had code or asked for it: Idle, with no hotness, and
    /// one more end. With `more` false it is the first end, or none.
    const fn ended(self, more: bool) -> TierWord {
        let n = match self.ends() {
            0 => 1,
            n if more && n < ENDS_MAX => n + 1,
            n => n,
        };
        TierWord((ENDED as u32 + n) << CAUSE_SHIFT)
    }
}

/// A piece of T1 code (a registry entry of the kind Baseline), as [`Round::uses`] found it.
#[derive(Debug)]
pub struct CodeUse<'r> {
    entry: CodeEntry,
    ran: bool,
    held: bool,
    /// The round: no `CodeUse` outlives it.
    round: PhantomData<&'r ()>,
}

impl CodeUse<'_> {
    /// `entry` as if no word of the stack named it. (The function that a test ends is on its own stack.)
    #[cfg(test)]
    pub(crate) fn not_held(entry: CodeEntry) -> Self {
        let (ran, held, round) = (false, false, PhantomData);
        CodeUse {
            entry,
            ran,
            held,
            round,
        }
    }

    /// The address range of the text.
    pub fn range(&self) -> Range<usize> {
        self.entry.range()
    }

    /// Its function had a sample since the last [`TierCx::look`], or since it got the code.
    pub fn ran(&self) -> bool {
        self.ran
    }

    /// A frame or a word of the native stack can still reach it: it must stay.
    pub fn held(&self) -> bool {
        self.held
    }
}

/// The function of the registry entry `entry` of a bytecode function.
fn function<'a>(_: &'a Runtime, entry: &CodeEntry) -> &'a FunctionInfo {
    // SAFETY: `native::register_code` wrote the address of a live FunctionInfo of a unit of this
    // isolate into the entry. Units are boxed and never freed while the isolate lives, and only
    // Cells of a FunctionInfo change. Its address is exposed: its frames hold it (`frame::native_of`).
    unsafe { &*core::ptr::with_exposed_provenance::<FunctionInfo>(entry.function) }
}

/// Calls `f` for each piece of T1 code in `chunks`.
fn each_code(rt: &Runtime, chunks: &[Range<usize>], mut f: impl FnMut(CodeEntry)) {
    let registry = rt.registry.borrow();
    for chunk in chunks {
        registry.each_in(chunk, |e| {
            if e.kind == DispatchKind::Baseline {
                f(e);
            }
        });
    }
}

impl TierCx<'_> {
    /// The hotness of each function with T1 code in `chunks` starts at 0 again. Nothing else reads the
    /// hotness of a function with code.
    pub fn look(&mut self, chunks: &[Range<usize>]) {
        let rt = self.rt;
        each_code(rt, chunks, |e| {
            let fi = function(rt, &e);
            let word = fi.tier.get();
            if TierWord(word).state() == TierState::Installed {
                super::set_word(rt, fi, word & !HOTNESS_MAX);
            }
        });
    }

    /// There is no room for the code of `f` now: it stays Idle, and its hotness starts at 0. It has one more
    /// end ([`TierWord::ends`]) if it was `made`, that is, if its code was made and then found no room; if
    /// not, it has 1 end at least. It does nothing for a function with code or with a refusal.
    pub fn later(&mut self, f: FunctionRef<'_>, made: bool) {
        let word = f.tier();
        if matches!(word.state(), TierState::Idle | TierState::Waiting) {
            super::set_word(self.rt, f.fi, word.ended(made).0);
        }
    }

    /// Runs `f`, which can end code. The frames of `f` are not looked at. (Miri has no scan of the stack:
    /// everything counts as held.)
    pub fn round<R>(&mut self, f: impl FnOnce(&mut Round<'_>) -> R) -> R {
        let rt = self.rt;
        if cfg!(miri) {
            return f(&mut Round { rt, stack: None });
        }
        let bounds = ep9_platform::current_thread_stack_bounds().ok();
        ep9_platform::with_spilled_registers(|registers| {
            let stack = live_stack(registers.sp(), bounds);
            f(&mut Round { rt, stack })
        })
    }
}

/// A round ([`TierCx::round`]).
pub struct Round<'r> {
    rt: &'r Runtime,
    /// The native stack from the spilled registers to its high end ([`live_stack`]). `None`: all code is
    /// held.
    stack: Option<Range<usize>>,
}

impl<'r> Round<'r> {
    /// The pieces of T1 code in `chunks` by address, each with what it is in use for (the table of the
    /// module).
    pub fn uses(&self, chunks: &[Range<usize>]) -> Vec<CodeUse<'r>> {
        let mut uses = Vec::new();
        let mut functions = Vec::new();
        each_code(self.rt, chunks, |entry| {
            functions.push(entry.function..entry.function + INFO);
            let word = TierWord(function(self.rt, &entry).tier.get());
            uses.push(CodeUse {
                entry,
                ran: word.hotness() != 0,
                held: true,
                round: PhantomData,
            });
        });
        uses.sort_unstable_by_key(|u| u.entry.start);
        if let Some(names) = self.names(&[bounds(chunks), bounds(&functions)]) {
            for u in &mut uses {
                let info = u.entry.function;
                // A return address can be the end of the code: a call can be its last instruction.
                u.held = names.any(u.entry.start, u.entry.start + u.entry.len)
                    || names.any(info, info + INFO - 1);
            }
        }
        uses
    }

    /// Puts the function of `code` back on T0: its calls run the bytecode from now on. True if it did.
    /// It does nothing for code that is held or that ended already. Code that lost the slot of its function
    /// (`opt.rs`, rule O1) leaves the registry, and that is no end of the function: false. The memory of the
    /// code is not touched.
    pub fn end(&mut self, code: &CodeUse<'r>) -> bool {
        if code.held {
            return false;
        }
        let fi = function(self.rt, &code.entry);
        if fi.slot.kind_byte() != DispatchKind::Baseline as u8
            || fi.slot.entry() != code.entry.start
        {
            let start = code.entry.start;
            if self.rt.registry.borrow_mut().unregister(start).is_some() {
                self.rt.deopt.remove(start);
            }
            return false;
        }
        if crate::native::uninstall_code(self.rt, fi).is_err() {
            return false;
        }
        super::set_word(self.rt, fi, TierWord(fi.tier.get()).ended(true).0);
        // A function of a unit has its unit code again.
        if crate::unit_hot::again(self.rt, fi) {
            super::got_unit_code(self.rt, fi);
        }
        true
    }

    /// For each of `chunks`: nothing in the isolate names an address in it, or its end. No registry entry of
    /// any kind lies there (so no dispatch slot points there, see `ALL_SLOTS`), no frame returns there, and
    /// no word of the native stack looks like such an address. Only the slot leads to T1 code, so the answer
    /// stays true until somebody installs code there. (The end counts because a call can be the last instruction. So
    /// give the part of a chunk that has code: its whole end is the entry of a function in the next one.)
    pub fn unused(&self, chunks: &[Range<usize>]) -> Vec<bool> {
        let all = bounds(chunks);
        let Some(names) = self.names(core::slice::from_ref(&all)) else {
            return vec![false; chunks.len()];
        };
        let registry = self.rt.registry.borrow();
        if ALL_SLOTS {
            for unit in self.rt.units.borrow().iter() {
                let slots = unit.infos.iter().map(|fi| fi.slot.entry());
                for entry in slots.filter(|entry| all.contains(entry)) {
                    let known = registry.lookup(entry).is_some();
                    assert!(known, "a slot leads to T1 code that is not in the registry");
                }
            }
        }
        let free = |chunk: &Range<usize>| {
            let mut entries = 0;
            registry.each_in(chunk, |_| entries += 1);
            entries == 0 && !names.any(chunk.start, chunk.end)
        };
        chunks.iter().map(free).collect()
    }

    /// The addresses in `of` that the frames of the VM stack and the words of the native stack name.
    /// `None` if the native stack is not known: then anything can be in use.
    fn names(&self, of: &[Range<usize>]) -> Option<Names> {
        let mut names = Vec::new();
        // Deep recursion has the same words in each level: an address that was the last one at its place in
        // `seen` does not go into the list again.
        let mut seen = [0; PLACES];
        let mut name = |addr: usize| {
            if of.iter().any(|r| r.start <= addr && addr <= r.end) {
                let seen = &mut seen[place(addr)];
                if *seen != addr {
                    *seen = addr;
                    names.push(addr);
                }
            }
        };
        let mut frame = FrameRef(self.rt.stack().fp());
        while !frame.is_null() {
            name(core::ptr::from_ref(frame.info()).addr());
            name(frame.return_pc().addr());
            frame = frame.caller();
        }
        let stack = self.stack.clone()?;
        for at in stack.clone().step_by(8).filter(|at| at + 8 <= stack.end) {
            // SAFETY: `at` is 8-byte aligned (the stack pointer is 16-byte aligned) and lies between the
            // spilled registers of `TierCx::round`, whose call is live, and the high end of the stack of
            // this thread, so it is readable. `load_word` is no read of Rust, so a slot that was never
            // written is fine.
            let word = unsafe { ep9_platform::load_word(at) };
            // An address, or the native word of one: a copy of a word of a VM frame or of a FUNCTION cell.
            name(word);
            if let Some(addr) = ExternalRef::<FunctionInfo>::from_word(word as u64).addr() {
                name(addr);
            }
        }
        names.sort_unstable();
        Some(Names(names))
    }
}

/// The part of the native stack that is in use: from the stack pointer `sp` to the high end. `None` if the
/// bounds of the thread are not known, or if `sp` lies outside them: a host can run the isolate on a stack
/// that it made itself (a coroutine), and nobody knows the end of that one.
fn live_stack(sp: usize, bounds: Option<StackBounds>) -> Option<Range<usize>> {
    bounds.filter(|b| b.contains(sp)).map(|b| sp..b.high)
}

/// Builds for tests look at the slots of all functions in each round, and stop the process if one leads to
/// T1 code with no registry entry. An install writes the entry before the slot, and `uninstall_code` takes
/// both out. With 400,000 functions this look takes 5 to 40 ms, so other builds do not do it.
const ALL_SLOTS: bool = cfg!(any(debug_assertions, feature = "tier-stress"));

/// The size of a FunctionInfo.
const INFO: usize = core::mem::size_of::<FunctionInfo>();

/// From the lowest start to the highest end.
fn bounds(ranges: &[Range<usize>]) -> Range<usize> {
    let start = ranges.iter().map(|r| r.start).min();
    start.unwrap_or(0)..ranges.iter().map(|r| r.end).max().unwrap_or(0)
}

/// The places of `seen` in [`Round::names`].
const PLACES: usize = 256;

/// The place of `addr`. Two addresses that take turns at one place are in the list again and again: it is longer
/// then, and still right.
fn place(addr: usize) -> usize {
    (addr ^ addr >> 8) % PLACES
}

/// Addresses that something names, sorted.
struct Names(Vec<usize>);

impl Names {
    /// True if one of them is `first`, `last` or between them.
    fn any(&self, first: usize, last: usize) -> bool {
        let i = self.0.partition_point(|&a| a < first);
        self.0.get(i).is_some_and(|&a| a <= last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_counts_the_ends_up_to_7() {
        // Installed, hotness 9, 2 direct calls.
        let mut word = TierWord(9 | 2 << 16).with_state(TierState::Installed);
        assert_eq!(word.ends(), 0);
        for n in 1..=9 {
            word = word.ended(true);
            assert_eq!((word.state(), word.hotness()), (TierState::Idle, 0));
            assert_eq!(word.ends(), n.min(ENDS_MAX));
            // An ask with no code made does not count.
            assert_eq!(word.ended(false), word);
            // New code keeps the count.
            assert_eq!(word.with_state(TierState::Installed).ends(), word.ends());
        }
        assert_eq!(TierWord(9).ended(false).ends(), 1);
        // The cause of a refusal is no count.
        let refused = TierWord(13 << CAUSE_SHIFT).with_state(TierState::Refused);
        assert_eq!((refused.cause(), refused.ends()), (13, 0));
    }

    /// Each holder of the table of the module, alone, on a native stack that the test writes: `f` has a
    /// made-up text in the middle of a made-up chunk, and `g` a frame.
    #[test]
    fn each_holder_holds_the_code() {
        use crate::frame::{UNDEFINED, native, slot};
        use crate::native::install_code_form;
        use crate::object::{function_context, function_info};
        use crate::tests::{Asm, config, meta, unit};
        use crate::tier::CodeForm;
        use crate::{Dispatch, ExecOptions, Isolate};

        static TEXT: [u64; 8] = [0; 8];
        let names = ["f", "g"];
        let mut script = Asm::script(0);
        for (k, name) in names.iter().enumerate() {
            let id = ep9_bytecode::FunctionId(k as u32 + 1);
            let c = script.b.function_constant(id);
            script.b.create_closure(c, script.closure, 0);
            script.sta_global(name);
        }
        script.b.lda_undefined().return_();
        let mut all = vec![script.finish()];
        for name in names {
            let mut a = Asm::new(meta(name, 0, 0, 0, 0));
            a.b.lda_undefined().return_();
            all.push(a.finish());
        }
        let c = config(Dispatch::Match, false);
        let mut iso = Isolate::new_with(c, ExecOptions::jitless()).unwrap();
        iso.with_cx_checkpoint(|cx| cx.run_script(unit("", all), "end.js").map(|_| ()))
            .unwrap();
        let [f, g] = names.map(|name| iso.global_raw(name).unwrap().to_bits());
        let rt = &iso.rt;
        let fi = function_info(f);
        // SAFETY: the VM stack is empty, and no argument is read.
        let fp = unsafe {
            let (base, exit) = (rt.stack().base(), crate::interp::EXIT_STUB.as_ptr());
            let (none, limit) = (core::ptr::null_mut(), iso.cx.stack_limit);
            let context = function_context(g);
            let info = function_info(g);
            crate::call::push_frame(
                base,
                limit,
                info,
                g,
                UNDEFINED,
                0,
                |_| UNDEFINED,
                none,
                exit,
                context,
                UNDEFINED,
            )
        }
        .expect("the frame fits");
        rt.stack().set_fp(fp);

        let chunk = TEXT.as_ptr().addr()..TEXT.as_ptr_range().end.addr();
        let text = chunk.start + 16..chunk.start + 32;
        let chunks = [chunk.clone()];
        let install = || {
            let (kind, form) = (DispatchKind::Baseline, CodeForm::Nested);
            // SAFETY: nothing calls `f` while it has the made-up text.
            unsafe { install_code_form(rt, fi, kind, form, text.clone()) }.unwrap();
        };
        // A round on the native stack `words`, which stay where they are.
        let round = |words: &[usize]| {
            let at = core::hint::black_box(words).as_ptr_range();
            let stack = Some(at.start.addr()..at.end.addr());
            Round { rt, stack }
        };
        let held = |r: &Round<'_>| match &r.uses(&chunks)[..] {
            [u] => (u.range() == text && !u.ran()).then_some(u.held()),
            _ => None,
        };
        let info = core::ptr::from_ref(fi).expose_provenance();
        let native_info = native(info) as usize;
        let empty = [0; 3];

        install();
        for (word, want) in [
            (0, false),
            (chunk.start, false),
            (text.start - 1, false),
            (text.start, true),
            (text.start + 9, true),
            // A return address behind a call that is the last instruction.
            (text.end, true),
            (text.end + 1, false),
            (info - 1, false),
            (info, true),
            (info + INFO - 1, true),
            (info + INFO, false),
            (native_info, true),
            (native_info + INFO, false),
        ] {
            for words in [[word, 1, 2], [1, word, 2], [1, 2, word]] {
                assert_eq!(held(&round(&words)), Some(want), "{word:#x}");
            }
        }
        // No bounds of the stack: everything is held, and no chunk is unused.
        let no_bounds = Round { rt, stack: None };
        assert_eq!(held(&no_bounds), Some(true));
        assert_eq!(no_bounds.unused(&chunks), [false]);
        // Deep recursion: the same words in each level take the room of 1 level.
        // (The system picks the addresses at each start. So take 2 of the text that do not share the place of `info`.)
        let mut apart = text.clone().filter(|&at| place(at) != place(info));
        let [a, b] = [(); 2].map(|()| apart.next().unwrap());
        assert_ne!(place(a), place(b));
        let words = [a, b, native_info, 1].repeat(10_000);
        let r = round(&words);
        assert_eq!(held(&r), Some(true));
        let of = [chunk.clone(), info..info + INFO];
        assert!(r.names(&of).unwrap().0.len() < 8);

        // The function of a frame, and its return pc.
        for (at, word) in [
            (slot::FUNCTION_INFO, native(info)),
            (slot::RETURN_PC, native(text.start + 9)),
        ] {
            // SAFETY: a header slot of the live frame, which gets its own word back.
            let old = unsafe { fp.offset(at).replace(word) };
            assert_eq!(held(&round(&empty)), Some(true), "slot {at}");
            // SAFETY: as above.
            unsafe { fp.offset(at).write(old) };
        }

        // Held code does not end. Code that ends leaves the slot and the registry.
        let words = [text.start; 3];
        let mut r = round(&words);
        let uses = r.uses(&chunks);
        assert!(!r.end(&uses[0]));
        let mut r = round(&empty);
        assert_eq!(r.unused(&chunks), [false]);
        let uses = r.uses(&chunks);
        assert!(r.end(&uses[0]) && !r.end(&uses[0]));
        assert_eq!(TierWord(fi.tier.get()).ends(), 1);
        assert!(r.uses(&chunks).is_empty());
        assert_eq!(r.unused(&chunks), [true]);

        // A slot with no registry entry, then a registry entry with no slot.
        install();
        let entry = rt.registry.borrow_mut().unregister(text.start).unwrap();
        if ALL_SLOTS {
            let look = std::panic::AssertUnwindSafe(|| r.unused(&chunks));
            assert!(std::panic::catch_unwind(look).is_err());
        }
        fi.install_bytecode();
        assert_eq!(r.unused(&chunks), [true]);
        rt.registry.borrow_mut().register(entry).unwrap();
        assert_eq!(r.unused(&chunks), [false]);
        assert!(rt.registry.borrow_mut().unregister(text.start).is_some());

        // A word that names any place of the chunk, and a frame that returns into it.
        for (word, want) in [
            (chunk.start - 1, true),
            (chunk.start, false),
            (text.start, false),
            (chunk.end, false),
            (chunk.end + 1, true),
            // The function has no code there any more.
            (info, true),
        ] {
            let words = [1, word, 2];
            assert_eq!(round(&words).unused(&chunks), [want], "{word:#x}");
        }
        // SAFETY: as above.
        let old = unsafe { fp.offset(slot::RETURN_PC).replace(native(text.start)) };
        assert_eq!(r.unused(&chunks), [false]);
        // SAFETY: as above.
        unsafe { fp.offset(slot::RETURN_PC).write(old) };
        rt.stack().set_fp(core::ptr::null_mut());
    }

    /// A stack pointer outside the stack of the thread: everything is held (`stack: None`).
    #[test]
    fn a_round_knows_only_the_stack_of_the_thread() {
        let (low, high) = (0x10_000, 0x20_000);
        let at = |sp| live_stack(sp, Some(StackBounds { low, high }));
        assert_eq!(at(0x18_000), Some(0x18_000..high));
        assert_eq!(at(low), Some(low..high));
        for sp in [low - 16, high + 16, 0x100_000] {
            assert_eq!(at(sp), None, "{sp:#x}");
        }
        assert_eq!(live_stack(0x18_000, None), None);
    }

    #[test]
    fn the_names_in_a_range_with_its_end() {
        let names = Names(vec![0x1000, 0x1100, 0x1200, 0x3050]);
        assert!(names.any(0x1000, 0x1080) && names.any(0xf00, 0x1000));
        // A return address after the last instruction.
        assert!(names.any(0x1101, 0x1200));
        assert!(!names.any(0x1101, 0x11ff) && !names.any(0, 0xfff) && !names.any(0x3051, 0x4000));
        assert!(!Names(Vec::new()).any(0, usize::MAX));
        assert_eq!(bounds(&[5..9, 1..3, 4..12]), 1..12);
        assert_eq!(bounds(&[]), 0..0);
    }
}
