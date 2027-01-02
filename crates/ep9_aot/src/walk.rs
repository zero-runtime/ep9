//! One pass over the bytecode of one function: values flow from the lines that make them to the cells.
//!
//! ```text
//!  registers ──> each line ──> registers, cells, calls (the cells of the parameters of the callee)
//!      ^                          |
//!      └── a label: the join of the registers at each jump to it, and of the line before it
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | W1 | The pass goes forward once. A log of the writes gives the registers of each jump back, so a label joins exactly what its jumps had, and the work is linear in the code |
//! | W2 | The head of a loop joins what the back edge had in the round before ([`Loops`]). The rounds of `lib.rs` end when nothing changes any more |
//! | W3 | A handler joins every value that a register had in its range |
//! | W4 | A function with labels that need more than [`WORK`] log entries for each line stops with W1: its registers only grow from there on |
//! | W5 | The hole and a register with no write have no kind: the program never uses them as a value |
//! | W6 | A call of a function that the step does not know may call each function that is an argument, with any value |
//! | W7 | A call `o.f()` with too many functions for a value goes to each function that the program stores as `f` |
//! | W8 | `x \|\| (x = {})`: the new object is used only when `x` has none, so all such lines of a program, one for each part of a namespace, make one object. Not for `x \|\| {}`, where both sides are used |

use ep9_bytecode::{
    ConstIndex, Constant, Function, Instruction, Instructions, Oddball, Opcode, OperandKind,
    RuntimeId, ScopeId,
};

use crate::builtins::{Does, Gives, Owner};
use crate::heap::{
    Accessor, BOUND_SAFE, Bound, Event, Found, Heap, Over, RETURN, SENT, Site, TARGET, THIS, Thing,
    When, YIELD,
};
use crate::map::Map;
use crate::number::{Operator, at_head, binary, binary_with, compare, constant, number, unary};
use crate::program::{Binding, Fun, Name, Part, Program, name};
use crate::record::Recorder;
use crate::value::{
    ANY, BIGINT, BOOLEAN, CONSTANT, FRACTION, FULL, GROWS, HOT, INT, INT32, KINDS, LOOP, MANY,
    NAMED, NEG, NULL, NULLISH, NUMBER, OBJECT, Obj, SELF, STRING, SUM, SYMBOL, UNDEFINED, VARIES,
    Val, WIDE,
};
use ep9_facts::ViewSet;

/// Rule W4.
const WORK: usize = 64;

/// The most fields of an object that a copy of it takes along, and those that `Object.values` looks at.
const COPIED: usize = 64;

/// The most built-in functions that call each other in one line: `f.call.call(..)` has two. A list that holds
/// `apply` and itself has no end.
const NESTED: u8 = 4;

/// The offset of the rest array of a function in its [`Site`], and those of other objects that a call makes.
const REST: u32 = u32::MAX;
const ARGUMENTS: u32 = u32::MAX - 1;
const ASYNC: u32 = u32::MAX - 2;
/// With the index of a constant: the literal that it is.
const INNER: u32 = 1 << 31;

/// What each back edge had: by function and offset of the loop, the registers that the loop writes,
/// with a widening counter so unbounded loop bounds converge in at most 3 rounds.
pub(crate) type Loops = Map<(Fun, u32), Vec<(u32, Val, Bound, u8)>>;

/// Local symbolic integer expression for parity (`x * (x ± 1)` -> `Even`, cleared at merges).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Expr {
    #[default]
    None,
    Even,
    Add(u32, i32),
    Sum(u32, u32, i32),
}

fn offset_expr(e: Expr, delta: i32) -> Expr {
    match e {
        Expr::Add(a, c) => c.checked_add(delta).map_or(Expr::None, |n| Expr::Add(a, n)),
        Expr::Sum(a, b, c) => c
            .checked_add(delta)
            .map_or(Expr::None, |n| Expr::Sum(a, b, n)),
        Expr::Even if delta & 1 == 0 => Expr::Even,
        _ => Expr::None,
    }
}

fn consecutive(l: Expr, r: Expr) -> bool {
    match (l, r) {
        (Expr::Add(a1, c1), Expr::Add(a2, c2)) => {
            a1 == a2 && c1.checked_sub(c2).is_some_and(|d| d == 1 || d == -1)
        }
        (Expr::Sum(a1, b1, c1), Expr::Sum(a2, b2, c2)) => {
            a1 == a2 && b1 == b2 && c1.checked_sub(c2).is_some_and(|d| d == 1 || d == -1)
        }
        _ => false,
    }
}

/// Tracks `a[idx] + delta` on a local array's element cell for sound bounded loop accumulations.
#[derive(Clone, Copy, Debug)]
struct SelfDelta {
    cell: u32,
    key_reg: Option<(u32, u32)>,
    added: Bound,
    tight: bool,
}

/// An enclosing loop while walking a function.
struct OpenLoop {
    head: u32,
    end: u32,
    proven_counter: Option<u32>,
    log_start: u32,
    ver_start: u32,
    tested: bool,
    counter: Option<u32>,
    counter_ver: u32,
    bound: Bound,
    pre_bounds: Vec<(u32, Bound)>,
}

/// A jump to a label: the registers as they were between two places of the log.
#[derive(Clone, Copy)]
struct Pred {
    lo: u32,
    hi: u32,
    acc: Val,
    acc_bound: Bound,
    context: Obj,
}

/// Buffers that each pass uses again.
#[derive(Default)]
pub(crate) struct Room {
    regs: Vec<Val>,
    bounds: Vec<Bound>,
    tight: Vec<bool>,
    exprs: Vec<Expr>,
    ver: Vec<u32>,
    origin: Vec<Option<(u32, u32)>>,
    deltas: Vec<Option<SelfDelta>>,
    next_id: u32,
    log: Vec<(u32, Val, Bound)>,
    /// By register, for one label: the mark of the label, the end of the life of `value`, and the join.
    seen: Vec<u32>,
    end: Vec<u32>,
    value: Vec<Val>,
    join: Vec<Val>,
    b_value: Vec<Bound>,
    b_join: Vec<Bound>,
    touched: Vec<u32>,
    label: u32,
}

/// The arguments of a call.
#[derive(Clone, Debug, Default)]
pub(crate) struct Args {
    list: Vec<Val>,
    bounds: Vec<Bound>,
    /// What a spread argument gives after them.
    rest: Option<Val>,
}

impl Args {
    fn of(list: &[Val]) -> Args {
        Args {
            list: list.to_vec(),
            bounds: Vec::new(),
            rest: None,
        }
    }

    fn with_bounds(list: Vec<Val>, bounds: Vec<Bound>) -> Args {
        Args {
            list,
            bounds,
            rest: None,
        }
    }

    fn get(&self, i: usize) -> Val {
        match (self.list.get(i), self.rest) {
            (Some(&v), _) => v,
            (None, Some(r)) => r,
            (None, None) => Val::of(UNDEFINED),
        }
    }

    fn bound(&self, i: usize) -> Bound {
        if i < self.list.len() {
            self.bounds.get(i).copied().unwrap_or(Bound::ANY)
        } else {
            Bound::ANY
        }
    }

    /// Every argument.
    fn all(&self) -> Val {
        let first = self.rest.unwrap_or(Val::NONE);
        self.list.iter().fold(first, |a, &b| a.join(b))
    }

    fn all_bound(&self) -> Bound {
        if self.rest.is_some() {
            return Bound::ANY;
        }
        self.list
            .iter()
            .enumerate()
            .fold(Bound::NONE, |a, (i, _)| a.join(self.bound(i)))
    }

    fn is_empty(&self) -> bool {
        self.list.is_empty() && self.rest.is_none()
    }
}

/// One loop of a function: header offset, offset past its last `JumpLoop`, and a register index
/// proven to advance strictly (`+= k`, `k > 0`) on every back-edge without being overwritten elsewhere.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LoopInfo {
    pub head: u32,
    pub end: u32,
    pub counter: Option<u32>,
}

/// Whether `insn` writes register `target`.
fn writes_reg(insn: &Instruction<'_>, target: i32) -> bool {
    let t = i64::from(target);
    for i in 0..insn.operand_count() {
        let (first, count) = match insn.operand_kind(i) {
            OperandKind::RegOut | OperandKind::RegInOut => (insn.signed(i), 1i64),
            OperandKind::RegOutPair => (insn.signed(i), 2i64),
            OperandKind::RegOutTriple => (insn.signed(i), 3i64),
            OperandKind::RegOutList => (insn.signed(i), i64::from(insn.unsigned(i + 1))),
            _ => continue,
        };
        let f = i64::from(first);
        if t >= f && t < f + count {
            return true;
        }
    }
    false
}

/// The loops of a function, ascending by header offset.
pub(crate) fn loop_heads(f: &Function) -> Vec<LoopInfo> {
    struct Cand {
        head: u32,
        end: u32,
        back_off: u32,
        ldar_off: u32,
        star_off: u32,
        reg: Option<i32>,
    }
    struct RawBack {
        head: u32,
        back: u32,
        end: u32,
        step: Option<(u32, u32, i32)>,
    }
    // Sliding window of the last 3 instructions: `(offset, opcode, signed0)`.
    let mut prev: [(u32, Option<Opcode>, i32); 3] = [(0, None, 0); 3];
    let mut has_mapped_args = false;
    let mut raw: Vec<RawBack> = Vec::new();
    for insn in Instructions::new(&f.bytecode).map_while(Result::ok) {
        let op = insn.opcode;
        if op == Opcode::CreateMappedArguments {
            has_mapped_args = true;
        }
        if op == Opcode::JumpLoop
            && let Some(head) = insn.jump_target()
        {
            let step = match (prev[0], prev[1], prev[2]) {
                (
                    (ldar_off, Some(Opcode::Ldar), r),
                    (_, Some(Opcode::Inc), _),
                    (star_off, Some(Opcode::Star), r2),
                ) if r == r2 => Some((ldar_off, star_off, r)),
                (
                    (ldar_off, Some(Opcode::Ldar), r),
                    (_, Some(Opcode::AddSmi), k),
                    (star_off, Some(Opcode::Star), r2),
                ) if r == r2 && k > 0 => Some((ldar_off, star_off, r)),
                _ => None,
            };
            raw.push(RawBack {
                head,
                back: insn.offset,
                end: insn.next_offset(),
                step,
            });
        }
        let s0 = match op {
            Opcode::Ldar | Opcode::Star | Opcode::AddSmi => insn.signed(0),
            _ => 0,
        };
        prev = [prev[1], prev[2], (insn.offset, Some(op), s0)];
    }
    if raw.is_empty() {
        return Vec::new();
    }
    raw.sort_unstable_by_key(|r| (r.head, r.back));
    let mut cands: Vec<Cand> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let head = raw[i].head;
        let mut end = raw[i].end;
        let mut j = i + 1;
        while j < raw.len() && raw[j].head == head {
            end = end.max(raw[j].end);
            j += 1;
        }
        // Only a single-back-edge loop with a trailing `Ldar r; Inc/AddSmi(+k); Star r; JumpLoop`
        // qualifies; multiple back-edges, generators/async, or other patterns stay `reg: None`.
        let suspends = f.flags.contains(ep9_bytecode::FunctionFlags::GENERATOR)
            || f.flags.contains(ep9_bytecode::FunctionFlags::ASYNC);
        let (back_off, ldar_off, star_off, reg) = if j == i + 1
            && !suspends
            && let Some((ldar_off, star_off, r)) = raw[i].step
            && ldar_off >= head
            && (r >= 0 || !has_mapped_args)
        {
            (raw[i].back, ldar_off, star_off, Some(r))
        } else {
            (raw[i].back, 0, 0, None)
        };
        cands.push(Cand {
            head,
            end,
            back_off,
            ldar_off,
            star_off,
            reg,
        });
        i = j;
    }
    if cands.iter().any(|c| c.reg.is_some()) {
        if !f.handlers.is_empty() {
            let mut targets: Vec<u32> = f.handlers.iter().map(|h| h.target).collect();
            targets.sort_unstable();
            targets.dedup();
            for c in &mut cands {
                if c.reg.is_some() {
                    let at = targets.partition_point(|&t| t <= c.ldar_off);
                    if targets.get(at).is_some_and(|&t| t <= c.back_off) {
                        c.reg = None;
                    }
                }
            }
        }
        let mut next = 0usize;
        let mut active: Vec<usize> = Vec::new();
        let mut budget = 65_536usize.saturating_add(WORK.saturating_mul(f.bytecode.len()));
        'scan: for insn in Instructions::new(&f.bytecode).map_while(Result::ok) {
            let off = insn.offset;
            while next < cands.len() && cands[next].head <= off {
                if cands[next].reg.is_some() {
                    if active.len() >= 16 {
                        cands[next].reg = None;
                    } else {
                        active.push(next);
                    }
                }
                next += 1;
            }
            active.retain(|&idx| cands[idx].reg.is_some() && off < cands[idx].back_off);
            if active.is_empty() {
                continue;
            }
            if active.len() > budget {
                for &idx in &active {
                    cands[idx].reg = None;
                }
                for c in &mut cands[next..] {
                    c.reg = None;
                }
                break 'scan;
            }
            budget -= active.len();
            let target = insn.jump_target();
            let switch_table = if insn.opcode == Opcode::SwitchOnSmi {
                match &f.constants[insn.unsigned(0) as usize] {
                    Constant::JumpTable(t) => Some(t.as_ref()),
                    _ => None,
                }
            } else {
                None
            };
            for &idx in &active {
                let c = &mut cands[idx];
                let Some(r) = c.reg else { continue };
                if off != c.star_off && writes_reg(&insn, r) {
                    c.reg = None;
                    continue;
                }
                if let Some(t) = target
                    && t > c.ldar_off
                    && t <= c.back_off
                {
                    c.reg = None;
                    continue;
                }
                if let Some(t) = switch_table
                    && t.iter().any(|&d| {
                        let dst = off.wrapping_add(d);
                        dst > c.ldar_off && dst <= c.back_off
                    })
                {
                    c.reg = None;
                }
            }
        }
    }
    let reg_idx = |r: i32| {
        if r >= 0 {
            1 + f.parameter_count + r as u32
        } else {
            (-1 - r) as u32
        }
    };
    cands
        .into_iter()
        .map(|c| LoopInfo {
            head: c.head,
            end: c.end,
            counter: c.reg.map(reg_idx),
        })
        .collect()
}

