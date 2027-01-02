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

use ep9_bytecode::{Function, FunctionFlags, FunctionKind, VerifiedUnit};
use ep9_facts::ElementsKind;
use ep9_opt::ir::Graph;
use ep9_opt::ir::eval::Options;
use ep9_opt::ir::verify::verify_all;
use ep9_opt::pass::sync::SyncPlan;
use ep9_opt::pass::{self, Passed};
use ep9_opt::request::{Inlinee, Target, TestControls};
use ep9_opt::{CompileRequest, Refusal, build, cfg};

use super::t0::{Cell, Out, T0};
use super::{LAYOUT, V, request};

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
    /// An object with no prototype.
    O(&'static [(&'static str, A)]),
    /// An object with the first prototype of the world.
    P(&'static [(&'static str, A)]),
    /// An object with the second one, which is the prototype of the first one.
    Q(&'static [(&'static str, A)]),
    /// An object with the third one, for a script that has a function `top_..`.
    R(&'static [(&'static str, A)]),
    /// A hole of an array.
    Hole,
    /// A function of the world, by its name: a global, or one of `Math`.
    F(&'static str),
    /// The pair of the accessor with this name: as a field it is the accessor. 9 if the script has none.
    Acc(&'static str),
    /// The first prototype of the world.
    Proto,
    /// A symbol.
    Symbol,
    /// A BigInt with this number of digits.
    Big(u32),
    /// The same Value as this argument, which comes before it.
    Same(usize),
}

/// The Values of a list of arguments.
pub fn values(args: &[A], t: &mut T0<'_>) -> Vec<u64> {
    let mut out = Vec::new();
    for a in args {
        let v = match *a {
            A::Same(i) => out[i],
            a => a.make(t),
        };
        out.push(v);
    }
    out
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
            A::F(name) => t.function(name).expect("a function"),
            A::Acc(name) => t.pairs.get(name).copied().unwrap_or(V.int32(9)),
            A::Proto => t.protos[0],
            A::Symbol => t.add(Cell::Symbol),
            A::Big(digits) => t.add(Cell::Big(digits)),
            A::Same(_) => panic!("only a whole argument is the same as another one"),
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
            A::O(list) | A::P(list) | A::Q(list) | A::R(list) => {
                let fields: Vec<(&str, u64)> = list.iter().map(|&(k, v)| (k, v.make(t))).collect();
                let proto = match self {
                    A::P(_) => t.protos[0],
                    A::Q(_) => t.protos[1],
                    A::R(_) => t.protos[2],
                    _ => V.null,
                };
                t.object(proto, &fields)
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
    /// The request has the live ids.
    pub live: bool,
    /// The exited slots of each function that the graph takes in.
    pub inside: Vec<u32>,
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
        let args = values(args, &mut t0);
        t0.call(&args);
    }
    f(&Trained {
        src,
        t0,
        live: false,
        inside: Vec::new(),
        unit,
        function,
    })
}

/// [`trained`], with a request that has the live ids.
pub fn trained_live<R>(
    src: &str,
    function: u32,
    train: &[&[A]],
    f: impl FnOnce(&Trained<'_>) -> R,
) -> R {
    trained(src, function, train, |t| {
        f(&Trained {
            t0: t.t0.clone(),
            live: true,
            inside: Vec::new(),
            ..*t
        })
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
        let functions = &self.unit.unit().functions;
        let inlinees: Vec<Inlinee<'_>> = facts
            .bodies
            .iter()
            .map(|(i, live)| {
                let f = &functions[*i as usize];
                Inlinee {
                    function: *i,
                    bytecode: &f.bytecode,
                    handlers: &f.handlers,
                    constants: &f.constants,
                    slot_kinds: &f.feedback_slots,
                    register_count: f.register_count,
                    parameter_count: f.parameter_count,
                    flags: flags(f),
                    facts: &facts.facts,
                    exited: &self.inside,
                    live: self.live.then_some(live),
                    has_vector: true,
                }
            })
            .collect();
        let function = &functions[self.function as usize];
        let mut req = request(self.function, function, &facts.facts);
        req.force = true;
        req.live = self.live.then_some(&facts.ids);
        req.inlinees = &inlinees;
        if !self.live && !inlinees.is_empty() {
            // A unit names the function of a body by its number.
            req.target = Target::Unit { slot: 0 };
        }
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

    /// The number of the guards that fail in a run on `args`.
    pub fn exits(&self, args: &[A]) -> u32 {
        let (g, passed) = self.graph();
        let mut exits = 0;
        self.end(args, |t, args| {
            let options = Options {
                sync: Some(&passed.sync),
                ..Options::default()
            };
            let out = t.graph(&g, args, options);
            exits = t.exits;
            out
        });
        exits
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
            pass::gvn::run(&mut g);
            good(&g, "after gvn");
            pass::range::run(&mut g);
            good(&g, "after range");
            pass::sink::run(&mut g);
            good(&g, "after sink");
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
        t.tables.holds = self.t0.facts().holds;
        let args = values(args, &mut t);
        let first = t.heap.len();
        let out = run(&mut t, &args);
        let mut cells = t.world();
        if !t.prototypes.is_empty() {
            // A new object that nobody can see may not be there.
            cells.truncate(first);
        }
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
        for (sync, lose_add) in [(Some(plan), false), (None, false), (Some(plan), true)] {
            if lose_add && !(self.live && fail_guard.is_none()) {
                continue;
            }
            let options = Options {
                fail_guard,
                poison: sync.is_none(),
                sync,
                lose_add,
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
        if self.live && !self.t0.facts().bodies.is_empty() {
            let t = self.exited_inside();
            let (g, passed) = t.graph();
            for right in &rights {
                t.same(&g, &passed.sync, right, None, &|| "exited inside".into());
            }
        }
    }

    /// The same with an exit at each slot of each function that the graph takes in.
    pub fn exited_inside(&self) -> Trained<'a> {
        Trained {
            t0: self.t0.clone(),
            inside: (0..64).collect(),
            ..*self
        }
    }
}

/// The `FunctionInfo` flags of `f`.
fn flags(f: &Function) -> u32 {
    let bits = &LAYOUT.function;
    let list = [
        (FunctionFlags::GENERATOR, bits.flag_generator),
        (FunctionFlags::ASYNC, bits.flag_async),
        (FunctionFlags::STRICT, bits.flag_strict),
    ];
    let mut flags = 0;
    for (flag, bit) in list {
        flags |= if f.flags.contains(flag) { bit } else { 0 };
    }
    if f.kind == FunctionKind::ClassConstructor {
        flags |= bits.flag_class_constructor;
    }
    flags
}

/// Trains `src` on `train` and checks it on `train` and on `more`.
pub fn check(src: &str, train: &[&[A]], more: &[&[A]]) {
    trained(src, 1, train, |t| {
        t.check(train);
        t.check(more);
    });
}
