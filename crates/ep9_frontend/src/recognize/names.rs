//! The names of the recognizer: scopes, declarations and references, with no tree.
//!
//! ```text
//! reference `x`            push x on `refs` (once per name and scope)
//! declaration of `x`       bind[x] = serial of the open scope; the old value goes on `undo`
//! end of a block scope     drop each of its refs with bind >= its serial; undo
//! end of a function        declare the `var` names, drop the refs that the function binds; what
//!                          is left is free in it
//! ```
//!
//! A function in a block of sloppy code is a name of the block and also a `var` name of the function
//! around it, if no scope between the two has a lexical declaration of that name (Annex B.3.2). It
//! goes on `hoists`: each scope that closes takes out the names that it declares, and what is left at
//! the end of the function is declared there.
//!
//! A serial grows with each scope, and the scopes inside a closed one are undone, so `bind[x] >=
//! serial of s` means: `s` (or a scope of the same function that opened with it) declares `x`. A
//! reference is resolved at the end of the scope only: a `var` or `let` can come after it.
//!
//! The scopes are those of `scope/collect.rs`, but the parameters and the body of a function
//! are always 2 scopes here. That changes no free name.

use std::cell::Cell;

use super::Reason;
use crate::buffers::{PVec, pvec, pvec_filled, pvec_reserve, release_pool};

/// A name: its index in [`Names::records`].
pub(super) type NameId = u32;

pub(super) const EVAL: NameId = 0;
pub(super) const ARGUMENTS: NameId = 1;

const NONE: u32 = u32::MAX;

/// The most slots that a lookup reads. A program can make names of one hash: then the text takes
/// the full path.
const MAX_PROBE: usize = 64;

#[derive(Clone, Copy)]
struct Record {
    /// The first 8 bytes, with zeros after a short name.
    head: u64,
    start: u32,
    len: u32,
    /// The serial of the innermost open scope that declares the name; 0: none.
    bind: u32,
    /// Where the last reference to it went in [`Names::refs`]. That entry can be gone.
    last: u32,
    /// The last function whose free names hold it ([`Names::close_function`]).
    free_in: u32,
}

/// An open scope, or what [`Names::open`] gives back to restore the scope around it.
#[derive(Clone, Copy)]
pub(super) struct Scope {
    serial: u32,
    /// A lexical declaration here must not name what this scope declares: the parameters for a
    /// function body, the catch parameter for the block of a `catch`. 0: none.
    forbid: u32,
    refs: u32,
    undo: u32,
    vars: u32,
    hoists: u32,
}

/// What [`Names::open_function`] gives to [`Names::close_function`].
#[derive(Clone, Copy)]
pub(super) struct Function {
    around: Scope,
    /// The serial of the function's own name (a function expression); the parameters are at +1.
    first: u32,
    refs: u32,
    undo: u32,
}

/// What [`Names::close_function`] says of the function.
#[derive(Clone, Copy)]
pub(super) struct Closed {
    /// The body reads the function's own `arguments` (never for an arrow function).
    pub(super) arguments: bool,
    /// Where the free names of the body end in the list.
    pub(super) body_free: u32,
}

/// The tables of [`Names`]. A thread keeps them for its next text, up to [`KEPT_BYTES`].
struct Tables {
    table: PVec<u32>,
    records: PVec<Record>,
    refs: PVec<NameId>,
    undo: PVec<(NameId, u32)>,
    vars: PVec<NameId>,
    hoists: PVec<(NameId, u32)>,
}

impl Default for Tables {
    fn default() -> Self {
        Self {
            table: pvec(),
            records: pvec(),
            refs: pvec(),
            undo: pvec(),
            vars: pvec(),
            hoists: pvec(),
        }
    }
}

/// Room for the names of a text of some 300 KB.
const KEPT_BYTES: usize = 256 << 10;

thread_local! {
    /// All empty.
    static KEPT: Cell<Option<Tables>> = const { Cell::new(None) };
}