/// See the module docs.
pub(crate) struct Walk<'p, 'a> {
    p: &'p Program<'a>,
    h: &'p mut Heap,
    loops: &'p mut Loops,
    room: &'p mut Room,
    f: Fun,
    u: u32,
    part: &'p Part<'a>,
    code: &'a Function,
    acc: Val,
    acc_bound: Bound,
    acc_tight: bool,
    acc_expr: Expr,
    acc_reg: Option<(u32, u32)>,
    acc_delta: Option<SelfDelta>,
    cmp_bound: Option<(u32, Bound, Bound)>,
    context: Obj,
    live: bool,
    preds: Map<u32, Vec<Pred>>,
    /// The end of the farthest jump so far, and true after a `return` in the middle.
    far: u32,
    returned: bool,
    /// The open loops.
    open: Vec<OpenLoop>,
    /// The iterators: register, open loops, steps that a pattern took.
    steps: Vec<(u32, usize, u8)>,
    /// The accumulator has a new iterator.
    fresh: bool,
    work: usize,
    flat: bool,
    /// The last test `x || ..`: its end, and the objects that `x` can be (rule W8).
    falsy: (u32, Val),
    /// What the promise of the last `await` gives.
    awaited: Val,
    this: Val,
    /// The built-in functions around the one at hand ([`NESTED`]).
    nested: u8,
    at: u32,
    events: Vec<Event>,
    record: Option<&'p mut Recorder>,
}

/// Goes over `f` once. `record` gets the facts of each line in the last pass.
pub(crate) fn walk(
    p: &Program<'_>,
    h: &mut Heap,
    loops: &mut Loops,
    room: &mut Room,
    heads: &[LoopInfo],
    f: Fun,
    record: Option<&mut Recorder>,
) {
    let u = p.part_of[f as usize];
    let part = &p.parts[u as usize];
    let code = p.function(f);
    let context = match p.context_of(f) {
        Some(s) => h.obj(Thing::Context(u, s.0)),
        None => 0,
    };
    let mut w = Walk {
        p,
        h,
        loops,
        room,
        f,
        u,
        part,
        code,
        acc: Val::of(UNDEFINED),
        acc_bound: Bound::ANY,
        acc_tight: false,
        acc_expr: Expr::None,
        acc_reg: None,
        acc_delta: None,
        cmp_bound: None,
        context,
        live: true,
        preds: Map::default(),
        far: 0,
        returned: false,
        open: Vec::new(),
        steps: Vec::new(),
        fresh: false,
        work: 0,
        flat: false,
        falsy: (0, Val::NONE),
        awaited: Val::of(ANY),
        this: Val::NONE,
        nested: 0,
        at: 0,
        events: Vec::new(),
        record,
    };
    w.enter();
    w.run(heads);
    let events = core::mem::take(&mut w.events);
    if !w.h.frozen {
        w.h.info_mut(f).events = events;
    }
}

