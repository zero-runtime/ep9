//! Two declarations of one name, one of them in a block (ECMA-262 14.2.1 and the like, Annex B.3):
//! which pairs are a SyntaxError, and what the name is before, in and after the block.
//!
//! `redeclare/table.tsv` has 18 kinds of code, 37 outer and 45 inner forms: 29,970 programs, with
//! the results of node 24. Its head says how a program is made, and where the spec says another
//! thing than node. The rule is in `ep9_frontend/src/scope/redeclare.rs`.

mod common;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Write;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, LazyEval, SourceOpts, Strictness};
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult, Local,
};

const TABLE: &str = include_str!("redeclare/table.tsv");

thread_local! {
    static OUT: RefCell<String> = const { RefCell::new(String::new()) };
}

/// `out(text)`: the reads of a program.
fn out<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    OUT.with_borrow_mut(|o| *o = text);
    Ok(Local::undefined())
}

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        other => CompileFailure::Internal(other.to_string()),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// The rows of one list of the table, without its name.
fn list(kind: &str) -> Vec<Vec<&'static str>> {
    let rows = TABLE.lines().map(|l| l.split('\t').collect::<Vec<_>>());
    rows.filter(|r| r[0] == kind)
        .map(|r| r[1..].to_vec())
        .collect()
}

/// Runs a script, or a module of this name: the error, if it has one.
fn run(iso: &mut Isolate, text: &str, module: Option<&str>) -> Result<(), String> {
    let opts = if module.is_some() {
        SourceOpts::module()
    } else {
        SourceOpts::script(Strictness::Sloppy)
    };
    let unit = match ep9_frontend::compile(text, opts, CompileOptions::default()) {
        Ok(unit) => unit,
        Err(CodegenError::Compile(CompileError::Syntax(_))) => return Err("SyntaxError".into()),
        Err(e) => return Err(format!("no code: {e}")),
    };
    let ran = iso.with_cx_checkpoint(|cx| {
        if let Some(name) = module {
            let mut resolve = |_: &str, spec: &str| Err(spec.to_owned());
            let mut load = |name: &str| Err(CompileFailure::Internal(name.to_owned()));
            cx.run_module(unit, name, &mut resolve, &mut load)
                .map(|_| ())
        } else {
            cx.run_script(unit, "s.js").map(|_| ())
        }
    });
    ran.map_err(|e| match e.message.split_once(':') {
        Some((name, _)) => name.to_owned(),
        None => e.message,
    })
}

/// The results of one outer form for the contexts `only`, as the rows of the table.
fn results(outer: &[&str], only: fn(&str) -> bool) -> Vec<String> {
    let text = |name: &str| list(name)[0][0];
    let (prelude, read, closure) = (text("prelude"), text("read"), text("closure"));
    let contexts = list("context");
    let mut iso = Isolate::new(IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    common::lazy_default(&mut iso);
    iso.register_host_function("out", 1, out);
    run(&mut iso, prelude, None).expect("the prelude runs");
    let mut rows = Vec::new();
    for (n, inner) in list("inner").iter().enumerate() {
        // The letters of the contexts with each result, in the order of the first one.
        let mut by_result: Vec<(String, String)> = Vec::new();
        for (letter, context) in ('a'..).zip(&contexts).filter(|(_, c)| only(c[0])) {
            let body = outer[1].replacen("INNER", &format!("# {} # %", inner[1]), 1);
            let name = format!("f{n}{letter}");
            let program = context[2]
                .replacen("BODY", &format!("# {body} # %"), 1)
                .replace('#', read)
                .replace('%', closure)
                .replace('@', &name);
            let module = (context[1] == "module").then_some(name.as_str());
            let ran = run(&mut iso, &program, module);
            run(&mut iso, "out(r.join(' ')); r.length = 0;", None).expect("the reads");
            let reads = OUT.take();
            let result = match ran {
                Ok(()) => reads,
                Err(e) if e == "SyntaxError" => e,
                Err(e) => format!("{e} {reads}"),
            };
            match by_result.iter_mut().find(|(r, _)| *r == result) {
                Some((_, letters)) => letters.push(letter),
                None => by_result.push((result, letter.into())),
            }
        }
        for (result, letters) in by_result {
            rows.push([outer[0], inner[0], &letters, &result].join("\t"));
        }
    }
    rows
}

/// The rows of the table for the contexts `only`: of a pair with rows `!` those, not the rows `=`.
fn wanted(only: fn(&str) -> bool) -> BTreeSet<String> {
    let contexts = list("context");
    let context = |letter: char| contexts[letter as usize - 'a' as usize][0];
    let (node, spec) = (list("="), list("!"));
    let of_pair = |r: &[&str]| spec.iter().any(|s| s[..2] == r[..2]);
    let rows = node.iter().filter(|r| !of_pair(r)).chain(&spec);
    let rows = rows.filter_map(|r| {
        let letters: String = r[2].chars().filter(|&l| only(context(l))).collect();
        (!letters.is_empty()).then(|| [r[0], r[1], &letters, r[3]].join("\t"))
    });
    rows.collect()
}

/// Every program of the contexts `only` gives what the table says.
fn compare(mode: LazyEval, only: fn(&str) -> bool) {
    let part = move |part: usize| {
        let outers = list("outer").into_iter().skip(part).step_by(4);
        let rows = outers.flat_map(|outer| results(&outer, only));
        common::in_lazy_mode(mode, || rows.collect::<Vec<_>>())
    };
    let threads: Vec<_> = (0..4)
        .map(|n| std::thread::spawn(move || common::on_big_stack(move || part(n))))
        .collect();
    let threads = threads.into_iter();
    let rows: BTreeSet<String> = threads.flat_map(|t| t.join().expect("no panic")).collect();
    let want = wanted(only);
    let pairs = list("outer").len() * list("inner").len();
    assert!(want.len() >= pairs, "{} rows, {pairs} pairs", want.len());
    let pair = |r: &str| r.split('\t').take(2).map(str::to_owned).collect::<Vec<_>>();
    let mut wrong = String::new();
    for r in rows.difference(&want).take(40) {
        let _ = writeln!(wrong, "ep9   {r}");
        for w in want.iter().filter(|w| pair(w) == pair(r)) {
            let _ = writeln!(wrong, "table {w}");
        }
    }
    let n = rows.difference(&want).count();
    assert!(n == 0, "{n} rows are not in the table:\n{wrong}");
    assert_eq!(rows.len(), want.len());
}

#[test]
fn each_pair_is_as_in_node() {
    compare(LazyEval::Off, |_| true);
}

/// The texts of `eval` and `Function` compile lazily.
#[test]
fn each_pair_is_as_in_node_with_lazy_functions() {
    compare(LazyEval::Force, |context| {
        context.starts_with("eval") || context == "Function"
    });
}
