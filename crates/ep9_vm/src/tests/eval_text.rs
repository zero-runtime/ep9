//! Tests of the text that a unit shares with the string that eval got (`eval_text.rs`), with the hook
//! of a hand-built unit. The JS-level tests are in `crates/ep9_builtins/tests/eval_lazy.rs`.

use ep9_bytecode::{
    CodeKind, EvalContext, FunctionId, FunctionMeta, SourceText, UnitBuilder, UnitOptions,
    shared_text,
};

use super::{Asm, config, on_big_stack, opts};
use crate::eval_text::LENT_FROM;
use crate::{CompileFailure, CompileResult, CompilerHooks, Dispatch, Isolate, IsolateConfig};

/// `return 42` for each text, with the text that the VM offers; an error for one that starts with `bad`.
fn keeping(source: &str, _: &EvalContext) -> CompileResult {
    if source.starts_with("bad") {
        return Err(CompileFailure::Syntax("bad".into()));
    }
    let text = shared_text(source).expect("the VM offers it");
    let mut s = Asm::new(FunctionMeta::entry(CodeKind::Eval, false, 0));
    s.b.lda_smi(42).return_();
    let options = UnitOptions {
        code_kind: CodeKind::Eval,
        ..opts()
    };
    let mut u = UnitBuilder::with_text(text, options, Box::default());
    u.set_function(FunctionId(0), s.finish());
    Ok(u.finish().unwrap())
}

static KEEPING: CompilerHooks = CompilerHooks {
    compile_eval: keeping,
    compile_function: |_, _, _| unreachable!(),
    compile_script: |_| unreachable!(),
};

fn isolate(stress: bool) -> Isolate {
    super::isolate(IsolateConfig {
        compiler: Some(&KEEPING),
        ..config(Dispatch::ALL[0], stress)
    })
}

/// How the test makes the string that eval gets.
#[derive(Clone, Copy, Debug)]
enum Form {
    Flat,
    /// The two halves, joined.
    Rope,
    /// A slice of a string with `.0` bytes more.
    Slice(usize),
}

/// Runs eval of `text`. Whether its unit has the bytes of the string: then they are in the heap.
fn eval(iso: &mut Isolate, text: &str, form: Form) -> bool {
    let done = iso.with_cx(|cx| {
        let g = cx.global();
        let f = cx.get(g, "eval")?;
        let s = match form {
            Form::Flat => cx.new_string(text)?,
            Form::Rope => {
                let (a, b) = text.split_at(text.len() / 2);
                let (a, b) = (cx.new_string(a)?, cx.new_string(b)?);
                cx.string_concat(a, b)?
            }
            Form::Slice(more) => {
                let whole = cx.new_string(&format!("{}{text}", "/".repeat(more)))?;
                cx.substring(whole, more, more + text.len())?
            }
        };
        cx.call(f, g, &[s.into()]).map(|v| cx.display(v))
    });
    match done {
        Ok(v) => assert_eq!(v, "42"),
        Err(e) => assert_eq!(e.message, "SyntaxError: bad"),
    }
    let units = iso.rt.units.borrow();
    units.last().is_some_and(|u| u.text.get().is_some())
}

/// The source of the last unit.
fn source(iso: &Isolate) -> SourceText {
    let units = iso.rt.units.borrow();
    let source = &units.last().expect("a unit").unit.source;
    source.clone().expect("a source")
}

fn ascii(n: usize) -> String {
    "a = 'text'; ".repeat(n / 12 + 1)[..n].to_owned()
}

/// Which texts are lent. After the string died and other strings took the free memory, each source is
/// as before, with GC stress too.
#[test]
fn a_long_ascii_text_has_no_copy() {
    let n = LENT_FROM;
    let cases = [
        (ascii(n), Form::Flat, true),
        (ascii(n), Form::Rope, true),
        (ascii(n - 1), Form::Flat, false),
        (ascii(n - 1), Form::Rope, false),
        // A slice keeps its parent alive: at most twice its own bytes.
        (ascii(n), Form::Slice(n / 2), true),
        (ascii(n), Form::Slice(n + 8), false),
        // Latin-1 and two-byte strings have other bytes than their UTF-8 text.
        (ascii(n) + "\u{e9}", Form::Flat, false),
        (ascii(n) + "\u{4e00}", Form::Flat, false),
        (ascii(n) + "\u{4e00}", Form::Rope, false),
    ];
    for stress in [false, true] {
        let cases = cases.clone();
        on_big_stack(move || {
            let mut iso = isolate(stress);
            for (i, (text, form, lent)) in cases.iter().enumerate() {
                // Another text each time, so no case is a hit of the eval cache.
                let text = &format!("{i}{}", &text[1..]);
                let label = format!("case {i}, {form:?}, stress {stress}");
                assert_eq!(eval(&mut iso, text, *form), *lent, "{label}");
                iso.collect_garbage();
                for _ in 0..4 {
                    let other = "z".repeat(text.len());
                    iso.with_cx(|cx| cx.new_string(&other).map(|_| ()))
                        .expect("room");
                }
                iso.collect_garbage();
                assert!(&*source(&iso) == text.as_str(), "{label}");
            }
            iso.verify_heap().expect("a valid heap");
        });
    }
}

