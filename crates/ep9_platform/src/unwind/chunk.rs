//! The unwind info of all code in one chunk, as one registration that grows: a chunk of generated code
//! gets one piece after the other, and goes away as a whole (`ep9_tier`, the code memory of T1).
//!
//! | Target | Form |
//! |---|---|
//! | unix | one FDE for the whole range; the rules of a new piece go into the free part of its program |
//! | Windows x64 | one growable function table for the whole range; a piece brings its entries |
//!
//! With a registration per piece, the drop of a chunk takes longer the more code the process has: Apple
//! libunwind and Windows search a list for each of the 200 to 280 pieces. Measured for a chunk of 512 KiB
//! beside 191 others: 11 ms on macOS arm64 and 10 ms on Windows x64.
//!
//! ```text
//! the program of the FDE (unix):
//!   advance to piece 0 | its rules | advance to its end | back to the rules of the CIE | advance to piece 1 | ..
//!   | nop nop nop ...  the free part: a nop changes nothing
//! ```
//!
//! So the bytes between two pieces have the rules of the CIE (the first instruction of a function). A walk
//! reads the program from its start to the pc: 280 pieces are some 15 KB. The program has no
//! `DW_CFA_remember_state`: LLVM libunwind takes new stack for each one that it reads (`alloca`, 1.6 KB on
//! aarch64), and a walk to the last piece reads those of all pieces. [`flat`] writes the rules out.

use super::cfi::{CfiProgram, Cie};
use std::collections::BTreeMap;
use std::io;
use std::ops::Range;

fn bad(m: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m)
}

/// The place of the next piece: after the last one, in the range.
fn next_piece(range: &Range<usize>, last: usize, at: usize, len: usize) -> io::Result<()> {
    let end = at.checked_add(len).filter(|&end| end <= range.end);
    if len == 0 || at < last || end.is_none() {
        return Err(bad("a piece is empty, out of order or outside the chunk"));
    }
    Ok(())
}

#[cfg(unix)]
pub use unix::ChunkUnwind;
#[cfg(windows)]
pub use windows::ChunkUnwind;

/// The rules at one place: the CFA (register, offset) and the saved registers with their factored offsets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Rules {
    cfa: (u16, u64),
    saved: BTreeMap<u16, u64>,
}

impl Rules {
    /// Adds the instructions that lead from these rules to the rules `to`. Only registers that have no
    /// place in the rules of the CIE lose theirs.
    fn lead(&mut self, to: &Rules, out: &mut CfiProgram) {
        if self.cfa != to.cfa {
            out.def_cfa(to.cfa.0, to.cfa.1);
        }
        for (&reg, &at) in &to.saved {
            if self.saved.get(&reg) != Some(&at) {
                out.offset(reg, at);
            }
        }
        for &reg in self.saved.keys().filter(|r| !to.saved.contains_key(r)) {
            out.restore(reg);
        }
        self.clone_from(to);
    }
}

/// The rules of `program`, which starts with the rules of `cie`, for a piece of `units` code-alignment
/// units: with no remembered state, and at the end the rules of `cie` again. `None` if the program leaves
/// the piece, or has an instruction that [`CfiProgram`] does not write.
#[cfg_attr(not(unix), allow(dead_code))]
fn flat(program: &CfiProgram, cie: &Cie, units: u32) -> Option<CfiProgram> {
    let mut first = Rules::default();
    run(
        cie.initial.bytes(),
        &mut first,
        &Rules::default(),
        |_, _| Some(()),
    )?;
    // The rules at the end of `out`, the rules at the end of what ran, and the remembered ones.
    let (mut wrote, mut now, mut kept) = (first.clone(), first.clone(), Vec::new());
    let (mut out, mut left) = (CfiProgram::new(), units);
    run(program.bytes(), &mut now, &first, |now, step| {
        match step {
            Step::Advance(n) => {
                left = left.checked_sub(n)?;
                wrote.lead(now, &mut out);
                out.advance_loc(n);
            }
            Step::Remember => kept.push(now.clone()),
            Step::Restore => *now = kept.pop()?,
        }
        Some(())
    })?;
    if left > 0 {
        wrote.lead(&now, &mut out);
        out.advance_loc(left);
    }
    wrote.lead(&first, &mut out);
    kept.is_empty().then_some(out)
}

/// A step of a program that changes no single rule.
enum Step {
    Advance(u32),
    Remember,
    Restore,
}

