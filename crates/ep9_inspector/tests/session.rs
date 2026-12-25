//! The debug-session model: each transition (R1-R16, E1-E2 of the module doc) and each refusal.
//! A refused request or event must leave the session as it was (`refuse` checks it).
use ep9_inspector::session::*;

fn sid(n: u32) -> ScriptId {
    ScriptId(n)
}

fn at(line: u32, column: u32) -> Position {
    Position { line, column }
}

fn bid(n: u32) -> BreakpointId {
    BreakpointId(n)
}

fn scope(kind: ScopeKind, bindings: &[(&str, BindingHome)]) -> Scope {
    Scope {
        kind,
        bindings: bindings
            .iter()
            .map(|&(n, home)| Binding {
                name: n.to_string(),
                home,
            })
            .collect(),
    }
}

/// A frame in script 1 with the scopes local {a: Frame, c: Context}, closure {m: Module},
/// script {s: Script}, global.
fn frame(tier: Tier) -> Frame {
    Frame {
        tier,
        script: sid(1),
        at: at(3, 2),
        scopes: vec![
            scope(
                ScopeKind::Local,
                &[("a", BindingHome::Frame), ("c", BindingHome::Context)],
            ),
            scope(ScopeKind::Closure, &[("m", BindingHome::Module)]),
            scope(ScopeKind::Script, &[("s", BindingHome::Script)]),
            scope(ScopeKind::Global, &[]),
        ],
    }
}

fn pause(reason: PauseReason, frames: Vec<Frame>, hit: Vec<BreakpointId>) -> Event {
    Event::Paused(Pause {
        reason,
        frames,
        hit,
    })
}

fn url_bp(url: &str, line: u32) -> Request {
    Request::SetBreakpoint(BreakpointSpec {
        key: BreakpointKey::Url(url.to_string()),
        at: at(line, 0),
        condition: None,
    })
}

fn ok(s: &mut Session, r: Request) -> Outcome {
    s.request(r.clone())
        .unwrap_or_else(|e| panic!("{r:?} refused: {e:?}"))
}

fn ok_event(s: &mut Session, e: Event) -> Outcome {
    s.event(e.clone())
        .unwrap_or_else(|r| panic!("{e:?} refused: {r:?}"))
}

fn effects(s: &mut Session, r: Request) -> Vec<Effect> {
    let o = ok(s, r);
    assert_eq!(o.reply, Reply::Done);
    o.effects
}

fn refuse(s: &mut Session, r: Request, want: Refusal) {
    let before = s.clone();
    assert_eq!(s.request(r.clone()), Err(want), "{r:?}");
    assert_eq!(*s, before, "a refused {r:?} changed the session");
}

fn refuse_event(s: &mut Session, e: Event, want: Refusal) {
    let before = s.clone();
    assert_eq!(s.event(e.clone()), Err(want), "{e:?}");
    assert_eq!(*s, before, "a refused {e:?} changed the session");
}

/// Attached, running, Debugger on, script 1 = "file:///a.js" and script 2 = "file:///b.js".
fn running() -> Session {
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///a.js".into(),
        },
    );
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(2),
            url: "file:///b.js".into(),
        },
    );
    s
}

/// As `running`, paused at a `debugger` statement with a T0 top frame and a frame of `lower`.
fn paused(lower: Tier) -> Session {
    let mut s = running();
    ok_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0), frame(lower)],
            vec![],
        ),
    );
    s
}

// R1
#[test]
fn r1_attach_pops_inspector_session_and_keeps_the_run_state() {
    for (start, state) in [
        (Start::Waiting, State::Waiting),
        (Start::Running, State::Running),
    ] {
        let mut s = Session::new(start);
        assert_eq!(s.state(), State::Detached);
        assert_eq!(
            effects(&mut s, Request::Attach),
            vec![Effect::PopFuse(Fuse::InspectorSession)]
        );
        assert_eq!(s.state(), state);
        refuse(&mut s, Request::Attach, Refusal::AlreadyAttached);
    }
}

#[test]
fn every_request_but_attach_needs_a_client() {
    let mut s = Session::new(Start::Running);
    let requests = [
        Request::Detach,
        Request::Enable(Domain::Runtime),
        Request::Enable(Domain::Debugger),
        Request::Disable(Domain::Runtime),
        Request::Disable(Domain::Debugger),
        Request::RunIfWaiting,
        url_bp("file:///a.js", 1),
        Request::RemoveBreakpoint(bid(1)),
        Request::Pause,
        Request::Resume,
        Request::Step(StepKind::Into),
        Request::PauseOnExceptions(ExceptionPauses::All),
        Request::ReadScope { frame: 0, scope: 0 },
        Request::SetVariable {
            frame: 0,
            scope: 0,
            name: "a".into(),
        },
        Request::EvaluateOnFrame { frame: 0 },
        Request::Evaluate,
    ];
    for r in requests {
        refuse(&mut s, r, Refusal::NotAttached);
    }
    refuse_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: String::new(),
        },
        Refusal::NotAttached,
    );
    refuse_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0)],
            vec![],
        ),
        Refusal::NotAttached,
    );
}

// R2
#[test]
fn r2_detach_disarms_resumes_and_drops_the_session_state() {
    let mut s = running();
    ok(&mut s, Request::Enable(Domain::Runtime));
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(
        &mut s,
        Request::SetBreakpoint(BreakpointSpec {
            key: BreakpointKey::Script(sid(2)),
            at: at(1, 0),
            condition: None,
        }),
    );
    ok(&mut s, Request::PauseOnExceptions(ExceptionPauses::All));
    ok_event(
        &mut s,
        pause(PauseReason::Breakpoint, vec![frame(Tier::T0)], vec![bid(1)]),
    );
    assert_eq!(
        effects(&mut s, Request::Detach),
        vec![
            Effect::Disarm {
                id: bid(1),
                script: sid(1)
            },
            Effect::Disarm {
                id: bid(2),
                script: sid(2)
            },
            Effect::Resume
        ]
    );
    assert_eq!(s.state(), State::Detached);
    refuse(&mut s, Request::Detach, Refusal::NotAttached);
    // The next client starts clean; the run state is Running (the pause was left).
    ok(&mut s, Request::Attach);
    assert_eq!(s.state(), State::Running);
    assert!(!s.enabled(Domain::Runtime) && !s.enabled(Domain::Debugger));
    assert_eq!(s.breakpoints().count(), 0);
    assert_eq!(s.script(sid(1)), None);
    assert_eq!(s.exception_pauses(), ExceptionPauses::None);
    // Breakpoint ids are not reused.
    ok(&mut s, Request::Enable(Domain::Debugger));
    assert_eq!(
        ok(&mut s, url_bp("file:///a.js", 3)).reply,
        Reply::Breakpoint(bid(3))
    );
}

