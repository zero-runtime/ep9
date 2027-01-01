//! The paths of T1 text in the place of a step (`ep9_baseline` `templates/{typed,for_in,make}.rs`): they are
//! what runs. A path gives the result of T0, and so does its way out, so a result alone does not say which of the
//! two answered. Here the text gets a changed fact:
//!
//! ```text
//! f with the real facts      the result of T0
//! f with 1 changed fact      a changed result: the path answered
//!                            the result of T0: the path left the case to the step
//! ```
//!
//! | Change | The path then gives |
//! |---|---|
//! | the place of the strings with 1 character, + 1 | the character after the right one |
//! | the results of `typeof`, 1 place on | the name of the next type |
//! | the first key of a key array, + 1 | the key after the right one |
//! | the value of a fuse that holds, 0 for 1 | an own element, where a setter of the prototype has the store |
//! | %Function.prototype% for %Array.prototype% | the same, with the fuse of all prototypes popped |
//!
//! Each way out against node is in the e2e programs: `arrays/keyed-views-and-characters.js`,
//! `loops/for_in_shapes_that_change.js`, `typeof/sites_of_each_type.js`, `arrays/literals_with_each_value.js`
//! and `strings/joins_of_each_kind.js`.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::{Control, StepFacts};
use ep9_vm::tier::TierStart;
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};
use t1::{Plan, plan, seen};

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after `secs`
/// seconds. A panic in the worker is the test's panic.
fn guarded(secs: u64, f: impl FnOnce() + Send + 'static) {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            f();
            let _ = tx.send(());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after {secs} s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

/// The control form and the dispatch that runs it.
const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::DEFAULT),
    (Control::Threaded, Dispatch::Sibling),
];

/// `f(...args)` 6 times in a new isolate, `f` with T1 code under `p`: the last 2 results.
fn results(body: &str, args: &str, dispatch: Dispatch, p: Plan) -> String {
    let src = format!(
        "function f(a, b, c) {{ {body} }}
         function first(a) {{ return a[0]; }}
         function fill(a, v) {{ a[0] = v; return a; }}
         function chain(o) {{ function P() {{}} P.prototype = {{ z: 1 }}; const r = new P(); for (const k in o) r[k] = 1; return r; }}
         function above(a) {{ return Object.setPrototypeOf(a, {{ set 1(v) {{}}, set 3(v) {{}}, set 5(v) {{}} }}); }}
         function room(a) {{ a.push(9); a.pop(); return a; }}
         function under(a) {{ Object.create(a); return a; }}
         function callable(a) {{ Object.defineProperty(Function.prototype, 1, {{ set(v) {{}}, configurable: true }}); return Object.setPrototypeOf(a, Function.prototype); }}
         function popped(a) {{ Object.prototype[99] = 0; return a; }}
         const r = [];
         for (let k = 0; k < 500; k++); // past the record window: a keyed load misses there
         const all = 'abcd'; for (let k = 0; k < 4; k++) all[k]; // the strings of 1 character are made at the first use
         for (let k = 0; k < 6; k++) r.push(f({args}));
         `${{r[4]}},${{r[5]}}`;"
    );
    let unit = ep9_frontend::compile_script_with_completion(&src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let exec = ExecOptions::jit()
        .feedback(Feedback::FULL)
        .tier_hooks(&t1::HOOKS, TierStart::FirstEntry);
    let config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    plan(Some(p));
    let text = iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    });
    let seen = seen();
    plan(None);
    let error = text.as_ref().err().map(|e| &e.message);
    assert_eq!(seen.len(), 1, "{body} {args}: {seen:?} {error:?}");
    assert!(seen[0].result.is_ok(), "{body}: no code: {seen:?}");
    text.unwrap_or_else(|e| panic!("{body} {args}: {}", e.message))
}

fn next_character(s: &mut StepFacts) {
    s.chars += 8;
}
fn next_name(s: &mut StepFacts) {
    s.type_names.rotate_left(1);
}
fn next_key(s: &mut StepFacts) {
    s.keys_data += 8;
}
fn popped_fuse(s: &mut StepFacts) {
    s.intact = 0;
}
/// The root before the one of %Array.prototype% is %Function.prototype%.
fn function_prototype(s: &mut StepFacts) {
    s.array_prototype -= 8;
}

type Row = (
    &'static str,
    &'static str,
    fn(&mut StepFacts),
    &'static str,
    &'static str,
);