/// Runs the instructions `p` on the rules `now`; `f` does the other steps. `first` has the rules of the CIE.
/// `None` for an instruction that [`CfiProgram`] does not write, or if `f` says so.
fn run(
    mut p: &[u8],
    now: &mut Rules,
    first: &Rules,
    mut f: impl FnMut(&mut Rules, Step) -> Option<()>,
) -> Option<()> {
    fn uleb(p: &mut &[u8]) -> Option<u64> {
        let (mut v, mut shift) = (0, 0);
        loop {
            let (&b, rest) = p.split_first()?;
            *p = rest;
            v |= u64::from(b & 0x7f).checked_shl(shift)?;
            shift += 7;
            if b < 0x80 {
                return Some(v);
            }
        }
    }
    fn reg(p: &mut &[u8]) -> Option<u16> {
        uleb(p)?.try_into().ok()
    }
    while let Some((&op, rest)) = p.split_first() {
        p = rest;
        let mut int = |n: usize| {
            let (bytes, rest) = p.split_at_checked(n)?;
            p = rest;
            Some(bytes.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b)))
        };
        let step = match op {
            0x40..=0x7f => Step::Advance(u32::from(op & 0x3f)),
            0x02 => Step::Advance(int(1)?),
            0x03 => Step::Advance(int(2)?),
            0x04 => Step::Advance(int(4)?),
            0x0a => Step::Remember,
            0x0b => Step::Restore,
            _ => {
                match op {
                    0x0c => now.cfa = (reg(&mut p)?, uleb(&mut p)?),
                    0x0d => now.cfa.0 = reg(&mut p)?,
                    0x0e => now.cfa.1 = uleb(&mut p)?,
                    0x05 | 0x80..=0xbf => {
                        let r = if op == 5 {
                            reg(&mut p)?
                        } else {
                            u16::from(op & 0x3f)
                        };
                        now.saved.insert(r, uleb(&mut p)?);
                    }
                    0x06 | 0xc0..=0xff => {
                        let r = if op == 6 {
                            reg(&mut p)?
                        } else {
                            u16::from(op & 0x3f)
                        };
                        match first.saved.get(&r) {
                            Some(&at) => now.saved.insert(r, at),
                            None => now.saved.remove(&r),
                        };
                    }
                    _ => return None,
                }
                continue;
            }
        };
        f(now, step)?;
    }
    Some(())
}

#[cfg(unix)]
mod unix {
    use super::{Range, bad, flat, io, next_piece};
    use crate::unwind::EhFrameRegistration;
    use crate::unwind::cfi::{CfiProgram, Cie, EhFrameBuilder};

    /// The unwind info of the code in one chunk (the module doc). Drop deregisters it.
    #[derive(Debug)]
    pub struct ChunkUnwind {
        registration: EhFrameRegistration,
        range: Range<usize>,
        /// The end of the last piece.
        last: usize,
        /// The free part of the program in the section.
        free: Range<usize>,
        cie: Cie,
    }

    impl ChunkUnwind {
        /// A chunk of `n` bytes has `n / SHARE` bytes for the program, and some more. A T1 function takes 40
        /// to 60 bytes: 1/40 of the text of the usual ones, 1/13 of the smallest ones (700 bytes).
        const SHARE: usize = 12;

        /// The most bytes that a piece with `program` takes: its rules and 2 moves of the location. 0 for a
        /// program that [`ChunkUnwind::add`] refuses. (It writes the rules out: ask once for a piece, not once
        /// for each chunk.)
        pub fn most(program: &CfiProgram) -> usize {
            flat(program, &Cie::host(), u32::MAX).map_or(0, |p| p.bytes().len() + 5)
        }

        /// A chunk of this length has room for a piece that takes `most` bytes ([`ChunkUnwind::most`]).
        pub fn chunk_len_for(most: usize) -> usize {
            most * Self::SHARE
        }

        /// Registers the chunk `range` with no piece yet.
        ///
        /// # Safety
        /// - The code in `range` stays mapped, and each piece unchanged, while the registration lives.
        ///   Drop the registration before the code memory.
        /// - Drop it, and call [`ChunkUnwind::add`], only when no other thread unwinds or walks through
        ///   code in `range`, and this thread runs none of it at the drop
        ///   ([`EhFrameRegistration::register`]).
        /// - No other live registration has a span that overlaps `range`.
        pub unsafe fn register(range: Range<usize>) -> io::Result<Self> {
            let cie = Cie::host();
            let mut nops = CfiProgram::new();
            nops.raw(&vec![0; range.len() / Self::SHARE + 256]);
            let mut b = EhFrameBuilder::new(&cie);
            b.add_fde(range.start, range.len(), &nops);
            let section = b.finish();
            // The program is the end of the FDE, which is the last record before the terminator of 4 bytes.
            let end = section.bytes().len() - 4;
            let free = end - nops.bytes().len()..end;
            // SAFETY: the FDE covers `range` with the rules of the CIE and nops. No code is there yet. The
            // rest is the caller's contract.
            let registration = unsafe { EhFrameRegistration::register(section) }?;
            Ok(Self {
                registration,
                last: range.start,
                range,
                free,
                cie,
            })
        }