#[test]
fn r2_detach_while_waiting_keeps_the_wait() {
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    assert_eq!(effects(&mut s, Request::Detach), vec![]);
    ok(&mut s, Request::Attach);
    assert_eq!(s.state(), State::Waiting);
}

// R3, R4
#[test]
fn r3_r4_domains_turn_on_and_off_with_no_effect() {
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    for d in [Domain::Runtime, Domain::Debugger] {
        assert_eq!(effects(&mut s, Request::Enable(d)), vec![]);
        assert_eq!(effects(&mut s, Request::Enable(d)), vec![]);
        assert!(s.enabled(d));
    }
    assert_eq!(effects(&mut s, Request::Disable(Domain::Runtime)), vec![]);
    assert!(!s.enabled(Domain::Runtime));
    assert!(s.enabled(Domain::Debugger));
    assert_eq!(effects(&mut s, Request::Disable(Domain::Runtime)), vec![]);
}

// R5
#[test]
fn r5_disable_debugger_disarms_resumes_and_keeps_runtime() {
    let mut s = paused(Tier::T0);
    ok(&mut s, Request::Enable(Domain::Runtime));
    ok(&mut s, url_bp("file:///b.js", 7));
    ok(
        &mut s,
        Request::PauseOnExceptions(ExceptionPauses::Uncaught),
    );
    assert_eq!(
        effects(&mut s, Request::Disable(Domain::Debugger)),
        vec![
            Effect::Disarm {
                id: bid(1),
                script: sid(2)
            },
            Effect::Resume
        ]
    );
    assert_eq!(s.state(), State::Running);
    assert!(s.enabled(Domain::Runtime));
    assert!(!s.enabled(Domain::Debugger));
    assert_eq!(s.breakpoints().count(), 0);
    assert_eq!(s.script(sid(2)), None);
    assert_eq!(s.exception_pauses(), ExceptionPauses::None);
    // Off already: nothing to do (S11). After Enable, the engine reports the scripts again.
    assert_eq!(effects(&mut s, Request::Disable(Domain::Debugger)), vec![]);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(2),
            url: "file:///b.js".into(),
        },
    );
}

// R6
#[test]
fn r6_run_if_waiting_starts_once_and_breaks_on_start_with_the_debugger_on() {
    for debugger in [false, true] {
        let mut s = Session::new(Start::Waiting);
        ok(&mut s, Request::Attach);
        if debugger {
            ok(&mut s, Request::Enable(Domain::Debugger));
        }
        assert_eq!(
            effects(&mut s, Request::RunIfWaiting),
            vec![Effect::Start {
                break_on_start: debugger
            }]
        );
        assert_eq!(s.state(), State::Running);
        assert_eq!(effects(&mut s, Request::RunIfWaiting), vec![]);
    }
    let mut s = paused(Tier::T0);
    assert_eq!(effects(&mut s, Request::RunIfWaiting), vec![]);
    assert_eq!(s.state(), State::Paused);
}

// R7
#[test]
fn r7_a_url_breakpoint_arms_every_known_script_with_that_url() {
    let mut s = running();
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(3),
            url: "file:///a.js".into(),
        },
    );
    let spec = BreakpointSpec {
        key: BreakpointKey::Url("file:///a.js".into()),
        at: at(4, 2),
        condition: Some("k > 1".into()),
    };
    let o = ok(&mut s, Request::SetBreakpoint(spec.clone()));
    assert_eq!(o.reply, Reply::Breakpoint(bid(1)));
    let arm = |script| Effect::Arm {
        id: bid(1),
        script,
        at: at(4, 2),
        condition: Some("k > 1".into()),
    };
    assert_eq!(
        o.effects,
        vec![
            Effect::PopFuse(Fuse::DebuggerBindingWrite),
            arm(sid(1)),
            arm(sid(3))
        ]
    );
    let (id, got, armed) = s.breakpoints().next().unwrap();
    assert_eq!(
        (id, got, armed.iter().copied().collect::<Vec<_>>()),
        (bid(1), &spec, vec![sid(1), sid(3)])
    );
    // A URL that no script has yet: kept, armed by a later ScriptParsed (E1).
    let o = ok(&mut s, url_bp("file:///later.js", 0));
    assert_eq!((o.reply, o.effects), (Reply::Breakpoint(bid(2)), vec![]));
}

#[test]
fn r7_a_script_breakpoint_arms_its_script() {
    let mut s = running();
    let o = ok(
        &mut s,
        Request::SetBreakpoint(BreakpointSpec {
            key: BreakpointKey::Script(sid(2)),
            at: at(1, 4),
            condition: None,
        }),
    );
    assert_eq!(o.reply, Reply::Breakpoint(bid(1)));
    assert_eq!(
        o.effects,
        vec![Effect::Arm {
            id: bid(1),
            script: sid(2),
            at: at(1, 4),
            condition: None
        }]
    );
    // Another position or another key is another breakpoint.
    ok(
        &mut s,
        Request::SetBreakpoint(BreakpointSpec {
            key: BreakpointKey::Script(sid(2)),
            at: at(1, 5),
            condition: None,
        }),
    );
    ok(&mut s, url_bp("file:///b.js", 1));
    assert_eq!(s.breakpoints().count(), 3);
}