/// The body and the arguments of `f`, the change, the result, and the result with the change.
const ROWS: &[Row] = &[
    // The characters of a string: a flat one, one with 2 bytes for each, a slice, a join that is flat. A character
    // above 0xFF is a new string, and past the end there is none.
    ("return a[b]", "'abc', 1", next_character, "b", "c"),
    ("return a[b]", "'a\\u0101c', 2", next_character, "c", "d"),
    (
        "return a[b]",
        "'a\\u0101c', 1",
        next_character,
        "\u{101}",
        "\u{101}",
    ),
    (
        "return a[b]",
        "'abc', 3",
        next_character,
        "undefined",
        "undefined",
    ),
    (
        "return a[b]",
        "'abc', -1",
        next_character,
        "undefined",
        "undefined",
    ),
    // `typeof`.
    ("return typeof a", "1", next_name, "number", "number"),
    ("return typeof a", "1.5", next_name, "number", "undefined"),
    (
        "return typeof a",
        "undefined",
        next_name,
        "undefined",
        "object",
    ),
    ("return typeof a", "null", next_name, "object", "boolean"),
    ("return typeof a", "true", next_name, "boolean", "string"),
    ("return typeof a", "'x'", next_name, "string", "symbol"),
    ("return typeof a", "1n", next_name, "bigint", "object"),
    ("return typeof a", "[]", next_name, "object", "function"),
    ("return typeof a", "f", next_name, "function", "object"),
    // The keys of a `for-in`, from the second one on and from the first: an object, and one with a key of its
    // prototype. The loop ends before the last key, whose next one is no key.
    (KEYS, "{ a: 1, b: 2, c: 3 }", next_key, "ab", "bc"),
    (KEYS, "chain({ a: 1, b: 2, c: 3 })", next_key, "ab", "bc"),
    (FIRST, "{ a: 1, b: 2, c: 3 }", next_key, "a", "b"),
    // An Array and a string have no kept key array.
    (KEYS, "[5, 6, 7]", next_key, "01", "01"),
    (KEYS, "'xyz'", next_key, "01", "01"),
    // A store of an element that is not there: a hole and the one at the length, for each kind of the elements.
    (OWN, "above([1, , 3]), 1, 7", popped_fuse, "false", "true"),
    (
        OWN,
        "above(room([1, 2, 3])), 3, 7",
        popped_fuse,
        "false",
        "true",
    ),
    (
        OWN,
        "above(room([1.5, 2, 3])), 3, 7",
        popped_fuse,
        "false",
        "true",
    ),
    (
        OWN,
        "above([1.5, , 3.5]), 1, 7.5",
        popped_fuse,
        "false",
        "true",
    ),
    (
        OWN,
        "above([1.5, , 3.5]), 1, 7",
        popped_fuse,
        "false",
        "true",
    ),
    (
        OWN,
        "above(['a', , 3]), 1, 'c'",
        popped_fuse,
        "false",
        "true",
    ),
    (
        OWN,
        "above(['a', , 3]), 1, 2.5",
        popped_fuse,
        "false",
        "true",
    ),
    // The other guards: a value of another kind, an index past the length, no room for it, an Array that is
    // not extensible, and one that is a prototype.
    (
        OWN,
        "above([1, , 3]), 1, 7.5",
        popped_fuse,
        "false",
        "false",
    ),
    (
        OWN,
        "above([1.5, , 3]), 1, 'c'",
        popped_fuse,
        "false",
        "false",
    ),
    (OWN, "above([1, , 3]), 5, 7", popped_fuse, "false", "false"),
    (OWN, "above([1, 2, 3]), 3, 7", popped_fuse, "false", "false"),
    (
        OWN,
        "Object.preventExtensions(above([1, , 3])), 1, 7",
        popped_fuse,
        "false",
        "false",
    ),
    (
        OWN,
        "under(above([1, , 3])), 1, 7",
        popped_fuse,
        "false",
        "false",
    ),
    // Some prototype has an index key, so the first fuse is popped. The path still takes an Array right under the
    // initial %Array.prototype% while the initial prototypes have none; no other Array, and no Array after that.
    (
        OWN,
        "callable([1, , 3]), 1, 7",
        function_prototype,
        "false",
        "true",
    ),
    (
        OWN,
        "callable(room([1.5, ,])), 1, 7",
        function_prototype,
        "false",
        "true",
    ),
    (
        OWN,
        "Object.setPrototypeOf(callable([1, , 3]), { set 1(v) {} }), 1, 7",
        function_prototype,
        "false",
        "false",
    ),
    // (A value that is no int32 also reads the elements kind of the Array after the test of the prototype.)
    (
        OWN,
        "callable(['a', , 3]), 1, 'c'",
        function_prototype,
        "false",
        "true",
    ),
    (
        OWN,
        "callable([1.5, , 3.5]), 1, 7.5",
        function_prototype,
        "false",
        "true",
    ),
    (
        OWN,
        "callable([1, , 3]), 1, 'c'",
        function_prototype,
        "false",
        "false",
    ),
    (
        OWN,
        "popped(callable([1, , 3])), 1, 7",
        function_prototype,
        "false",
        "false",
    ),
];
const OWN: &str = "a[b] = c; return a[b] === c";
const KEYS: &str =
    "let r = ''; for (const k in a) { r = r + k; if (r.length > 1) break; } return r";
const FIRST: &str = "for (const k in a) return k";

#[test]
fn the_path_is_what_runs() {
    guarded(300, rows);
}

fn rows() {
    let mut wrong = Vec::new();
    for &(body, args, change, real, changed) in ROWS {
        for (control, dispatch) in ARMS {
            for (steps, want) in [(None, real), (Some(change), changed)] {
                let p = Plan {
                    control,
                    count: false,
                    only: Some(1),
                    steps,
                    ..Plan::default()
                };
                let got = results(body, args, dispatch, p);
                if got != format!("{want},{want}") {
                    let changed = steps.is_some();
                    wrong.push(format!(
                        "{body} | {args} | {control:?} changed={changed}: {got}, not {want}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
