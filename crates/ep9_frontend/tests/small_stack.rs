//! Deep lazy eval texts, compiled for threads with small stacks: a unit or an error, never a crash,
//! and the same answer on each of them. `harness = false`: `main` runs on the main thread of the
//! process (1 MiB on Windows, 8 MiB elsewhere), as in a program that embeds the engine.
//!
//! ```text
//! each form x each depth --> on a thread with 256 MiB --> answers A
//!                        --> on the main thread ------+
//!                        --> on threads of 512 KiB,   +--> the same answers A
//!                            1 MiB, ..                |
//!                        --> near the least room -----+
//! ```
//!
//! - Each thread tells the front end where its stack ends (`run_small_jobs_here`). With the room for
//!   a small job the skeleton of a text and the first call of a function compile right there, else on
//!   the worker. The sizes around the least room find a walk that needs more than the job says.
//! - The crate is built as a program has it, with no `cfg(test)`: in a release build none of the
//!   checks of the test builds runs. A walk that goes too deep ends this process.
//! - The depths: far below the bounds of the recognizer, around them (its answer is then the skeleton
//!   or the full path), and above the caps of the full path (a RangeError).

use std::thread;

use ep9_bytecode::{EvalContext, FunctionId, FunctionRequest, SlotNames};
use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, LazyMode, compile_eval_lazy, compile_one,
};

/// A form of nesting: `open` n times, `mid`, `close` n times.
struct Form(&'static str, &'static str, &'static str, &'static str);

const FORMS: &[Form] = &[
    Form("block", "{", "0", "}"),
    Form("call", "f(", "0", ")"),
    Form("array", "[", "0", "]"),
    Form("object", "x = {a: ", "0", "}"),
    Form("class in a heritage", "(class extends ", "A", " {})"),
    Form("class in a key", "(class { [", "0", "]() { return 1; } })"),
    Form("class in a method", "(class { m() { ", "0", " } })"),
    Form("parentheses", "(", "0", ")"),
    Form("if", "if (a) ", "0", ""),
    Form("else if", "if (a) 1; else ", "0", ""),
    Form("loop", "for (;;) ", "0", ""),
    Form("block in a loop", "while (a) { ", "0", " }"),
    Form("try", "try { ", "0", " } finally { 1 }"),
    Form("switch", "switch (a) { case 1: ", "0", " }"),
    Form("sum", "", "1", " + 1"),
    Form("sum on the right", "1 + (", "1", ")"),
    Form("member calls", "", "a", ".b()"),
    Form("members", "", "a", ".b"),
    Form("arrow functions", "() => ", "0", ""),
    Form("functions", "(function () { ", "0", " })"),
    Form("called functions", "(function () { ", "0", " })()"),
    Form("conditions", "a ? 1 : ", "0", ""),
    Form("unary", "- ", "0", ""),
    Form("assignments", "a = ", "0", ""),
    Form("template", "`${", "0", "}`"),
    Form("default values", "(a = ", "0", ") => 1"),
    Form("regex groups", "", "/", ""),
];

impl Form {
    fn text(&self, n: usize) -> String {
        if self.2 == "/" {
            return format!("/{}a{}/", "(".repeat(n), ")".repeat(n));
        }
        [&self.1.repeat(n), self.2, &self.3.repeat(n)].concat()
    }
}

/// The recognizer takes at most 200 steps, and 2,000 operators in a chain. The caps of the full
/// path are 20,000 and 25,000.
const DEPTHS: &[usize] = &[1, 60, 180, 199, 201, 900, 1_990, 2_010, 30_000];

/// What the front end says of the text and, if its unit is lazy, of the first call of function 1.
#[derive(PartialEq)]
enum Answer {
    Unit(
        Box<(
            ep9_frontend::LazyCompiled,
            Option<ep9_bytecode::FragmentUnit>,
        )>,
    ),
    Error(CodegenError),
}