// R7, S8: a condition is an evaluation (M: node 24.22.1 runs the condition `(k = 42, false)` at
// each break; the captured local k changes and no pause comes).
#[test]
fn r7_a_condition_pops_debugger_binding_write_before_its_first_arm() {
    let mut s = running();
    let cond = |key, line| {
        Request::SetBreakpoint(BreakpointSpec {
            key,
            at: at(line, 0),
            condition: Some("(k = 42, false)".into()),
        })
    };
    let arm = |id, script, line| Effect::Arm {
        id,
        script,
        at: at(line, 0),
        condition: Some("(k = 42, false)".into()),
    };
    let o = ok(&mut s, cond(BreakpointKey::Script(sid(2)), 1));
    assert_eq!(
        o.effects,
        vec![
            Effect::PopFuse(Fuse::DebuggerBindingWrite),
            arm(bid(1), sid(2), 1)
        ]
    );
    // A URL that no script has yet: the pop now; the Arm at its ScriptParsed (E1) needs no
    // second pop (a pop is one-way).
    let o = ok(
        &mut s,
        cond(BreakpointKey::Url("file:///later.js".into()), 2),
    );
    assert_eq!(o.effects, vec![Effect::PopFuse(Fuse::DebuggerBindingWrite)]);
    let o = ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(3),
            url: "file:///later.js".into(),
        },
    );
    assert_eq!(o.effects, vec![arm(bid(2), sid(3), 2)]);
    // No condition: no evaluation, no pop.
    let o = ok(&mut s, url_bp("file:///a.js", 4));
    assert_eq!(
        o.effects,
        vec![Effect::Arm {
            id: bid(3),
            script: sid(1),
            at: at(4, 0),
            condition: None
        }]
    );
}

#[test]
fn r7_refusals() {
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(
        &mut s,
        url_bp("file:///a.js", 1),
        Refusal::DebuggerNotEnabled,
    );
    let mut s = running();
    ok(&mut s, url_bp("file:///a.js", 1));
    // Same key and position, another condition: still a duplicate (S3).
    let dup = BreakpointSpec {
        key: BreakpointKey::Url("file:///a.js".into()),
        at: at(1, 0),
        condition: Some("x".into()),
    };
    refuse(
        &mut s,
        Request::SetBreakpoint(dup),
        Refusal::DuplicateBreakpoint,
    );
    let unknown = BreakpointSpec {
        key: BreakpointKey::Script(sid(9)),
        at: at(1, 0),
        condition: None,
    };
    refuse(
        &mut s,
        Request::SetBreakpoint(unknown),
        Refusal::UnknownScript(sid(9)),
    );
}

// R8
#[test]
fn r8_remove_disarms_each_armed_script_and_an_unknown_id_is_no_error() {
    let mut s = running();
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(3),
            url: "file:///a.js".into(),
        },
    );
    ok(&mut s, url_bp("file:///a.js", 1));
    assert_eq!(
        effects(&mut s, Request::RemoveBreakpoint(bid(1))),
        vec![
            Effect::Disarm {
                id: bid(1),
                script: sid(1)
            },
            Effect::Disarm {
                id: bid(1),
                script: sid(3)
            }
        ]
    );
    assert_eq!(s.breakpoints().count(), 0);
    assert_eq!(effects(&mut s, Request::RemoveBreakpoint(bid(1))), vec![]);
    assert_eq!(effects(&mut s, Request::RemoveBreakpoint(bid(77))), vec![]);
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(
        &mut s,
        Request::RemoveBreakpoint(bid(1)),
        Refusal::DebuggerNotEnabled,
    );
}

// R9
#[test]
fn r9_pause_asks_once_and_is_no_error_while_paused() {
    let mut s = running();
    assert_eq!(effects(&mut s, Request::Pause), vec![Effect::RequestPause]);
    assert_eq!(effects(&mut s, Request::Pause), vec![]);
    assert_eq!(s.state(), State::Running);
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    assert_eq!(effects(&mut s, Request::Pause), vec![Effect::RequestPause]);
    let mut s = paused(Tier::T0);
    assert_eq!(effects(&mut s, Request::Pause), vec![]);
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(&mut s, Request::Pause, Refusal::DebuggerNotEnabled);
}

// R10, R11
#[test]
fn r10_r11_resume_and_steps_leave_the_pause() {
    let mut s = paused(Tier::T0);
    assert_eq!(effects(&mut s, Request::Resume), vec![Effect::Resume]);
    assert_eq!(s.state(), State::Running);
    for k in [StepKind::Into, StepKind::Over, StepKind::Out] {
        let mut s = paused(Tier::T0);
        assert_eq!(effects(&mut s, Request::Step(k)), vec![Effect::Step(k)]);
        assert_eq!(s.state(), State::Running);
        assert_eq!(s.pause(), None);
    }
}

#[test]
fn r10_r11_refusals_check_the_pause_only() {
    let mut s = running();
    refuse(&mut s, Request::Resume, Refusal::NotPaused);
    refuse(&mut s, Request::Step(StepKind::Over), Refusal::NotPaused);
    // The agent's resume and steps check only the pause (S10): with the debugger off too.
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(&mut s, Request::Resume, Refusal::NotPaused);
    refuse(&mut s, Request::Step(StepKind::Out), Refusal::NotPaused);
}

// R12
#[test]
fn r12_pause_on_exceptions_sets_the_mode() {
    let mut s = running();
    for m in [
        ExceptionPauses::All,
        ExceptionPauses::Caught,
        ExceptionPauses::Uncaught,
        ExceptionPauses::None,
    ] {
        assert_eq!(effects(&mut s, Request::PauseOnExceptions(m)), vec![]);
        assert_eq!(s.exception_pauses(), m);
    }
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(
        &mut s,
        Request::PauseOnExceptions(ExceptionPauses::All),
        Refusal::DebuggerNotEnabled,
    );
}

// R13
#[test]
fn r13_scope_reads_need_a_pause_a_frame_and_a_scope() {
    let mut s = paused(Tier::Aot);
    assert_eq!(
        effects(&mut s, Request::ReadScope { frame: 1, scope: 3 }),
        vec![Effect::ReadScope { frame: 1, scope: 3 }]
    );
    refuse(
        &mut s,
        Request::ReadScope { frame: 2, scope: 0 },
        Refusal::UnknownFrame(2),
    );
    refuse(
        &mut s,
        Request::ReadScope { frame: 0, scope: 4 },
        Refusal::UnknownScope(4),
    );
    let mut s = running();
    refuse(
        &mut s,
        Request::ReadScope { frame: 0, scope: 0 },
        Refusal::NotPaused,
    );
}

