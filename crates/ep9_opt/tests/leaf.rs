//! Calls that are no calls in the graph: `Math`, small functions, getters and setters. Each function runs
//! in the small T0 and in the evaluator, with every guard made to fail and a leave at each instruction.

mod common;

use std::collections::BTreeSet;

use common::LAYOUT;
use common::check::{A, A::*, Trained, trained, trained_live};
use common::leaves::{ACCESSORS, LEAVES, LOOPS, MATH, METHODS, NEWS, Row, SUNK, TEXTS};
use common::t0::Out;
use ep9_opt::build::leaf::{MOST, MOST_IN_ALL, TRIES};
use ep9_opt::ir::{Graph, Op};
use ep9_opt::request::{Callee, CompileRequest, Control, Inlinee, LiveAccess, LiveIds};
use ep9_opt::{build, cfg};

/// The calls and the generic steps of a graph.
fn left(g: &Graph) -> usize {
    let call = |op| matches!(op, Op::CallAny | Op::Step { .. } | Op::StepBranch { .. });
    g.order().filter(|&n| call(g.node(n).op)).count()
}

fn all(rows: &[Row]) {
    let show = std::env::var_os("EP9_OPT_SHOW").is_some();
    let mut wrong = Vec::new();
    for (src, train, more, calls) in rows {
        trained_live(src, 1, train, |t| {
            let (g, _) = t.graph();
            if show {
                eprintln!("{src}\n{g}");
            }
            if left(&g) != *calls {
                wrong.push(format!(
                    "{src}: {} calls and steps, not {calls}\n{g}",
                    left(&g)
                ));
            }
            the_slots(&g, src);
            t.check(train);
            t.check(more);
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Rule T9 of `build/leaf.rs`: each exit of a body counts at the slot of its call.
fn the_slots(g: &Graph, src: &str) {
    for &(bc, _, _) in &g.bodies {
        let all = g.order().map(|n| g.node(n)).filter(|n| n.bc == bc);
        let slots: BTreeSet<Option<u32>> = all.filter_map(|n| n.guard).map(|g| g.slot).collect();
        // A setter below a getter of the same object needs no check of its own.
        let one = slots.len() < 2 && slots.iter().all(Option::is_some);
        assert!(one, "{src}: the slots {slots:?} at {bc}\n{g}");
    }
}

#[test]
fn math_functions() {
    all(MATH);
}

#[test]
fn small_functions() {
    all(LEAVES);
}

/// `new` with no call: `build/make.rs`.
#[test]
fn new_objects() {
    all(NEWS);
}

/// The pass `sink`: the object is in no node, and the states of the exits have it.
#[test]
fn objects_that_only_an_exit_needs() {
    all(SUNK);
    let (mut exits, mut named) = (0, 0);
    for (src, train, more, _) in SUNK {
        trained_live(src, 1, train, |t| {
            let (g, _) = t.graph();
            let new = |n| matches!(g.node(n).op, Op::NewObject { .. } | Op::InitField { .. });
            assert!(!g.order().any(new), "{src}\n{g}");
            let states = || g.order().filter_map(|n| g.frame_of(n));
            named += usize::from(states().any(|s| !s.objects.is_empty()));
            exits += more.iter().map(|args| t.exits(args)).sum::<u32>();
        });
    }
    // In the loop each check is above the objects.
    assert_eq!(named, SUNK.len() - 1);
    assert!(exits as usize >= SUNK.len(), "{exits} exits");
}

#[test]
fn strings() {
    all(TEXTS);
}

#[test]
fn methods() {
    all(METHODS);
}

#[test]
fn getters_and_setters() {
    all(ACCESSORS);
}

/// Rule L10: with no live ids, as in a unit, a function has its body in the graph by its number.
#[test]
fn bodies_of_a_unit() {
    let mut with = 0;
    for (src, train, more, _) in [LEAVES, METHODS].into_iter().flatten() {
        trained(src, 1, train, |t| {
            let (g, _) = t.graph();
            with += usize::from(!g.bodies.is_empty());
            let by_cell = |op| matches!(op, Op::CheckIs(_) | Op::Is(_) | Op::ContextOf(_));
            assert!(!g.order().any(|n| by_cell(g.node(n).op)), "{src}\n{g}");
            the_slots(&g, src);
            t.check(train);
            t.check(more);
        });
    }
    assert!(with > 20, "{with} programs have a body");
}

/// Rules B4, B8, L8 and T11: the graph does not leave for what T0 did in the training, but for a run that ends
/// with an error. An exit in each run costs the function its code.
#[test]
fn no_exit_in_the_runs_of_the_training() {
    let mut wrong = Vec::new();
    for (src, train, ..) in [MATH, LEAVES, METHODS, ACCESSORS, TEXTS]
        .into_iter()
        .flatten()
    {
        trained_live(src, 1, train, |t| {
            for args in *train {
                if let Out::Throw(_) = t.right(args).end.0 {
                    continue;
                }
                let exits = t.exits(args);
                if exits > 0 {
                    wrong.push(format!("{src} {args:?}: {exits}\n{}", t.graph().0));
                }
            }
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The loops of `LOOPS`: their calls are gone.
#[test]
fn loops_with_calls() {
    for (name, src, train) in LOOPS {
        trained_live(src, 1, train, |t| {
            let (g, _) = t.graph();
            assert_eq!(left(&g), 0, "{name}\n{g}");
            t.sample(train, 5);
        });
    }
}

/// Rule T10: a function with many calls takes in the first ones.
#[test]
fn many_calls() {
    let calls = "s = g(s, x); ".repeat(400);
    let src = format!(
        "function f(x) {{ var s = 0; {calls}return s; }} function g(a, b) {{ return (a ^ b) + 1; }}"
    );
    trained_live(&src, 1, &[&[N(5.0)]], |t| {
        let (g, _) = t.graph();
        let taken = g.asked.calls as usize;
        assert_eq!(left(&g), 400 - taken);
        assert!(
            (100..400).contains(&taken),
            "{taken} calls are in the graph"
        );
        t.sample(&[&[N(5.0)], &[N(-1.0)], &[S("a")]], 97);
    });
}

/// Rule T10: a callee that is no leaf is not tried at each of its calls, and all bodies that are none have a
/// bound together. `7` is the call that would be a leaf.
#[test]
fn many_calls_of_no_leaf() {
    let train: &[&[A]] = &[&[N(5.0)]];
    // A string makes the add generic, so the body is no leaf at that call.
    let g = "function g(a, b) { return (a ^ 3) + b; }";
    for bad in 0..=TRIES + 1 {
        let calls = "s = g(s, 'a') ^ 1; ".repeat(bad as usize);
        let src = format!("function f(x) {{ var s = 0; {calls}return g(x, 7); }} {g}");
        trained_live(&src, 1, train, |t| {
            let (g, _) = t.graph();
            assert_eq!(g.bodies.len(), usize::from(bad < TRIES), "{bad}\n{g}");
            t.sample(&[&[N(5.0)], &[S("a")]], 3);
        });
    }
    // Callees with a call at the end, and a leaf below all of them. Those that read `this` cost nothing.
    let steps = "s = s ^ 1; ".repeat(6);
    for (count, end, want) in [
        (5, "id(s)", true),
        (80, "id(s)", false),
        (80, "this === s", true),
    ] {
        let calls: String = (0..count).map(|k| format!("s = h{k}(s); ")).collect();
        let bodies: String = (0..count)
            .map(|k| format!(" function h{k}(a) {{ var s = a; {steps}return {end}; }}"))
            .collect();
        let src = format!("function f(x) {{ var s = 0; {calls}return s + g(x, 7); }} {g}{bodies}");
        trained_live(&src, 1, train, |t| {
            let (g, _) = t.graph();
            let long = t.with(|_| (), |req| length(req, &req.inlinees[0]));
            assert!(long > 10 && long <= MOST, "{long}");
            assert_eq!(count * long > MOST_IN_ALL, count == 80, "{count} of {long}");
            assert_eq!(g.bodies.len() == 1, want, "{count} with {end}");
            t.sample(train, 61);
        });
    }
}

/// Rule T10: the bodies in a body that is no leaf count as lost too.
#[test]
fn many_calls_of_no_leaf_with_a_leaf_in_it() {
    let steps = "s = s ^ 1; ".repeat(4);
    for (count, want) in [(5, true), (60, false)] {
        let calls: String = (0..count).map(|k| format!("s = h{k}(s); ")).collect();
        let bodies: String = (0..count)
            .map(|k| format!(" function h{k}(a) {{ return id(w(a) ^ 1); }}"))
            .collect();
        let src = format!(
            "function f(x) {{ var s = 0; {calls}return s + g(x, 7); }} \
             function g(a, b) {{ return (a ^ 3) + b; }} \
             function w(a) {{ var s = a; {steps}return s; }}{bodies}"
        );
        trained_live(&src, 1, &[&[N(5.0)]], |t| {
            let (g, _) = t.graph();
            let all = t.with(
                |_| (),
                |req| {
                    let longs = req.inlinees.iter().map(|l| length(req, l));
                    let [h, w] = [longs.clone().min(), longs.max()].map(|n| n.expect("a callee"));
                    // Each of the two parts is below the bound.
                    assert!(count * h.max(w) < MOST_IN_ALL, "{h} {w}");
                    count * (h + w)
                },
            );
            assert_eq!(all > MOST_IN_ALL, !want, "{all}");
            assert_eq!(g.bodies.len() == 1, want, "{count}\n{g}");
            t.sample(&[&[N(5.0)]], 61);
        });
    }
}

/// Rule T8: a function is not tried in itself. The depth alone would say no too, but after three times the
/// work, and the leaf below the calls would be behind the bound of rule T10.
#[test]
fn a_function_in_itself_is_tried_once() {
    let steps = "s = s ^ 1; ".repeat(6);
    // The call in the callee runs in the training: a call that never ran would end the body before it.
    let calls: String = (0..24).map(|k| format!("s = s ^ h{k}(x); ")).collect();
    let bodies: String = (0..24)
        .map(|k| {
            format!(" function h{k}(a) {{ var s = a; {steps}return a < 1 ? s : h{k}(a - 1); }}")
        })
        .collect();
    let src = format!(
        "function f(x) {{ var s = 0; {calls}return s + g(x, 7); }} \
         function g(a, b) {{ return (a ^ 3) + b; }}{bodies}"
    );
    trained_live(&src, 1, &[&[N(5.0)]], |t| {
        let (g, _) = t.graph();
        let long = t.with(
            |_| (),
            |req| req.inlinees.iter().map(|l| length(req, l)).max(),
        );
        let once = 24 * long.expect("a callee");
        assert!(once < MOST_IN_ALL - 10 && 3 * once > MOST_IN_ALL, "{once}");
        assert_eq!(g.bodies.len(), 1, "{g}");
        t.sample(&[&[N(5.0)]], 61);
    });
}

/// Rules T8 and T10: a body that has no room for the calls in it is no lost one: at the last call, which is not as
/// deep, `h3` is a leaf.
#[test]
fn too_deep_at_one_call_is_no_loss_at_another() {
    let src = "function f(x) { var s = 0; s = h1(x); s = s ^ h1(s); s = s ^ h1(s); return s ^ h3(s); } \
         function h1(a) { return h2(a) ^ 1; } function h2(a) { return h3(a) ^ 2; } \
         function h3(a) { return h4(a) ^ 3; } function h4(a) { return (a ^ 4) + 5; }";
    trained_live(src, 1, &[&[N(5.0)]], |t| {
        let (g, _) = t.graph();
        assert_eq!((left(&g), g.asked.calls), (3, 2), "{g}");
        t.sample(&[&[N(5.0)], &[N(-1.0)], &[S("a")]], 11);
    });
}

/// Rule T8: the field initializer of a class is as deep as its constructor.
#[test]
fn the_fields_of_a_class_are_not_deeper() {
    let src = "function f(x) { return h1(x) ^ 1; } function h1(a) { return h2(a) ^ 2; } \
         function h2(a) { var p = new P(a); return (p.x ^ p.y) | 0; } \
         class P { x = 7; constructor(a) { this.y = a; } }";
    trained_live(src, 1, &[&[N(5.0)]], |t| {
        let (g, _) = t.graph();
        assert_eq!(left(&g), 0, "{g}");
        t.sample(&[&[N(5.0)], &[N(-1.0)], &[S("a")]], 11);
    });
}

/// Rule L7 of `call.rs`: what is known above a call of two methods is known in the bodies of both. The bodies
/// read `o.x`, and the one load of it is above the call.
#[test]
fn both_methods_know_what_is_above_the_call() {
    let src = "function f(o, i) { return o.x + o.add(i); } function any_add(k) { return this.x + k; } function far_add(k) { return this.x - k; }";
    let both: &[&[A]] = &[
        &[P(&[("x", N(3.0)), ("y", N(4.0))]), N(5.0)],
        &[Q(&[("x", N(1.0)), ("y", N(2.0)), ("z", N(3.0))]), N(5.0)],
    ];
    trained_live(src, 1, both, |t| {
        let (g, _) = t.graph();
        let loads = g.order().filter(|&n| g.node(n).op.name() == "LoadField");
        assert_eq!((g.bodies.len(), loads.count()), (2, 1), "{g}");
        t.check(both);
    });
}

/// The number of the bodies in the graph for changed inlinees and rows.
fn bodies(t: &Trained<'_>, leaf: &dyn Fn(&mut Inlinee<'_>), rows: &dyn Fn(&mut LiveIds)) -> usize {
    t.with(
        |_| (),
        |req| {
            let mut list = req.inlinees.to_vec();
            list.iter_mut().for_each(leaf);
            let mut live = req.live.cloned().expect("live ids");
            rows(&mut live);
            let req = CompileRequest {
                inlinees: &list,
                live: Some(&live),
                ..*req
            };
            t.compile(&req).0.bodies.len()
        },
    )
}

/// Rules L3 and L8: a row that does not agree with its fact gives no body, although the function that it names
/// is a leaf. An exited slot of the callee (rule T9) makes the body generic, so it is no leaf.
#[test]
fn rows_that_do_not_agree() {
    let train: &[&[A]] = &[&[P(&[("x", N(3.0)), ("y", N(4.0))]), N(5.0)]];
    let two = "function f(o, i) { return g(i) + h(i); } function g(a) { return a + 1; } function h(a) { return a - 1; }";
    trained_live(two, 1, train, |t| {
        assert_eq!(bodies(t, &|_| (), &|_| ()), 2);
        let swap = |live: &mut LiveIds| {
            for c in &mut live.calls {
                if let Callee::Body(i) = &mut c.is {
                    *i ^= 1;
                }
            }
        };
        assert_eq!(bodies(t, &|_| (), &swap), 0, "the body of the other one");
        let all: Vec<u32> = (0..8).collect();
        let exited = |t: &Trained<'_>| {
            t.with(
                |_| (),
                |req| {
                    let mut list = req.inlinees.to_vec();
                    list[0].exited = &all;
                    let req = CompileRequest {
                        inlinees: &list,
                        ..*req
                    };
                    t.compile(&req).0.bodies.len()
                },
            )
        };
        assert_eq!(exited(t), 1, "a slot of one callee had an exit");
    });
    let two = "function f(o, i) { return o.v + o.len; } function get_v() { return this.x; } function get_len() { return this.y; }";
    trained_live(two, 1, train, |t| {
        assert_eq!(bodies(t, &|_| (), &|_| ()), 2);
        let change = |f: fn(&mut Option<(u32, u32)>, &mut u32)| {
            move |live: &mut LiveIds| {
                for c in &mut live.cases {
                    if let LiveAccess::Accessor { chain, body, .. } = &mut c.access {
                        f(chain, body);
                    }
                }
            }
        };
        let swap = change(|_, body| *body ^= 1);
        assert_eq!(bodies(t, &|_| (), &swap), 0, "the getter of the other one");
        let own = change(|chain, _| *chain = None);
        assert_eq!(
            bodies(t, &|_| (), &own),
            0,
            "a property of the object itself"
        );
    });
    // The property is one of the object itself, and the row says that it is one of a prototype.
    let own: &[&[A]] = &[&[P(&[("x", N(7.0)), ("v", Acc("v"))]), P(&[("x", N(1.0))])]];
    let one = "function f(o, q) { return o.v + q.v; } function get_v() { return this.x; }";
    trained_live(one, 1, own, |t| {
        assert_eq!(bodies(t, &|_| (), &|_| ()), 2);
        let far = |live: &mut LiveIds| {
            let chain = live.cases.iter().find_map(|c| match c.access {
                LiveAccess::Accessor { chain, .. } => chain,
                _ => None,
            });
            assert!(chain.is_some());
            for c in &mut live.cases {
                if let LiveAccess::Accessor { chain: c, .. } = &mut c.access {
                    *c = chain;
                }
            }
        };
        assert_eq!(bodies(t, &|_| (), &far), 1, "a property of the prototype");
    });
}

/// Rule T1: what the request says about a function, and how long it is.
#[test]
fn which_functions_are_leaves() {
    let flags = LAYOUT.function;
    let bodies = |t: &Trained<'_>, change: &dyn Fn(&mut Inlinee<'_>)| bodies(t, change, &|_| ());
    let train: &[&[A]] = &[&[N(5.0)]];
    let small = "function f(x) { return g(x); } function g(a) { return a + 1; }";
    trained_live(small, 1, train, |t| {
        assert_eq!(bodies(t, &|_| ()), 1);
        for flag in [
            flags.flag_generator,
            flags.flag_async,
            flags.flag_async_generator,
            flags.flag_class_constructor,
        ] {
            assert_eq!(bodies(t, &|leaf| leaf.flags |= flag), 0, "{flag:#x}");
        }
        assert_eq!(bodies(t, &|leaf| leaf.function += 1), 0, "another function");
    });
    // Around the limit.
    let mut seen = BTreeSet::new();
    for adds in 38..54 {
        let src = format!(
            "function f(x) {{ return g(x); }} function g(a) {{ return a{}; }}",
            " + 1".repeat(adds)
        );
        trained_live(&src, 1, train, |t| {
            let long = t.with(|_| (), |req| length(req, &req.inlinees[0]));
            let taken = bodies(t, &|_| ()) == 1;
            assert_eq!(taken, long <= MOST, "{long} instructions");
            seen.insert(long);
        });
    }
    assert!(
        seen.contains(&MOST) && seen.contains(&(MOST + 1)),
        "{seen:?}"
    );
}

/// The state of a body with a frame has an offset of its own function: it is no state of the loop behind the call,
/// whatever offset that one has (rule V8 of `ir/verify.rs`).
#[test]
fn a_body_with_a_frame_ahead_of_a_loop() {
    let mut layout = LAYOUT;
    layout.runtime.inline_room = 64;
    layout.rt.call_site = 26;
    let train: &[&[A]] = &[&[N(5.0)]];
    let (mut same, mut frames) = (0, 0);
    for pad in 0..24 {
        let src = format!(
            "function f(n) {{ {} let s = g(n); for (let i = 0; i < n; i++) s = s + i; return s; }} function g(a) {{ let p = new P(a); let b = a * 2; let q = new P(b); return a + b; }} class P {{ x; constructor(x) {{ this.x = x; }} }}",
            "n = n + 1;".repeat(pad)
        );
        trained_live(&src, 1, train, |t| {
            t.with(
                |_| (),
                |req| {
                    let mut list = req.inlinees.to_vec();
                    let mut live = list[0].live.cloned().expect("live ids");
                    live.news.clear();
                    list[0].live = Some(&live);
                    let req = CompileRequest {
                        inlinees: &list,
                        control: Control::Threaded,
                        layout: &layout,
                        ..*req
                    };
                    let cfg = cfg::build(&req).expect("blocks");
                    let mut g = build::build(&req, &cfg).expect("a graph");
                    frames += g.inlines.len();
                    let at: BTreeSet<u32> = (g.order().filter_map(|n| g.frame_of(n)))
                        .filter(|s| s.inline.is_some())
                        .map(|s| s.bc)
                        .collect();
                    let is = |b: &ep9_opt::ir::Block| b.preds.len() > 1 && at.contains(&b.bc);
                    same += g.blocks.iter().filter(|b| is(b)).count();
                    let done = ep9_opt::pass::run(&mut g, &req);
                    assert!(done.is_ok(), "{pad}: {:?}\n{g}", done.err());
                },
            );
        });
    }
    assert!(frames >= 24 && same > 0, "{frames} frames, {same} loops");
}

/// Rule L12 of `build/call.rs`: a construct that is a call stays in a body only if the function of the body has
/// its feedback vector.
#[test]
fn a_construct_in_a_body_reads_the_feedback_of_its_function() {
    let src = "function f(x) { return g(x) + 1; } function g(a) { let p = new P(a); return a; } class P { x; constructor(x) { this.x = x; } }";
    let train: &[&[A]] = &[&[N(5.0)]];
    trained_live(src, 1, train, |t| {
        let mut layout = LAYOUT;
        layout.runtime.inline_room = 64;
        layout.rt.call_site = 26;
        let frames = |has_vector: bool, rows: bool| {
            t.with(
                |_| (),
                |req| {
                    let mut list = req.inlinees.to_vec();
                    let mut live = list[0].live.cloned().expect("live ids");
                    if !rows {
                        live.news.clear();
                    }
                    list[0].live = Some(&live);
                    list[0].has_vector = has_vector;
                    let req = CompileRequest {
                        inlinees: &list,
                        control: Control::Threaded,
                        layout: &layout,
                        ..*req
                    };
                    let cfg = cfg::build(&req).expect("blocks");
                    let g = build::build(&req, &cfg).expect("a graph");
                    (g.inlines.len(), g.bodies.len())
                },
            )
        };
        assert_eq!(frames(true, false), (1, 0));
        assert_eq!(frames(false, false), (0, 0));
        // The text makes the object (`g`, `P` and its fields): nothing reads the vector.
        assert_eq!(frames(false, true), (0, 3));
    });
}

/// The number of the instructions of `leaf`.
fn length(req: &CompileRequest<'_>, leaf: &Inlinee<'_>) -> usize {
    let req = CompileRequest {
        function: leaf.function,
        bytecode: leaf.bytecode,
        constants: leaf.constants,
        slot_kinds: leaf.slot_kinds,
        register_count: leaf.register_count,
        parameter_count: leaf.parameter_count,
        flags: leaf.flags,
        ..*req
    };
    cfg::build(&req).expect("blocks").insns.len()
}

/// Rule T7: a body that is no leaf leaves nothing behind. The graph is the one without the row of the call.
#[test]
fn a_body_that_goes_away() {
    let mut seen = 0;
    for (src, train, ..) in LEAVES.iter().chain(METHODS).chain(ACCESSORS) {
        trained_live(src, 1, train, |t| {
            let graph = |rows: bool| {
                t.with(
                    |_| (),
                    |req| {
                        let mut live = req.live.cloned().unwrap_or_default();
                        if !rows {
                            live.calls.clear();
                        }
                        let req = CompileRequest {
                            live: Some(&live),
                            inlinees: if rows { req.inlinees } else { &[] },
                            ..*req
                        };
                        let cfg = cfg::build(&req).expect("blocks");
                        build::build(&req, &cfg).expect("a graph")
                    },
                )
            };
            let (with, without) = (graph(true), graph(false));
            if with.asked.calls > 0 || !with.bodies.is_empty() {
                return;
            }
            seen += 1;
            assert_eq!(with.to_string(), without.to_string(), "{src}");
            let sizes = |g: &Graph| {
                [
                    g.nodes.len(),
                    g.blocks.len(),
                    g.frames.len(),
                    g.shapes.len(),
                    g.cells.len(),
                    g.ids.len(),
                    g.cases.len(),
                ]
            };
            assert_eq!(sizes(&with), sizes(&without), "{src}");
        });
    }
    assert!(seen > 15, "{seen} functions with a call that stays");
}
