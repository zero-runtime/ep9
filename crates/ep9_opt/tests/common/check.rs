//! Compares the graph of a JS function with the small T0 (`t0.rs`), in every way in which the graph can
//! leave.
//!
//! ```text
//!  train   T0 runs the function on the training arguments ──> facts
//!  graph   cfg, build, passes; `verify` after each of them
//!  for each list of arguments, the graph gives what T0 gives (result, log, all cells):
//!     as it is ; with each guard made to fail
//!     from the graph with a leave at each instruction
//!     from the graph with each feedback slot exited, and with all of them
//! ```
//!
//! Each run is two runs of the evaluator: with the sync plan, and with a bad Value in each slot that is
//! not in the state of a safepoint. The two do not go together: the plan counts on a slot that keeps a
//! constant while its register is dead (rule S3 of `pass::sync`).

use ep9_bytecode::VerifiedUnit;
use ep9_facts::ElementsKind;
use ep9_opt::ir::Graph;
use ep9_opt::ir::eval::Options;
use ep9_opt::ir::verify::verify_all;
use ep9_opt::pass::sync::SyncPlan;
use ep9_opt::pass::{self, Passed};
use ep9_opt::request::TestControls;
use ep9_opt::{CompileRequest, Refusal, build, cfg};

use super::t0::{Cell, Out, T0};
use super::{V, request};