// R14: the write rule table of the module doc.
#[test]
fn r14_a_frame_local_is_written_only_in_a_t0_frame() {
    for lower in [Tier::T0, Tier::Jit, Tier::Aot] {
        let mut s = paused(lower);
        let w = |frame| Request::SetVariable {
            frame,
            scope: 0,
            name: "a".into(),
        };
        assert_eq!(
            effects(&mut s, w(0)),
            vec![Effect::WriteBinding {
                frame: 0,
                scope: 0,
                name: "a".into()
            }]
        );
        if lower == Tier::T0 {
            assert_eq!(
                effects(&mut s, w(1)),
                vec![Effect::WriteBinding {
                    frame: 1,
                    scope: 0,
                    name: "a".into()
                }]
            );
        } else {
            refuse(&mut s, w(1), Refusal::FrameNotT0(lower));
        }
    }
}

#[test]
fn r14_a_context_module_or_script_binding_pops_debugger_binding_write_first_in_every_tier() {
    for lower in [Tier::T0, Tier::Jit, Tier::Aot] {
        let mut s = paused(lower);
        for (frame, scope, name) in [(0, 0, "c"), (1, 0, "c"), (1, 1, "m"), (1, 2, "s")] {
            assert_eq!(
                effects(
                    &mut s,
                    Request::SetVariable {
                        frame,
                        scope,
                        name: name.into()
                    }
                ),
                vec![
                    Effect::PopFuse(Fuse::DebuggerBindingWrite),
                    Effect::WriteBinding {
                        frame,
                        scope,
                        name: name.into()
                    }
                ]
            );
        }
    }
}

// M: node 24.22.1 answers -32603 to a write to a `with` object's property and to a global
// property, and both values stay (V8 ScopeIterator::SetVariableValue returns false for both).
#[test]
fn r14_an_object_scope_write_is_refused() {
    for lower in [Tier::T0, Tier::Jit] {
        let mut s = running();
        // The top frame: with, local, closure, script, global.
        let mut top = frame(Tier::T0);
        top.scopes.insert(0, scope(ScopeKind::With, &[]));
        ok_event(
            &mut s,
            pause(
                PauseReason::DebuggerStatement,
                vec![top, frame(lower)],
                vec![],
            ),
        );
        for (frame, scope, kind) in [
            (0, 0, ScopeKind::With),
            (0, 4, ScopeKind::Global),
            (1, 3, ScopeKind::Global),
        ] {
            refuse(
                &mut s,
                Request::SetVariable {
                    frame,
                    scope,
                    name: "w".into(),
                },
                Refusal::ObjectScope(kind),
            );
        }
        // A scope read of an object scope stays.
        assert_eq!(
            effects(&mut s, Request::ReadScope { frame: 0, scope: 0 }),
            vec![Effect::ReadScope { frame: 0, scope: 0 }]
        );
    }
}

#[test]
fn r14_refusals() {
    let mut s = paused(Tier::T0);
    refuse(
        &mut s,
        Request::SetVariable {
            frame: 2,
            scope: 0,
            name: "a".into(),
        },
        Refusal::UnknownFrame(2),
    );
    refuse(
        &mut s,
        Request::SetVariable {
            frame: 0,
            scope: 9,
            name: "a".into(),
        },
        Refusal::UnknownScope(9),
    );
    refuse(
        &mut s,
        Request::SetVariable {
            frame: 0,
            scope: 1,
            name: "a".into(),
        },
        Refusal::UnknownVariable,
    );
    let mut s = running();
    refuse(
        &mut s,
        Request::SetVariable {
            frame: 0,
            scope: 0,
            name: "a".into(),
        },
        Refusal::NotPaused,
    );
    // The agent's setVariableValue checks the domain before the pause (S10).
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse(
        &mut s,
        Request::SetVariable {
            frame: 0,
            scope: 0,
            name: "a".into(),
        },
        Refusal::DebuggerNotEnabled,
    );
}

// R15
#[test]
fn r15_a_frame_evaluation_pops_first_and_gets_read_only_locals_off_t0() {
    for (lower, locals) in [
        (Tier::T0, Locals::ReadWrite),
        (Tier::Jit, Locals::ReadOnly),
        (Tier::Aot, Locals::ReadOnly),
    ] {
        let mut s = paused(lower);
        assert_eq!(
            effects(&mut s, Request::EvaluateOnFrame { frame: 1 }),
            vec![
                Effect::PopFuse(Fuse::DebuggerBindingWrite),
                Effect::Evaluate(EvalSite::Frame { frame: 1, locals })
            ]
        );
        assert_eq!(
            effects(&mut s, Request::EvaluateOnFrame { frame: 0 }),
            vec![
                Effect::PopFuse(Fuse::DebuggerBindingWrite),
                Effect::Evaluate(EvalSite::Frame {
                    frame: 0,
                    locals: Locals::ReadWrite
                })
            ]
        );
        refuse(
            &mut s,
            Request::EvaluateOnFrame { frame: 2 },
            Refusal::UnknownFrame(2),
        );
    }
    let mut s = running();
    refuse(
        &mut s,
        Request::EvaluateOnFrame { frame: 0 },
        Refusal::NotPaused,
    );
}

// R16
#[test]
fn r16_a_global_evaluation_runs_at_an_interrupt_poll_while_js_runs() {
    let eval = |when| {
        vec![
            Effect::PopFuse(Fuse::DebuggerBindingWrite),
            Effect::Evaluate(EvalSite::Global(when)),
        ]
    };
    // No domain is on (the R18 interrupt probe).
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    assert_eq!(
        effects(&mut s, Request::Evaluate),
        eval(When::AtInterruptPoll)
    );
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    assert_eq!(effects(&mut s, Request::Evaluate), eval(When::Now));
    let mut s = paused(Tier::T0);
    assert_eq!(effects(&mut s, Request::Evaluate), eval(When::Now));
    assert_eq!(s.state(), State::Paused);
}

// E1
#[test]
fn e1_a_parsed_script_arms_the_url_breakpoints_that_name_it() {
    let mut s = running();
    ok(&mut s, url_bp("file:///c.js", 5));
    ok(&mut s, url_bp("file:///a.js", 6));
    ok(&mut s, url_bp("file:///c.js", 7));
    let o = ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(4),
            url: "file:///c.js".into(),
        },
    );
    assert_eq!(o.reply, Reply::Done);
    assert_eq!(
        o.effects,
        vec![
            Effect::Arm {
                id: bid(1),
                script: sid(4),
                at: at(5, 0),
                condition: None
            },
            Effect::Arm {
                id: bid(3),
                script: sid(4),
                at: at(7, 0),
                condition: None
            }
        ]
    );
    assert_eq!(s.script(sid(4)), Some("file:///c.js"));
    // A later remove disarms it there.
    assert_eq!(
        effects(&mut s, Request::RemoveBreakpoint(bid(3))),
        vec![Effect::Disarm {
            id: bid(3),
            script: sid(4)
        }]
    );
}