impl Tables {
    fn bytes(&self) -> usize {
        self.table.capacity() * size_of::<u32>()
            + self.records.capacity() * size_of::<Record>()
            + self.refs.capacity() * size_of::<NameId>()
            + self.undo.capacity() * size_of::<(NameId, u32)>()
            + self.vars.capacity() * size_of::<NameId>()
            + self.hoists.capacity() * size_of::<(NameId, u32)>()
    }

    fn keep(mut self) {
        if self.bytes() <= KEPT_BYTES {
            release_pool(&mut self.table);
            release_pool(&mut self.records);
            release_pool(&mut self.refs);
            release_pool(&mut self.undo);
            release_pool(&mut self.vars);
            release_pool(&mut self.hoists);
            KEPT.set(Some(self));
        }
    }
}

/// Test only: the bytes that this thread keeps.
#[cfg(test)]
pub(super) fn kept_bytes() -> usize {
    let kept = KEPT.take();
    let bytes = kept.as_ref().map_or(0, Tables::bytes);
    KEPT.set(kept);
    bytes
}

impl Drop for Names<'_> {
    fn drop(&mut self) {
        Tables {
            table: std::mem::replace(&mut self.table, pvec()),
            records: std::mem::replace(&mut self.records, pvec()),
            refs: std::mem::replace(&mut self.refs, pvec()),
            undo: std::mem::replace(&mut self.undo, pvec()),
            vars: std::mem::replace(&mut self.vars, pvec()),
            hoists: std::mem::replace(&mut self.hoists, pvec()),
        }
        .keep();
    }
}

pub(super) struct Names<'s> {
    src: &'s [u8],
    /// Open addressing: a name id, or [`NONE`]. The length is a power of 2.
    table: PVec<u32>,
    records: PVec<Record>,
    refs: PVec<NameId>,
    undo: PVec<(NameId, u32)>,
    /// The names of [`Names::declare_var`], in the order of the text.
    vars: PVec<NameId>,
    /// The names of [`Names::declare_block_function`], each with the serial of its block.
    hoists: PVec<(NameId, u32)>,
    scope: Scope,
    /// The next serial.
    next: u32,
    /// References read at the ends of scopes. The bound keeps the pass linear.
    visits: usize,
}

impl<'s> Names<'s> {
    const PROGRAM: Scope = Scope {
        serial: 1,
        forbid: 0,
        refs: 0,
        undo: 0,
        vars: 0,
        hoists: 0,
    };

    /// The names of `text`, with the scope of the program open. `hint`: the slice length this pass
    /// scans (whole `text.len()`, or one block of `ahead.rs`).
    pub(super) fn new(text: &'s str, hint: usize) -> Self {
        // A name and what stands around it take some 8 bytes; `grow` helps a denser text.
        // Large scans start with a larger table so megabyte files do not rehash 6 times from 4 KiB.
        let size = if hint >= 64 << 10 {
            (hint / 64).next_power_of_two().clamp(1 << 10, 1 << 16)
        } else {
            (hint / 4).next_power_of_two().clamp(1 << 6, 1 << 10)
        };
        let mut t = KEPT.take().unwrap_or_default();
        if t.table.capacity() < size {
            t.table = pvec_filled(NONE, size);
        } else {
            t.table.resize(size, NONE);
        }
        pvec_reserve(&mut t.records, size / 2 + 1);
        let mut names = Self {
            src: text.as_bytes(),
            table: t.table,
            records: t.records,
            refs: t.refs,
            undo: t.undo,
            vars: t.vars,
            hoists: t.hoists,
            scope: Self::PROGRAM,
            next: 3,
            visits: 0,
        };
        for (id, name) in [(EVAL, "eval"), (ARGUMENTS, "arguments")] {
            // Not in the text: `start` is the end of it, and `is` compares by `head` only for
            // a name of up to 8 bytes. `arguments` has 9: see `same`.
            let made = names.add(head_of(name.as_bytes()), NONE, name.len() as u32);
            debug_assert_eq!(made, id);
            let slot = names.free_slot(hash(name.as_bytes(), head_of(name.as_bytes())));
            names.table[slot] = id;
        }
        names
    }

