//! The question that [`enter_loop`] asks a T0 frame before it goes over: does it show what the text behind the loop
//! header takes for true? In code of the front end each frame does (sloppy code gets an object as its receiver, and
//! a context is where the scopes say), so the needs of the entry are set by hand here.

use super::*;
use crate::vm::IsolateTier;
use ep9_baseline::LoopNeeds;
use std::cell::RefCell;

thread_local! {
    static NEEDS: RefCell<LoopNeeds> = RefCell::new(LoopNeeds::default());
}

/// [`enter_loop`] with the needs [`NEEDS`] in the entry.
fn with_needs(cx: &mut TierCx<'_>, f: FunctionRef<'_>, header: u32) -> usize {
    if let Some(start) = f.code_start() {
        let tier = cx.state().as_deref_mut();
        let tier = tier.and_then(|s| s.downcast_mut::<IsolateTier>());
        let tier = tier.expect("the tier state");
        let mut place = tier.loop_at(start, header).expect("an entry").clone();
        place.needs = NEEDS.with_borrow(Clone::clone);
        tier.set_loops(start, Box::new([place]));
    }
    enter_loop(cx, f, header)
}

/// Code at a poll of a loop only, so the frame that polls is one of T0.
static HOOKS: TierHooks = TierHooks {
    on_hot: |cx, f, reason| {
        if reason == HotReason::LoopPoll {
            offer(cx, f, Control::Threaded);
        }
    },
    on_osr: with_needs,
    on_invalidate: |_, _| {},
};

/// True if the loop of `inner` went over, with this receiver and these needs in its entry. The current context of
/// `inner` is the one of `outer`, with `a` and `b`; its parameter `n` is an int32.
fn goes_over(receiver: &str, needs: LoopNeeds) -> bool {
    let src = format!(
        "function outer(a, b) {{
             return function inner(n) {{
                 'use strict';
                 let s = 0;
                 for (let i = 0; i < n; i++) s = (s + a + b) | 0;
                 return s;
             }};
         }}
         outer(1, 2).call({receiver}, 30000);"
    );
    let before = ENTERED.load(Ordering::Relaxed);
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::Sampled);
    // With no optimization each instruction that T0 runs takes some of the native stack.
    let got = on_stack(4 << 10, 60, move || {
        NEEDS.set(needs);
        let config = IsolateConfig {
            dispatch: Dispatch::Sibling,
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        let unit =
            ep9_frontend::compile_script_with_completion(&src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        let got = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()));
        got.map_err(|e| e.message)
    });
    assert_eq!(got, Ok(Some(90_000)));
    ENTERED.load(Ordering::Relaxed) > before
}

#[test]
fn a_frame_goes_over_only_with_what_the_text_needs() {
    let _l = lock();
    // The first code of the process tests the unwinder for good, and that walk gives up after 65,536 native frames.
    // With no optimization a loop in T0 has more, so a small function goes first.
    let (t0, forced) = t0_and(FORCE, FIVES);
    assert_eq!(forced, t0);
    let context = |from, depth, slots| ContextNeed { from, depth, slots };
    let contexts = |c: &[ContextNeed]| LoopNeeds {
        receiver: false,
        contexts: c.to_vec(),
    };
    let object = || LoopNeeds {
        receiver: true,
        contexts: Vec::new(),
    };
    let there = context(None, 0, 2);
    let rows = [
        ("7", LoopNeeds::default(), true),
        ("{}", object(), true),
        ("7", object(), false),
        ("undefined", object(), false),
        ("7", contexts(&[there]), true),
        // More slots than the context has, and more contexts than there are.
        ("7", contexts(&[context(None, 0, 1000)]), false),
        ("7", contexts(&[context(None, 40, 0)]), false),
        // From a parameter that is an int32, and from a register that the function does not have.
        ("7", contexts(&[context(Some(-2), 0, 0)]), false),
        ("7", contexts(&[context(Some(1 << 20), 0, 0)]), false),
        ("7", contexts(&[context(Some(-9), 0, 0)]), false),
        // Each one counts.
        ("7", contexts(&[there, context(None, 0, 1000)]), false),
    ];
    for (receiver, needs, goes) in rows {
        assert_eq!(
            goes_over(receiver, needs.clone()),
            goes,
            "{receiver} {needs:?}"
        );
    }
}