#[test]
fn e1_refusals() {
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: String::new(),
        },
        Refusal::DebuggerNotEnabled,
    );
    let mut s = running();
    refuse_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///other.js".into(),
        },
        Refusal::DuplicateScript(sid(1)),
    );
}

// E2
#[test]
fn e2_each_reason_pauses_when_asked() {
    // Breakpoint, debugger statement: T0 top frame.
    let mut s = running();
    ok(&mut s, url_bp("file:///a.js", 3));
    ok_event(
        &mut s,
        pause(
            PauseReason::Breakpoint,
            vec![frame(Tier::T0), frame(Tier::Jit)],
            vec![bid(1)],
        ),
    );
    assert_eq!(s.state(), State::Paused);
    assert_eq!(s.pause().unwrap().hit, vec![bid(1)]);
    // Step: after a Step request.
    ok(&mut s, Request::Step(StepKind::Into));
    ok_event(
        &mut s,
        pause(PauseReason::Step, vec![frame(Tier::T0)], vec![]),
    );
    // PauseRequest and Exception may stop in any tier (S6).
    ok(&mut s, Request::Resume);
    ok(&mut s, Request::Pause);
    ok_event(
        &mut s,
        pause(PauseReason::PauseRequest, vec![frame(Tier::Aot)], vec![]),
    );
    ok(&mut s, Request::Resume);
    ok(
        &mut s,
        Request::PauseOnExceptions(ExceptionPauses::Uncaught),
    );
    ok_event(
        &mut s,
        pause(PauseReason::Exception, vec![frame(Tier::Jit)], vec![]),
    );
    // BreakOnStart: after RunIfWaiting with the debugger on, in any tier.
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///a.js".into(),
        },
    );
    refuse_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![frame(Tier::T0)], vec![]),
        Refusal::NotStarted,
    );
    ok(&mut s, Request::RunIfWaiting);
    ok_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![frame(Tier::Jit)], vec![]),
    );
}

#[test]
fn e2_a_pause_drops_the_pending_step_and_pause_requests() {
    let mut s = paused(Tier::T0);
    ok(&mut s, Request::Step(StepKind::Over));
    ok(&mut s, Request::Pause);
    ok_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0)],
            vec![],
        ),
    );
    ok(&mut s, Request::Resume);
    refuse_event(
        &mut s,
        pause(PauseReason::Step, vec![frame(Tier::T0)], vec![]),
        Refusal::Unrequested(PauseReason::Step),
    );
    refuse_event(
        &mut s,
        pause(PauseReason::PauseRequest, vec![frame(Tier::T0)], vec![]),
        Refusal::Unrequested(PauseReason::PauseRequest),
    );
}

#[test]
fn e2_refusals() {
    let ds = |frames| pause(PauseReason::DebuggerStatement, frames, vec![]);
    let mut s = Session::new(Start::Running);
    ok(&mut s, Request::Attach);
    refuse_event(
        &mut s,
        ds(vec![frame(Tier::T0)]),
        Refusal::DebuggerNotEnabled,
    );
    let mut s = paused(Tier::T0);
    refuse_event(&mut s, ds(vec![frame(Tier::T0)]), Refusal::AlreadyPaused);
    let mut s = running();
    refuse_event(&mut s, ds(vec![]), Refusal::NoFrames);
    let mut other = frame(Tier::T0);
    other.script = sid(9);
    refuse_event(
        &mut s,
        ds(vec![frame(Tier::T0), other]),
        Refusal::UnknownScript(sid(9)),
    );
    for reason in [
        PauseReason::BreakOnStart,
        PauseReason::Step,
        PauseReason::PauseRequest,
        PauseReason::Exception,
        PauseReason::PromiseRejection,
    ] {
        refuse_event(
            &mut s,
            pause(reason, vec![frame(Tier::T0)], vec![]),
            Refusal::Unrequested(reason),
        );
    }
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(&mut s, url_bp("file:///b.js", 3));
    refuse_event(
        &mut s,
        pause(PauseReason::Breakpoint, vec![frame(Tier::T0)], vec![]),
        Refusal::HitMismatch,
    );
    refuse_event(
        &mut s,
        ds(vec![frame(Tier::T0)]).with_hit(bid(1)),
        Refusal::HitMismatch,
    );
    refuse_event(
        &mut s,
        pause(PauseReason::Breakpoint, vec![frame(Tier::T0)], vec![bid(7)]),
        Refusal::UnknownBreakpoint(bid(7)),
    );
    // Breakpoint 2 is armed in script 2, the top frame is in script 1.
    refuse_event(
        &mut s,
        pause(PauseReason::Breakpoint, vec![frame(Tier::T0)], vec![bid(2)]),
        Refusal::UnknownBreakpoint(bid(2)),
    );
    for tier in [Tier::Jit, Tier::Aot] {
        refuse_event(
            &mut s,
            pause(PauseReason::Breakpoint, vec![frame(tier)], vec![bid(1)]),
            Refusal::TopFrameNotT0(tier),
        );
        refuse_event(&mut s, ds(vec![frame(tier)]), Refusal::TopFrameNotT0(tier));
        ok(&mut s, Request::Pause);
        ok_event(
            &mut s,
            pause(PauseReason::PauseRequest, vec![frame(Tier::T0)], vec![]),
        );
        ok(&mut s, Request::Step(StepKind::Into));
        // The step ends at a poll of machine code.
        ok_event(&mut s, pause(PauseReason::Step, vec![frame(tier)], vec![]));
        ok(&mut s, Request::Step(StepKind::Into));
        ok_event(&mut s, ds(vec![frame(Tier::T0)]));
        ok(&mut s, Request::Resume);
    }
}

trait WithHit {
    fn with_hit(self, id: BreakpointId) -> Event;
}

impl WithHit for Event {
    fn with_hit(self, id: BreakpointId) -> Event {
        match self {
            Event::Paused(mut p) => {
                p.hit.push(id);
                Event::Paused(p)
            }
            e => e,
        }
    }
}

