//! The break locations of a function, and lines and columns.
//!
//! | Location | Offset | Source position |
//! |---|---|---|
//! | [`PlaceKind::Statement`] | an entry of the position table that starts a statement | its start; for a declarator with an initializer the start of the initializer |
//! | [`PlaceKind::Debugger`] | the `Debugger` instruction | the statement |
//! | [`PlaceKind::Return`] | a `Return` instruction | the end of its `return` statement, else the end of the function |
//! | [`PlaceKind::Call`] | a call or `new` of the program with an expression position | that position |
//!
//! No location, as in V8: an instruction that no path reaches; the entry on `CallRuntime
//! DeclareGlobals`; an entry at the word `try`, `catch` or `class` (the statements inside have their
//! own); the entry on `Ldar r` between `Star r` and a `Return`, which only gives the value back that
//! the accumulator has (`let s = a + b; return s;` stops at the initializer and at the return). The
//! rules are those of `tools/cdp/scripts/session.golden.jsonl`.
//!
//! A hidden location ([`Location::hidden`]) ends a step only; no list has it and no breakpoint goes
//! there: a `Return` that is neither the one of a `return` statement nor the end of the function (a
//! generator that is resumed with `return`, the way out of a `finally`, a rejected async function).

use std::rc::Rc;

use ep9_bytecode::{Constant, Instructions, Opcode, OpcodeFlags, OperandKind, RuntimeId};

use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

use super::frames::RawFrame;
use super::{DebugState, Debugger, PlaceKind, Script, twin};

/// A break location.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Location {
    /// The bytecode offset.
    pub offset: u32,
    /// The byte offset in the text of the unit.
    pub source: u32,
    pub kind: PlaceKind,
    /// See the module text.
    pub hidden: bool,
}

/// The locations of function `id` of the script, in the order of the bytecode; made at the first use.
pub(super) fn of(rt: &Runtime, d: &DebugState, script: &Script, id: u32) -> Rc<[Location]> {
    if let Some(known) = script.locations.borrow().get(&id) {
        return Rc::clone(known);
    }
    let made: Rc<[Location]> = if id < script.first_function() {
        Rc::new([])
    } else {
        find(rt, d, script, id).into()
    };
    script.locations.borrow_mut().insert(id, Rc::clone(&made));
    made
}