/// An argument.
#[derive(Clone, Copy, Debug)]
pub enum A {
    /// A number.
    N(f64),
    /// A string.
    S(&'static str),
    /// `undefined`.
    U,
    /// `null`.
    Null,
    /// A boolean.
    B(bool),
    /// An array of numbers.
    L(&'static [f64]),
    /// An array of a kind; `Hole` is a hole.
    K(ElementsKind, &'static [A]),
    /// A frozen array of numbers.
    Frozen(&'static [f64]),
    /// An object.
    O(&'static [(&'static str, A)]),
    /// A hole of an array.
    Hole,
    /// A native function, by its name.
    F(&'static str),
}

impl A {
    /// The Value, in the world of `t`.
    pub fn make(self, t: &mut T0<'_>) -> u64 {
        match self {
            A::N(d) => V.number(d),
            A::S(s) => t.text(s),
            A::U => V.undefined,
            A::Null => V.null,
            A::B(b) => V.boolean(b),
            A::Hole => V.hole,
            A::F(name) => T0::native(name).expect("a native function"),
            A::L(items) => t.numbers(items),
            A::K(kind, items) => {
                let items: Vec<u64> = items.iter().map(|&i| i.make(t)).collect();
                t.array(kind, &items)
            }
            A::Frozen(items) => {
                let items = items.iter().map(|&d| Some(V.number(d))).collect();
                t.add(Cell::Array {
                    kind: ElementsKind::PackedElements,
                    frozen: true,
                    items,
                })
            }
            A::O(fields) => {
                let fields: Vec<(&str, u64)> =
                    fields.iter().map(|&(k, v)| (k, v.make(t))).collect();
                t.object(&fields)
            }
        }
    }
}

/// A function with the facts of its training.
pub struct Trained<'a> {
    /// The source.
    pub src: &'a str,
    /// T0 with the feedback.
    pub t0: T0<'a>,
    unit: &'a VerifiedUnit,
    function: u32,
}

/// What a run gives: the result, the log and the cells. The strings are not in the cells: a repeated
/// instruction can make one more.
pub type End = (Out, Vec<String>, Vec<String>);

/// What T0 gives for the arguments.
pub struct Right<'a> {
    /// The arguments.
    pub args: &'a [A],
    /// The end of T0.
    pub end: End,
}

/// Runs `f` on function `function` of `src` after training on `train`.
pub fn trained<R>(
    src: &str,
    function: u32,
    train: &[&[A]],
    f: impl FnOnce(&Trained<'_>) -> R,
) -> R {
    trained_unit(src, &super::unit(src), function, train, f)
}

/// The same for a unit that is made by hand; `src` is its name in a message.
pub fn trained_unit<R>(
    src: &str,
    unit: &VerifiedUnit,
    function: u32,
    train: &[&[A]],
    f: impl FnOnce(&Trained<'_>) -> R,
) -> R {
    let mut t0 = T0::new(unit, function);
    for args in train {
        let args: Vec<u64> = args.iter().map(|a| a.make(&mut t0)).collect();
        t0.call(&args);
    }
    f(&Trained {
        src,
        t0,
        unit,
        function,
    })
}

impl<'a> Trained<'a> {
    /// Calls `f` with a request that `change` can change.
    pub fn with<R>(
        &self,
        change: impl FnOnce(&mut CompileRequest<'_>),
        f: impl FnOnce(&CompileRequest<'_>) -> R,
    ) -> R {
        let facts = self.t0.facts();
        let function = &self.unit.unit().functions[self.function as usize];
        let mut req = request(self.function, function, &facts);
        req.force = true;
        change(&mut req);
        f(&req)
    }

    /// The graph after the passes. It has the same text when it is built again.
    pub fn graph(&self) -> (Graph, Passed) {
        self.with(
            |_| (),
            |req| {
                let (g, passed) = self.compile(req);
                assert_eq!(g.to_string(), self.compile(req).0.to_string());
                (g, passed)
            },
        )
    }

    /// The graph for `req`, with `verify` after each pass.
    pub fn compile(&self, req: &CompileRequest<'_>) -> (Graph, Passed) {
        let make = || -> Result<(Graph, Passed), Refusal> {
            let cfg = cfg::build(req)?;
            let mut g = build::build(req, &cfg)?;
            let good = |g: &Graph, when: &str| {
                let bad = verify_all(g);
                assert!(bad.is_empty(), "{} {when}: {}\n{g}", self.src, bad[0]);
            };
            good(&g, "after build");
            pass::repr::run(&mut g)?;
            good(&g, "after repr");
            pass::hoist::run(&mut g)?;
            good(&g, "after hoist");
            pass::dce::run(&mut g);
            good(&g, "after dce");
            let passed = pass::prepare(&g)?;
            Ok((g, passed))
        };
        make().unwrap_or_else(|r| panic!("{}: {r:?}", self.src))
    }

    /// The end of `run` on `args`, in a new world.
    pub fn end(&self, args: &[A], run: impl FnOnce(&mut T0<'a>, &[u64]) -> Out) -> End {
        let mut t = self.t0.fresh();
        let args: Vec<u64> = args.iter().map(|a| a.make(&mut t)).collect();
        let out = run(&mut t, &args);
        let mut cells = t.world();
        cells.retain(|s| !s.starts_with('"'));
        (out, t.log, cells)
    }

    /// What T0 gives for `args`.
    pub fn right<'b>(&self, args: &'b [A]) -> Right<'b> {
        let end = self.end(args, |t, args| t.call(args));
        Right { args, end }
    }

    /// The end of the graph, which must be the one of T0.
    pub fn same(
        &self,
        g: &Graph,
        plan: &SyncPlan,
        right: &Right<'_>,
        fail_guard: Option<u32>,
        what: &dyn Fn() -> String,
    ) {
        for sync in [Some(plan), None] {
            let options = Options {
                fail_guard,
                poison: sync.is_none(),
                sync,
                ..Options::default()
            };
            let end = self.end(right.args, |t, args| t.graph(g, args, options));
            assert!(
                end == right.end,
                "{} {:?} {}\n{end:?}\n{:?}\n{g}",
                self.src,
                right.args,
                what(),
                right.end,
            );
        }
    }

    /// Every way to leave, for each list of arguments.
    pub fn check(&self, runs: &[&[A]]) {
        self.sample(runs, 1);
    }

    /// Each `stride`th way to leave, for each list of arguments.
    pub fn sample(&self, runs: &[&[A]], stride: usize) {
        let rights: Vec<Right<'_>> = runs.iter().map(|args| self.right(args)).collect();
        let (g, passed) = self.graph();
        for right in &rights {
            self.same(&g, &passed.sync, right, None, &String::new);
            for k in (0..g.guards().len() as u32).step_by(stride) {
                self.same(&g, &passed.sync, right, Some(k), &|| format!("guard {k}"));
            }
        }
        let (offsets, slots) = self.with(
            |_| (),
            |req| {
                let cfg = cfg::build(req).expect("blocks");
                let offsets: Vec<u32> = cfg.insns.iter().map(|x| x.offset).collect();
                (offsets, req.slot_kinds.len() as u32)
            },
        );
        for bc in offsets.into_iter().step_by(stride) {
            let leave = |req: &mut CompileRequest<'_>| {
                req.tests = TestControls {
                    leave_at: Some(bc),
                    ..TestControls::OFF
                };
            };
            let (g, passed) = self.with(leave, |req| self.compile(req));
            for right in &rights {
                self.same(&g, &passed.sync, right, None, &|| format!("leave at {bc}"));
            }
        }
        let all: Vec<u32> = (0..slots).collect();
        for exited in all.chunks(1).step_by(stride).chain([&all[..]]) {
            let (g, passed) = self.with(
                |_| (),
                |req| {
                    let req = CompileRequest { exited, ..*req };
                    self.compile(&req)
                },
            );
            for right in &rights {
                self.same(&g, &passed.sync, right, None, &|| {
                    format!("exited {exited:?}")
                });
            }
        }
    }
}

/// Trains `src` on `train` and checks it on `train` and on `more`.
pub fn check(src: &str, train: &[&[A]], more: &[&[A]]) {
    trained(src, 1, train, |t| {
        t.check(train);
        t.check(more);
    });
}