/// No `data.reasons`: a pause with one reason.
const NO_REASONS: &[&str] = &[];

/// The CDP reason and `data.reasons` of the current pause.
fn cdp_of(s: &Session) -> (&'static str, &'static [&'static str]) {
    (s.cdp_reason().expect("paused"), s.cdp_reasons())
}

// E2, the pause rule: a step or the start that ends on a breakpoint (M: node 24.22.1 pauses
// once with reason "ambiguous", data.reasons [step or start, "other"] and the hit).
#[test]
fn e2_a_step_or_the_start_that_ends_on_a_breakpoint_is_ambiguous() {
    let mut s = paused(Tier::T0);
    ok(&mut s, url_bp("file:///a.js", 3));
    for k in [StepKind::Into, StepKind::Over, StepKind::Out] {
        ok(&mut s, Request::Step(k));
        ok_event(
            &mut s,
            pause(PauseReason::Step, vec![frame(Tier::T0)], vec![bid(1)]),
        );
        assert_eq!(cdp_of(&s), ("ambiguous", &["step", "other"][..]));
        assert_eq!(s.pause().unwrap().hit, vec![bid(1)]);
    }
    // With no hit, a step stays "step".
    ok(&mut s, Request::Step(StepKind::Over));
    ok_event(
        &mut s,
        pause(PauseReason::Step, vec![frame(Tier::T0)], vec![]),
    );
    assert_eq!(cdp_of(&s), ("step", NO_REASONS));
    // The start: a breakpoint on the first statement.
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(&mut s, Request::RunIfWaiting);
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///a.js".into(),
        },
    );
    ok_event(
        &mut s,
        pause(
            PauseReason::BreakOnStart,
            vec![frame(Tier::T0)],
            vec![bid(1)],
        ),
    );
    assert_eq!(cdp_of(&s), ("ambiguous", &["Break on start", "other"][..]));
    // The other reasons keep one CDP reason.
    let mut s = paused(Tier::T0);
    assert_eq!(cdp_of(&s), ("other", NO_REASONS));
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(&mut s, Request::Resume);
    ok_event(
        &mut s,
        pause(PauseReason::Breakpoint, vec![frame(Tier::T0)], vec![bid(1)]),
    );
    assert_eq!(cdp_of(&s), ("other", NO_REASONS));
}

#[test]
fn e2_a_step_or_start_hit_is_checked_like_a_breakpoint_hit() {
    // Breakpoint 1 is armed in script 1 (the top frame's script), breakpoint 2 in script 2.
    let mut s = paused(Tier::T0);
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(&mut s, url_bp("file:///b.js", 3));
    ok(&mut s, Request::Step(StepKind::Over));
    for id in [bid(2), bid(7)] {
        refuse_event(
            &mut s,
            pause(PauseReason::Step, vec![frame(Tier::T0)], vec![id]),
            Refusal::UnknownBreakpoint(id),
        );
    }
    // A pause with a hit needs a T0 top frame (S6), also a BreakOnStart pause.
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok(&mut s, url_bp("file:///a.js", 3));
    ok(&mut s, Request::RunIfWaiting);
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///a.js".into(),
        },
    );
    for tier in [Tier::Jit, Tier::Aot] {
        refuse_event(
            &mut s,
            pause(PauseReason::BreakOnStart, vec![frame(tier)], vec![bid(1)]),
            Refusal::TopFrameNotT0(tier),
        );
    }
    // A debugger statement, a pause request and an exception take no hit: the engine reports a
    // breakpoint at a `debugger` statement as a Breakpoint pause (node: "other" with the hit).
    ok_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![frame(Tier::T0)], vec![]),
    );
    ok(&mut s, Request::Resume);
    ok(&mut s, Request::Pause);
    ok(&mut s, Request::PauseOnExceptions(ExceptionPauses::All));
    for reason in [
        PauseReason::DebuggerStatement,
        PauseReason::PauseRequest,
        PauseReason::Exception,
        PauseReason::PromiseRejection,
    ] {
        refuse_event(
            &mut s,
            pause(reason, vec![frame(Tier::T0)], vec![bid(1)]),
            Refusal::HitMismatch,
        );
    }
}

// E2, the pause rule: a pending step leads every pause but an exception pause, and the pending
// start leads a BreakOnStart, Breakpoint or DebuggerStatement pause (M: node 24.22.1 gives
// "ambiguous", data.reasons [step or "Break on start", "other"] and no hit for a stepOver onto a
// `debugger` statement, the start on a `debugger` statement and a Debugger.pause while a
// stepOver runs; V8 OnDebugBreak adds the step reason, its exception path does not and keeps the
// step).
#[test]
fn e2_a_pending_step_or_start_leads_the_pause() {
    let step_other: &[&str] = &["step", "other"];
    let mut s = paused(Tier::T0);
    ok(&mut s, url_bp("file:///a.js", 3));
    // A step onto a `debugger` statement: no hit.
    ok(&mut s, Request::Step(StepKind::Over));
    ok_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0)],
            vec![],
        ),
    );
    assert_eq!(cdp_of(&s), ("ambiguous", step_other));
    assert!(s.pause().unwrap().hit.is_empty());
    // A step that stops at a breakpoint in a called function, reported as Breakpoint.
    ok(&mut s, Request::Step(StepKind::Over));
    ok_event(
        &mut s,
        pause(
            PauseReason::Breakpoint,
            vec![frame(Tier::T0), frame(Tier::T0)],
            vec![bid(1)],
        ),
    );
    assert_eq!(cdp_of(&s), ("ambiguous", step_other));
    // A pause request while a step runs (any tier).
    ok(&mut s, Request::Step(StepKind::Over));
    ok(&mut s, Request::Pause);
    ok_event(
        &mut s,
        pause(PauseReason::PauseRequest, vec![frame(Tier::Jit)], vec![]),
    );
    assert_eq!(cdp_of(&s), ("ambiguous", step_other));
    // An exception while a step runs keeps its one reason, and the step stays pending: after
    // Resume a `debugger` statement is "ambiguous" (M: node 24.22.1, a stepOver over a call that
    // throws, then a `debugger` statement in the catch block).
    ok(&mut s, Request::PauseOnExceptions(ExceptionPauses::All));
    ok(&mut s, Request::Step(StepKind::Over));
    ok_event(
        &mut s,
        pause(PauseReason::Exception, vec![frame(Tier::Jit)], vec![]),
    );
    assert_eq!(cdp_of(&s), ("exception", NO_REASONS));
    ok(&mut s, Request::Resume);
    ok_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0)],
            vec![],
        ),
    );
    assert_eq!(cdp_of(&s), ("ambiguous", step_other));
    // That pause dropped the step: a `debugger` statement is "other" again.
    ok(&mut s, Request::Resume);
    ok_event(
        &mut s,
        pause(
            PauseReason::DebuggerStatement,
            vec![frame(Tier::T0)],
            vec![],
        ),
    );
    assert_eq!(cdp_of(&s), ("other", NO_REASONS));
    ok(&mut s, Request::Resume);
    assert_eq!((s.cdp_reason(), s.cdp_reasons()), (None, NO_REASONS));
    // The start on a `debugger` statement, and on a breakpoint reported as Breakpoint.
    for (reason, hit) in [
        (PauseReason::DebuggerStatement, vec![]),
        (PauseReason::Breakpoint, vec![bid(1)]),
    ] {
        let mut s = Session::new(Start::Waiting);
        ok(&mut s, Request::Attach);
        ok(&mut s, Request::Enable(Domain::Debugger));
        ok(&mut s, url_bp("file:///a.js", 3));
        ok(&mut s, Request::RunIfWaiting);
        ok_event(
            &mut s,
            Event::ScriptParsed {
                id: sid(1),
                url: "file:///a.js".into(),
            },
        );
        ok_event(&mut s, pause(reason, vec![frame(Tier::T0)], hit));
        assert_eq!(cdp_of(&s), ("ambiguous", &["Break on start", "other"][..]));
    }
}