fn find(rt: &Runtime, d: &DebugState, script: &Script, id: u32) -> Vec<Location> {
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    let function = &unit.unit.functions[id as usize];
    let text = unit.unit.source.as_deref().unwrap_or_default().as_bytes();
    let info = Debugger { rt, d }.info(script);
    let (returns, initializers) = info.as_deref().map_or((&[][..], &[][..]), |i| {
        (&i.returns[..], &i.initializers[..])
    });
    let leave = info
        .as_deref()
        .and_then(|i| i.functions.get(id as usize))
        .map_or(function.source_end.saturating_sub(1), |f| f.leave)
        // (function 1 of a wrapped text ends in the embedder's bytes)
        .min(script.end.saturating_sub(1));
    let code: Vec<_> = Instructions::new(&function.bytecode)
        .map(|i| i.expect("verified code"))
        .collect();
    // Where a jump, a switch or a handler goes.
    let mut targets: Vec<u32> = function.handlers.iter().map(|h| h.target).collect();
    for insn in &code {
        targets.extend(insn.jump_target());
        if insn.opcode.info().flags.contains(OpcodeFlags::SWITCH) {
            for (i, operand) in insn.opcode.info().operands.iter().enumerate() {
                if operand.kind == OperandKind::Const
                    && let Constant::JumpTable(table) =
                        &function.constants[insn.unsigned(i) as usize]
                {
                    targets.extend(table.iter().map(|&e| insn.offset + e));
                }
            }
        }
    }
    targets.sort_unstable();
    // Where the code goes on after a `finally`.
    let mut after_finally: Vec<u32> = Vec::new();
    for w in code.windows(3) {
        if w[0].opcode == Opcode::SetPendingMessage
            && w[2].opcode == Opcode::SwitchOnSmi
            && let Constant::JumpTable(table) = &function.constants[w[2].unsigned(0) as usize]
        {
            after_finally.extend(table.iter().map(|&e| w[2].offset + e));
        }
    }
    // The way out of an async function that throws.
    let rejects = |i: usize| {
        [
            RuntimeId::AsyncFunctionReject,
            RuntimeId::AsyncGeneratorReject,
        ]
        .iter()
        .any(|&id| {
            i > 0
                && code[i - 1].opcode == Opcode::CallRuntime
                && code[i - 1].unsigned(0) == id as u32
        })
    };
    // The `Return` at the end of the function.
    let last_return = (0..code.len()).rfind(|&i| code[i].opcode == Opcode::Return && !rejects(i));
    let is_target = |offset: u32| targets.binary_search(&offset).is_ok();
    let position = |offset: u32| {
        let p = &function.positions;
        let i = p.partition_point(|e| e.bytecode_offset <= offset);
        (i > 0).then(|| p[i - 1])
    };
    let mut found = Vec::new();
    let mut reached = true;
    // The start of the statement that the instruction belongs to.
    let mut statement = None;
    // On the way from a `finally` to the end of the function.
    let mut leaves = false;
    for (i, insn) in code.iter().enumerate() {
        if is_target(insn.offset) {
            reached = true;
            leaves = after_finally.contains(&insn.offset);
        }
        let here = position(insn.offset).filter(|p| p.bytecode_offset == insn.offset);
        if let Some(p) = here
            && p.is_statement
        {
            statement = Some(p.source_offset);
            leaves = false;
        } else if insn.opcode == Opcode::LdaUndefined
            && is_target(insn.offset)
            && code[i - 1].opcode == Opcode::Return
        {
            // The end of the function behind an `if` that returns: no part of that `return`.
            statement = None;
        }
        let mut hidden = false;
        if reached {
            let flags = insn.opcode.info().flags;
            let reloads = insn.opcode == Opcode::Ldar
                && !is_target(insn.offset)
                && i > 0
                && code[i - 1].opcode == Opcode::Star
                && code[i - 1].register(0) == insn.register(0)
                && code.get(i + 1).is_some_and(|n| n.opcode == Opcode::Return);
            let declares = insn.opcode == Opcode::CallRuntime
                && insn.unsigned(0) == RuntimeId::DeclareGlobals as u32;
            let source = |start: u32| {
                initializers
                    .binary_search_by_key(&start, |&(s, _)| s)
                    .map_or(start, |i| initializers[i].1)
            };
            let location = if insn.opcode == Opcode::Return {
                // The `return` statement around the last statement position: that position can be
                // the one of its expression.
                let leaves = leaves || rejects(i);
                let end = statement.filter(|_| !leaves).and_then(|s| {
                    let before = returns.partition_point(|&(start, _)| start <= s);
                    let near = returns[..before].iter().rev();
                    near.take_while(|&&(start, _)| start >= function.source_start)
                        .find(|&&(_, end)| s < end)
                });
                hidden = end.is_none() && (leaves || last_return != Some(i));
                Some((end.map_or(leave, |r| r.1), PlaceKind::Return))
            } else if insn.opcode == Opcode::Debugger {
                let at = here.map(|p| p.source_offset).or(statement);
                at.map(|at| (at, PlaceKind::Debugger))
            } else if let Some(p) = here.filter(|p| p.is_statement)
                && !reloads
                && !declares
                && !has_no_place(&text[p.source_offset as usize..])
            {
                Some((source(p.source_offset), PlaceKind::Statement))
            } else if flags.contains(OpcodeFlags::CALL)
                && !matches!(
                    insn.opcode,
                    Opcode::CallRuntime | Opcode::CallRuntimeForPair | Opcode::GetIterator
                )
            {
                position(insn.offset)
                    .filter(|p| !p.is_statement)
                    .map(|p| (p.source_offset, PlaceKind::Call))
            } else {
                None
            };
            if let Some((source, kind)) = location {
                found.push(Location {
                    offset: insn.offset,
                    source,
                    kind,
                    hidden,
                });
            }
            if flags.contains(OpcodeFlags::TERMINATOR) {
                reached = false;
            }
        }
    }
    // `return yield x` has two: the first one is for a generator that is resumed with `return`.
    let mut ends = Vec::new();
    for l in found.iter_mut().rev() {
        if l.kind == PlaceKind::Return && !l.hidden {
            l.hidden = ends.contains(&l.source);
            ends.push(l.source);
        }
    }
    found
}

/// Whether the text starts with a word of a statement that is no place: a `try`, or a declaration of a
/// class or a function.
fn has_no_place(text: &[u8]) -> bool {
    let words = [
        &b"try"[..],
        b"catch",
        b"class",
        b"function",
        b"async function",
    ];
    words.iter().any(|word| {
        let rest = text.strip_prefix(*word);
        rest.is_some_and(|r| {
            // (a byte of 0x80 or more, `$`, `_` and `\` go on with an identifier)
            r.first()
                .is_none_or(|b| b.is_ascii() && !b.is_ascii_alphanumeric() && !b"$_\\".contains(b))
        })
    })
}