impl<'a> Walk<'_, 'a> {
    /// The registers at the start: `this`, the parameters, the locals.
    fn enter(&mut self) {
        let params = self.code.parameter_count;
        let count = (1 + params + self.code.register_count) as usize;
        let room = &mut *self.room;
        room.regs.clear();
        room.regs.resize(count, Val::NONE);
        room.bounds.clear();
        room.bounds.resize(count, Bound::NONE);
        room.tight.clear();
        room.tight.resize(count, false);
        room.exprs.clear();
        room.exprs.resize(count, Expr::None);
        room.ver.clear();
        room.ver.extend(1..=(count as u32));
        room.origin.clear();
        room.origin.resize(count, None);
        room.deltas.clear();
        room.deltas.resize(count, None);
        room.next_id = count as u32 + 1;
        room.log.clear();
        room.seen.clear();
        room.seen.resize(count, 0);
        room.end.resize(count.max(room.end.len()), 0);
        room.value.resize(count.max(room.value.len()), Val::NONE);
        room.join.resize(count.max(room.join.len()), Val::NONE);
        room.b_value
            .resize(count.max(room.b_value.len()), Bound::NONE);
        room.b_join
            .resize(count.max(room.b_join.len()), Bound::NONE);
        room.label = 0;
        let info = self.h.info(self.f);
        let (base, reached, home) = (info.base, info.reached, info.home);
        if reached {
            self.room.regs[0] = self.h.read(base + THIS);
            self.room.bounds[0] = Bound::ANY;
            for i in 0..params {
                let c = self.h.param(self.f, i);
                self.room.regs[1 + i as usize] = c.map_or(Val::NONE, |c| self.h.read(c));
                self.room.bounds[1 + i as usize] = c.map_or(Bound::NONE, |c| self.h.read_bound(c));
            }
        } else {
            // No line of the program calls it: the values are not known, but a method has its class.
            let this = match self.h.thing(home) {
                Thing::Proto(c) => self.h.known(Thing::Inst(c)).map(Val::object),
                Thing::Func(_) | Thing::Literal(_) => Some(Val::object(home)),
                _ if self.p.is_class(self.f) => self.h.known(Thing::Inst(self.f)).map(Val::object),
                _ => None,
            };
            self.room.regs[0] = this.unwrap_or(Val::of(ANY));
            self.room.bounds[0] = Bound::ANY;
            for i in 0..params {
                self.room.regs[1 + i as usize] = Val::of(ANY);
                self.room.bounds[1 + i as usize] = Bound::ANY;
            }
        }
        self.room.regs[0].bits |= SELF;
        self.this = self.room.regs[0];
    }

    fn run(&mut self, heads: &[LoopInfo]) {
        let limit = 65_536 + WORK * self.code.bytecode.len();
        let mut heads = heads.iter().copied().peekable();
        let code: &'a Function = self.code;
        // The starts and the ends of the handlers, in the order of the code. An end comes before a start.
        let mut edges: Vec<(u32, bool, usize)> = Vec::with_capacity(2 * code.handlers.len());
        for (i, h) in code.handlers.iter().enumerate() {
            edges.push((h.start, true, i));
            edges.push((h.end, false, i));
        }
        edges.sort_unstable();
        let mut edges = edges.into_iter().peekable();
        let mut starts = vec![0u32; code.handlers.len()];
        for insn in Instructions::new(&code.bytecode).map_while(Result::ok) {
            self.at = insn.offset;
            if self.work > limit {
                self.flat = true;
            }
            // Rule W3.
            while let Some((_, start, i)) = edges.next_if(|e| e.0 <= self.at) {
                let now = self.room.log.len() as u32;
                if start {
                    starts[i] = now;
                    continue;
                }
                let h = &code.handlers[i];
                let context = self.reg(h.context.to_operand()).objs().first().copied();
                let pred = Pred {
                    lo: starts[i],
                    hi: now,
                    acc: Val::of(ANY),
                    acc_bound: Bound::ANY,
                    context: context.unwrap_or(self.context),
                };
                self.preds.entry(h.target).or_default().push(pred);
            }
            if let Some(preds) = self.preds.remove(&self.at) {
                self.label(&preds);
            }
            if let Some(info) = heads.next_if(|l| l.head == self.at) {
                self.head(info);
            }
            self.line(&insn);
        }
    }

    // ---- registers ------------------------------------------------------------------------------

    fn index(&self, r: i32) -> usize {
        if r >= 0 {
            (1 + self.code.parameter_count) as usize + r as usize
        } else {
            (-1 - r) as usize
        }
    }

    fn reg(&self, r: i32) -> Val {
        self.room.regs[self.index(r)]
    }

    fn reg_bound(&self, r: i32) -> Bound {
        self.room.bounds[self.index(r)]
    }

    fn reg_tight(&self, r: i32) -> bool {
        self.room.tight[self.index(r)]
    }

    fn expr_of_reg(&self, r: i32) -> Expr {
        let i = self.index(r);
        match self.room.exprs[i] {
            Expr::None => Expr::Add(self.room.ver[i], 0),
            e => e,
        }
    }

    fn origin_of(&self, i: usize) -> u32 {
        if let Some((orig, ver)) = self.room.origin[i]
            && self.room.ver[orig as usize] == ver
        {
            orig
        } else {
            i as u32
        }
    }

    fn origin_pair(&self, i: usize) -> (u32, u32) {
        let orig = self.origin_of(i);
        (orig, self.room.ver[orig as usize])
    }

    fn set(&mut self, r: i32, v: Val) {
        let i = self.index(r);
        self.set_index_with(i, v, Bound::ANY, false, Expr::None, None, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn set_full(
        &mut self,
        r: i32,
        v: Val,
        bound: Bound,
        tight: bool,
        expr: Expr,
        origin: Option<(u32, u32)>,
        delta: Option<SelfDelta>,
    ) {
        let i = self.index(r);
        self.set_index_with(i, v, bound, tight, expr, origin, delta);
    }

    #[allow(clippy::too_many_arguments)]
    fn set_index_with(
        &mut self,
        i: usize,
        v: Val,
        bound: Bound,
        tight: bool,
        expr: Expr,
        origin: Option<(u32, u32)>,
        delta: Option<SelfDelta>,
    ) {
        set_room_with(
            self.room, self.flat, i, v, bound, tight, expr, origin, delta,
        );
    }

    fn jump(&mut self, target: u32) {
        let now = self.room.log.len() as u32;
        self.far = self.far.max(target);
        self.preds.entry(target).or_default().push(Pred {
            lo: now,
            hi: now,
            acc: self.acc,
            acc_bound: self.acc_bound,
            context: self.context,
        });
    }

    /// Rule W1.
    fn label(&mut self, preds: &[Pred]) {
        self.acc_tight = false;
        self.acc_expr = Expr::None;
        self.acc_reg = None;
        self.acc_delta = None;
        self.cmp_bound = None;
        if self.live {
            self.acc = preds.iter().fold(self.acc, |a, p| a.join(p.acc));
            self.acc_bound = preds
                .iter()
                .fold(self.acc_bound, |a, p| a.join(p.acc_bound));
        } else {
            self.acc = preds.iter().fold(Val::NONE, |a, p| a.join(p.acc));
            self.acc_bound = preds.iter().fold(Bound::NONE, |a, p| a.join(p.acc_bound));
            self.context = preds[0].context;
        }
        let live = core::mem::replace(&mut self.live, true);
        if self.flat {
            return;
        }
        let room = &mut *self.room;
        let now = room.log.len() as u32;
        let first = preds.iter().map(|p| p.lo).min().unwrap_or(now);
        self.work += (now - first) as usize;
        let mut points: Vec<u32> = preds
            .iter()
            .filter(|p| p.lo == p.hi)
            .map(|p| p.lo)
            .collect();
        if live {
            points.push(now);
        }
        points.sort_unstable();
        let ranges: Vec<(u32, u32)> = preds
            .iter()
            .filter(|p| p.lo != p.hi)
            .map(|p| (p.lo, p.hi))
            .collect();
        let held = |a: u32, b: u32| {
            let i = points.partition_point(|&p| p < a);
            points.get(i).is_some_and(|&p| p <= b) || ranges.iter().any(|&(l, h)| l <= b && h >= a)
        };
        room.label += 1;
        room.touched.clear();
        for at in (first..now).rev() {
            let (r, old, old_b) = room.log[at as usize];
            let i = r as usize;
            if room.seen[i] != room.label {
                room.seen[i] = room.label;
                room.end[i] = now;
                room.value[i] = room.regs[i];
                room.join[i] = Val::NONE;
                room.b_value[i] = room.bounds[i];
                room.b_join[i] = Bound::NONE;
                room.touched.push(r);
            }
            if held(at + 1, room.end[i]) {
                room.join[i] = room.join[i].join(room.value[i]);
                room.b_join[i] = room.b_join[i].join(room.b_value[i]);
            }
            room.end[i] = at;
            room.value[i] = old;
            room.b_value[i] = old_b;
        }
        for t in 0..room.touched.len() {
            let r = room.touched[t];
            let i = r as usize;
            if held(first, room.end[i]) {
                room.join[i] = room.join[i].join(room.value[i]);
                room.b_join[i] = room.b_join[i].join(room.b_value[i]);
            }
            room.tight[i] = false;
            room.exprs[i] = Expr::None;
            room.origin[i] = None;
            room.deltas[i] = None;
            room.ver[i] = room.next_id;
            room.next_id = room.next_id.wrapping_add(1);
            if room.join[i] != room.regs[i] || room.b_join[i] != room.bounds[i] {
                room.log.push((r, room.regs[i], room.bounds[i]));
                room.regs[i] = room.join[i];
                room.bounds[i] = room.b_join[i];
            }
        }
    }

    /// The head of a loop (rule W2).
    fn head(&mut self, info: LoopInfo) {
        self.acc_tight = false;
        self.acc_expr = Expr::None;
        self.acc_reg = None;
        self.acc_delta = None;
        self.cmp_bound = None;
        let mut pre_bounds = Vec::new();
        if let Some(vals) = self.loops.get(&(self.f, self.at)) {
            pre_bounds.reserve(vals.len());
            for &(r, v, b, _) in vals {
                let i = r as usize;
                pre_bounds.push((r, self.room.bounds[i]));
                let mut v = self.room.regs[i].join(v);
                if v.has(NUMBER) {
                    v = v.with(LOOP | VARIES);
                }
                let b = self.room.bounds[i].join(b);
                set_room_with(self.room, self.flat, i, v, b, false, Expr::None, None, None);
            }
        }
        self.open.push(OpenLoop {
            head: self.at,
            end: info.end,
            proven_counter: info.counter,
            log_start: self.room.log.len() as u32,
            ver_start: self.room.next_id,
            tested: false,
            counter: None,
            counter_ver: 0,
            bound: Bound::NONE,
            pre_bounds,
        });
    }

    /// The back edge to `target`.
    fn back(&mut self, target: u32) {
        let Some(at) = self.open.iter().rposition(|o| o.head == target) else {
            return;
        };
        let start = self.open[at].log_start as usize;
        self.open.truncate(at);
        self.steps.retain(|s| s.1 <= at);
        if self.h.frozen {
            return;
        }
        let room = &mut *self.room;
        self.work += room.log.len().saturating_sub(start);
        room.label += 1;
        // The first pass did not mark the numbers of the loop yet, so it can not tell a counter.
        let first = !self.loops.contains_key(&(self.f, target));
        let vals = self.loops.entry((self.f, target)).or_default();
        let known = vals.len();
        for (k, (r, _, _, _)) in vals.iter().enumerate() {
            room.seen[*r as usize] = room.label;
            room.end[*r as usize] = k as u32;
        }
        for &(r, _, _) in room.log.get(start..).unwrap_or_default() {
            let i = r as usize;
            if room.seen[i] != room.label {
                room.seen[i] = room.label;
                room.end[i] = vals.len() as u32;
                vals.push((r, Val::NONE, Bound::NONE, 0));
            }
        }
        for (k, (r, v, b, bumps)) in vals.iter_mut().enumerate() {
            let end = room.regs[*r as usize];
            let end = if first { end.with(LOOP) } else { end };
            let new = v.join(at_head(end));
            let end_b = if end.without(LOOP).is_none() {
                Bound::NONE
            } else if new.has(WIDE | FULL | FRACTION | NEG | ANY) {
                Bound::ANY
            } else {
                room.bounds[*r as usize]
            };
            let mut new_b = b.join(end_b);
            if new_b != *b && *b != Bound::NONE {
                if *bumps >= 2 {
                    new_b = Bound::ANY;
                } else {
                    *bumps += 1;
                }
            }
            if new != *v || new_b != *b || k >= known {
                *v = new;
                *b = new_b;
                self.h.changed = true;
            }
        }
    }

    // ---- lines ----------------------------------------------------------------------------------

    fn constant(&self, i: u32) -> &'a Constant {
        &self.code.constants[i as usize]
    }

    fn name(&self, i: u32) -> Name {
        match self.constant(i) {
            Constant::String(s) => self.part.names[s.index()],
            _ => 0,
        }
    }

    /// The value of the constant `i`. A literal in a literal is an object of its own.
    fn value(&mut self, i: u32) -> Val {
        match self.constant(i) {
            Constant::ArrayBoilerplate(items) => {
                let o = self.h.obj(Thing::Array((self.f, INNER | i)));
                self.array_items(o, items);
                Val::object(o)
            }
            Constant::ObjectBoilerplate(items) => {
                let o = self.h.obj(Thing::Literal((self.f, INNER | i)));
                self.object_items(o, items);
                Val::object(o)
            }
            Constant::Number(n) => number(n.value()),
            Constant::String(s) => Val::constant(STRING, self.part.names[s.index()]),
            Constant::BigInt(_) => Val::of(BIGINT),
            Constant::Oddball(o) => match o {
                Oddball::Undefined => Val::of(UNDEFINED),
                Oddball::Null => Val::of(NULL),
                Oddball::True | Oddball::False => Val::of(BOOLEAN),
                _ => Val::NONE,
            },
            _ => Val::of(ANY),
        }
    }

    fn array_items(&mut self, o: Obj, items: &'a [Option<ConstIndex>]) {
        for (i, c) in items.iter().enumerate() {
            // No constant: a line after this one stores the value.
            let hole = Constant::Oddball(Oddball::Hole);
            if let Some(c) = c.filter(|c| *self.constant(c.0) != hole) {
                let v = self.value(c.0);
                self.h.store_element(o, Some(i as u32), v);
            } else {
                self.h.items(o, |a| a.holes = true);
            }
        }
        self.h.items(o, |a| a.filled = true);
    }

    fn object_items(&mut self, o: Obj, items: &'a [(ConstIndex, Option<ConstIndex>)]) {
        let mut names = Vec::with_capacity(items.len());
        let mut known = true;
        for (k, v) in items {
            let v = v.map_or(Val::NONE, |v| self.value(v.0));
            let Constant::String(s) = self.constant(k.0) else {
                // An index: it is an element.
                known = false;
                self.h.store_element(o, None, v);
                continue;
            };
            let n = self.part.names[s.index()];
            names.push(n);
            self.h.first(o, n, v);
        }
        if !self.h.frozen {
            self.h.literals.entry(o).or_insert((names, known));
        }
    }

    fn site(&self) -> Site {
        (self.f, self.at)
    }

    /// The line runs each time that the function runs. The code of a file outside of its functions runs one
    /// time, and most of its tests are of the form `if (!lib.part) lib.part = {}`: they count as true.
    fn sure(&self) -> bool {
        let once = self.f == self.part.base;
        // `x.n || (x.n = {})`: the field is there after it in both cases.
        let either = self.at < self.falsy.0;
        (once || either || self.at >= self.far) && !self.returned && self.open.is_empty()
    }

    /// The same, but a test counts as one that may be false.
    fn always(&self) -> bool {
        self.at >= self.far && !self.returned && self.open.is_empty()
    }

    /// How the line runs beside the lines after it (rule L2 of `layout.rs`).
    fn when(&self) -> When {
        let until = match self.sure() {
            true => u32::MAX,
            // Too many open jumps to look at: a line of a large `switch`.
            false if self.preds.len() > 64 => 0,
            false => self.preds.keys().copied().min().unwrap_or(u32::MAX),
        };
        When {
            sure: self.sure(),
            at: self.at,
            until,
        }
    }

    /// The list of registers of operand `i`, with the count in operand `i + 1`.
    fn list(&self, insn: &Instruction<'_>, i: usize) -> Vec<Val> {
        let first = insn.register(i).to_operand();
        (0..insn.unsigned(i + 1) as i32)
            .map(|k| self.reg(first + k))
            .collect()
    }

    fn list_bounds(&self, insn: &Instruction<'_>, i: usize) -> Vec<Bound> {
        let first = insn.register(i).to_operand();
        (0..insn.unsigned(i + 1) as i32)
            .map(|k| self.reg_bound(first + k))
            .collect()
    }

    /// The cell of a context slot.
    fn slot(&self, context: Obj, slot: u32, depth: u32) -> Option<u32> {
        let Thing::Context(u, s) = self.h.thing(context) else {
            return None;
        };
        let part = &self.p.parts[u as usize];
        let mut scope = part.scopes[ScopeId(s).index()]?;
        for _ in 0..depth {
            scope = part.scopes[scope.outer?.index()]?;
        }
        (slot < scope.count).then_some(scope.cells + slot)
    }

    fn read_slot(&self, context: Obj, slot: u32, depth: u32) -> (Val, Bound) {
        self.slot(context, slot, depth)
            .map_or((Val::of(ANY), Bound::ANY), |c| {
                (self.h.read(c), self.h.read_bound(c))
            })
    }

    fn write_slot(&mut self, context: Obj, slot: u32, depth: u32, bound: Bound) {
        if let Some(c) = self.slot(context, slot, depth) {
            let v = self.acc;
            self.h.write_bounded(c, v, bound);
        }
    }

    /// The cell of a module binding.
    fn binding(&mut self, cell: i32) -> Result<u32, Val> {
        let b = if cell > 0 {
            Binding::Cell {
                unit: self.u,
                cell: cell as u32,
            }
        } else {
            let i = (-1 - cell) as usize;
            self.part
                .imports
                .get(i)
                .copied()
                .unwrap_or(Binding::Outside)
        };
        match b {
            Binding::Cell { unit, cell } => {
                let part = &self.p.parts[unit as usize];
                if cell == 0 || cell > part.export_count {
                    return Err(Val::of(ANY));
                }
                Ok(part.exports + cell - 1)
            }
            Binding::Namespace(u) => Err(self.h.val(Thing::Namespace(u))),
            Binding::Outside => Err(Val::of(ANY)),
        }
    }

    fn line(&mut self, insn: &Instruction<'a>) {
        use Opcode as O;
        let op = insn.opcode;
        let slot = |i: usize| insn.unsigned(i);
        let prev_bound = core::mem::replace(&mut self.acc_bound, Bound::ANY);
        let prev_tight = core::mem::take(&mut self.acc_tight);
        let prev_expr = core::mem::take(&mut self.acc_expr);
        let prev_reg = self.acc_reg.take();
        let prev_delta = self.acc_delta.take();
        let prev_cmp = self.cmp_bound.take();
        match op {
            O::LdaZero => {
                self.acc = constant(0);
                self.acc_bound = Bound::of(0);
                self.acc_expr = Expr::Even;
            }
            O::LdaSmi => {
                let k = insn.signed(0);
                self.acc = constant(k);
                self.acc_bound = u32::try_from(k).map_or(Bound::ANY, Bound::of);
                if k & 1 == 0 {
                    self.acc_expr = Expr::Even;
                }
            }
            O::LdaUndefined => self.acc = Val::of(UNDEFINED),
            O::LdaNull => self.acc = Val::of(NULL),
            O::LdaTheHole => {
                self.acc = Val::NONE;
                self.acc_bound = Bound::NONE;
            }
            O::LdaTrue | O::LdaFalse => self.acc = Val::of(BOOLEAN),
            O::LdaConstant => {
                let idx = insn.unsigned(0);
                if let Constant::Number(n) = self.constant(idx) {
                    let x = n.value();
                    if x >= 0.0 && x.fract() == 0.0 && x < (u32::MAX - 1) as f64 {
                        let k = x as u32;
                        self.acc_bound = Bound::of(k);
                        if k & 1 == 0 {
                            self.acc_expr = Expr::Even;
                        }
                    }
                }
                self.acc = self.value(idx);
            }
            O::Ldar => {
                let r = insn.signed(0);
                let idx = self.index(r);
                self.acc = self.reg(r);
                self.acc_bound = self.reg_bound(r);
                self.acc_tight = self.reg_tight(r);
                self.acc_expr = self.expr_of_reg(r);
                self.acc_reg = Some(self.origin_pair(idx));
                self.acc_delta = self.room.deltas[idx];
            }
            O::Star => {
                let v = self.acc;
                let dst = insn.signed(0);
                self.set_full(
                    dst, v, prev_bound, prev_tight, prev_expr, prev_reg, prev_delta,
                );
                let dst_idx = self.index(dst);
                self.acc_bound = prev_bound;
                self.acc_tight = prev_tight;
                self.acc_expr = prev_expr;
                self.acc_reg = Some(self.origin_pair(dst_idx));
                self.acc_delta = prev_delta;
                if core::mem::take(&mut self.fresh) {
                    let r = dst_idx as u32;
                    self.steps.retain(|s| s.0 != r);
                    self.steps.push((r, self.open.len(), 0));
                }
            }
            O::Mov => {
                let r0 = insn.signed(0);
                let src = self.index(r0);
                let (v, b, t, e, orig, delta) = (
                    self.reg(r0),
                    self.reg_bound(r0),
                    self.reg_tight(r0),
                    self.expr_of_reg(r0),
                    Some(self.origin_pair(src)),
                    self.room.deltas[src],
                );
                self.set_full(insn.signed(1), v, b, t, e, orig, delta);
                self.acc_bound = prev_bound;
                self.acc_tight = prev_tight;
                self.acc_expr = prev_expr;
                self.acc_reg = prev_reg;
                self.acc_delta = prev_delta;
            }
            O::LdaCurrentFunction => self.acc = self.h.val(Thing::Func(self.f)),
            O::LdaNewTarget => {
                self.acc = self.h.read(self.h.info(self.f).base + TARGET);
                if self.acc.is_none() {
                    self.acc = Val::of(UNDEFINED);
                }
            }
            O::LdaGlobal | O::LdaGlobalInsideTypeof => {
                let n = self.name(insn.unsigned(0));
                self.acc = self.load_global(n);
                if let Some(r) = &mut self.record {
                    r.load_global(
                        self.h,
                        self.f,
                        slot(1),
                        n,
                        op == O::LdaGlobalInsideTypeof,
                        self.acc,
                    );
                }
            }
            O::StaGlobal => {
                let c = self.h.global(self.name(insn.unsigned(0)));
                let v = self.acc;
                self.h.write_bounded(c, v, prev_bound);
            }
            O::PushContext => {
                let old = Val::object(self.context);
                self.context = self.acc.objs().first().copied().unwrap_or(0);
                self.set(insn.signed(0), old);
            }
            O::PopContext => {
                self.context = self
                    .reg(insn.signed(0))
                    .objs()
                    .first()
                    .copied()
                    .unwrap_or(0);
            }
            O::LdaCurrentContext => self.acc = Val::object(self.context),
            O::LdaContextSlot | O::LdaImmutableContextSlot | O::LdaContextSlotStar => {
                let c = self
                    .reg(insn.signed(0))
                    .objs()
                    .first()
                    .copied()
                    .unwrap_or(0);
                let (v, b) = self.read_slot(c, insn.unsigned(1), insn.unsigned(2));
                self.acc = v;
                self.acc_bound = b;
                if op == O::LdaContextSlotStar {
                    self.set_full(insn.signed(3), v, b, false, Expr::None, None, None);
                }
            }
            O::LdaCurrentContextSlot
            | O::LdaImmutableCurrentContextSlot
            | O::LdaCurrentContextSlotStar => {
                let (v, b) = self.read_slot(self.context, insn.unsigned(0), 0);
                self.acc = v;
                self.acc_bound = b;
                if op == O::LdaCurrentContextSlotStar {
                    self.set_full(insn.signed(1), v, b, false, Expr::None, None, None);
                }
            }
            O::StaContextSlot => {
                let c = self
                    .reg(insn.signed(0))
                    .objs()
                    .first()
                    .copied()
                    .unwrap_or(0);
                self.write_slot(c, insn.unsigned(1), insn.unsigned(2), prev_bound);
                self.acc_bound = prev_bound;
            }
            O::StaCurrentContextSlot => {
                self.write_slot(self.context, insn.unsigned(0), 0, prev_bound);
                self.acc_bound = prev_bound;
            }
            O::LdaModuleVariable => match self.binding(insn.signed(0)) {
                Ok(c) => {
                    self.acc = self.h.read(c);
                    self.acc_bound = self.h.read_bound(c);
                }
                Err(v) => self.acc = v,
            },
            O::StaModuleVariable => {
                if let Ok(c) = self.binding(insn.signed(0)) {
                    let v = self.acc;
                    self.h.write_bounded(c, v, prev_bound);
                }
                self.acc_bound = prev_bound;
            }

            // Properties.
            O::GetNamedProperty | O::GetNamedPropertyStar => {
                let n = self.name(insn.unsigned(1));
                let object = self.holder(self.reg(insn.signed(0)), n);
                self.acc = self.load(object, n);
                let recv = object.used().without(NULLISH);
                if n == name::LENGTH && recv.only_objs() && !recv.has(ANY) {
                    let mut lb = Bound::NONE;
                    for &o in recv.objs() {
                        lb = lb.join(self.h.len_bound(o));
                    }
                    if lb != Bound::NONE {
                        self.acc_bound = lb;
                    }
                }
                if let Some(r) = &mut self.record {
                    r.load_named(
                        self.h,
                        self.p,
                        (self.f, self.at),
                        slot(2),
                        object,
                        n,
                        self.acc,
                    );
                }
                if op == O::GetNamedPropertyStar {
                    let (v, b) = (self.acc, self.acc_bound);
                    self.set_full(insn.signed(3), v, b, false, Expr::None, None, None);
                }
            }
            O::GetNamedPropertyFromSuper => {
                let home = self.acc;
                let n = self.name(insn.unsigned(1));
                self.acc = home.objs().iter().fold(Val::NONE, |v, &o| {
                    let found = match self.h.super_of(o) {
                        Some(p) => self.h.load(p, n),
                        None => self.h.guess(n),
                    };
                    v.join(found)
                });
                if self.acc.is_none() {
                    self.acc = self.h.guess(n);
                }
            }
            O::SetNamedProperty | O::DefineNamedOwnProperty => {
                let n = self.name(insn.unsigned(1));
                let object = self.reg(insn.signed(0));
                self.store(object, n);
                let object = self.holder(object, n);
                let define = op == O::DefineNamedOwnProperty;
                if let Some(r) = &mut self.record {
                    let at = (self.f, self.at);
                    r.store_named(self.h, self.p, at, slot(2), define, object, n, self.acc);
                }
            }
            O::GetKeyedProperty => {
                let (object, key) = (self.reg(insn.signed(0)), self.acc);
                self.acc = self.load_keyed(object, key, prev_reg);
                if let Some(r) = &mut self.record {
                    r.load_keyed(self.h, self.f, slot(1), object, key, self.acc);
                }
            }
            O::SetKeyedProperty => {
                let (object, key) = (self.reg(insn.signed(0)), self.reg(insn.signed(1)));
                let key_reg = Some(self.origin_pair(self.index(insn.signed(1))));
                self.store_keyed(object, key, key_reg, prev_bound, prev_delta);
                if let Some(r) = &mut self.record {
                    r.store_keyed(self.h, self.f, slot(2), object, key, self.acc);
                }
            }
            O::DefineKeyedOwnProperty | O::DefineKeyedOwnPropertyInLiteral => {
                let (object, key) = (self.reg(insn.signed(0)), self.reg(insn.signed(1)));
                self.store_keyed(object, key, None, prev_bound, None);
            }
            O::StaInArrayLiteral => {
                let (object, key) = (self.reg(insn.signed(0)), self.reg(insn.signed(1)));
                let v = self.acc;
                for &o in object.objs() {
                    self.h.store_element_bounded(o, key.index(), v, prev_bound);
                    self.h.items(o, |a| a.filled = true);
                }
            }

            // Operators.
            O::Inc | O::Dec => {
                let one = constant(1);
                let v = if self.acc.has(NUMBER) {
                    self.acc
                } else {
                    unary(op, self.acc).0
                };
                let arith = if op == O::Inc {
                    Operator::Add
                } else {
                    Operator::Sub
                };
                let (out, hint) = binary(arith, false, v, one, Some(1));
                let hint = if v == self.acc {
                    hint
                } else {
                    unary(op, self.acc).1
                };
                self.acc = out;
                if op == O::Inc {
                    self.acc_bound = prev_bound.add(Bound::of(1));
                    self.acc_expr = offset_expr(prev_expr, 1);
                } else {
                    self.acc_expr = offset_expr(prev_expr, -1);
                }
                self.hint(slot(0), hint);
            }
            O::Negate | O::BitwiseNot | O::ToNumber | O::ToNumeric => {
                let (mut v, hint) = unary(op, self.acc);
                if op == O::Negate && v.has(INT32) {
                    v = v.with(VARIES);
                    v.from = 0;
                }
                self.acc = v;
                self.hint(slot(0), hint);
            }
            O::TestEqual
            | O::TestEqualStrict
            | O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual => {
                let raw_idx = self.index(insn.signed(0));
                let r_idx = self.origin_of(raw_idx);
                let l = self.room.regs[raw_idx];
                if matches!(op, O::TestLessThan | O::TestLessThanOrEqual)
                    && !l.has(NEG | HOT | FULL | WIDE | FRACTION | ANY)
                    && l.has(INT)
                    && let Some(lim) = prev_bound.get()
                {
                    let max_iters = if op == O::TestLessThan {
                        lim
                    } else {
                        lim.saturating_add(1)
                    };
                    let max_i = if op == O::TestLessThan {
                        lim.saturating_sub(1)
                    } else {
                        lim
                    };
                    self.cmp_bound = Some((r_idx, Bound::of(max_i), Bound::of(max_iters)));
                }
                if let Some(r) = &mut self.record
                    && let Some(hint) = compare(l, self.acc)
                {
                    r.compare(self.f, slot(1), hint, l.join(self.acc));
                }
                self.acc = Val::of(BOOLEAN);
            }
            O::TestInstanceOf => {
                if let Some(r) = &mut self.record {
                    r.instance_of(self.h, self.p, self.f, slot(1), self.acc);
                }
                self.acc = Val::of(BOOLEAN);
            }
            O::TypeOf => {
                if let Some(r) = &mut self.record {
                    r.type_of(self.h, self.f, slot(0), self.acc);
                }
                self.acc = Val::of(STRING);
            }
            O::DeletePropertyStrict | O::DeletePropertySloppy => {
                let object = self.reg(insn.signed(0));
                let key = self.key(self.acc);
                for &o in object.objs() {
                    self.h.delete(o, key);
                }
                self.acc = Val::of(BOOLEAN);
            }
            O::ToBooleanLogicalNot
            | O::LogicalNot
            | O::TestReferenceEqual
            | O::TestIn
            | O::TestUndetectable
            | O::TestNull
            | O::TestUndefined
            | O::TestTypeOf
            | O::ToBoolean => self.acc = Val::of(BOOLEAN),
            O::ToName => {}
            O::ToObject => {
                let v = self.acc;
                self.set(insn.signed(0), v);
            }
            O::ToString => self.acc = Val::of(STRING),

            // Calls.
            O::CallAnyReceiver | O::CallProperty | O::CallWithSpread => {
                let callee = self.reg(insn.signed(0));
                let mut list = self.list(insn, 1);
                let mut bounds = self.list_bounds(insn, 1);
                let this = if list.is_empty() {
                    Val::of(UNDEFINED)
                } else {
                    bounds.remove(0);
                    list.remove(0)
                };
                let args = self.spread(list, bounds, op == O::CallWithSpread);
                self.call_line(callee, this, &args, slot(3));
            }
            O::CallProperty0 | O::CallProperty1 | O::CallProperty2 => {
                let callee = self.reg(insn.signed(0));
                let this = self.reg(insn.signed(1));
                let args = match op {
                    O::CallProperty0 => Args::default(),
                    O::CallProperty1 => Args::with_bounds(
                        vec![self.reg(insn.signed(2))],
                        vec![self.reg_bound(insn.signed(2))],
                    ),
                    _ => Args::with_bounds(
                        vec![self.reg(insn.signed(2)), self.reg(insn.signed(3))],
                        vec![
                            self.reg_bound(insn.signed(2)),
                            self.reg_bound(insn.signed(3)),
                        ],
                    ),
                };
                let slot = slot(insn.operand_count() - 1);
                if op == O::CallProperty0 && self.next_step(callee, insn.signed(1)) {
                    if let Some(rec) = &mut self.record {
                        rec.call(self.h, self.p, self.f, slot, callee, self.acc);
                    }
                    return;
                }
                self.call_line(callee, this, &args, slot);
            }
            O::CallUndefinedReceiver => {
                let args = Args::with_bounds(self.list(insn, 1), self.list_bounds(insn, 1));
                let callee = self.reg(insn.signed(0));
                self.call_line(callee, Val::of(UNDEFINED), &args, slot(3));
            }
            O::CallUndefinedReceiver0 | O::CallUndefinedReceiver1 | O::CallUndefinedReceiver2 => {
                let callee = self.reg(insn.signed(0));
                let args = match op {
                    O::CallUndefinedReceiver0 => Args::default(),
                    O::CallUndefinedReceiver1 => Args::with_bounds(
                        vec![self.reg(insn.signed(1))],
                        vec![self.reg_bound(insn.signed(1))],
                    ),
                    _ => Args::with_bounds(
                        vec![self.reg(insn.signed(1)), self.reg(insn.signed(2))],
                        vec![
                            self.reg_bound(insn.signed(1)),
                            self.reg_bound(insn.signed(2)),
                        ],
                    ),
                };
                let slot = slot(insn.operand_count() - 1);
                self.call_line(callee, Val::of(UNDEFINED), &args, slot);
            }
            O::Construct | O::ConstructWithSpread => {
                let callee = self.reg(insn.signed(0));
                let target = self.acc;
                let args = self.spread(
                    self.list(insn, 1),
                    self.list_bounds(insn, 1),
                    op == O::ConstructWithSpread,
                );
                self.acc = self.construct(callee, target, &args);
                if let Some(r) = &mut self.record {
                    r.construct(self.h, self.p, self.f, slot(3), callee, self.acc);
                }
            }
            O::CallRuntime => {
                let id = RuntimeId::from_u16(insn.operand(0) as u16);
                let args = self.list(insn, 1);
                self.runtime(id, &args);
            }
            O::CallRuntimeForPair => {
                let r = insn.signed(3);
                self.set(r, Val::of(ANY));
                self.set(r + 1, Val::of(ANY));
            }

            // Literals.
            O::CreateRegExpLiteral => self.acc = self.h.val(Thing::RegExp),
            O::CreateArrayLiteral => {
                let o = self.h.obj(Thing::Array(self.site()));
                if let Constant::ArrayBoilerplate(items) = self.constant(insn.unsigned(0)) {
                    self.array_items(o, items);
                }
                self.acc = Val::object(o);
                if let Some(r) = &mut self.record {
                    r.array_literal(self.h, self.f, slot(1), o);
                }
            }
            O::CreateEmptyArrayLiteral => {
                let o = self.h.obj(Thing::Array(self.site()));
                self.h.items(o, |a| a.empty = true);
                self.acc = Val::object(o);
                if let Some(r) = &mut self.record {
                    r.array_literal(self.h, self.f, slot(0), o);
                }
            }
            O::CreateArrayFromIterable => {
                let o = self.h.obj(Thing::Array(self.site()));
                let v = self.elements(self.acc);
                self.h.store_element(o, None, v);
                self.acc = Val::object(o);
            }
            O::CreateObjectLiteral => {
                let o = self.h.obj(Thing::Literal(self.site()));
                if let Constant::ObjectBoilerplate(items) = self.constant(insn.unsigned(0)) {
                    self.object_items(o, items);
                }
                self.acc = Val::object(o);
                if let Some(r) = &mut self.record {
                    r.object_literal(self.h, self.p, self.f, slot(1), o);
                }
            }
            O::CreateEmptyObjectLiteral => {
                let (end, old) = self.falsy;
                self.acc = if insn.next_offset() < end && !old.is_none() {
                    old
                } else {
                    self.h.val(Thing::Literal(self.site()))
                };
            }
            O::CloneObject => {
                let from = self.reg(insn.signed(0));
                let o = self.h.obj(Thing::Literal((self.f, self.at)));
                self.copy(from, o);
                self.acc = Val::object(o);
            }
            O::GetTemplateObject => self.acc = Val::of(ANY | OBJECT),
            O::CreateClosure => {
                if let Constant::Function(f) = self.constant(insn.unsigned(0)) {
                    let f = self.part.base + f.0;
                    self.acc = self.h.val(Thing::Func(f));
                    self.h.obj(Thing::Proto(f));
                }
            }
            O::CreateFunctionContext | O::CreateBlockContext | O::CreateEvalContext => {
                self.acc = self.new_context(insn.unsigned(0));
            }
            O::CreateCatchContext => self.acc = self.new_context(insn.unsigned(1)),
            O::CreateWithContext => self.acc = Val::NONE,
            O::CreateMappedArguments | O::CreateUnmappedArguments => {
                self.acc = self.h.val(Thing::Array((self.f, ARGUMENTS)));
            }
            O::CreateRestParameter => self.acc = self.h.val(Thing::Array((self.f, REST))),

            // Jumps.
            O::JumpLoop => {
                if let Some(t) = insn.jump_target() {
                    self.back(t);
                }
                self.acc = Val::NONE;
                self.live = false;
            }
            O::Jump => {
                self.acc_bound = prev_bound;
                self.acc_tight = prev_tight;
                self.acc_expr = prev_expr;
                self.acc_reg = prev_reg;
                self.acc_delta = prev_delta;
                self.jump_of(insn);
                self.live = false;
            }
            O::JumpIfTrue
            | O::JumpIfFalse
            | O::JumpIfToBooleanTrue
            | O::JumpIfToBooleanFalse
            | O::JumpIfNull
            | O::JumpIfNotNull
            | O::JumpIfUndefined
            | O::JumpIfNotUndefined
            | O::JumpIfUndefinedOrNull
            | O::JumpIfJSReceiver
            | O::JumpIfForInDone => {
                self.acc_bound = prev_bound;
                self.acc_tight = prev_tight;
                self.acc_expr = prev_expr;
                self.acc_reg = prev_reg;
                self.acc_delta = prev_delta;
                self.branch(insn);
                if op == O::JumpIfFalse
                    && let Some((r_idx, max_i, max_iters)) = prev_cmp
                {
                    let i = r_idx as usize;
                    let target = insn.jump_target();
                    let is_loop_test = if let Some(lp) = self.open.last_mut()
                        && !lp.tested
                        && lp.bound == Bound::NONE
                        && lp.proven_counter == Some(r_idx)
                        && target.is_some_and(|t| t >= lp.end)
                    {
                        lp.counter = Some(r_idx);
                        lp.counter_ver = self.room.ver[i];
                        lp.bound = max_iters;
                        true
                    } else {
                        false
                    };
                    if !self.flat {
                        let cur = self.room.bounds[i];
                        let next = if is_loop_test {
                            max_i
                        } else {
                            match (cur.get(), max_i.get()) {
                                (Some(a), Some(b)) => Bound::of(a.min(b)),
                                (None, Some(_)) => max_i,
                                _ => cur,
                            }
                        };
                        if next != cur {
                            self.room
                                .log
                                .push((r_idx, self.room.regs[i], self.room.bounds[i]));
                            self.room.bounds[i] = next;
                        }
                    }
                }
                if let Some(lp) = self.open.last_mut() {
                    lp.tested = true;
                }
            }
            O::SwitchOnSmi => {
                self.acc_bound = prev_bound;
                if let Some(lp) = self.open.last_mut() {
                    lp.tested = true;
                }
                if let Constant::JumpTable(t) = self.constant(insn.unsigned(0)) {
                    for &d in t.iter() {
                        self.jump(insn.offset + d);
                    }
                }
            }
            O::ForInEnumerate => {}
            O::ForInPrepare => {
                let r = insn.signed(0);
                for k in 0..3 {
                    self.set(r + k, Val::of(ANY));
                }
            }
            O::ForInNext => self.acc = Val::of(STRING | UNDEFINED),
            O::ForInStep => {}
            O::GetIterator => {
                let object = self.reg(insn.signed(0));
                self.acc = self.iterator(object);
                self.fresh = true;
            }
            O::Throw | O::ReThrow => self.live = false,
            O::Return => {
                let c = self.h.info(self.f).base + RETURN;
                let v = self.acc;
                self.h.write_bounded(c, v, prev_bound);
                if v.has(SUM) && self.h.param(self.f, 0) == Some(v.from) && !self.h.frozen {
                    self.h.info_mut(self.f).sums = true;
                }
                self.returned |= self.at + insn.size() < self.code.bytecode.len() as u32;
                self.live = false;
            }
            O::GetSuperConstructor => {
                let v = self.acc.objs().iter().fold(Val::NONE, |v, &o| {
                    v.join(match self.h.thing(o) {
                        Thing::Func(f) if self.h.info(f).has_heritage => self.h.info(f).heritage,
                        _ => Val::of(ANY),
                    })
                });
                self.set(insn.signed(0), v);
            }
            O::SwitchOnGeneratorState => {}
            O::SuspendGenerator => {}
            O::ResumeGenerator => self.acc = core::mem::replace(&mut self.awaited, Val::of(ANY)),
            _ => {
                if !insn.opcode.info().acc.writes() {
                    self.acc_bound = prev_bound;
                    self.acc_tight = prev_tight;
                    self.acc_expr = prev_expr;
                    self.acc_reg = prev_reg;
                    self.acc_delta = prev_delta;
                }
                self.other(insn);
            }
        }
        if let Some((o, imm)) = Operator::of(op) {
            let live_acc_reg = prev_reg
                .filter(|&(orig, ver)| self.room.ver[orig as usize] == ver)
                .map(|(orig, _)| orig);
            let (l, r, k, l_bound, r_bound, l_tight, r_tight, l_expr, r_expr, l_reg, l_delta) =
                if imm {
                    let k = insn.signed(0);
                    let kb = u32::try_from(k).map_or(Bound::ANY, Bound::of);
                    let ke = if k & 1 == 0 { Expr::Even } else { Expr::None };
                    (
                        self.acc,
                        constant(k),
                        Some(k),
                        prev_bound,
                        kb,
                        prev_tight,
                        false,
                        prev_expr,
                        ke,
                        live_acc_reg,
                        prev_delta,
                    )
                } else {
                    let lr = insn.signed(0);
                    let lr_raw = self.index(lr);
                    let lr_idx = Some(self.origin_of(lr_raw));
                    (
                        self.reg(lr),
                        self.acc,
                        None,
                        self.reg_bound(lr),
                        prev_bound,
                        self.reg_tight(lr),
                        prev_tight,
                        self.expr_of_reg(lr),
                        prev_expr,
                        lr_idx,
                        self.room.deltas[lr_raw],
                    )
                };
            let k = k.or_else(|| r.index().map(|k| k as i32));
            let exact_half = o == Operator::Quotient
                && k == Some(2)
                && l_expr == Expr::Even
                && !l.has(NEG | FULL | WIDE | FRACTION | ANY);
            let (mut v, hint) =
                binary_with(o, matches!(op, O::Add | O::AddSmi), l, r, k, exact_half);
            let mut out_bound = Bound::ANY;
            let mut out_tight = false;
            if v.has(NUMBER) && !v.has(NEG | FRACTION | WIDE | FULL | ANY) {
                match o {
                    Operator::Add => {
                        out_bound = l_bound.add(r_bound);
                        // Bounded register loop sum (`sum += data[i]`): do not mark `GROWS` when
                        // pre_bound + total_iters * tight_step <= BOUND_SAFE and the register is
                        // accumulated at most once per loop iteration.
                        if !imm
                            && v.has(GROWS)
                            && !l.has(HOT | FULL | WIDE | FRACTION | NEG | ANY)
                            && !r.has(FULL | WIDE | FRACTION | NEG | ANY)
                        {
                            let candidate = if l.has(LOOP) && r_tight {
                                l_reg.map(|idx| (idx, r_bound))
                            } else if r.has(LOOP) && l_tight {
                                live_acc_reg.map(|idx| (idx, l_bound))
                            } else {
                                None
                            };
                            if let Some((acc_idx, step_b)) = candidate
                                && let Some(max_val) = self.bounded_reg_sum(acc_idx, step_b)
                            {
                                v = v.without(GROWS);
                                out_bound = Bound::of(max_val);
                            }
                        }
                        if let Some(d) = l_delta
                            && !r.has(NEG | FRACTION | WIDE | FULL | ANY)
                        {
                            self.acc_delta = Some(SelfDelta {
                                cell: d.cell,
                                key_reg: d.key_reg,
                                added: d.added.add(r_bound),
                                tight: d.tight && r_tight,
                            });
                        } else if !imm
                            && let Some(d) = prev_delta
                            && !l.has(NEG | FRACTION | WIDE | FULL | ANY)
                        {
                            self.acc_delta = Some(SelfDelta {
                                cell: d.cell,
                                key_reg: d.key_reg,
                                added: d.added.add(l_bound),
                                tight: d.tight && l_tight,
                            });
                        }
                    }
                    Operator::Product => out_bound = l_bound.mul(r_bound),
                    Operator::And => {
                        if let Some(m) = k.filter(|&m| m >= 0) {
                            out_bound = Bound::of(m as u32);
                            out_tight = true;
                        }
                    }
                    Operator::Remainder => {
                        if !l.has(NEG | FRACTION | WIDE | FULL | ANY)
                            && !r.has(NEG | FRACTION | WIDE | FULL | ANY)
                            && let Some(m) = r_bound.get()
                            && m > 0
                        {
                            out_bound = Bound::of(m - 1);
                            out_tight = true;
                        }
                    }
                    Operator::Right | Operator::RightUnsigned => {
                        if !l.has(NEG | FRACTION | WIDE | FULL | ANY)
                            && let Some(s) = k.filter(|&s| (0..=31).contains(&s))
                        {
                            out_bound = l_bound.get().map_or(Bound::ANY, |b| Bound::of(b >> s));
                        }
                    }
                    _ => {}
                }
            }
            if v.has(NUMBER) && !v.has(WIDE | FRACTION | ANY) {
                self.acc_expr = match o {
                    Operator::Add => {
                        if let Some(c) = k {
                            offset_expr(l_expr, c)
                        } else if l_expr == Expr::Even && r_expr == Expr::Even {
                            Expr::Even
                        } else if let (Expr::Add(a, c1), Expr::Add(b, c2)) = (l_expr, r_expr) {
                            c1.checked_add(c2)
                                .map_or(Expr::None, |c| Expr::Sum(a.min(b), a.max(b), c))
                        } else {
                            Expr::None
                        }
                    }
                    Operator::Sub => {
                        if let Some(c) = k {
                            c.checked_neg()
                                .map_or(Expr::None, |nc| offset_expr(l_expr, nc))
                        } else if l_expr == Expr::Even && r_expr == Expr::Even {
                            Expr::Even
                        } else {
                            Expr::None
                        }
                    }
                    Operator::Product => {
                        if !l.has(WIDE | FRACTION | ANY)
                            && !r.has(WIDE | FRACTION | ANY)
                            && (l_expr == Expr::Even
                                || r_expr == Expr::Even
                                || consecutive(l_expr, r_expr))
                        {
                            Expr::Even
                        } else {
                            Expr::None
                        }
                    }
                    Operator::Left if k.is_some_and(|s| (1..=31).contains(&s)) => Expr::Even,
                    Operator::And if k.is_some_and(|m| m & 1 == 0) => Expr::Even,
                    _ => Expr::None,
                };
            }
            self.acc = v;
            self.acc_bound = out_bound;
            self.acc_tight = out_tight;
            self.hint(slot(1), hint);
        }
    }

    /// Sound upper bound for a local register accumulated in counted loop(s) by a tight step.
    fn bounded_reg_sum(&self, reg_idx: u32, step: Bound) -> Option<u32> {
        if self.flat {
            return None;
        }
        let step = step.get()?;
        let top = self.open.last()?;
        // Ensure `reg_idx` has not already been modified earlier in this loop body.
        if self.room.ver[reg_idx as usize] >= top.ver_start {
            return None;
        }
        let pre = top
            .pre_bounds
            .iter()
            .find(|&&(r, _)| r == reg_idx)?
            .1
            .get()?;
        let mut iters = 1u64;
        for lp in &self.open {
            let b = lp.bound.get()?;
            iters = iters.checked_mul(u64::from(b))?;
            if iters > u64::from(BOUND_SAFE) {
                return None;
            }
        }
        let total = u64::from(pre).checked_add(iters.checked_mul(u64::from(step))?)?;
        if total > u64::from(BOUND_SAFE) {
            return None;
        }
        let total = total as u32;
        if self.room.bounds[reg_idx as usize]
            .get()
            .is_none_or(|cur| cur > total)
        {
            return None;
        }
        Some(total)
    }

    /// A line with no rule: its results are not known.
    fn other(&mut self, insn: &Instruction<'_>) {
        for i in 0..insn.operand_count() {
            let n = match insn.operand_kind(i) {
                OperandKind::RegOut | OperandKind::RegInOut => 1,
                OperandKind::RegOutPair => 2,
                OperandKind::RegOutTriple => 3,
                _ => continue,
            };
            for k in 0..n {
                self.set(insn.signed(i) + k, Val::of(ANY));
            }
        }
        if insn.opcode.info().acc.writes() && !insn.opcode.info().acc.reads() {
            self.acc = Val::of(ANY);
        }
    }

    fn hint(&mut self, slot: u32, hint: Option<ep9_facts::BinaryHint>) {
        if let (Some(r), Some(hint)) = (&mut self.record, hint) {
            r.binary(self.f, slot, hint, self.acc);
        }
    }

    fn jump_of(&mut self, insn: &Instruction<'_>) {
        if let Some(t) = insn.jump_target() {
            self.jump(t);
        }
    }

    /// A jump that tests the accumulator: each side knows what the test told.
    fn branch(&mut self, insn: &Instruction<'_>) {
        use Opcode as O;
        let v = self.acc;
        if insn.opcode == O::JumpIfToBooleanTrue {
            self.falsy = (insn.jump_target().unwrap_or(0), v.objects());
        }
        let nullish = UNDEFINED | NULL;
        let (jumps, stays) = match insn.opcode {
            O::JumpIfNull => (v.only(NULL), v.without(NULL)),
            O::JumpIfNotNull => (v.without(NULL), v.only(NULL)),
            O::JumpIfUndefined => (v.only(UNDEFINED), v.without(UNDEFINED)),
            O::JumpIfNotUndefined => (v.without(UNDEFINED), v.only(UNDEFINED)),
            O::JumpIfUndefinedOrNull => (v.only(nullish), v.without(nullish)),
            O::JumpIfToBooleanTrue => (v.without(nullish), v),
            O::JumpIfToBooleanFalse => (v, v.without(nullish)),
            _ => (v, v),
        };
        self.acc = jumps;
        self.jump_of(insn);
        self.acc = stays;
    }

    fn new_context(&mut self, i: u32) -> Val {
        match self.constant(i) {
            Constant::Scope(s) => self.h.val(Thing::Context(self.u, s.0)),
            _ => Val::NONE,
        }
    }

    // ---- objects --------------------------------------------------------------------------------

    fn load_global(&mut self, n: Name) -> Val {
        if let Some(c) = self.h.has_global(n) {
            return self.h.read(c);
        }
        match self.h.row(Owner::Global, n) {
            Some(row) => self.h.val(Thing::Builtin(row)),
            None if n == name::GLOBAL_THIS => self.h.val(Thing::Global),
            None => Val::of(ANY),
        }
    }

    /// `object.n`.
    fn load(&mut self, object: Val, n: Name) -> Val {
        let mut out = Val::NONE;
        for &o in object.objs() {
            let v = match self.h.thing(o) {
                Thing::Namespace(u) => self.export(u, n),
                Thing::Global => self.load_global(n),
                Thing::Builtin(row) if self.h.builtin(row).name == "Symbol" => self.symbol(n),
                Thing::Typed(Some(_), _, ViewSet::UINT32)
                    if *self.p.texts[n as usize] == ep9_bytecode::UnitString::new("buffer") =>
                {
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write(c, Val::of(WIDE));
                    self.h.load(o, n)
                }
                _ => self.h.load(o, n),
            };
            out = out.join(v);
        }
        if object.has(STRING) {
            out = out.join(if n == name::LENGTH {
                Val::of(INT | VARIES)
            } else {
                self.member(Owner::Str, n)
            });
        }
        if object.has(NUMBER) {
            out = out.join(self.member(Owner::Num, n));
        }
        if object.has(BIGINT) {
            out = out.join(self.member(Owner::Big, n));
        }
        if object.has(ANY | OBJECT | MANY | SYMBOL) {
            out = out.join(self.h.guess(n));
        }
        out
    }

    fn member(&mut self, owner: Owner, n: Name) -> Val {
        match self.h.row(owner, n) {
            Some(row) => self.h.val(Thing::Builtin(row)),
            None => self.h.guess(n),
        }
    }

    /// `Symbol.iterator`.
    fn symbol(&self, n: Name) -> Val {
        let text = self.p.texts[n as usize];
        if *text == ep9_bytecode::UnitString::new("iterator") {
            Val::constant(SYMBOL, name::ITERATOR)
        } else {
            Val::of(SYMBOL)
        }
    }

    /// The export `n` of a part of the program.
    fn export(&mut self, u: u32, n: Name) -> Val {
        match self.p.export(u as usize, n) {
            Binding::Cell { unit, cell } => {
                let part = &self.p.parts[unit as usize];
                if cell == 0 || cell > part.export_count {
                    return Val::of(ANY);
                }
                self.h.read(part.exports + cell - 1)
            }
            Binding::Namespace(u) => self.h.val(Thing::Namespace(u)),
            Binding::Outside => self.h.guess(n),
        }
    }

    /// Rule O7 of `heap.rs`: `object` as the one that has a field `n`.
    fn holder(&self, object: Val, n: Name) -> Val {
        let seen = object.used().without(NULLISH);
        if seen.has(KINDS & !(OBJECT | MANY)) {
            return object;
        }
        let unknown = |&o: &Obj| self.h.find(o, n) == Found::Unknown;
        // What has no value, or no such field, when the rounds are over comes from outside.
        let late = self.h.settled && seen.objs().iter().all(unknown);
        if !seen.has(ANY | OBJECT | MANY) && !late {
            return object;
        }
        let holders = self.h.holders(n);
        if holders.is_none() {
            return object;
        }
        let known = seen.objs().iter().filter(|o| !unknown(o));
        let all = known.fold(holders, |v, &o| v.join(Val::object(o)));
        if all.has(MANY) {
            object
        } else {
            all.with(NAMED)
        }
    }

    /// `{ ...from }` into `to`. The names after it have no place: the order of the names of `from` may be
    /// another one at each run of the line.
    fn copy(&mut self, from: Val, to: Obj) {
        if self.h.frozen {
            return;
        }
        self.h.literals.entry(to).or_default().1 = false;
        for &o in from.objs() {
            let names = self.h.names_of(o);
            for n in names.into_iter().take(COPIED) {
                let v = self.h.load(o, n);
                self.h.first(to, n, v);
            }
        }
    }

    /// `object.n = acc`.
    fn store(&mut self, object: Val, n: Name) {
        let (v, at) = (self.acc, self.site());
        let when = self.when();
        if self.is_this(object) {
            self.events.push(Event::Add { name: n, when });
        }
        for &o in object.objs() {
            match self.h.thing(o) {
                Thing::Array(_) if n == name::LENGTH => continue,
                Thing::Global => {
                    let c = self.h.global(n);
                    self.h.write(c, v);
                    continue;
                }
                // Rule O5 of `heap.rs`: `if (!Array.prototype.at) Array.prototype.at = ..`.
                _ if !self.always() && self.h.replaces(o, n).is_some() => continue,
                _ => {}
            }
            self.h.store(o, n, v, when, at);
        }
        if object.has(ANY | OBJECT | MANY) {
            self.h.store_loose(n, v, object.has(MANY));
        }
    }

    /// The name of a key that is a constant or a private name.
    fn key(&self, key: Val) -> Option<Name> {
        if let Some(n) = key.name() {
            return Some(n);
        }
        match (key.objs(), key.has(KINDS | ANY)) {
            ([o], false) => match self.h.thing(*o) {
                Thing::Private(_, n) => Some(n),
                _ => None,
            },
            _ => None,
        }
    }

    /// `object[key]`.
    fn load_keyed(&mut self, object: Val, key: Val, key_reg: Option<(u32, u32)>) -> Val {
        if let Some(n) = self.key(key) {
            return self.load(object, n);
        }
        let k = key.index().map_or(255, |k| k.min(255) as u8);
        let mut out = Val::NONE;
        let mut bound = Bound::NONE;
        let recv = object.used().without(NULLISH);
        let mut all_tight = !recv.objs().is_empty() && !recv.has(KINDS | ANY);
        for &o in object.objs() {
            let (v, b, tight) = match self.h.thing(o) {
                Thing::Array(_) => {
                    let v = self.h.place(o, k);
                    let b = self
                        .h
                        .own(o, name::ELEMENT)
                        .map_or(Bound::ANY, |c| self.h.read_bound(c));
                    (v, b, false)
                }
                Thing::Typed(site, bits, ty) => {
                    let v = self.h.typed_element(o, site, bits);
                    let (b, tight) = match ty {
                        ViewSet::UINT8 | ViewSet::UINT8_CLAMPED => (Bound::of(255), true),
                        ViewSet::UINT16 => (Bound::of(65535), true),
                        _ => (Bound::ANY, false),
                    };
                    (v, b, tight)
                }
                Thing::Entry(m) => (self.h.pair(m, k), Bound::ANY, false),
                Thing::Literal(_) | Thing::Inst(_) | Thing::Func(_) | Thing::Proto(_) => {
                    let v = self.h.element(o, name::ELEMENT);
                    let v = if v.is_none() {
                        Val::of(ANY)
                    } else {
                        v.with(UNDEFINED)
                    };
                    (v, Bound::ANY, false)
                }
                _ => (Val::of(ANY), Bound::ANY, false),
            };
            out = out.join(v);
            bound = bound.join(b);
            all_tight &= tight;
        }
        if object.has(STRING) {
            out = out.join(Val::of(if key.has(NUMBER) { STRING } else { ANY }));
            bound = Bound::ANY;
            all_tight = false;
        }
        if object.has(ANY | OBJECT | MANY | NUMBER | BIGINT | SYMBOL) {
            out = out.join(Val::of(ANY));
            bound = Bound::ANY;
            all_tight = false;
        }
        if bound != Bound::NONE {
            self.acc_bound = bound;
        }
        self.acc_tight = all_tight;
        if let ([o], false) = (object.objs(), object.has(KINDS | ANY))
            && let Thing::Array((home, _)) = self.h.thing(*o)
            && home == self.f
            && let Some(c) = self.h.own(*o, name::ELEMENT)
        {
            self.acc_delta = Some(SelfDelta {
                cell: c,
                key_reg,
                added: Bound::of(0),
                tight: true,
            });
        }
        out
    }

    /// `object[key] = acc`.
    fn store_keyed(
        &mut self,
        object: Val,
        key: Val,
        key_reg: Option<(u32, u32)>,
        bound: Bound,
        delta: Option<SelfDelta>,
    ) {
        if let Some(n) = self.key(key) {
            self.store(object, n);
            return;
        }
        let v = self.acc;
        for &o in object.objs() {
            match self.h.thing(o) {
                Thing::Typed(Some(_), _, ViewSet::UINT32) => {
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write_bounded(c, uint32_elem(v), bound);
                }
                Thing::Typed(..) => {}
                Thing::Array((home, _))
                    if home == self.f
                        && v.has(NUMBER)
                        && !v.has(NEG | FRACTION | WIDE | FULL | ANY)
                        && let Some(d) = delta
                        && d.key_reg.is_some()
                        && d.key_reg == key_reg
                        && self.h.own(o, name::ELEMENT) == Some(d.cell)
                        && let Some(total) = self.bounded_elem_add(d)
                        && self
                            .h
                            .write_self_add(d.cell, self.site(), total, v.without(SUM)) =>
                {
                    let clean = v.without(SUM);
                    let kc = self.h.field(o, name::KEY);
                    self.h.write(kc, clean);
                    self.small(o, clean);
                }
                _ => {
                    self.h.store_element_bounded(o, key.index(), v, bound);
                    self.small(o, v);
                }
            }
        }
    }

    /// Sound upper bound on the total increment added to one element `a[key_reg]` of a local array
    /// across enclosing counted loops whose counter is not `key_reg`.
    fn bounded_elem_add(&self, d: SelfDelta) -> Option<u32> {
        let added = d.added.get()?;
        let key_idx = d.key_reg.map(|(r, _)| r);
        let mut iters = 1u64;
        for lp in &self.open {
            if lp.counter == key_idx
                && let Some(k) = key_idx
                && self.room.ver[k as usize] == lp.counter_ver
            {
                continue;
            }
            let b = lp.bound.get()?;
            iters = iters.checked_mul(u64::from(b))?;
            if iters > u64::from(BOUND_SAFE) {
                return None;
            }
        }
        if iters > 1 && !d.tight {
            return None;
        }
        let total = iters.checked_mul(u64::from(added))?;
        (total <= u64::from(BOUND_SAFE)).then_some(total as u32)
    }

    /// The values that an iteration over `v` gives.
    fn elements(&mut self, v: Val) -> Val {
        let it = self.iterator(v);
        let mut out = Val::NONE;
        for &o in it.objs() {
            let v = self.h.step(o, 255);
            out = out.join(v);
        }
        if it.has(ANY) {
            out = out.join(Val::of(ANY));
        }
        out
    }

    /// `v[Symbol.iterator]()`.
    fn iterator(&mut self, v: Val) -> Val {
        let mut out = Val::NONE;
        for &o in v.objs() {
            let it = match self.h.thing(o) {
                Thing::Map(_) => self.h.val(Thing::Iterator(o, Over::Entries)),
                Thing::Array(_) | Thing::Typed(..) | Thing::Set(_) | Thing::Entry(_) => {
                    self.h.val(Thing::Iterator(o, Over::Values))
                }
                Thing::Iterator(..) | Thing::Generator(_) => Val::object(o),
                _ => {
                    let f = self.h.load(o, name::ITERATOR);
                    if f.objs().is_empty() {
                        Val::of(ANY)
                    } else {
                        self.call(f, Val::object(o), &Args::default())
                    }
                }
            };
            out = out.join(it);
        }
        if v.has(STRING) {
            // No object: the characters of a string.
            let chars = self.h.val(Thing::Iterator(0, Over::Values));
            out = out.join(chars);
        }
        if v.has(ANY | OBJECT | MANY) {
            out = out.join(Val::of(ANY));
        }
        out
    }

    // ---- calls ----------------------------------------------------------------------------------

    /// The arguments of a call whose last one may be spread.
    fn spread(&mut self, mut list: Vec<Val>, mut bounds: Vec<Bound>, spread: bool) -> Args {
        if !spread {
            return Args {
                list,
                bounds,
                rest: None,
            };
        }
        let last = list.pop().unwrap_or_default();
        bounds.pop();
        if let ([o], false) = (last.objs(), last.has(KINDS | ANY)) {
            for p in name::PLACES {
                match self.h.own(*o, p) {
                    Some(c) => {
                        list.push(self.h.read(c));
                        bounds.push(self.h.read_bound(c));
                    }
                    None => break,
                }
            }
        }
        let rest = self.elements(last);
        Args {
            list,
            bounds,
            rest: (!rest.is_none()).then_some(rest),
        }
    }

    /// `next()` of an iterator in the register `object`: the step of a pattern, or of a loop.
    fn next_step(&mut self, callee: Val, object: i32) -> bool {
        let [f] = *callee.objs() else {
            return false;
        };
        let Thing::Next(of) = self.h.thing(f) else {
            return false;
        };
        if matches!(self.h.thing(of), Thing::Generator(_)) {
            return false;
        }
        let r = self.index(object) as u32;
        let depth = self.open.len();
        let k = match self.steps.iter_mut().find(|s| s.0 == r) {
            Some(s) if s.1 == depth => {
                s.2 = s.2.saturating_add(1);
                s.2 - 1
            }
            Some(_) => 255,
            None => 255,
        };
        self.acc = self.h.val(Thing::Step(of, k));
        true
    }

    fn call_line(&mut self, callee: Val, this: Val, args: &Args, slot: u32) {
        // `this.init()`: what it stores is a part of the object that `new` makes.
        if self.is_this(this) {
            self.runs(callee, false);
        } else if let [f] = *callee.objs()
            && let Thing::Builtin(row) = self.h.thing(f)
            && matches!(self.h.builtin(row).does, Does::Calls | Does::Applies)
            && self.is_this(args.get(0))
        {
            self.runs(this, true);
        }
        self.acc = self.call(callee, this, args);
        if let Some(rec) = &mut self.record {
            rec.call(self.h, self.p, self.f, slot, callee, self.acc);
        }
    }

    /// Rule V8 of `value.rs`. The `this` of a derived class comes from `super(..)`, and may go through a context.
    fn is_this(&self, v: Val) -> bool {
        let same = || !v.objs().is_empty() && v.objs() == self.this.objs();
        v.has(SELF) || self.p.is_derived(self.f) && same()
    }

    /// The function `f` gets the `this` of this one.
    fn runs(&mut self, f: Val, parent: bool) {
        if let [f] = *f.objs()
            && let Thing::Func(f) = self.h.thing(f)
        {
            let when = self.when();
            self.events.push(Event::Run { f, when, parent });
        } else if f.objs().len() > 1 || f.has(MANY) {
            self.events.push(Event::Lost);
        }
    }

    /// Gives a function its values for one call, and takes its result.
    fn enter_call(&mut self, f: Fun, this: Val, args: &Args) -> Val {
        self.h.reach(f);
        if self.h.info(f).called.is_none() && !self.h.frozen {
            self.h.info_mut(f).called = Some((self.f, self.at));
        }
        let base = self.h.info(f).base;
        let this = self.h.receivers(f, this);
        self.h.write(base + THIS, this);
        let params = self.h.info(f).params;
        for i in 0..params {
            if let Some(c) = self.h.param(f, i) {
                self.h
                    .write_bounded(c, args.get(i as usize), args.bound(i as usize));
            }
        }
        if let Some(rest) = self.h.known(Thing::Array((f, REST))) {
            for (i, &v) in args.list.iter().skip(params as usize).enumerate() {
                self.h.store_element(rest, Some(i as u32), v);
            }
            if let Some(v) = args.rest {
                self.h.store_element(rest, None, v);
            }
        }
        if let Some(all) = self.h.known(Thing::Array((f, ARGUMENTS))) {
            for (i, &v) in args.list.iter().enumerate() {
                self.h.store_element(all, Some(i as u32), v);
            }
            if let Some(v) = args.rest {
                self.h.store_element(all, None, v);
            }
        }
        match self.p.suspends(f) {
            (true, false) => self.h.val(Thing::Generator(f)),
            (false, true) => self.h.val(Thing::Promise((f, ASYNC))),
            (true, true) => Val::of(ANY),
            // The result of a call is no cell that a sum goes back to.
            _ => self.h.read(base + RETURN).plain(),
        }
    }

    fn call(&mut self, callee: Val, this: Val, args: &Args) -> Val {
        let mut out = Val::NONE;
        for &o in callee.objs() {
            let v = match self.h.thing(o) {
                Thing::Func(f) => self.enter_call(f, this, args),
                Thing::Builtin(row) => self.builtin(row, this, args),
                Thing::Next(of) => {
                    if let Thing::Generator(f) = self.h.thing(of) {
                        let c = self.h.info(f).base + SENT;
                        self.h.write(c, args.get(0));
                    }
                    self.h.val(Thing::Step(of, 255))
                }
                Thing::Resolve(p) => {
                    let v = self.settled(args.get(0));
                    let c = self.h.field(p, name::VALUE);
                    self.h.write(c, v);
                    Val::of(UNDEFINED)
                }
                _ => {
                    self.escape(args);
                    Val::of(ANY)
                }
            };
            out = out.join(v);
        }
        if callee.has(MANY) && callee.from & CONSTANT != 0 {
            // Rule W7.
            for f in self.h.owners(callee.from & !CONSTANT) {
                let v = self.enter_call(f, this, args);
                out = out.join(v);
            }
        } else if callee.has(ANY | OBJECT | MANY) {
            self.escape(args);
            out = out.join(Val::of(ANY));
        }
        out
    }

    /// Rule W6.
    fn escape(&mut self, args: &Args) {
        for &o in args.all().objs() {
            match self.h.thing(o) {
                Thing::Func(f) => escape(self.h, f),
                Thing::Typed(Some(_), _, ViewSet::UINT32) => {
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write(c, Val::of(WIDE));
                }
                _ => {}
            }
        }
    }

    /// `new callee(args)` with `target` as `new.target`.
    fn construct(&mut self, callee: Val, target: Val, args: &Args) -> Val {
        let mut out = Val::NONE;
        for &o in callee.objs() {
            let v = match self.h.thing(o) {
                Thing::Func(f) => {
                    let mut made = Val::NONE;
                    for &t in target.objs() {
                        made = made.join(match self.h.thing(t) {
                            Thing::Func(t) => self.h.val(Thing::Inst(t)),
                            _ => Val::of(ANY),
                        });
                    }
                    if target.has(ANY | OBJECT | MANY) {
                        made = made.join(Val::of(ANY));
                    }
                    let base = self.h.info(f).base;
                    self.h.write(base + TARGET, target);
                    let derived = self.p.is_derived(f);
                    let this = if derived { Val::NONE } else { made };
                    self.made(target);
                    let back = self.enter_call(f, this, args);
                    // `super(..)`: the rest of this function works on the object.
                    if self.p.is_derived(self.f) && is_super(self, target) {
                        self.this = made;
                        made.bits |= SELF;
                        self.runs(Val::object(o), true);
                    }
                    if derived || back.objs().is_empty() {
                        made
                    } else {
                        made.join(back.objects())
                    }
                }
                Thing::Builtin(row) => self.make(row, args),
                _ => {
                    self.escape(args);
                    Val::of(ANY)
                }
            };
            out = out.join(v);
        }
        if callee.has(ANY | OBJECT | MANY) {
            self.escape(args);
            out = out.join(Val::of(ANY | OBJECT));
        }
        if self.p.is_derived(self.f) && target.objs() != callee.objs() {
            // A class of the host above this one: the object is of the class that `new` names.
            let mut made = Val::NONE;
            for &t in target.objs() {
                if let Thing::Func(t) = self.h.thing(t) {
                    made = made.join(self.h.val(Thing::Inst(t)));
                }
            }
            if !made.is_none() {
                self.this = made;
                return made;
            }
        }
        out
    }

    /// `new` makes objects of these classes.
    fn made(&mut self, target: Val) {
        for &t in target.objs() {
            if let Thing::Func(t) = self.h.thing(t)
                && !self.h.frozen
                && !self.h.info(t).made
            {
                self.h.info_mut(t).made = true;
                self.h.changed = true;
            }
        }
    }

    /// `new` of a built-in.
    fn make(&mut self, row: u16, args: &Args) -> Val {
        let site = self.site();
        let b = self.h.builtin(row);
        if b.owner != Owner::Global {
            return Val::of(ANY);
        }
        if let Some(array) = Heap::typed(b.name) {
            let numeric_len = args.list.len() == 1
                && args.rest.is_none()
                && args.get(0).has(NUMBER)
                && !args.get(0).has(ANY | (KINDS & !NUMBER))
                && args.get(0).objs().is_empty();
            let o = if b.name == "Uint32Array" && numeric_len {
                let o = self.h.obj(Thing::Typed(Some(site), WIDE, ViewSet::UINT32));
                let c = self.h.field(o, name::ELEMENT);
                self.h.write_bounded(c, Val::of(INT), Bound::of(0));
                o
            } else {
                self.h.obj(array)
            };
            if numeric_len {
                self.h.note_len_bound(o, args.bound(0));
            }
            return Val::object(o);
        }
        match b.name {
            "Array" => {
                let o = self.h.obj(Thing::Array(site));
                if args.list.len() == 1 && args.rest.is_none() {
                    self.h.items(o, |a| {
                        a.holes = true;
                        a.empty = true;
                    });
                } else if args.is_empty() {
                    self.h.items(o, |a| a.empty = true);
                } else {
                    for (i, &v) in args.list.iter().enumerate() {
                        self.h.store_element(o, Some(i as u32), v);
                    }
                }
                Val::object(o)
            }
            "Map" | "WeakMap" => {
                let o = self.h.obj(Thing::Map(site));
                if !args.is_empty() {
                    let items = self.elements(args.get(0));
                    let (k, v) = self.key_value(items);
                    let c = self.h.field(o, name::KEY);
                    self.h.write(c, k);
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write(c, v);
                }
                Val::object(o)
            }
            "Set" | "WeakSet" => {
                let o = self.h.obj(Thing::Set(site));
                if !args.is_empty() {
                    let v = self.elements(args.get(0));
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write(c, v);
                }
                Val::object(o)
            }
            "Promise" => {
                let o = self.h.obj(Thing::Promise(site));
                let resolve = self.h.val(Thing::Resolve(o));
                self.call(
                    args.get(0),
                    Val::of(UNDEFINED),
                    &Args::of(&[resolve, Val::of(ANY)]),
                );
                Val::object(o)
            }
            "RegExp" => self.h.val(Thing::RegExp),
            _ => Val::of(ANY | OBJECT),
        }
    }

    /// The first two places of the pairs in `items`.
    fn key_value(&mut self, items: Val) -> (Val, Val) {
        let (mut k, mut v) = (Val::NONE, Val::NONE);
        for &o in items.objs() {
            let (a, b) = match self.h.thing(o) {
                Thing::Array(_) => (self.h.place(o, 0), self.h.place(o, 1)),
                Thing::Entry(m) => (self.h.pair(m, 0), self.h.pair(m, 1)),
                _ => (Val::of(ANY), Val::of(ANY)),
            };
            k = k.join(a);
            v = v.join(b);
        }
        if items.has(ANY | OBJECT | MANY) {
            k = k.join(Val::of(ANY));
            v = v.join(Val::of(ANY));
        }
        (k, v)
    }

    /// What `await v` gives.
    fn settled(&mut self, v: Val) -> Val {
        let mut out = v.kinds();
        for &o in v.objs() {
            let x = match self.h.thing(o) {
                Thing::Promise(_) => self.h.element(o, name::VALUE),
                _ => Val::object(o),
            };
            out = out.join(x);
        }
        out
    }

    /// The elements of the receiver of a built-in function.
    fn receiver(&mut self, this: Val) -> Val {
        let mut out = Val::NONE;
        for &o in this.objs() {
            let v = match self.h.thing(o) {
                Thing::Typed(site, bits, _) => self.h.typed_element(o, site, bits),
                Thing::Array(_) | Thing::Map(_) | Thing::Set(_) => self.h.element(o, name::ELEMENT),
                Thing::Entry(m) => self.h.pair(m, 255),
                _ => Val::of(ANY),
            };
            out = out.join(v);
        }
        if this.has(ANY | OBJECT | MANY) {
            out = out.join(Val::of(ANY));
        }
        out
    }

    /// A call of a row of `builtins.rs`.
    fn builtin(&mut self, row: u16, this: Val, args: &Args) -> Val {
        if self.nested == NESTED {
            return Val::of(ANY);
        }
        self.nested += 1;
        let v = self.row(row, this, args);
        self.nested -= 1;
        v
    }

    fn row(&mut self, row: u16, this: Val, args: &Args) -> Val {
        let b = self.h.builtin(row);
        let site = self.site();
        let mut from_call = Val::NONE;
        match b.does {
            Does::Nothing => {
                if b.owner == Owner::Typed && b.name == "set" {
                    let src = args.get(0).used();
                    let mut v = if !src.only_objs() || src.has(ANY) {
                        Val::of(WIDE)
                    } else {
                        Val::NONE
                    };
                    for &s in src.objs() {
                        let elem = match self.h.thing(s) {
                            Thing::Array(_) if !self.h.items_of(s).holes => {
                                self.h.element(s, name::ELEMENT)
                            }
                            Thing::Typed(site, bits, _) => self.h.typed_element(s, site, bits),
                            // Holey arrays and array-like objects may read prototype/exotic values.
                            _ => Val::of(WIDE),
                        };
                        v = v.join(elem);
                    }
                    let w = uint32_elem(v);
                    for &o in this.objs() {
                        if matches!(self.h.thing(o), Thing::Typed(Some(_), _, ViewSet::UINT32)) {
                            let c = self.h.field(o, name::ELEMENT);
                            self.h.write(c, w);
                        }
                    }
                }
            }
            Does::Adds | Does::AddsFrom(_) => {
                let skip = match b.does {
                    Does::AddsFrom(n) => usize::from(n),
                    _ => 0,
                };
                // `fill(value, start, end)` stores its first argument only.
                let (list, bounds) = if b.name == "fill" {
                    (
                        args.list.get(..1).unwrap_or_default(),
                        args.bounds.get(..1).unwrap_or_default(),
                    )
                } else {
                    (
                        args.list.get(skip..).unwrap_or_default(),
                        args.bounds.get(skip..).unwrap_or_default(),
                    )
                };
                let sub = Args {
                    list: list.to_vec(),
                    bounds: bounds.to_vec(),
                    rest: args.rest,
                };
                let v = sub.all();
                let vb = sub.all_bound();
                for &o in this.objs() {
                    match self.h.thing(o) {
                        Thing::Typed(Some(_), _, ViewSet::UINT32) => {
                            let c = self.h.field(o, name::ELEMENT);
                            self.h.write_bounded(c, uint32_elem(v), vb);
                        }
                        Thing::Typed(..) => {}
                        _ => {
                            self.h.store_element_bounded(o, None, v, vb);
                            self.h.items(o, |a| a.filled = true);
                            self.small(o, v);
                        }
                    }
                }
            }
            Does::Sets => {
                for &o in this.objs() {
                    let c = self.h.field(o, name::KEY);
                    self.h.write(c, args.get(0));
                    let c = self.h.field(o, name::ELEMENT);
                    self.h.write(c, args.get(1));
                }
            }
            Does::Each | Does::Compare | Does::Fold => {
                let e = self.receiver(this);
                let key = self.keys(this);
                let f = args.get(0);
                if b.does == Does::Fold {
                    // The accumulator is the start value and what the callback gives.
                    let start = if args.list.len() > 1 { args.get(1) } else { e };
                    let back = self.returns(f);
                    let a = start.join(back);
                    // `(sum, x) => sum + x`: a sum over the array.
                    let sums = f.objs().iter().any(|&o| match self.h.thing(o) {
                        Thing::Func(f) => self.h.info(f).sums,
                        _ => false,
                    });
                    let a = if a.has(NUMBER) && sums {
                        a.with(VARIES | WIDE)
                    } else {
                        a
                    };
                    from_call = self.call(f, Val::of(UNDEFINED), &Args::of(&[a, e, key, this]));
                    from_call = start.join(at_head(from_call));
                } else if !args.is_empty() {
                    let list = if b.does == Does::Compare {
                        vec![e, e]
                    } else {
                        vec![e, key, this]
                    };
                    from_call = self.call(f, Val::of(UNDEFINED), &Args::of(&list));
                }
            }
            Does::Then => {
                let v = self.settled(this);
                from_call = self.call(args.get(0), Val::of(UNDEFINED), &Args::of(&[v]));
                self.escape(args);
            }
            Does::Calls | Does::Applies => {
                let rest = if b.does == Does::Calls {
                    Args {
                        list: args.list.get(1..).unwrap_or_default().to_vec(),
                        bounds: args.bounds.get(1..).unwrap_or_default().to_vec(),
                        rest: args.rest,
                    }
                } else {
                    let list = args.get(1);
                    if list.has(UNDEFINED | NULL) && list.objs().is_empty() {
                        Args::default()
                    } else {
                        self.spread(vec![list], Vec::new(), true)
                    }
                };
                return self.call(this, args.get(0), &rest);
            }
        }
        match b.gives {
            Gives::Is(bits) => {
                if b.owner == Owner::Global || b.owner == Owner::Object {
                    self.escape(args);
                }
                let v = Val::of(bits);
                if v.has(NUMBER) { v.with(VARIES) } else { v }
            }
            Gives::Whole => {
                let v = args.get(0).used();
                let neg = if v.has(NEG | ANY) || !v.has(NUMBER) {
                    NEG
                } else {
                    0
                };
                if v.has(FRACTION | WIDE) || !v.has(NUMBER) {
                    // A whole number: most are indices and counts.
                    Val::of(INT | VARIES | neg)
                } else {
                    Val::of(v.bits & (NUMBER | NEG) | VARIES | neg)
                }
            }
            Gives::Same => {
                // `Math.abs`: result is non-negative (or NaN, still FRACTION); `abs(i32::MIN)` leaves int32.
                let v = args.get(0).used();
                let n = numbers(v);
                let bits = if n & (FULL | NEG) == (FULL | NEG) {
                    (n & !NEG) | WIDE
                } else {
                    n & !NEG
                };
                Val::of(bits | VARIES)
            }
            Gives::OneOf => {
                let v = args.all().used();
                Val::of(numbers(v) | VARIES)
            }
            Gives::This => this,
            Gives::Element => self.receiver(this).with(UNDEFINED),
            Gives::Copy => {
                let mut e = self.receiver(this);
                if b.name == "concat" {
                    for &v in &args.list {
                        let x = if v.objs().is_empty() {
                            v
                        } else {
                            self.receiver(v)
                        };
                        e = e.join(x);
                    }
                }
                self.array(site, e)
            }
            Gives::Strings => self.h.strings(site),
            Gives::Mapped => {
                let e = if b.name == "flatMap" {
                    self.receiver(from_call)
                } else {
                    from_call
                };
                self.array(site, e)
            }
            Gives::Folded => from_call,
            Gives::List => {
                let e = args.all();
                self.array(site, e)
            }
            Gives::FromIterable => {
                let source = args.get(0);
                let known = source.objs().iter().any(|&o| {
                    !matches!(self.h.thing(o), Thing::Literal(_) | Thing::Inst(_))
                        || self.h.own(o, name::ITERATOR).is_some()
                });
                let mut e = if known || source.has(STRING) {
                    self.elements(source)
                } else {
                    Val::of(UNDEFINED)
                };
                if args.list.len() > 1 {
                    let list = Args::of(&[e, Val::of(INT | VARIES)]);
                    e = self.call(args.get(1), Val::of(UNDEFINED), &list);
                }
                self.array(site, e)
            }
            Gives::Value => self.receiver(this).with(UNDEFINED),
            Gives::Keys | Gives::Values | Gives::Entries => {
                let over = match b.gives {
                    Gives::Keys => Over::Keys,
                    Gives::Values => Over::Values,
                    _ => Over::Entries,
                };
                let mut out = Val::NONE;
                for &o in this.objs() {
                    let v = self.h.val(Thing::Iterator(o, over));
                    out = out.join(v);
                }
                if out.is_none() { Val::of(ANY) } else { out }
            }
            Gives::Promise => {
                let v = if b.does == Does::Then {
                    from_call
                } else {
                    args.get(0)
                };
                self.promise(site, v)
            }
            Gives::AllPromises => {
                let e = self.elements(args.get(0));
                let e = self.settled(e);
                let list = self.array(site, e);
                self.promise(site, list)
            }
            Gives::First => args.get(0),
            Gives::FieldValues => {
                let source = args.get(0);
                let mut e = Val::NONE;
                for &o in source.objs() {
                    for n in self.h.names_of(o).into_iter().take(COPIED) {
                        let v = self.h.load(o, n);
                        e = e.join(v);
                    }
                }
                let e = if e.is_none() { Val::of(ANY) } else { e };
                self.array(site, e)
            }
        }
    }

    /// What a callback gave in the lines before.
    fn returns(&self, f: Val) -> Val {
        f.objs()
            .iter()
            .fold(Val::NONE, |v, &o| match self.h.thing(o) {
                Thing::Func(f) => v.join(at_head(self.h.read(self.h.info(f).base + RETURN))),
                _ => v,
            })
    }

    fn keys(&mut self, this: Val) -> Val {
        this.objs().iter().fold(Val::NONE, |v, &o| {
            v.join(match self.h.thing(o) {
                Thing::Map(_) => self.h.element(o, name::KEY),
                Thing::Set(_) => self.h.element(o, name::ELEMENT),
                _ => Val::of(INT | VARIES),
            })
        })
    }

    /// An array gets `v`: with an int32 the array starts as one of int32 values.
    fn small(&mut self, o: Obj, v: Val) {
        if v.has(INT32) {
            self.h.items(o, |a| a.ints = true);
        }
    }

    fn array(&mut self, site: Site, e: Val) -> Val {
        let o = self.h.obj(Thing::Array(site));
        self.h.store_element(o, None, e);
        self.h.items(o, |a| a.filled = true);
        self.small(o, e);
        Val::object(o)
    }

    fn promise(&mut self, site: Site, v: Val) -> Val {
        let v = self.settled(v);
        let o = self.h.obj(Thing::Promise(site));
        let c = self.h.field(o, name::VALUE);
        self.h.write(c, v);
        Val::object(o)
    }

    // ---- runtime functions ----------------------------------------------------------------------

    fn runtime(&mut self, id: Option<RuntimeId>, args: &[Val]) {
        use RuntimeId as R;
        let arg = |i: usize| args.get(i).copied().unwrap_or_default();
        let func = |h: &Heap, v: Val| match v.objs() {
            [o] => match h.thing(*o) {
                Thing::Func(f) => Some(f),
                _ => None,
            },
            _ => None,
        };
        let mut out = Val::of(ANY);
        match id {
            Some(R::DefineClass) => {
                if let Some(f) = func(self.h, arg(0)) {
                    let proto = self.h.obj(Thing::Proto(f));
                    if !self.h.frozen {
                        self.h.obj(Thing::Inst(f));
                        if let Some(up) = func(self.h, arg(1))
                            && !self.h.info(up).below.contains(&f)
                        {
                            self.h.info_mut(up).below.push(f);
                            self.h.changed = true;
                        }
                        let info = self.h.info_mut(f);
                        info.home = proto;
                        let old = info.heritage;
                        info.heritage = old.join(arg(1));
                        let has = info.has_heritage || !arg(1).is_none();
                        if info.heritage != old || has != info.has_heritage {
                            info.has_heritage = has;
                            self.h.changed = true;
                        }
                    }
                    out = Val::object(proto);
                }
            }
            Some(R::DefineClassMethod) => {
                if let ([home], Some(f)) = (arg(0).objs(), func(self.h, arg(2))) {
                    if !self.h.frozen {
                        self.h.info_mut(f).home = *home;
                    }
                    if let Some(n) = self.key(arg(1)) {
                        let when = self.when();
                        self.h.store(*home, n, arg(2), when, (self.f, self.at));
                    }
                }
            }
            Some(R::DefineClassAccessor | R::DefineAccessorInLiteral) => {
                if let [home] = arg(0).objs() {
                    let a = Accessor {
                        getter: func(self.h, arg(2)),
                        setter: func(self.h, arg(3)),
                    };
                    for f in [a.getter, a.setter].into_iter().flatten() {
                        if !self.h.frozen {
                            self.h.info_mut(f).home = *home;
                        }
                    }
                    if let Some(n) = self.key(arg(1)) {
                        let (when, at) = (self.when(), self.site());
                        self.h.define_accessor(*home, n, a, when, at);
                    }
                }
            }
            Some(R::SetHomeObject) => {
                if let ([home], Some(f)) = (arg(1).objs(), func(self.h, arg(0)))
                    && !self.h.frozen
                {
                    self.h.info_mut(f).home = *home;
                }
                out = arg(0);
            }
            Some(R::GetHomeObject) => {
                out = func(self.h, arg(0))
                    .map(|f| self.h.info(f).home)
                    .filter(|&h| h != 0)
                    .map_or(Val::of(ANY), Val::object);
            }
            Some(R::SetClassFieldsInitializer) => {
                if let (Some(c), Some(init)) = (func(self.h, arg(0)), func(self.h, arg(1)))
                    && self.h.info(c).fields != Some(init)
                    && !self.h.frozen
                {
                    let home = self.h.obj(Thing::Proto(c));
                    self.h.info_mut(c).fields = Some(init);
                    self.h.info_mut(init).home = home;
                    self.h.changed = true;
                }
            }
            Some(R::RunClassFieldsInitializer) => {
                if let Some(c) = func(self.h, arg(0))
                    && let Some(init) = self.h.info(c).fields
                {
                    self.h.reach(init);
                    let base = self.h.info(init).base;
                    self.h.write(base + THIS, arg(1));
                    let when = self.when();
                    self.events.push(Event::Run {
                        f: init,
                        when,
                        parent: false,
                    });
                }
            }
            Some(R::InitializeGlobal) => {
                if let Some(n) = arg(0).name() {
                    let c = self.h.global(n);
                    self.h.write(c, arg(1));
                }
            }
            Some(R::CreatePrivateName) => {
                if let Some(n) = arg(0).name() {
                    out = self.h.val(Thing::Private(self.u, n));
                }
            }
            Some(R::CreateIterResultObject) => {
                let base = self.h.info(self.f).base;
                self.h.write(base + YIELD, arg(0));
                self.awaited = self.h.read(base + SENT);
                if self.awaited.is_none() {
                    self.awaited = Val::of(UNDEFINED);
                }
            }
            Some(R::AsyncFunctionAwait | R::AsyncGeneratorAwait) => {
                self.awaited = self.settled(arg(1));
            }
            Some(R::AsyncFunctionResolve) => {
                let v = self.settled(arg(1));
                let p = self.h.obj(Thing::Promise((self.f, ASYNC)));
                let c = self.h.field(p, name::VALUE);
                self.h.write(c, v);
                out = Val::object(p);
            }
            Some(R::SetFunctionName) => out = arg(0),
            Some(R::CopyDataProperties) => {
                if let [o] = arg(0).objs() {
                    self.copy(arg(1), *o);
                }
            }
            Some(R::ResolvePossiblyDirectEval) => out = arg(0),
            Some(R::StoreToSuper) => out = arg(3),
            _ => {
                if id.is_some_and(|id| id.info().name.starts_with("Throw")) {
                    self.live = false;
                }
            }
        }
        self.acc = out;
    }
}