/// Only the string of a unit that has its text stays: not that of an error, and not that of a hit of
/// the eval cache, whose unit has the text of the first one.
#[test]
fn no_other_string_stays() {
    on_big_stack(|| {
        let mut iso = isolate(false);
        let n = 4 * LENT_FROM;
        let used = |iso: &mut Isolate| {
            iso.collect_garbage();
            iso.rt.heap.stats().last_marked_bytes
        };
        assert!(eval(&mut iso, &ascii(n), Form::Flat));
        let one = used(&mut iso);
        for _ in 0..8 {
            eval(&mut iso, &ascii(n), Form::Flat);
            eval(&mut iso, &format!("bad{}", ascii(n)), Form::Rope);
        }
        // An old word on the stack can keep one of them. If each of a kind stayed, it would be 8 * n.
        let now = used(&mut iso);
        assert!(
            now < one + 4 * n,
            "strings stay: {} of {n} bytes",
            (now - one) / n
        );
        assert!(eval(&mut iso, &format!("b{}", ascii(n)), Form::Flat));
        assert!(
            used(&mut iso) >= one + n,
            "the string of a new text is there"
        );
    });
}

/// A text that somebody holds longer than the isolate: a panic, no read of memory that is gone.
#[test]
fn a_text_ends_with_its_isolate() {
    on_big_stack(|| {
        let mut iso = isolate(false);
        assert!(eval(&mut iso, &ascii(LENT_FROM), Form::Flat));
        let lent = source(&iso);
        assert_eq!(lent.len(), LENT_FROM);
        let own = lent.clone().into_own();
        drop(iso);
        assert!(*own == *ascii(LENT_FROM));
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lent.len()));
        let message = *read
            .expect_err("a panic")
            .downcast::<&str>()
            .expect("a text");
        assert_eq!(message, "the text of a unit whose isolate is gone");
    });
}

/// A unit with a text of one isolate never runs in another one (T3), and a unit with a copy of it does.
#[test]
#[cfg(debug_assertions)]
fn a_unit_with_a_lent_text_stays_in_its_isolate() {
    on_big_stack(|| {
        let mut one = isolate(false);
        assert!(eval(&mut one, &ascii(LENT_FROM), Form::Flat));
        let unit = one.rt.units.borrow().last().expect("a unit").unit.clone();
        let mut own = unit.clone().into_inner();
        own.source = own.source.map(SourceText::into_own);
        let own = ep9_bytecode::verify(own).expect("a valid unit");
        let mut two = isolate(false);
        let mut run = |unit| two.with_cx(|cx| cx.run_script(unit, "x.js").map(|v| cx.display(v)));
        assert_eq!(run(own).expect("no error"), "42");
        let load = std::panic::AssertUnwindSafe(|| run(unit).map(drop));
        let message = *std::panic::catch_unwind(load)
            .expect_err("a panic")
            .downcast::<&str>()
            .expect("a text");
        assert_eq!(
            message,
            "a unit with the text of a string of another isolate"
        );
    });
}

/// A front end that goes on with a lent text after its answer (T4) does not stay unseen.
#[test]
#[cfg(debug_assertions)]
fn nobody_keeps_the_text_of_an_eval_that_failed() {
    std::thread_local! {
        static KEPT: core::cell::RefCell<Option<SourceText>> = const { core::cell::RefCell::new(None) };
    }
    static HOLDING: CompilerHooks = CompilerHooks {
        compile_eval: |source, _| {
            KEPT.set(shared_text(source));
            Err(CompileFailure::Syntax("bad".into()))
        },
        compile_function: |_, _, _| unreachable!(),
        compile_script: |_| unreachable!(),
    };
    on_big_stack(|| {
        let mut iso = super::isolate(IsolateConfig {
            compiler: Some(&HOLDING),
            ..config(Dispatch::ALL[0], false)
        });
        assert!(!eval(&mut iso, &ascii(LENT_FROM - 1), Form::Flat));
        let run = std::panic::AssertUnwindSafe(|| eval(&mut iso, &ascii(LENT_FROM), Form::Flat));
        let message = *std::panic::catch_unwind(run)
            .expect_err("a panic")
            .downcast::<&str>()
            .expect("a text");
        assert_eq!(
            message,
            "somebody still has the text of an eval that made no unit of it"
        );
        let kept = KEPT.take().expect("a text");
        let read = std::panic::AssertUnwindSafe(|| kept.len());
        assert!(std::panic::catch_unwind(read).is_err(), "the loan is over");
    });
}