    fn add(&mut self, head: u64, start: u32, len: u32) -> NameId {
        let id = self.records.len() as u32;
        self.records.push(Record {
            head,
            start,
            len,
            bind: 0,
            last: NONE,
            free_in: 0,
        });
        id
    }

    /// Gives one of the 2 fixed names its place in the text.
    pub(super) fn found_at(&mut self, id: NameId, start: u32) {
        self.records[id as usize].start = start;
    }

    /// The start and the length of each name, from one place where the text has it.
    pub(super) fn ranges(&self) -> Vec<(u32, u32)> {
        self.records.iter().map(|r| (r.start, r.len)).collect()
    }

    /// The first empty slot for the hash `h` (the table is never full).
    fn free_slot(&self, h: u64) -> usize {
        let mask = self.table.len() - 1;
        let mut i = h as usize & mask;
        while self.table[i] != NONE {
            i = (i + 1) & mask;
        }
        i
    }

    fn same(&self, r: &Record, text: &[u8]) -> bool {
        if r.len as usize != text.len() {
            return false;
        }
        if r.start == NONE {
            return text == b"eval" || text == b"arguments";
        }
        let start = r.start as usize;
        text.len() <= 8 || self.src[start..start + text.len()] == *text
    }

    /// The id of the name `start..end` of the text.
    pub(super) fn intern(&mut self, start: u32, end: u32) -> Result<NameId, Reason> {
        let src = self.src;
        let text = &src[start as usize..end as usize];
        let head = match src.get(start as usize..start as usize + 8) {
            Some(eight) => {
                let all = u64::from_le_bytes(eight.try_into().expect("8 bytes"));
                let unused = 8 - text.len().min(8);
                // `unused` is at most 7: a name has a byte.
                all & (u64::MAX >> (8 * unused))
            }
            None => head_of(text),
        };
        let h = hash(text, head);
        let mask = self.table.len() - 1;
        let mut i = h as usize & mask;
        for _ in 0..MAX_PROBE {
            let id = self.table[i];
            if id == NONE {
                let id = self.add(head, start, end - start);
                self.table[i] = id;
                if self.records.len() * 2 > self.table.len() {
                    self.grow();
                }
                return Ok(id);
            }
            let r = &self.records[id as usize];
            if r.head == head && self.same(r, text) {
                return Ok(id);
            }
            i = (i + 1) & mask;
        }
        Err(Reason::HashProbe)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let len = self.table.len() * 4;
        self.table = pvec_filled(NONE, len);
        for id in 0..self.records.len() {
            let r = self.records[id];
            let h = if r.start == NONE {
                let name: &[u8] = if id as u32 == EVAL {
                    b"eval"
                } else {
                    b"arguments"
                };
                hash(name, r.head)
            } else {
                hash(
                    &self.src[r.start as usize..(r.start + r.len) as usize],
                    r.head,
                )
            };
            let slot = self.free_slot(h);
            self.table[slot] = id as u32;
        }
    }

    /// [`Names::visits`], for a function that another pass has read (`ahead.rs`).
    pub(super) fn visits(&self) -> usize {
        self.visits
    }

    pub(super) fn add_visits(&mut self, visits: usize) -> Result<(), Reason> {
        self.count(visits)
    }

    /// With only the scope of the program open: moves the places of the names with a reference to `out`.
    pub(super) fn take_left(&mut self, out: &mut Vec<(u32, u32)>) {
        let place = |&id: &NameId| {
            (
                self.records[id as usize].start,
                self.records[id as usize].len,
            )
        };
        out.extend(self.refs.iter().map(place));
        self.refs.clear();
    }

    /// Closes all scopes but that of the program, after an error, with no reference and no declaration.
    pub(super) fn forget_scopes(&mut self) {
        self.undo_to(0);
        self.refs.clear();
        self.vars.clear();
        self.hoists.clear();
        self.scope = Self::PROGRAM;
    }