fn answer(text: &str) -> Answer {
    let context = EvalContext::default();
    let made = compile_eval_lazy(text, &context, CompileOptions::default(), LazyMode::Force);
    let made = match made {
        Ok(made) => made,
        Err(e) => return Answer::Error(e),
    };
    let one = made.lazy.then(|| {
        compile_one(&FunctionRequest {
            unit: &made.unit,
            function: FunctionId(1),
            context: &context,
            names: &SlotNames::default(),
        })
    });
    Answer::Unit(Box::new((made, one.flatten())))
}

/// The deep code outside of every function (the skeleton is deep), in a function, and both.
fn texts() -> Vec<(String, String)> {
    let mut texts = Vec::new();
    for form in FORMS {
        for &n in DEPTHS {
            let (deep, name) = (form.text(n), form.0);
            for (place, text) in [
                ("outside", format!("function w() {{ return 1; }} {deep}")),
                ("in a function", format!("function w() {{ {deep}\n}}")),
                ("both", format!("function w() {{ {deep}\n}} {deep}")),
            ] {
                texts.push((format!("{name}, {n}, {place}"), text));
            }
        }
    }
    texts
}

/// Compiles each text on this thread and compares with `want`. Gives the number of differences.
fn check(place: &str, texts: &[(String, String)], want: &[Answer]) -> usize {
    let low = ep9_platform::current_thread_stack_bounds().map_or(0, |bounds| bounds.low);
    ep9_frontend::run_small_jobs_here(low);
    let mut wrong = 0;
    for ((name, text), want) in texts.iter().zip(want) {
        if answer(text) != *want {
            println!("{place}: another answer for {name}");
            wrong += 1;
        }
    }
    println!("{place}: {} texts, {wrong} wrong", texts.len());
    wrong
}

fn on_thread<R: Send>(bytes: usize, job: impl FnOnce() -> R + Send) -> R {
    thread::scope(|threads| {
        let thread = thread::Builder::new().stack_size(bytes);
        let thread = thread.spawn_scoped(threads, job).expect("a thread");
        thread.join().expect("no panic")
    })
}

fn main() {
    let texts = texts();
    let want: Vec<_> = on_thread(256 << 20, || {
        texts.iter().map(|(_, text)| answer(text)).collect()
    });
    // The texts are what the test needs: lazy units with a first call, and RangeErrors.
    let (mut lazy, mut alone, mut range) = (0, 0, 0);
    for ((name, _), answer) in texts.iter().zip(&want) {
        match answer {
            Answer::Unit(made) => {
                lazy += usize::from(made.0.lazy);
                alone += usize::from(made.1.is_some());
            }
            Answer::Error(CodegenError::Compile(CompileError::Range(_))) => range += 1,
            Answer::Error(e) => panic!("{name}: {e}"),
        }
    }
    println!("{lazy} lazy units, {alone} functions alone, {range} RangeErrors");
    assert!(lazy > 200 && alone > 100 && range > 50);

    let mut wrong = check("the main thread", &texts, &want);
    // The least room for a small job is about 6.2 MiB in release builds and 15.1 MiB in debug builds.
    let least = if cfg!(debug_assertions) { 14 } else { 5 } << 20;
    let mut sizes = vec![512 << 10, 1 << 20, 2 << 20, 8 << 20, 64 << 20];
    sizes.extend((0..16).map(|i| least + i * (128 << 10)));
    let (texts, want) = (&texts, &want);
    // A few threads at a time: each one has a worker.
    for sizes in sizes.chunks(4) {
        wrong += thread::scope(|threads| {
            let started: Vec<_> = sizes
                .iter()
                .map(|&bytes| {
                    let place = format!("a stack of {} KiB", bytes >> 10);
                    let thread = thread::Builder::new().stack_size(bytes);
                    let job = move || check(&place, texts, want);
                    thread.spawn_scoped(threads, job).expect("a thread")
                })
                .collect();
            let ended = started.into_iter().map(|t| t.join().expect("no panic"));
            ended.sum::<usize>()
        });
    }
    assert_eq!(wrong, 0, "answers that depend on the stack");
}