        /// True if a piece that takes `most` bytes ([`ChunkUnwind::most`]) still has room.
        pub fn fits(&self, most: usize) -> bool {
            most <= self.free.len()
        }

        /// Adds the piece of `len` bytes at `at`, after the last one. `InvalidInput` for a piece at a wrong
        /// place and for a program that leaves it or keeps a remembered state; `OutOfMemory` with no room.
        ///
        /// # Safety
        /// `program` describes the code of the piece correctly (after the rules of [`Cie::host`]); the
        /// unwinder trusts it. No code of the piece runs yet. And the contract of
        /// [`ChunkUnwind::register`].
        pub unsafe fn add(
            &mut self,
            at: usize,
            len: usize,
            program: &CfiProgram,
        ) -> io::Result<()> {
            next_piece(&self.range, self.last, at, len)?;
            let unit = self.cie.code_align as usize;
            let units = |n: usize| {
                u32::try_from(n / unit)
                    .ok()
                    .filter(|_| n.is_multiple_of(unit))
            };
            let rules = units(len).and_then(|n| flat(program, &self.cie, n));
            let (Some(before), Some(rules)) = (units(at - self.last), rules) else {
                return Err(bad(
                    "the program of a piece is not whole or leaves the piece",
                ));
            };
            let mut p = CfiProgram::new();
            p.advance_loc(before).raw(rules.bytes());
            if p.bytes().len() > self.free.len() {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
            self.registration.patch(self.free.start, p.bytes());
            self.free.start += p.bytes().len();
            self.last = at + len;
            Ok(())
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::{Range, bad, io, next_piece};
    use crate::unwind::win64::RuntimeFunction;
    use std::ffi::c_void;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        IMAGE_RUNTIME_FUNCTION_ENTRY, RtlAddGrowableFunctionTable, RtlDeleteGrowableFunctionTable,
        RtlGrowFunctionTable,
    };

    /// The unwind info of the code in one chunk (the module doc). Drop deletes its table.
    #[derive(Debug)]
    pub struct ChunkUnwind {
        /// Null until the first piece.
        table: *mut c_void,
        range: Range<usize>,
        /// The end of the last piece.
        last: usize,
        /// The entries of all pieces. The system reads them in place, so the vector never grows past its
        /// first capacity.
        entries: Vec<RuntimeFunction>,
    }

    // SAFETY: the handle is a process-wide table id, which any thread may delete. The entries change only
    // through `&mut self`.
    unsafe impl Send for ChunkUnwind {}
    // SAFETY: no method changes anything through `&self`.
    unsafe impl Sync for ChunkUnwind {}

    impl ChunkUnwind {
        /// A chunk of `len` bytes has `len / SHARE` entries, and 256 at least.
        const SHARE: usize = 128;

        fn most(len: usize) -> usize {
            (len / Self::SHARE).max(256)
        }

        /// A chunk of this length has room for a piece with `entries` entries.
        pub fn chunk_len_for(entries: usize) -> usize {
            entries * Self::SHARE
        }

        /// The chunk `range` with no piece yet.
        ///
        /// # Safety
        /// - The code in `range` stays mapped, and each piece with its UNWIND_INFO unchanged, while the
        ///   registration lives. Drop the registration before the code memory.
        /// - No other function table covers a part of `range`.
        pub unsafe fn register(range: Range<usize>) -> io::Result<Self> {
            if range.is_empty() || range.len() > u32::MAX as usize {
                return Err(bad("range is empty, reversed or larger than 4 GiB"));
            }
            Ok(Self {
                table: std::ptr::null_mut(),
                last: range.start,
                entries: Vec::with_capacity(Self::most(range.len())),
                range,
            })
        }

        /// True if there is room for one more piece with `entries` entries.
        pub fn fits(&self, entries: usize) -> bool {
            self.entries.len() + entries <= Self::most(self.range.len())
        }

        /// Adds a piece after the last one: its entries in text order. The first one begins the text, the last
        /// one ends it, and each UNWIND_INFO lies behind it. All offsets count from the start of the range, the
        /// base of the table: a chained UNWIND_INFO names its parent by the same offsets. `InvalidInput` for a
        /// piece or an entry at a wrong place; `OutOfMemory` with no room.
        ///
        /// # Safety
        /// The entries with their UNWIND_INFO describe the text correctly; the unwinder trusts them. And the
        /// contract of [`ChunkUnwind::register`].
        pub unsafe fn add(&mut self, entries: &[RuntimeFunction]) -> io::Result<()> {
            let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
                return Err(bad("a piece with no entry"));
            };
            let at = self.range.start + first.begin as usize;
            let text_len = last.end.saturating_sub(first.begin) as usize;
            next_piece(&self.range, self.last, at, text_len)?;
            let mut from = first.begin;
            for e in entries {
                let info = self.range.start + e.unwind_info as usize;
                let in_order = from <= e.begin && e.begin < e.end;
                if !in_order || e.unwind_info < last.end || !info.is_multiple_of(4) {
                    return Err(bad("the entries of a piece are out of order or unaligned"));
                }
                if info + 4 > self.range.end {
                    return Err(bad("an UNWIND_INFO leaves the chunk"));
                }
                from = e.end;
            }
            if !self.fits(entries.len()) {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
            let before = self.entries.len();
            self.entries.extend_from_slice(entries);
            let count = self.entries.len() as u32;
            if !self.table.is_null() {
                // SAFETY: the table is live, and its entries below `count` are written.
                unsafe { RtlGrowFunctionTable(self.table, count) };
            } else {
                // SAFETY: the vector has `count` entries and room for `most` entries at an address that does
                // not change while the table lives. `RuntimeFunction` has the layout of the system type
                // (`unwind/windows.rs`); the caller vouches for the UNWIND_INFO.
                let status = unsafe {
                    RtlAddGrowableFunctionTable(
                        &mut self.table,
                        self.entries.as_ptr().cast::<IMAGE_RUNTIME_FUNCTION_ENTRY>(),
                        count,
                        Self::most(self.range.len()) as u32,
                        self.range.start,
                        self.range.end,
                    )
                };
                if status != 0 {
                    self.table = std::ptr::null_mut();
                    self.entries.truncate(before);
                    return Err(io::Error::other(format!(
                        "RtlAddGrowableFunctionTable failed: NTSTATUS {status:#x}"
                    )));
                }
            }
            self.last = at + text_len;
            Ok(())
        }
    }

    impl Drop for ChunkUnwind {
        fn drop(&mut self) {
            if !self.table.is_null() {
                // SAFETY: the table came from a successful call and is deleted once; the entries are still
                // alive here.
                unsafe { RtlDeleteGrowableFunctionTable(self.table) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unwind::cfi::reg::x86_64::{RBP, RBX, RSP};

    /// The places where the rules change, each with the rules from there on.
    fn changes(program: &CfiProgram, cie: &Cie) -> Vec<(u32, Rules)> {
        let (mut now, mut kept) = (Rules::default(), Vec::new());
        let (mut all, mut at) = (Vec::<(u32, Rules)>::new(), 0);
        run(cie.initial.bytes(), &mut now, &Rules::default(), |_, _| {
            Some(())
        })
        .unwrap();
        let first = now.clone();
        let mut see = |at: u32, now: &Rules| {
            if all.last().is_none_or(|(_, last)| last != now) {
                all.push((at, now.clone()));
            }
        };
        run(program.bytes(), &mut now, &first, |now, step| {
            match step {
                Step::Advance(n) => {
                    see(at, now);
                    at += n;
                }
                Step::Remember => kept.push(now.clone()),
                Step::Restore => *now = kept.pop()?,
            }
            Some(())
        })
        .unwrap();
        see(at, &now);
        all
    }

    /// A flat program has the same rules at each place and no remembered state, and ends as it began.
    #[test]
    fn a_flat_program_has_the_same_rules() {
        for cie in [Cie::x86_64(), Cie::aarch64()] {
            let mut p = CfiProgram::new();
            p.advance_loc(1)
                .def_cfa_offset(16)
                .offset(RBP, 2)
                .advance_loc(3);
            p.def_cfa_register(RBP)
                .advance_loc(1)
                .offset(RBX, 3)
                .offset(100, 300);
            p.advance_loc(70)
                .remember_state()
                .advance_loc(2)
                .restore(RBX);
            p.remember_state()
                .def_cfa(RSP, 8)
                .restore(RBP)
                .advance_loc(300);
            p.restore_state()
                .restore(100)
                .advance_loc(1)
                .restore_state();
            p.advance_loc(70_000).offset(RBX, 4).advance_loc(5);
            // 7 units more than the moves of the program.
            let units = 70_390;
            let f = flat(&p, &cie, units).expect("a flat program");
            let mut want = changes(&p, &cie);
            want.push((units, changes(&CfiProgram::new(), &cie).remove(0).1));
            assert_eq!(changes(&f, &cie), want);
            run(
                f.bytes(),
                &mut Rules::default(),
                &Rules::default(),
                |_, s| (!matches!(s, Step::Remember | Step::Restore)).then_some(()),
            )
            .expect("no remembered state");
            // It leaves the piece; it restores what it did not remember; it keeps a state.
            assert_eq!(flat(&p, &cie, 70_381), None);
            assert_eq!(flat(CfiProgram::new().restore_state(), &cie, 1), None);
            assert_eq!(flat(CfiProgram::new().remember_state(), &cie, 1), None);
        }
    }
}
