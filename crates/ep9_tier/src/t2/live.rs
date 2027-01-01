//! The live ids of a compile (`ep9_opt::LiveIds`): what the inline caches of the function and of the small
//! functions that it calls say in this isolate, in the words of `ep9_opt`.
//!
//! ```text
//! f ──TierCx::live_rows──> rows, calls ──small functions──> their rows, calls ──...──> at most DEEP, MOST
//!                            │                                   │
//!                            └──────── one table of cells ───────┘
//! ```

use std::collections::VecDeque;

use ep9_facts::FactSnapshot;
use ep9_opt::build::leaf::{DEEP, MOST as LENGTH};
use ep9_opt::request::{
    Callee, Inlinee, LiveAccess, LiveCall, LiveCase, LiveHolder, LiveIds, LiveMethod, MathFn,
};
use ep9_vm::layout;
use ep9_vm::tier::{self, FunctionRef, LiveCells, LiveRows, TargetIs, TierCx};

/// The most functions of one compile beside its own.
const MOST: usize = 32;

/// One function of a compile: the first is its own, the others are the inlinees.
pub(super) struct Part<'t> {
    f: FunctionRef<'t>,
    pub(super) facts: FactSnapshot,
    pub(super) exited: Vec<u32>,
    pub(super) live: LiveIds,
}

impl Part<'_> {
    pub(super) fn inlinee(&self) -> Inlinee<'_> {
        Inlinee {
            function: self.f.function_id(),
            bytecode: self.f.bytecode(),
            handlers: self.f.handlers(),
            constants: self.f.constants(),
            slot_kinds: self.f.slot_kinds(),
            register_count: self.f.register_count(),
            parameter_count: self.f.parameter_count(),
            flags: self.f.flags(),
            facts: &self.facts,
            exited: &self.exited,
            live: &self.live,
        }
    }
}

/// True if the body of `f` can be a leaf: `ep9_opt` looks closer.
fn small(f: FunctionRef<'_>) -> bool {
    let never = layout::FI_FLAG_GENERATOR
        | layout::FI_FLAG_ASYNC
        | layout::FI_FLAG_ASYNC_GENERATOR
        | layout::FI_FLAG_CLASS_CONSTRUCTOR;
    f.flags() & never == 0 && f.handlers().is_empty() && f.instructions().nth(LENGTH).is_none()
}

/// The functions that wait for their rows: each with a cell that is a closure of it, and how deep it is.
struct Bodies<'t> {
    all: Vec<(FunctionRef<'t>, u32, usize)>,
    next: VecDeque<usize>,
}

impl<'t> Bodies<'t> {
    /// The index of the inlinee `f`, called at the depth `deep`.
    fn index(&mut self, f: FunctionRef<'t>, closure: u32, deep: usize) -> Option<u32> {
        if let Some(i) = self.all.iter().position(|b| b.0.id() == f.id()) {
            return Some(i as u32);
        }
        if deep > DEEP || self.all.len() >= MOST || !small(f) {
            return None;
        }
        self.all.push((f, closure, deep));
        self.next.push_back(self.all.len() - 1);
        Some(self.all.len() as u32 - 1)
    }

    fn callee(&mut self, is: TargetIs<'t>, closure: u32, deep: usize) -> Option<Callee> {
        match is {
            TargetIs::Builtin("math", name) => {
                let f = MathFn::ALL.iter().find(|f| f.0 == name)?;
                Some(Callee::Math(f.1))
            }
            TargetIs::Builtin("number", "parseInt") => Some(Callee::ParseInt),
            TargetIs::Builtin(..) => None,
            TargetIs::Function(f) => self.index(f, closure, deep).map(Callee::Body),
        }
    }

    /// `rows` in the words of `ep9_opt`; the functions that they name are at the depth `deep`.
    fn ids(&mut self, rows: LiveRows<'t>, deep: usize) -> LiveIds {
        use tier::LiveAccess as A;
        let access = |s: &mut Self, a: A<'t>| {
            Some(match a {
                A::Own => LiveAccess::Own,
                A::Proto { holder, valid } => LiveAccess::Proto { holder, valid },
                A::Missing { valid } => LiveAccess::Missing { valid },
                A::Add { to, valid } => LiveAccess::Add { to, valid },
                A::Accessor {
                    holder,
                    valid,
                    pair,
                    function,
                    body,
                } => LiveAccess::Accessor {
                    chain: Some((holder, valid)),
                    pair,
                    body: s.index(body, function, deep)?,
                },
                A::StringLength => LiveAccess::StringLength,
                A::Lexical => LiveAccess::Lexical,
                A::Global { lexical } => LiveAccess::Global { lexical },
            })
        };
        let mut ids = LiveIds::default();
        for r in rows.cases {
            // A row that is not there makes its site generic.
            let Some(access) = access(self, r.access) else {
                continue;
            };
            ids.cases.push(LiveCase {
                slot: r.slot,
                case: r.case,
                shape_id: r.shape_id,
                handler: r.handler,
                access,
            });
        }
        for c in rows.calls {
            if let Some(is) = self.callee(c.is, c.callee, deep) {
                let (slot, callee) = (c.slot, c.callee);
                ids.calls.push(LiveCall { slot, callee, is });
            }
        }
        for (handler, m) in rows.methods {
            if let Some(is) = self.callee(m.is, m.callee, deep) {
                ids.methods.push(LiveMethod {
                    holder: m.slot,
                    handler,
                    callee: m.callee,
                    is,
                });
            }
        }
        ids
    }
}

/// The function `f` and its inlinees; `None` if it is of no unit. `exited`: the slots of a function with no
/// check.
pub(super) fn parts<'t>(
    cx: &TierCx<'_>,
    f: FunctionRef<'t>,
    exited: impl Fn(FunctionRef<'t>) -> Vec<u32>,
    cells: &mut LiveCells,
) -> Option<Vec<Part<'t>>> {
    let mut bodies = Bodies {
        all: Vec::new(),
        next: VecDeque::new(),
    };
    let facts = cx.facts(f)?;
    let rows = cx.live_rows(f, None, &facts, cells);
    let live = bodies.ids(rows, 1);
    let mut out = vec![Part {
        f,
        facts,
        exited: exited(f),
        live,
    }];
    // The indices come in the order of the queue.
    while let Some(i) = bodies.next.pop_front() {
        let (f, closure, deep) = bodies.all[i];
        let facts = cx.facts(f)?;
        let rows = cx.live_rows(f, Some(closure), &facts, cells);
        let live = bodies.ids(rows, deep + 1);
        out.push(Part {
            f,
            facts,
            exited: exited(f),
            live,
        });
    }
    // One table for all of them (rule L2 of `Inlinee`): `ep9_opt` reads the one of the request.
    let all = cells.cells().iter().map(|&cell| LiveHolder {
        slot: 0,
        case: 0,
        cell,
    });
    out[0].live.holders = all.collect();
    Some(out)
}