    /// A reference to `name` from the open scope.
    #[inline]
    pub(super) fn reference(&mut self, name: NameId) {
        let r = &mut self.records[name as usize];
        // Once per scope is enough: the scope resolves each of its references to a name alike.
        if r.last >= self.scope.refs && self.refs.get(r.last as usize) == Some(&name) {
            return;
        }
        r.last = self.refs.len() as u32;
        self.refs.push(name);
    }

    /// Opens a block scope. Give the result to [`Names::close`].
    #[inline]
    pub(super) fn open(&mut self) -> Scope {
        self.open_with(0)
    }

    /// Opens the block of a `catch`: its lexical names must not be names of the scope around it.
    pub(super) fn open_catch_block(&mut self) -> Scope {
        self.open_with(self.scope.serial)
    }

    #[inline]
    fn open_with(&mut self, forbid: u32) -> Scope {
        let around = self.scope;
        self.scope = Scope {
            serial: self.next,
            forbid,
            refs: self.refs.len() as u32,
            undo: self.undo.len() as u32,
            vars: self.vars.len() as u32,
            hoists: self.hoists.len() as u32,
        };
        self.next += 1;
        around
    }

    /// Closes the block scope that [`Names::open`] opened.
    ///
    /// # Errors
    ///
    /// A `var` declaration in it names a lexical one of it.
    #[inline]
    pub(super) fn close(&mut self, around: Scope) -> Result<(), Reason> {
        let s = self.scope;
        self.scope = around;
        if self.undo.len() as u32 == s.undo {
            return Ok(());
        }
        self.close_declared(s, around)
    }

    fn close_declared(&mut self, s: Scope, around: Scope) -> Result<(), Reason> {
        let vars = &self.vars[s.vars as usize..];
        self.visits += vars.len();
        for &v in vars {
            if self.records[v as usize].bind == s.serial {
                return Err(Reason::Redeclare);
            }
        }
        self.resolve(s.refs, s.serial, around.refs)?;
        if self.hoists.len() as u32 != s.hoists {
            self.stop_hoists(s)?;
        }
        self.undo_to(s.undo);
        Ok(())
    }

    /// Takes out of [`Names::hoists`] the names that the scope `s` declares, but not its own
    /// functions.
    #[cold]
    fn stop_hoists(&mut self, s: Scope) -> Result<(), Reason> {
        let from = s.hoists as usize;
        self.count(self.hoists.len() - from)?;
        let mut to = from;
        for i in from..self.hoists.len() {
            let (name, block) = self.hoists[i];
            if block == s.serial || self.records[name as usize].bind != s.serial {
                self.hoists[to] = (name, block);
                to += 1;
            }
        }
        self.hoists.truncate(to);
        Ok(())
    }

    /// Drops each reference from `from` on that a scope of serial `serial` or more binds, and
    /// each one that the scope around (its references start at `floor`) already holds.
    fn resolve(&mut self, from: u32, serial: u32, floor: u32) -> Result<(), Reason> {
        let from = from as usize;
        self.count(self.refs.len() - from)?;
        let mut to = from;
        for i in from..self.refs.len() {
            let name = self.refs[i];
            let r = &mut self.records[name as usize];
            if r.bind >= serial {
                continue;
            }
            let last = r.last as usize;
            if last < to && r.last >= floor && self.refs[last] == name {
                continue;
            }
            r.last = to as u32;
            self.refs[to] = name;
            to += 1;
        }
        self.refs.truncate(to);
        Ok(())
    }

    fn count(&mut self, visits: usize) -> Result<(), Reason> {
        self.visits += visits;
        if self.visits > 4 * self.src.len() + 1_000_000 {
            return Err(Reason::Work);
        }
        Ok(())
    }

    fn undo_to(&mut self, mark: u32) {
        for &(name, old) in self.undo[mark as usize..].iter().rev() {
            self.records[name as usize].bind = old;
        }
        self.undo.truncate(mark as usize);
    }