/// Whether the frame waits at a `Return`.
pub(super) fn is_return(frame: &RawFrame) -> bool {
    twin::pristine(frame.info())[frame.offset as usize] == Opcode::Return as u8
}

/// Every location of the script that is not hidden.
pub(super) fn all(rt: &Runtime, d: &DebugState, script: &Script) -> Vec<Location> {
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    (script.first_function()..unit.infos.len() as u32)
        .flat_map(|id| of(rt, d, script, id).to_vec())
        .filter(|l| !l.hidden)
        .collect()
}

/// The location of a breakpoint at the byte `at` of the unit text, by the rule of V8: the nearest one at
/// or behind this place, in the innermost function that has this byte or in a function that starts
/// inside of it; the last one of the innermost function, if it has none there itself. In one function
/// the nearest is the first one in the bytecode. `None`: the script has no location.
///
/// A function of a class (its constructor, its field initializers) has the range of the class, so the
/// range alone does not say which function a byte belongs to: its locations do.
pub(super) fn nearest(
    rt: &Runtime,
    d: &DebugState,
    script: &Script,
    at: u32,
) -> Option<(*const FunctionInfo, Location)> {
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    // Function 0 is the whole text.
    let range = |id: u32| match &unit.unit.functions[id as usize] {
        _ if id == 0 => (0, u32::MAX),
        f => (f.source_start, f.source_end),
    };
    let mut ids: Vec<u32> = (script.first_function()..unit.infos.len() as u32).collect();
    // In text order, a function before the ones inside of it.
    ids.sort_by_key(|&id| (range(id).0, core::cmp::Reverse(range(id).1), id));
    let found = |id: u32, l: Location| (core::ptr::from_ref(&unit.infos[id as usize]), l);
    // A location of an outer function can be at the start of an inner one, and an arrow can have one
    // at its end.
    for &id in ids.iter().rev() {
        let (start, end) = range(id);
        if start <= at
            && at <= end
            && let Some(&l) = of(rt, d, script, id)
                .iter()
                .find(|l| !l.hidden && l.source == at)
        {
            return Some(found(id, l));
        }
    }
    let is_of_class = |id: u32| {
        use ep9_bytecode::FunctionKind as K;
        matches!(
            unit.unit.functions[id as usize].kind,
            K::ClassConstructor | K::DerivedConstructor | K::ClassFieldsInitializer
        )
    };
    for &outer in ids.iter().rev() {
        let (start, end) = range(outer);
        if at < start || at >= end {
            continue;
        }
        let own = of(rt, d, script, outer);
        let mut own = own.iter().filter(|l| !l.hidden);
        if !is_of_class(outer)
            && own.clone().all(|l| l.source < at)
            && let Some(&last) = own.next_back()
        {
            return Some(found(outer, last));
        }
        let mut best: Option<(u32, Location)> = None;
        for &id in &ids {
            let (from, to) = range(id);
            let is_inside = from >= start || (is_of_class(id) && to == end);
            if !is_inside || to > end || to <= at {
                continue;
            }
            // Each location of a function is behind its start.
            if from >= end || best.is_some_and(|(_, l)| l.source <= from.max(at)) {
                break;
            }
            let all = of(rt, d, script, id);
            let mut all = all.iter().filter(|l| !l.hidden);
            if let Some(&l) = all.find(|l| l.source > at)
                && best.is_none_or(|(_, b)| l.source < b.source)
            {
                best = Some((id, l));
            }
        }
        if let Some((id, l)) = best {
            return Some(found(id, l));
        }
    }
    None
}

/// The line starts of a text, and for a text that is not ASCII the UTF-16 length of the text before
/// every [`STRIDE`]th byte.
pub(super) struct Lines {
    tables: core::cell::OnceCell<Tables>,
}

struct Tables {
    starts: Vec<u32>,
    /// Empty for an ASCII text.
    units: Vec<u32>,
}

const STRIDE: usize = 1024;

/// The UTF-16 length of UTF-8 bytes: 1 for each first byte, 1 more for one of 4 bytes. A part that
/// starts in the middle of a character counts the bytes that it has.
fn utf16_len(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .map(|&b| u32::from(b & 0xc0 != 0x80) + u32::from(b >= 0xf0))
        .sum()
}

impl Lines {
    pub(super) fn new() -> Lines {
        Lines {
            tables: core::cell::OnceCell::new(),
        }
    }