// E2, the pause rule: an exception pause keeps a pending step and the pending start (M: node
// 24.22.1: a stepOver or a stepOut over a call that throws pauses with "exception" and no
// data.reasons, and after Resume the step ends with a "step" pause; a caught throw in a preload
// before the start pauses with "exception", and after Resume the start comes. V8 OnException does
// not clear the step).
#[test]
fn e2_an_exception_pause_keeps_the_pending_step_and_start() {
    for (k, reason) in [
        (StepKind::Over, PauseReason::Exception),
        (StepKind::Out, PauseReason::Exception),
        (StepKind::Over, PauseReason::PromiseRejection),
    ] {
        let mut s = paused(Tier::T0);
        ok(&mut s, Request::PauseOnExceptions(ExceptionPauses::All));
        ok(&mut s, Request::Step(k));
        ok_event(&mut s, pause(reason, vec![frame(Tier::Jit)], vec![]));
        assert_eq!(cdp_of(&s), (reason.cdp(), NO_REASONS));
        ok(&mut s, Request::Resume);
        ok_event(
            &mut s,
            pause(PauseReason::Step, vec![frame(Tier::T0)], vec![]),
        );
        assert_eq!(cdp_of(&s), ("step", NO_REASONS));
        // The step pause ends the step.
        ok(&mut s, Request::Resume);
        refuse_event(
            &mut s,
            pause(PauseReason::Step, vec![frame(Tier::T0)], vec![]),
            Refusal::Unrequested(PauseReason::Step),
        );
    }
    // The start: a preload (script 1) throws before the main script (script 2) starts.
    let mut s = Session::new(Start::Waiting);
    ok(&mut s, Request::Attach);
    ok(&mut s, Request::Enable(Domain::Debugger));
    ok(&mut s, Request::PauseOnExceptions(ExceptionPauses::All));
    ok(&mut s, Request::RunIfWaiting);
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(1),
            url: "file:///pre.js".into(),
        },
    );
    ok_event(
        &mut s,
        pause(PauseReason::Exception, vec![frame(Tier::T0)], vec![]),
    );
    assert_eq!(cdp_of(&s), ("exception", NO_REASONS));
    ok(&mut s, Request::Resume);
    ok_event(
        &mut s,
        Event::ScriptParsed {
            id: sid(2),
            url: "file:///main.js".into(),
        },
    );
    let mut main = frame(Tier::T0);
    main.script = sid(2);
    ok_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![main.clone()], vec![]),
    );
    assert_eq!(cdp_of(&s), ("Break on start", NO_REASONS));
    // The start pause ends the start.
    ok(&mut s, Request::Resume);
    refuse_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![main], vec![]),
        Refusal::Unrequested(PauseReason::BreakOnStart),
    );
}

/// A frame of tools/cdp/fixtures/session.js (script 1) with node's scope chain (M: node 24.22.1
/// scope types and names; the binding homes are D).
fn session_js_frame(function: &str, line: u32, column: u32) -> Frame {
    use ep9_inspector::session::BindingHome::{Context as C, Frame as R};
    let closure = || scope(ScopeKind::Closure, &[("add", C)]);
    let global = || scope(ScopeKind::Global, &[]);
    let scopes = match function {
        // The CommonJS wrapper: its parameters and the two functions are its locals.
        "" => vec![
            scope(
                ScopeKind::Local,
                &[
                    ("exports", R),
                    ("require", R),
                    ("module", R),
                    ("__filename", R),
                    ("__dirname", R),
                    ("add", C),
                    ("outer", R),
                ],
            ),
            global(),
        ],
        "outer" => vec![
            scope(ScopeKind::Local, &[("n", R), ("x", R), ("y", R)]),
            closure(),
            global(),
        ],
        "add" => vec![
            scope(ScopeKind::Local, &[("a", R), ("b", R), ("sum", R)]),
            closure(),
            global(),
        ],
        _ => unreachable!("{function}"),
    };
    Frame {
        tier: Tier::T0,
        script: sid(1),
        at: at(line, column),
        scopes,
    }
}