    fn bind(&mut self, name: NameId, serial: u32) {
        let r = &mut self.records[name as usize];
        self.undo.push((name, r.bind));
        r.bind = serial;
    }

    /// `let`, `const`, `class`, a function of a block, or a catch parameter in the open scope.
    pub(super) fn declare(&mut self, name: NameId) -> Result<(), Reason> {
        let old = self.records[name as usize].bind;
        let s = &self.scope;
        if old == s.serial || (old == s.forbid && old != 0) {
            return Err(Reason::Redeclare);
        }
        self.bind(name, self.scope.serial);
        Ok(())
    }

    /// After [`Names::declare`]: `name` is a function of a block of sloppy code.
    pub(super) fn declare_block_function(&mut self, name: NameId) {
        self.hoists.push((name, self.scope.serial));
    }

    /// Whether the open scope declares the name of a function in a block inside it.
    pub(super) fn stops_a_hoist(&self) -> bool {
        let hoists = self.hoists.get(self.scope.hoists as usize..);
        let serial = self.scope.serial;
        hoists.is_some_and(|h| {
            h.iter()
                .any(|&(name, _)| self.records[name as usize].bind == serial)
        })
    }

    /// `var`, or a function declaration at the top of a function body or of the program.
    #[inline]
    pub(super) fn declare_var(&mut self, name: NameId) {
        self.vars.push(name);
    }

    /// Opens a function, at its parameters. `own` is the name of a function expression.
    pub(super) fn open_function(&mut self, own: Option<NameId>) -> Function {
        let first = self.next;
        self.next += 1;
        let (refs, undo) = (self.refs.len() as u32, self.undo.len() as u32);
        if let Some(name) = own {
            self.bind(name, first);
        }
        let around = self.open_with(0);
        Function {
            around,
            first,
            refs,
            undo,
        }
    }

    /// A parameter. False: a second one of this name.
    pub(super) fn declare_parameter(&mut self, name: NameId) -> bool {
        if self.records[name as usize].bind == self.scope.serial {
            return false;
        }
        self.bind(name, self.scope.serial);
        true
    }

    /// The body starts, after the parameters.
    pub(super) fn open_body(&mut self) {
        // The parameter scope stays bound: `forbid` is its serial. `next` + 1 is for the `var`
        // names ([`Names::close_function`]).
        let parameters = self.open_with(self.scope.serial);
        debug_assert_eq!(self.scope.forbid, parameters.serial);
        self.next += 1;
    }

    /// Closes the function `f`, whose body ends here. `arrow`: `arguments` is a name of the
    /// scope around. With `LIST` the names that the function leaves free go to `free`, each one
    /// once: first those of the body, up to the length in [`Closed::body_free`].
    pub(super) fn close_function<const LIST: bool>(
        &mut self,
        f: Function,
        arrow: bool,
        free: &mut Vec<NameId>,
    ) -> Result<Closed, Reason> {
        let body = self.scope;
        self.declare_vars(body)?;
        let mut arguments = false;
        let from = body.refs as usize;
        self.count(self.refs.len() - from)?;
        // The references of the body, in place. With no reference in the parameter list (nearly
        // every function) this is the only pass.
        let one_pass = body.refs == f.refs;
        let floor = f.around.refs;
        let mut to = from;
        let (refs, records) = (&mut self.refs[..], &mut self.records[..]);
        for i in from..refs.len() {
            let name = refs[i];
            let r = &mut records[name as usize];
            if r.bind >= f.first {
                continue;
            }
            if name == ARGUMENTS && !arrow {
                arguments = true;
                continue;
            }
            if LIST && r.free_in != body.serial {
                r.free_in = body.serial;
                free.push(name);
            }
            if one_pass {
                let last = r.last as usize;
                if last < to && r.last >= floor && refs[last] == name {
                    continue;
                }
                r.last = to as u32;
            }
            refs[to] = name;
            to += 1;
        }
        self.refs.truncate(to);
        let closed = Closed {
            arguments,
            body_free: free.len() as u32,
        };
        if one_pass {
            self.undo_to(f.undo);
            self.scope = f.around;
            return Ok(closed);
        }
        self.undo_to(body.undo);
        // The references of the parameter list see no declaration of the body.
        self.count(from - f.refs as usize)?;
        let mut to = f.refs as usize;
        let (refs, records) = (&mut self.refs[..], &mut self.records[..]);
        for i in f.refs as usize..refs.len() {
            let name = refs[i];
            if i < from {
                let r = &mut records[name as usize];
                if r.bind >= f.first || (name == ARGUMENTS && !arrow) {
                    continue;
                }
                if LIST && r.free_in != body.serial {
                    r.free_in = body.serial;
                    free.push(name);
                }
            }
            refs[to] = name;
            to += 1;
        }
        self.refs.truncate(to);
        self.undo_to(f.undo);
        self.scope = f.around;
        // What is left are references of the scope around, once each.
        self.resolve(f.refs, NONE, f.around.refs)?;
        Ok(closed)
    }