    fn tables(&self, text: &str) -> &Tables {
        self.tables.get_or_init(|| {
            let bytes = text.as_bytes();
            let mut starts = vec![0];
            for (i, &b) in bytes.iter().enumerate() {
                let ends = match b {
                    b'\n' => true,
                    b'\r' => bytes.get(i + 1) != Some(&b'\n'),
                    // U+2028 and U+2029: E2 80 A8, E2 80 A9.
                    0xa8 | 0xa9 => i >= 2 && bytes[i - 2..i] == [0xe2, 0x80],
                    _ => false,
                };
                if ends {
                    starts.push(i as u32 + 1);
                }
            }
            let mut units = Vec::new();
            if !text.is_ascii() {
                let mut n = 0;
                for part in bytes.chunks(STRIDE) {
                    units.push(n);
                    n += utf16_len(part);
                }
                units.push(n);
            }
            Tables { starts, units }
        })
    }

    /// The UTF-16 offset of the byte `offset`.
    fn unit(tables: &Tables, text: &str, offset: usize) -> u32 {
        if tables.units.is_empty() {
            return offset as u32;
        }
        let k = offset / STRIDE;
        tables.units[k] + utf16_len(&text.as_bytes()[k * STRIDE..offset])
    }

    /// The UTF-16 length of the text before the byte `offset`.
    pub(super) fn length(&self, text: &str, offset: u32) -> u32 {
        Self::unit(self.tables(text), text, (offset as usize).min(text.len()))
    }

    /// The line and the UTF-16 column of a byte offset, from 0.
    pub(super) fn place(&self, text: &str, offset: u32) -> (u32, u32) {
        let t = self.tables(text);
        let offset = (offset as usize).min(text.len());
        let line = t.starts.partition_point(|&s| s as usize <= offset) - 1;
        let start = t.starts[line] as usize;
        (
            line as u32,
            Self::unit(t, text, offset) - Self::unit(t, text, start),
        )
    }

    /// The byte offset of a line and a column; past the end of the line: its end.
    pub(super) fn offset(&self, text: &str, line: u32, column: u32) -> u32 {
        let t = self.tables(text);
        let Some(&start) = t.starts.get(line as usize) else {
            return text.len() as u32;
        };
        let end = t
            .starts
            .get(line as usize + 1)
            .map_or(text.len(), |&next| next as usize - 1);
        if t.units.is_empty() {
            return (start as usize).saturating_add(column as usize).min(end) as u32;
        }
        let want = Self::unit(t, text, start as usize).saturating_add(column);
        // The last table entry at or before `want`, then byte by byte.
        let k = t.units.partition_point(|&n| n <= want).saturating_sub(1);
        let mut at = (k * STRIDE).max(start as usize).min(end);
        let mut n = Self::unit(t, text, at);
        let bytes = text.as_bytes();
        while at < end && (n < want || !text.is_char_boundary(at)) {
            n += utf16_len(&bytes[at..=at]);
            at += 1;
        }
        while at < end && !text.is_char_boundary(at) {
            at += 1;
        }
        at as u32
    }
}

#[cfg(test)]
mod tests {
    use super::Lines;

    #[test]
    fn lines_and_columns() {
        let text = "ab\r\ncd\re\u{2028}f\u{1f600}g\n\nh";
        let lines = Lines::new();
        let at = |s: &str| text.find(s).unwrap() as u32;
        for (s, place) in [
            ("ab", (0, 0)),
            ("b", (0, 1)),
            ("cd", (1, 0)),
            ("e", (2, 0)),
            ("f", (3, 0)),
            ("\u{1f600}", (3, 1)),
            ("g", (3, 3)),
            ("h", (5, 0)),
        ] {
            assert_eq!(lines.place(text, at(s)), place, "{s}");
            assert_eq!(lines.offset(text, place.0, place.1), at(s), "{s}");
        }
        // Past the end of a line, and of the text.
        assert_eq!(lines.offset(text, 0, 99), at("\r\ncd") + 1);
        assert_eq!(lines.offset(text, 99, 0), text.len() as u32);
    }

    #[test]
    fn a_long_line_that_is_not_ascii() {
        let text = "é😀x".repeat(3000);
        let lines = Lines::new();
        for i in (0..3000u32).step_by(97) {
            let byte = i * 7;
            assert_eq!(lines.place(&text, byte), (0, i * 4));
            assert_eq!(lines.offset(&text, 0, i * 4), byte);
            assert_eq!(lines.offset(&text, 0, i * 4 + 1), byte + 2);
            assert_eq!(lines.offset(&text, 0, i * 4 + 3), byte + 6);
        }
    }
}