#[allow(clippy::too_many_arguments)]
fn set_room_with(
    room: &mut Room,
    flat: bool,
    i: usize,
    v: Val,
    bound: Bound,
    tight: bool,
    expr: Expr,
    origin: Option<(u32, u32)>,
    delta: Option<SelfDelta>,
) {
    let old = room.regs[i];
    let old_b = room.bounds[i];
    room.tight[i] = tight;
    room.exprs[i] = expr;
    room.origin[i] = origin.filter(|&(o, ver)| o as usize != i && room.ver[o as usize] == ver);
    room.deltas[i] = delta;
    room.ver[i] = room.next_id;
    room.next_id = room.next_id.wrapping_add(1);
    if flat {
        room.regs[i] = old.join(v);
        room.bounds[i] = old_b.join(bound);
        return;
    }
    room.log.push((i as u32, old, old_b));
    room.regs[i] = v;
    room.bounds[i] = bound;
}

/// Element value written into a tracked `Uint32Array(n)`: preserves `v` (including `SUM` and cell
/// provenance so repeated self-accumulations widen) only when every possible input is a non-negative
/// small integer, otherwise widens to `WIDE`.
fn uint32_elem(v: Val) -> Val {
    if v.objs().is_empty() && v.has(INT) && !v.has((KINDS & !INT) | ANY | NEG) {
        v
    } else {
        Val::of(WIDE)
    }
}

/// The number kinds of the result of a function that gives one of its arguments back.
fn numbers(v: Val) -> u32 {
    let unknown = if v.has(ANY) || !v.has(NUMBER) {
        FRACTION | NEG
    } else {
        0
    };
    v.bits & (NUMBER | NEG) | unknown
}

/// `target` is the `new.target` of this function: the line is `super()`.
fn is_super(w: &Walk<'_, '_>, target: Val) -> bool {
    let own = w.h.read(w.h.info(w.f).base + TARGET);
    target.objs() == own.objs()
}

/// Code outside of the program may call `f` (rule W6).
pub(crate) fn escape(h: &mut Heap, f: Fun) {
    if h.frozen || h.info(f).escaped {
        return;
    }
    h.info_mut(f).escaped = true;
    h.changed = true;
    h.reach(f);
    for i in 0..h.info(f).params {
        if let Some(c) = h.param(f, i) {
            h.write(c, Val::of(ANY));
        }
    }
}