    /// The `var` names of the body `s` are bound in all of it.
    fn declare_vars(&mut self, s: Scope) -> Result<(), Reason> {
        let from = s.vars as usize;
        self.count(self.vars.len() - from)?;
        for i in from..self.vars.len() {
            let name = self.vars[i];
            let bind = self.records[name as usize].bind;
            if bind == s.serial {
                return Err(Reason::Redeclare);
            }
            if bind != s.serial + 1 {
                self.bind(name, s.serial + 1);
            }
        }
        self.vars.truncate(from);
        if self.hoists.len() as u32 != s.hoists {
            self.declare_hoists(s)?;
        }
        Ok(())
    }

    /// The names left on [`Names::hoists`], but for those that the top of the body `s` declares.
    #[cold]
    fn declare_hoists(&mut self, s: Scope) -> Result<(), Reason> {
        let from = s.hoists as usize;
        self.count(self.hoists.len() - from)?;
        for i in from..self.hoists.len() {
            let name = self.hoists[i].0;
            let bind = self.records[name as usize].bind;
            // A parameter keeps its name (`forbid` is the scope of the parameters).
            if bind < s.serial && (bind != s.forbid || bind == 0) {
                self.bind(name, s.serial + 1);
            }
        }
        self.hoists.truncate(from);
        Ok(())
    }

    /// After [`Names::close_program`]: the program declares `name`.
    pub(super) fn is_declared(&self, name: NameId) -> bool {
        let bind = self.records[name as usize].bind;
        bind == self.scope.serial || bind == self.scope.serial + 1
    }

    /// The end of the program: its `var` names against its lexical ones.
    pub(super) fn close_program(&mut self) -> Result<(), Reason> {
        self.declare_vars(self.scope)
    }
}

fn head_of(text: &[u8]) -> u64 {
    let mut eight = [0; 8];
    let n = text.len().min(8);
    eight[..n].copy_from_slice(&text[..n]);
    u64::from_le_bytes(eight)
}

/// The hash of a name: its first 8 bytes, its last 8 and its length.
#[inline(always)]
fn hash(text: &[u8], head: u64) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let tail = if text.len() > 8 {
        let last = &text[text.len() - 8..];
        u64::from_le_bytes(last.try_into().expect("8 bytes"))
    } else {
        0
    };
    // Both halves of the product: the last bytes of a name decide the low bits too.
    let h = u128::from(head ^ tail.rotate_left(29) ^ text.len() as u64) * u128::from(K);
    h as u64 ^ (h >> 64) as u64
}

/// Test only: names of one place in a table of `size` slots, which is a power of 2.
#[cfg(test)]
pub(super) fn of_one_slot(size: u64, count: usize) -> Vec<String> {
    let names = (0..).map(|i| format!("x{i}"));
    let first = |n: &String| hash(n.as_bytes(), head_of(n.as_bytes())).is_multiple_of(size);
    names.filter(first).take(count).collect()
}