/// The steps of tools/cdp/scripts/session.json in model terms: what W9 and C2-b will run. The
/// frames have the golden's positions and node's scope chains; node's loader frames below the
/// top-level frame are left out (ep9 has no bootstrap JS, and the script does not check them).
#[test]
fn the_exit_5_session_in_model_terms() {
    let f = session_js_frame;
    let mut s = Session::new(Start::Waiting);
    assert_eq!(
        effects(&mut s, Request::Attach),
        vec![Effect::PopFuse(Fuse::InspectorSession)]
    );
    ok(&mut s, Request::Enable(Domain::Runtime));
    ok(&mut s, Request::Enable(Domain::Debugger));
    let o = ok(&mut s, url_bp("file:///session.js", 8));
    assert_eq!((o.reply, o.effects), (Reply::Breakpoint(bid(1)), vec![]));
    assert_eq!(
        effects(&mut s, Request::RunIfWaiting),
        vec![Effect::Start {
            break_on_start: true
        }]
    );
    assert_eq!(
        ok_event(
            &mut s,
            Event::ScriptParsed {
                id: sid(1),
                url: "file:///session.js".into()
            }
        )
        .effects,
        vec![Effect::Arm {
            id: bid(1),
            script: sid(1),
            at: at(8, 0),
            condition: None
        }]
    );
    let kinds = |s: &Session, frame: usize| -> Vec<&'static str> {
        s.pause().unwrap().frames[frame]
            .scopes
            .iter()
            .map(|sc| sc.kind.cdp())
            .collect()
    };
    ok_event(
        &mut s,
        pause(PauseReason::BreakOnStart, vec![f("", 11, 0)], vec![]),
    );
    assert_eq!(s.cdp_reason(), Some("Break on start"));
    assert_eq!(kinds(&s, 0), ["local", "global"]);
    ok(&mut s, Request::Resume);
    ok_event(
        &mut s,
        pause(
            PauseReason::Breakpoint,
            vec![f("outer", 8, 2), f("", 11, 22)],
            vec![bid(1)],
        ),
    );
    assert_eq!(s.cdp_reason(), Some("other"));
    // Golden line 7: the scope chain of outer.
    assert_eq!(kinds(&s, 0), ["local", "closure", "global"]);
    ok(&mut s, Request::ReadScope { frame: 0, scope: 0 });
    let steps = [
        (
            StepKind::Into,
            vec![f("add", 2, 14), f("outer", 8, 6), f("", 11, 22)],
        ),
        (
            StepKind::Over,
            vec![f("add", 3, 13), f("outer", 8, 6), f("", 11, 22)],
        ),
        (StepKind::Out, vec![f("outer", 9, 2), f("", 11, 22)]),
        (StepKind::Over, vec![f("outer", 9, 15), f("", 11, 22)]),
    ];
    for (k, frames) in steps {
        ok(&mut s, Request::Step(k));
        ok_event(&mut s, pause(PauseReason::Step, frames, vec![]));
        assert_eq!(s.cdp_reason(), Some("step"));
    }
    ok(&mut s, Request::EvaluateOnFrame { frame: 0 });
    ok(&mut s, Request::Evaluate);
    assert_eq!(effects(&mut s, Request::Resume), vec![Effect::Resume]);
    assert_eq!(
        effects(&mut s, Request::Detach),
        vec![Effect::Disarm {
            id: bid(1),
            script: sid(1)
        }]
    );
}

#[test]
fn cdp_names_and_errors() {
    let reasons = [
        (PauseReason::BreakOnStart, "Break on start"),
        (PauseReason::Breakpoint, "other"),
        (PauseReason::DebuggerStatement, "other"),
        (PauseReason::PauseRequest, "other"),
        (PauseReason::Step, "step"),
        (PauseReason::Exception, "exception"),
        (PauseReason::PromiseRejection, "promiseRejection"),
    ];
    for (r, name) in reasons {
        assert_eq!(r.cdp(), name);
    }
    let scopes = [
        (ScopeKind::Local, "local", false),
        (ScopeKind::Block, "block", false),
        (ScopeKind::Catch, "catch", false),
        (ScopeKind::Closure, "closure", false),
        (ScopeKind::With, "with", true),
        (ScopeKind::Eval, "eval", false),
        (ScopeKind::Script, "script", false),
        (ScopeKind::Module, "module", false),
        (ScopeKind::Global, "global", true),
    ];
    for (k, name, object) in scopes {
        assert_eq!((k.cdp(), k.is_object()), (name, object));
    }
    // The V8 agent texts (decision S10), as node 24.22.1 sends them.
    assert_eq!(
        Refusal::DebuggerNotEnabled.cdp_error(),
        (-32000, "Debugger agent is not enabled")
    );
    assert_eq!(
        Refusal::NotPaused.cdp_error(),
        (-32000, "Can only perform operation while paused.")
    );
    assert_eq!(
        Refusal::DuplicateBreakpoint.cdp_error(),
        (-32000, "Breakpoint at specified location already exists.")
    );
    assert_eq!(
        Refusal::UnknownScript(sid(1)).cdp_error(),
        (-32000, "Could not resolve breakpoint")
    );
    assert_eq!(
        Refusal::UnknownScope(1).cdp_error(),
        (-32000, "Could not find scope with given number")
    );
    assert_eq!(
        Refusal::UnknownVariable.cdp_error(),
        (-32603, "Internal error")
    );
    for kind in [ScopeKind::Global, ScopeKind::With] {
        assert_eq!(
            Refusal::ObjectScope(kind).cdp_error(),
            (-32603, "Internal error")
        );
    }
    // The H24 refusal is a protocol error (-32000), the code the R18 script's variant expects.
    assert_eq!(Refusal::FrameNotT0(Tier::Jit).cdp_error().0, -32000);
    assert_eq!(Refusal::HitMismatch.cdp_error().0, -32603);
}

/// The fuse indices and names equal the H31 static list of ep9_vm (append-only).
#[test]
fn fuse_indices_match_the_ep9_vm_static_list() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ep9_vm/src/fuse.rs");
    let text = std::fs::read_to_string(&path).expect("read crates/ep9_vm/src/fuse.rs");
    let start = text
        .find("pub(crate) const STATIC: [&str; ")
        .expect("the STATIC list");
    let body = &text[start..];
    let body = &body[body.find("= [").expect("list start") + 3..body.find("];").expect("list end")];
    let names: Vec<&str> = body
        .split(',')
        .map(|n| n.trim().trim_matches('"'))
        .filter(|n| !n.is_empty())
        .collect();
    for f in [Fuse::InspectorSession, Fuse::DebuggerBindingWrite] {
        assert_eq!(
            names.get(f.static_index()).copied(),
            Some(f.name()),
            "{f:?} in {}",
            path.display()
        );
    }
}
