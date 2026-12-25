//! (A1 EVAL-LAZY, stage 2) Tests of the functions that compile alone, `lazy_eval.rs`: a front end
//! of a few lines for a language of nested functions, so that the unit U, the fragments and the
//! unit E of one text come from the same code. Each case runs under every dispatch expansion, with
//! and without GC stress.
//!
//! ```text
//! a{b{c{}}k{}}d{}     functions are a letter and a body; the text runs as
//!
//!   { let x = 4000; return { a: closure, d: closure } }      function 0
//!   a(p): a context with p; returns { b: closure, k: closure }
//!   c(p): no functions inside: p + every slot around it (b's p, a's p, x)
//!
//! a mark in a body:  !  throws "boom" there     =  returns its argument
//!                    %  compile_one gives none  ?  compile_one gives another function
//! a mark in the text:  $  the eager compile fails
//!                      #  the block of function 0 has 100 more slots
//!                      &  the same, with names of 1000 bytes
//!                      @  the block of function 0 stands in 100 blocks with no slots
//!                      ~  each fragment has its own copy of the text
//!                      ^  each fragment has a text with a space in place of this mark
//! ```
//!
//! U has function 0 and stubs of the functions at the top level (a skeleton), or with `+` at the
//! start of the text stubs of all functions and E's scopes. The context of a fragment names the
//! functions around the next request, so the log of the requests shows that each gets the context
//! of its own unit.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ep9_bytecode::{
    CodeKind, CompiledUnit, EvalContext, FragmentUnit, FunctionBuilder, FunctionCode,
    FunctionCtorKind, FunctionId, FunctionMeta, FunctionRequest, ScopeFlags, ScopeId, ScopeKind,
    UnitBuilder, UnitOptions, UnitString, VariableMode, VerifiedUnit,
};

use super::eval_lazy::{objects_only_rust_memory_holds, shown};
use super::{Asm, config, isolate, meta, on_big_stack, opts, unit};
use crate::abi::{JsFunction, Local};
use crate::frame::UNDEFINED;
use crate::interp::slow::CLOSURES_DIRECT;
use crate::lazy_eval::{MAX_FUNCTIONS, SCOPES_COMPARED, answers};
use crate::unit::{FunctionInfo, LoadedUnit};
use crate::{
    CompileFailure, CompileResult, CompilerHooks, Cx, Dispatch, DispatchKind, Isolate,
    IsolateConfig, LazyCompileResult, LazyEvalHooks, LazyUnit,
};

std::thread_local! {
    /// The requests: the function and the names in the context of its unit.
    static ONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The eager and the lazy compiles.
    static EAGER: Cell<u32> = const { Cell::new(0) };
    static LAZY: Cell<u32> = const { Cell::new(0) };
    /// The time in [`compile_one`].
    static COMPILE: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// A function of a text; the first one is the text itself.
struct Fun {
    name: String,
    start: usize,
    end: usize,
    parent: usize,
    children: Vec<usize>,
}

fn parse(text: &str) -> Vec<Fun> {
    let mut funs = vec![Fun {
        name: String::new(),
        start: 0,
        end: text.len(),
        parent: 0,
        children: Vec::new(),
    }];
    let mut open = vec![0];
    for (i, c) in text.bytes().enumerate() {
        let id = funs.len();
        match c {
            b'{' => {
                let parent = *open.last().unwrap();
                funs[parent].children.push(id);
                funs.push(Fun {
                    name: text[i - 1..i].to_owned(),
                    start: i - 1,
                    end: 0,
                    parent,
                    children: Vec::new(),
                });
                open.push(id);
            }
            b'}' => funs[open.pop().unwrap()].end = i + 1,
            _ => {}
        }
    }
    funs
}

/// Whether `mark` stands in function `f` itself, not in one inside it.
fn mark(text: &str, funs: &[Fun], f: usize, mark: char) -> Option<usize> {
    let inside = |i: usize| {
        let mut at = funs[f].children.iter().map(|&c| &funs[c]);
        at.any(|c| (c.start..c.end).contains(&i))
    };
    let range = &text[funs[f].start..funs[f].end];
    let mut found = range.match_indices(mark).map(|(i, _)| funs[f].start + i);
    found.find(|&i| !inside(i))
}

/// Where the functions and the scopes of a text are in a unit that has some of them.
struct Places {
    /// The function of the text for each function id.
    functions: Vec<usize>,
    /// The function whose scope it is, for each scope id after the `empty` ones.
    scopes: Vec<usize>,
    /// The number of scopes around the one of function 0.
    empty: usize,
}

/// [`Places::empty`] of a text.
fn empty(text: &str) -> usize {
    if text.starts_with('@') { 100 } else { 0 }
}

impl Places {
    fn function(&self, f: usize) -> FunctionId {
        FunctionId(self.functions.iter().position(|&g| g == f).unwrap() as u32)
    }

    fn scope(&self, f: usize) -> ScopeId {
        let at = self.scopes.iter().position(|&g| g == f).unwrap();
        ScopeId((self.empty + at) as u32)
    }

    fn meta(&self, funs: &[Fun], f: usize) -> FunctionMeta {
        let fun = &funs[f];
        let parent = self.functions.iter().position(|&g| g == fun.parent);
        FunctionMeta {
            parent: Some(FunctionId(parent.unwrap_or(0) as u32)),
            outer_scope: Some(self.scope(fun.parent)),
            ..meta(&fun.name, 1, 0, fun.start as u32, fun.end as u32)
        }
    }

    /// Adds the scopes to `u`: one slot each, the parameter of the function or `x` of function 0.
    fn add_scopes(&self, text: &str, funs: &[Fun], u: &mut UnitBuilder) {
        let mut around = None;
        for _ in 0..self.empty {
            let slots = Vec::<(UnitString, _)>::new();
            around = Some(u.add_scope(ScopeKind::Block, ScopeFlags::default(), around, slots));
        }
        for &f in &self.scopes {
            let (kind, outer, name) = if f == 0 {
                (ScopeKind::Block, around, "x".to_owned())
            } else {
                let name = format!("p_{}", funs[f].name);
                (ScopeKind::Function, Some(self.scope(funs[f].parent)), name)
            };
            let mut slots = vec![(name.as_str().into(), VariableMode::Let)];
            if f == 0 && text.starts_with(['#', '&']) {
                let long = if text.starts_with('&') { 996 } else { 0 };
                let name = |i| format!("name{i:0long$}").as_str().into();
                slots.extend((0..100).map(|i| (name(i), VariableMode::Let)));
            }
            u.add_scope(kind, ScopeFlags::NEEDS_CONTEXT, outer, slots);
        }
    }
}

fn stub(m: FunctionMeta) -> FunctionCode {
    let mut b = FunctionBuilder::new(m);
    b.lda_undefined();
    b.throw();
    b.finish().unwrap()
}

/// `{ name: closure, .. }` of the functions right inside `f` into the accumulator.
fn closures(s: &mut Asm, funs: &[Fun], f: usize, at: &Places) {
    let o = s.b.new_register();
    s.b.create_empty_object_literal().star(o);
    for &c in &funs[f].children {
        let k = s.b.function_constant(at.function(c));
        s.b.create_closure(k, s.closure, 0);
        s.set_named(o, &funs[c].name);
    }
    s.b.ldar(o);
}

/// Function 0.
fn entry(text: &str, funs: &[Fun], at: &Places) -> FunctionCode {
    let len = text.len() as u32;
    let mut s = Asm::new(FunctionMeta::entry(CodeKind::Eval, false, len));
    let save = s.b.new_register();
    let scope = s.b.scope_constant(at.scope(0));
    s.b.create_block_context(scope).push_context(save);
    s.b.lda_smi(4000).sta_current_context_slot(0);
    closures(&mut s, funs, 0, at);
    s.b.return_();
    s.finish()
}

/// Function `f` of the text: the same code in E and in a fragment, but for the ids.
fn code(text: &str, funs: &[Fun], f: usize, at: &Places) -> FunctionCode {
    let mut s = Asm::new(at.meta(funs, f));
    let (outer, p) = (s.b.new_register(), s.b.parameter(0));
    let scope = s.b.scope_constant(at.scope(f));
    s.b.create_function_context(scope, 1).push_context(outer);
    s.b.ldar(p).sta_current_context_slot(0);
    if let Some(i) = mark(text, funs, f, '!') {
        s.b.set_statement_position(i as u32);
        s.lda_str("boom").b.throw();
        return s.finish();
    }
    if mark(text, funs, f, '=').is_some() {
        // A string of this function only: the load of its unit allocates it.
        s.lda_str(&format!("only in {}", funs[f].name));
        s.b.ldar(p).return_();
        return s.finish();
    }
    if !funs[f].children.is_empty() {
        closures(&mut s, funs, f, at);
        s.b.return_();
        return s.finish();
    }
    let (sum, bin) = (s.b.new_register(), s.bin);
    s.lda_str(&format!("only in {}", funs[f].name));
    s.b.lda_current_context_slot(0).star(sum);
    let (mut g, mut depth) = (f, 0);
    while g != 0 {
        s.b.lda_context_slot(outer, 0, depth)
            .add(sum, bin)
            .star(sum);
        (g, depth) = (funs[g].parent, depth + 1);
    }
    s.b.ldar(sum).return_();
    s.finish()
}

fn builder(text: &str) -> UnitBuilder {
    let code_kind = CodeKind::Eval;
    UnitBuilder::new(
        text,
        UnitOptions {
            code_kind,
            ..opts()
        },
    )
}

fn whole(text: &str, lazy: bool) -> VerifiedUnit {
    let funs = parse(text);
    let all: Vec<usize> = (0..funs.len()).collect();
    let top = |&f: &usize| f == 0 || funs[f].parent == 0;
    let skeleton = lazy && !text.starts_with('+');
    let at = Places {
        functions: match skeleton {
            true => all.iter().copied().filter(top).collect(),
            false => all.clone(),
        },
        scopes: if skeleton { vec![0] } else { all },
        empty: empty(text),
    };
    let mut u = builder(text);
    at.add_scopes(text, &funs, &mut u);
    u.set_function(FunctionId(0), entry(text, &funs, &at));
    for (id, &f) in at.functions.iter().enumerate().skip(1) {
        let made = match lazy {
            true => stub(at.meta(&funs, f)),
            false => code(text, &funs, f, &at),
        };
        u.set_function(FunctionId(id as u32), made);
    }
    u.finish().unwrap()
}

/// The fragment of function `f`.
fn fragment(unit: &CompiledUnit, text: &str, funs: &[Fun], f: usize) -> VerifiedUnit {
    let mut chain = vec![f];
    while let Some(&g) = chain.last()
        && g != 0
    {
        chain.push(funs[g].parent);
    }
    chain.reverse();
    let mut functions = vec![funs[f].parent, f];
    functions.extend(&funs[f].children);
    let at = Places {
        functions,
        scopes: chain,
        empty: empty(text),
    };
    let mut u = UnitBuilder::fragment_of(unit, Box::default());
    at.add_scopes(text, funs, &mut u);
    let len = text.len() as u32;
    let entry = FunctionMeta::entry(CodeKind::Eval, false, len);
    u.set_function(FunctionId(0), stub(entry));
    u.set_function(FunctionId(1), code(text, funs, f, &at));
    for (i, &c) in funs[f].children.iter().enumerate() {
        u.set_function(FunctionId(i as u32 + 2), stub(at.meta(funs, c)));
    }
    u.finish().unwrap()
}

fn compile_one(r: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let start = Instant::now();
    let one = answer(r);
    COMPILE.set(COMPILE.get() + start.elapsed());
    one
}

fn answer(r: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let text = r.unit.source.as_deref().unwrap();
    let funs = parse(text);
    let g = &r.unit.functions[r.function.index()];
    let same = |f: &Fun| (f.start, f.end) == (g.source_start as usize, g.source_end as usize);
    let f = 1 + funs.iter().skip(1).position(same).unwrap();
    let around = r.context.private_names.concat();
    ONE.with_borrow_mut(|l| l.push(format!("{}[{around}]", funs[f].name)));
    if mark(text, &funs, f, '%').is_some() {
        return None;
    }
    let mut context = r.context.clone();
    context.private_names.push(funs[f].name.clone());
    context.in_function = true;
    let other = mark(text, &funs, f, '?').map(|_| f + 1);
    // The fragment has the text object of the unit that it is made from.
    let from = match text {
        t if t.contains('~') => Some(whole(t, true)),
        t if t.contains('^') => Some(whole(&t.replace('^', " "), true)),
        _ => None,
    };
    let from = from.as_deref().unwrap_or(r.unit);
    Some(FragmentUnit {
        unit: fragment(from, text, &funs, other.unwrap_or(f)),
        context,
    })
}

fn eager_eval(text: &str, _ctx: &EvalContext) -> CompileResult {
    EAGER.set(EAGER.get() + 1);
    if text.contains('$') {
        return Err(CompileFailure::Syntax("late".into()));
    }
    Ok(whole(text, false))
}

fn lazy_eval(text: &str, _ctx: &EvalContext) -> LazyCompileResult {
    LAZY.set(LAZY.get() + 1);
    Ok(LazyUnit {
        unit: whole(text, true),
        lazy: true,
    })
}

fn no_function(_: FunctionCtorKind, _: &str, _: &str) -> CompileResult {
    Err(CompileFailure::Unsupported("Function()".into()))
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: eager_eval,
    compile_function: no_function,
    compile_script: |_| Err(CompileFailure::Unsupported("scripts".into())),
};

static LAZY_HOOKS: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval,
    compile_function: None,
    compile_one: Some(compile_one),
    release: None,
    thread_stack: None,
};

/// The script of the call paths of bytecode: `callIt(f, v) = f(v)`, `newIt(f, v) = new f(v)`.
fn helpers() -> VerifiedUnit {
    let mut s = Asm::script(0);
    for (id, name) in [(1, "callIt"), (2, "newIt")] {
        let k = s.b.function_constant(FunctionId(id));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(name);
    }
    s.b.lda_undefined().return_();
    let mut call = Asm::new(meta("callIt", 2, 0, 0, 0));
    let (f, v) = (call.b.parameter(0), call.b.parameter(1));
    let a0 = call.a.get(0);
    call.b.ldar(v).star(a0);
    call.b.call_undefined_receiver1(f, a0, call.call).return_();
    let mut new = Asm::new(meta("newIt", 2, 0, 0, 0));
    let (f, v) = (new.b.parameter(0), new.b.parameter(1));
    let args = new.b.new_register_list(1);
    new.b.ldar(v).star(args.get(0)).ldar(f);
    new.b.construct(f, args, 1, new.call).return_();
    unit("", vec![s.finish(), call.finish(), new.finish()])
}

/// What a run gave: the lines, the requests, and the number of eager and lazy compiles.
#[derive(Debug, PartialEq, Eq)]
struct Out {
    lines: Vec<String>,
    one: Vec<String>,
    eager: u32,
    lazy: u32,
}

type Body = for<'s> fn(&mut Cx<'s>) -> Vec<String>;

/// The run of `body` in an isolate with the hooks and the helpers; all runs agree.
fn run(body: Body) -> Out {
    let mut first: Option<(String, Out)> = None;
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let out = on_big_stack(move || run_one(config(d, stress), body));
            let label = format!("{} stress={stress}", d.name());
            match &first {
                None => first = Some((label, out)),
                Some((l0, o0)) => assert_eq!(&out, o0, "{label} differs from {l0}"),
            }
        }
    }
    first.unwrap().1
}

fn run_one(c: IsolateConfig, body: Body) -> Out {
    run_in(isolate(with_hooks(c)), body)
}

fn with_hooks(c: IsolateConfig) -> IsolateConfig {
    IsolateConfig {
        compiler: Some(&HOOKS),
        ..c
    }
}

fn run_in(mut iso: Isolate, body: Body) -> Out {
    ONE.take();
    EAGER.set(0);
    LAZY.set(0);
    iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
    iso.with_cx_checkpoint(|cx| cx.run_script(helpers(), "helpers.js").map(|_| ()))
        .unwrap();
    let lines = iso.with_cx_checkpoint(|cx| Ok(body(cx))).unwrap();
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    Out {
        lines,
        one: ONE.take(),
        eager: EAGER.get(),
        lazy: LAZY.get(),
    }
}

/// `eval(text)`: the object with the closures of the functions at the top level. Spaces after the
/// text keep its functions under the bound on the bytes that compile alone.
fn eval<'s>(cx: &mut Cx<'s>, text: &str) -> Local<'s> {
    eval_text(cx, &format!("{text}{}", " ".repeat(8 * text.len())))
}

fn eval_text<'s>(cx: &mut Cx<'s>, text: &str) -> Local<'s> {
    let eval = cx.global_binding("eval").unwrap().unwrap();
    let text = cx.new_string(text).unwrap().into();
    cx.call(eval, Local::undefined(), &[text]).unwrap()
}

/// `o[name]`.
fn fun<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str) -> Local<'s, JsFunction> {
    cx.get_v(o, name).unwrap().as_function().unwrap()
}

/// `f(v)`, from Rust.
fn call<'s>(cx: &mut Cx<'s>, f: Local<'s, JsFunction>, v: i32) -> Local<'s> {
    cx.call(f, Local::undefined(), &[Local::int32(v)]).unwrap()
}

/// `callIt(f, v)` or `newIt(f, v)`: from bytecode.
fn by<'s>(cx: &mut Cx<'s>, path: &str, f: Local<'s, JsFunction>, v: i32) -> Local<'s> {
    let path = cx.global_binding(path).unwrap().unwrap();
    let args = [f.into(), Local::int32(v)];
    cx.call(path, Local::undefined(), &args).unwrap()
}

fn info<'s>(f: Local<'s, JsFunction>) -> &'s FunctionInfo {
    crate::object::function_info(f.bits())
}

fn is_stub(f: Local<'_, JsFunction>) -> bool {
    info(f).slot.is_lazy()
}

/// The loaded units of the eval code of `f`.
fn units<'s>(cx: &mut Cx<'s>, f: Local<'s, JsFunction>) -> Vec<&'s LoadedUnit> {
    let code = info(f).loaded_unit().unwrap().code;
    let n = cx.inner().rt().units.borrow().len() as u32;
    (0..n)
        // SAFETY: the unit is loaded, and stays so until the isolate drops.
        .map(|i| unsafe { &*cx.inner().rt().unit(i) })
        .filter(|u| u.code == code)
        .collect()
}

/// Functions 3 deep: each compiles alone at its first call, from bytecode, by `new` and from Rust,
/// in the contexts that the units around it made; the request into a fragment has its context.
#[test]
fn nested_functions_compile_alone() {
    let out = run(|cx| {
        let mut lines = Vec::new();
        for text in ["a{b{c{}}k{}}d{}", "+a{b{c{}}k{}}d{}"] {
            let top = eval(cx, text);
            let a = fun(cx, top, "a");
            lines.push(is_stub(a).to_string());
            let in_a = by(cx, "callIt", a, 1);
            let (b, k) = (fun(cx, in_a, "b"), fun(cx, in_a, "k"));
            let in_b = by(cx, "newIt", b, 20);
            let c = fun(cx, in_b, "c");
            let r = call(cx, c, 300);
            lines.push(cx.display(r));
            let r = call(cx, k, 50);
            lines.push(format!("{} {} {}", cx.display(r), is_stub(a), is_stub(c)));
            let d = fun(cx, top, "d");
            lines.push(format!("{} {}", is_stub(d), units(cx, d).len()));
        }
        lines
    });
    let lines = ["true", "4321", "4051 false false", "true 5"];
    assert_eq!(out.lines, [lines, lines].concat());
    let one = ["a[]", "b[a]", "c[ab]", "k[a]"];
    assert_eq!(out.one, [one, one].concat());
    assert_eq!((out.eager, out.lazy), (0, 2));
}

/// Two closures of one stub run one compiled function, and a closure made after the compile is
/// no stub: also in a function of a fragment that runs again. The handler itself makes each of the
/// three (`closure_site.rs`), with the name and the length of the function.
#[test]
fn closures_of_a_stub_share_the_compiled_function() {
    let out = run(|cx| {
        let top = eval(cx, "a{b{}}");
        let a = fun(cx, top, "a");
        CLOSURES_DIRECT.set(0);
        let (one, two) = (call(cx, a, 1), call(cx, a, 2));
        let (b1, b2) = (fun(cx, one, "b"), fun(cx, two, "b"));
        let (r1, r2) = (call(cx, b1, 10), call(cx, b2, 10));
        let mut lines = vec![format!("{} {}", cx.display(r1), cx.display(r2))];
        let three = call(cx, a, 3);
        lines.push(CLOSURES_DIRECT.get().to_string());
        let b3 = fun(cx, three, "b");
        for f in [b1, b3] {
            let f: Local<'_> = f.into();
            let (name, length) = (cx.get_v(f, "name"), cx.get_v(f, "length"));
            lines.push(format!("{} {}", shown(cx, name), shown(cx, length)));
        }
        lines.push(is_stub(b3).to_string());
        let r3 = call(cx, b3, 10);
        lines.push(cx.display(r3));
        let one = core::ptr::eq(info(b1), info(b2)) && core::ptr::eq(info(b1), info(b3));
        lines.push(one.to_string());
        lines
    });
    assert_eq!(
        out.lines,
        ["4011 4012", "3", "b 1", "b 1", "false", "4013", "true"]
    );
    assert_eq!(out.one, ["a[]", "b[a]"]);
}

/// The same text again (an eval cache hit): the fragments are copied, also the inner ones, each
/// at its first call; a function that did not run before compiles then.
#[test]
fn an_eval_cache_hit_copies_the_fragments() {
    let out = run(|cx| {
        let mut lines = Vec::new();
        let mut before = Vec::new();
        for i in 0..3 {
            let top = eval(cx, "a{b{c{}}}d{}");
            let a = fun(cx, top, "a");
            let in_a = call(cx, a, 1);
            let b = fun(cx, in_a, "b");
            let in_b = call(cx, b, 20);
            let c = fun(cx, in_b, "c");
            let mut r = call(cx, c, 300);
            if i == 1 {
                let d = fun(cx, top, "d");
                r = call(cx, d, 9);
            }
            let new = before.iter().all(|&f| !core::ptr::eq(f, info(c)));
            before.push(info(c));
            lines.push(format!(
                "{} {new} {} {}",
                cx.display(r),
                units(cx, c).len(),
                ONE.with_borrow(Vec::len)
            ));
        }
        lines
    });
    assert_eq!(
        out.lines,
        ["4321 true 4 3", "4009 true 5 4", "4321 true 4 4"]
    );
    assert_eq!((out.eager, out.lazy), (0, 1));
}

/// `compile_one` gives none for `b`: the whole text compiles once, and every stub that is left
/// gets its function from it: `b` and `k` in the fragment of `a`, `c` made by E's `b`, `d` of U.
/// What compiled alone before goes on. The next load of the text goes to E at once.
#[test]
fn a_refused_function_takes_the_whole_text() {
    let out = run(|cx| {
        let mut lines = Vec::new();
        let mut line = |cx: &mut Cx<'_>, s: String| {
            lines.push(format!("{s} {}", ONE.with_borrow(Vec::len)));
            let _ = cx;
        };
        for text in ["a{b{%c{}}k{l{}}}d{}", "+a{b{%c{}}k{l{}}}d{}"] {
            ONE.take();
            let top = eval(cx, text);
            let a = fun(cx, top, "a");
            let in_a = call(cx, a, 1);
            let b = fun(cx, in_a, "b");
            let in_b = by(cx, "callIt", b, 20);
            let c = fun(cx, in_b, "c");
            let r = call(cx, c, 300);
            let s = format!("{} {}", cx.display(r), units(cx, a).len());
            line(cx, s);
            let k = fun(cx, in_a, "k");
            let in_k = by(cx, "newIt", k, 20);
            let l = fun(cx, in_k, "l");
            let d = fun(cx, top, "d");
            let (r1, r2) = (call(cx, l, 300), call(cx, d, 7));
            let s = format!("{} {} {}", cx.display(r1), cx.display(r2), is_stub(d));
            line(cx, s);
            // `a` is still the function of the fragment, and its closures are E's functions.
            let in_a = call(cx, a, 2);
            let again = fun(cx, in_a, "b");
            let same = core::ptr::eq(info(again), info(b));
            let one = info(a).loaded_unit().unwrap().is_fragment();
            line(cx, format!("{same} {one}"));

            let top = eval(cx, text);
            let a = fun(cx, top, "a");
            let in_a = call(cx, a, 1);
            let k = fun(cx, in_a, "k");
            let in_k = call(cx, k, 20);
            let l = fun(cx, in_k, "l");
            let r = call(cx, l, 300);
            let s = format!("{} {}", cx.display(r), units(cx, a).len());
            line(cx, s);
        }
        lines
    });
    let lines = ["4321 3 2", "4321 4007 false 2", "true true 2", "4321 2 2"];
    assert_eq!(out.lines, [lines, lines].concat());
    assert_eq!((out.eager, out.lazy), (2, 2));
}

/// A refusal deep in fragments: the ids of E come through 3 units whose ids nobody asked for
/// before, and 2 functions of one name and shape are told apart by their place.
#[test]
fn the_whole_text_finds_functions_of_nested_fragments() {
    let out = run(|cx| {
        let top = eval(cx, "z{a{b{}}}a{y{}a{q{}b{%}}b{}}a{b{}}");
        // The last function named `a` won in the object; its closure has the last `b`.
        let a = fun(cx, top, "a");
        let in_a = call(cx, a, 1);
        let b = fun(cx, in_a, "b");
        let z = fun(cx, top, "z");
        let in_z = call(cx, z, 5);
        let za = fun(cx, in_z, "a");
        let in_za = call(cx, za, 60);
        let mut lines = vec![];
        let r = call(cx, b, 10);
        lines.push(cx.display(r));
        // The one that `compile_one` refuses.
        let top = eval(cx, "m{a{y{}a{q{}b{%}}b{}}}");
        let m = fun(cx, top, "m");
        let in_m = call(cx, m, 1);
        let a = fun(cx, in_m, "a");
        let in_a = call(cx, a, 20);
        let aa = fun(cx, in_a, "a");
        let in_aa = call(cx, aa, 300);
        for (o, name, v) in [
            (in_aa, "b", 5),
            (in_aa, "q", 6),
            (in_a, "b", 7),
            (in_a, "y", 8),
        ] {
            let f = fun(cx, o, name);
            let r = call(cx, f, v);
            let unit = info(f).loaded_unit().unwrap();
            let own = unit.unit.functions[info(f).function_id as usize].source_start;
            lines.push(format!("{} {} {own}", cx.display(r), unit.is_fragment()));
        }
        let b = fun(cx, in_za, "b");
        let r = call(cx, b, 700);
        lines.push(cx.display(r));
        lines
    });
    let lines = [
        "4011",
        "4326 false 12",
        "4327 false 9",
        "4028 false 17",
        "4029 false 4",
        "4765",
    ];
    assert_eq!(out.lines, lines);
    assert_eq!((out.eager, out.lazy), (1, 2));
}

/// The bound on the functions that compile alone: the ones after it come from E, compiled once.
#[test]
fn many_functions_take_the_whole_text() {
    let out = run_plain(|cx| {
        // Names are one letter: 26 functions in each of 26 functions.
        let letters = || (b'a'..=b'z').map(char::from);
        let inner: String = letters().map(|c| format!("{c}{{}}")).collect();
        let text: String = letters().map(|c| format!("{c}{{{inner}}}")).collect();
        let top = eval(cx, &text);
        let mut sum = 0;
        for i in letters() {
            let f = fun(cx, top, &i.to_string());
            let o = call(cx, f, 1);
            for j in letters() {
                let f = fun(cx, o, &j.to_string());
                let r = call(cx, f, 1);
                sum += cx.display(r).parse::<i32>().unwrap();
            }
        }
        let f = fun(cx, top, "z");
        vec![sum.to_string(), units(cx, f).len().to_string()]
    });
    // U, the fragments and E.
    let units = (MAX_FUNCTIONS + 2).to_string();
    assert_eq!(out.lines, [(26 * 26 * 4002).to_string(), units]);
    assert_eq!(out.one.len(), MAX_FUNCTIONS as usize);
    assert_eq!(out.eager, 1);
}

/// The bounds on the bytes: over a quarter of the text in fragments, the rest comes from E; but
/// not when more than half of the text is compiled; and the text is read about 4 times at most,
/// for functions deep inside each other.
#[test]
fn many_bytes_take_the_whole_text() {
    let out = run_plain(|cx| {
        let mut lines = Vec::new();
        let pad = |n: usize| " ".repeat(n);
        let texts = [
            // a and b over a quarter: c is E's.
            format!("a{{{}}}b{{{}}}c{{}}{}", pad(150), pad(150), pad(690)),
            // b over a half: c compiles alone.
            format!("a{{{}}}b{{{}}}c{{}}{}", pad(10), pad(690), pad(290)),
            // The bytes of the functions inside do not count for a.
            format!("a{{x{{{}}}}}b{{}}c{{}}{}", pad(900), pad(90)),
        ];
        for text in texts {
            let top = eval_text(cx, &text);
            for name in ["a", "b", "c"] {
                let f = fun(cx, top, name);
                call(cx, f, 1);
                let alone = info(f).loaded_unit().unwrap().is_fragment();
                lines.push(alone.to_string());
            }
        }
        let mut deep = 0;
        let open = format!("a{{{}", pad(50));
        let mut o = eval_text(cx, &format!("{}{}", open.repeat(20), "}".repeat(20)));
        while deep < 19 {
            let f = fun(cx, o, "a");
            o = call(cx, f, 1);
            if !info(f).loaded_unit().unwrap().is_fragment() {
                break;
            }
            deep += 1;
        }
        lines.push(deep.to_string());
        lines
    });
    let lines = [
        "true", "true", "false", //
        "true", "true", "true", //
        "true", "true", "true", //
        "4",
    ];
    assert_eq!(out.lines, lines);
}

/// The scopes around a function, their slots and the names of the slots count as text that the
/// front end reads: it looks at them for each function, and a fragment keeps a copy.
#[test]
fn many_scopes_around_a_function_take_the_whole_text() {
    let out = run_plain(|cx| {
        let letters = || (b'a'..=b'z').map(|c| char::from(c).to_string());
        let mut lines = Vec::new();
        for start in ["", "#", "&", "@"] {
            let functions: String = letters().map(|c| c + "{}").collect();
            let text = format!("{start}{functions}{}", " ".repeat(2000));
            let top = eval_text(cx, &text);
            ONE.take();
            let mut sum = 0;
            for name in letters() {
                let f = fun(cx, top, &name);
                let r = call(cx, f, 1);
                sum += cx.display(r).parse::<i32>().unwrap();
            }
            lines.push(format!("{} {}", sum / 4001, ONE.take().len()));
        }
        lines
    });
    assert_eq!(out.lines, ["26 26", "26 22", "26 1", "26 3"]);
    assert_eq!(out.eager, 3);
}

/// After the change to the whole text, the first calls of the functions of one unit compare each
/// scope around them once (Z7), also in a fragment: `a` is an immediately called function with
/// all functions of a library, and N first calls under its N names must not cost N x N.
#[test]
fn first_calls_compare_each_scope_once() {
    let out = run(|cx| {
        let letters = || (b'c'..=b'z').map(|c| char::from(c).to_string());
        let inner: String = letters().map(|c| c + "{}").collect();
        let mut lines = Vec::new();
        for text in [format!("a{{b{{%}}{inner}}}"), format!("b{{%}}{inner}")] {
            SCOPES_COMPARED.set(0);
            let mut o = eval(cx, &text);
            if text.starts_with('a') {
                let a = fun(cx, o, "a");
                o = call(cx, a, 0);
            }
            let mut sum = 0;
            for name in letters() {
                // The first one is refused.
                for name in ["b", &name] {
                    let f = fun(cx, o, name);
                    let r = call(cx, f, 1);
                    sum += cx.display(r).parse::<i32>().unwrap();
                }
            }
            lines.push(format!("{sum} {}", SCOPES_COMPARED.get()));
        }
        lines
    });
    let sum = 2 * 24 * 4001;
    // The scope of the text for the fragment of `a`; then for E the one of `a` and it again. The
    // second text: only for E.
    assert_eq!(out.lines, [format!("{sum} 3"), format!("{sum} 1")]);
    assert_eq!(out.eager, 2);
}

/// `run` in one mode, for texts whose size matters and not their GC points.
fn run_plain(body: Body) -> Out {
    on_big_stack(move || run_one(config(Dispatch::ALL[0], false), body))
}

/// The eager compile fails: each call of a stub that is left throws the same error, also of one
/// that could compile alone; one eager compile; the functions that ran go on.
#[test]
fn a_failing_whole_text_throws_at_each_call_of_a_stub() {
    let out = run(|cx| {
        let top = eval(cx, "a{}b{%}c{}$");
        let mut lines = Vec::new();
        for name in ["a", "b", "b", "c", "a"] {
            let f = fun(cx, top, name);
            let r = cx.call(f, Local::undefined(), &[Local::int32(1)]);
            lines.push(shown(cx, r));
        }
        lines
    });
    let late = "threw SyntaxError: late";
    assert_eq!(out.lines, ["4001", late, late, late, "4001"]);
    assert_eq!(out.one, ["a[]", "b[]"]);
    assert_eq!(out.eager, 1);
}

/// A fragment of another function or of another text is not run: the function comes from E. (A
/// debug build stops there: the front end has a bug.)
#[test]
fn a_wrong_fragment_takes_the_whole_text() {
    if cfg!(debug_assertions) {
        return;
    }
    let out = run(|cx| {
        let first = |text| {
            let top = eval(cx, text);
            let a = fun(cx, top, "a");
            let r = call(cx, a, 1);
            cx.display(r)
        };
        ["a{?}b{}", "a{}b{}^"].map(first).to_vec()
    });
    assert_eq!(out.lines, ["4001", "4001"]);
    assert_eq!((out.one.len(), out.eager), (2, 2));
}

/// A fragment whose text is an equal copy runs.
#[test]
fn a_fragment_with_a_copy_of_the_text_runs() {
    let out = run(|cx| {
        let top = eval(cx, "a{}b{}~");
        let a = fun(cx, top, "a");
        let r = call(cx, a, 1);
        let fragment = info(a).loaded_unit().unwrap().is_fragment();
        vec![format!("{} {fragment}", cx.display(r))]
    });
    assert_eq!(out.lines, ["4001 true"]);
    assert_eq!((out.one.len(), out.eager), (1, 0));
}

/// The self-check of a fragment, in all builds: it takes the text object of U and an equal copy,
/// and refuses another text with the same ranges and names, and a unit with no text.
#[test]
fn a_fragment_needs_the_text_of_its_unit() {
    let (text, other) = ("a{}b{} ", "a{}b{};");
    let u = whole(text, true);
    let of = |from: &CompiledUnit| fragment(from, text, &parse(text), 1).into_inner();
    let shared = of(&u);
    let (a, b) = (u.source.as_ref().unwrap(), shared.source.as_ref().unwrap());
    assert!(Arc::ptr_eq(a, b));
    assert!(answers(&u, 1, &shared));
    let copy = of(&whole(text, true));
    assert!(!Arc::ptr_eq(a, copy.source.as_ref().unwrap()));
    assert!(answers(&u, 1, &copy));
    assert!(!answers(&u, 1, &of(&whole(other, true))));
    // The checks after the text are the same for all of them: with no text on both sides, or
    // with the text of U, the other one is taken.
    let mut one = of(&whole(other, true));
    one.source.clone_from(&u.source);
    assert!(answers(&u, 1, &one));
    one.source = None;
    assert!(!answers(&u, 1, &one));
    let mut u = u.into_inner();
    u.source = None;
    assert!(answers(&u, 1, &one));
    assert!(!answers(&u, 1, &shared));
}

/// A throw in a fragment has the file, the line and the column of the eval text, and one line
/// table serves all units of the text.
#[test]
fn a_throw_in_a_fragment_has_the_place_in_the_text() {
    let out = run(|cx| {
        let top = eval(cx, "a{\n b{\n  !}\n}\nd{ !}e{%!}");
        let mut lines = Vec::new();
        let a = fun(cx, top, "a");
        let in_a = call(cx, a, 1);
        for (o, name) in [(in_a, "b"), (top, "d"), (top, "e")] {
            let f = fun(cx, o, name);
            cx.call(f, Local::undefined(), &[]).unwrap_err();
            let site = cx.inner().rt().shared.throw_site.take().unwrap();
            let rt = cx.inner().rt();
            rt.take_pending();
            lines.push(crate::error::site_text(rt, site));
        }
        let tables = units(cx, a).iter().filter(|u| u.lines_built()).count();
        lines.push(format!("{} units, {tables} table", units(cx, a).len()));
        lines
    });
    let lines = ["<eval>:3:3", "<eval>:5:4", "<eval>:5:9", "5 units, 1 table"];
    assert_eq!(out.lines, lines);
}

/// The units of one eval code share the code index, the file and the referrer; a direct eval in
/// an arrow of a fragment gets the receiver flags of the fragment's context; and a key of the
/// eval cache has one script part for all of them.
#[test]
fn the_units_of_a_text_are_one_code() {
    let out = run(|cx| {
        let top = eval(cx, "a{b{}}d{%}");
        let a = fun(cx, top, "a");
        let in_a = call(cx, a, 1);
        let (b, d) = (fun(cx, in_a, "b"), fun(cx, top, "d"));
        call(cx, b, 1);
        call(cx, d, 1);
        let units = units(cx, a);
        let mut lines = Vec::new();
        for v in &units {
            let referrer = v.script_or_module.as_ref().unwrap();
            let shared = Rc::ptr_eq(referrer, units[0].script_or_module.as_ref().unwrap());
            lines.push(format!(
                "{} {} {shared} {} {}",
                v.file,
                v.same_code(units[0]),
                v.is_fragment(),
                v.eval_receiver.in_function,
            ));
        }
        lines
    });
    let lines = [
        "<eval> true true false false",
        "<eval> true true true true",
        "<eval> true true true true",
        "<eval> true true false false",
    ];
    assert_eq!(out.lines, lines);
}

/// A first call from Rust whose arguments only a Rust `Vec` holds: the load of the fragment
/// allocates (a string that no other unit has), and GC stress collects there. (The same check for
/// E: `calls_from_rust_keep_arguments_that_only_rust_memory_holds`.)
#[test]
fn arguments_live_through_the_load_of_a_fragment() {
    let out = run(|cx| {
        let top = eval(cx, "a{=}");
        let a = fun(cx, top, "a").bits();
        let args = objects_only_rust_memory_holds(cx, 6);
        let r =
            crate::call::call_with(cx.inner(), a, UNDEFINED, 6, |i| args[i as usize], UNDEFINED);
        drop(args);
        let x = match r {
            Ok(b) => {
                let v: Local<'_> = Local::from_bits(b);
                cx.get_v(v, "x")
            }
            Err(t) => Err(t),
        };
        vec![shown(cx, x)]
    });
    assert_eq!(out.lines, ["100"]);
    assert_eq!((out.one.len(), out.eager), (1, 0));
}

/// The first cold call of a stub does not make its call site look as if it had 2 targets.
#[test]
fn a_call_site_that_resolves_a_stub_keeps_one_target() {
    let out = run_with_feedback(|cx| {
        let top = eval(cx, "a{}b{}");
        let a = fun(cx, top, "a");
        for _ in 0..4 {
            // In the window of the budget that the record samples.
            cx.inner().budget = crate::interp::BUDGET;
            by(cx, "callIt", a, 1);
        }
        let call_it = cx.global_binding("callIt").unwrap().unwrap();
        let call_it = call_it.as_function().unwrap();
        let v = crate::feedback::vector(info(call_it)).expect("a vector");
        let key = crate::feedback::key(v, 0);
        let word = crate::external_ref::ExternalRef::new(info(a)).to_word();
        vec![
            (key == word).to_string(),
            (info(a).slot.kind() == Some(DispatchKind::Interp)).to_string(),
        ]
    });
    assert_eq!(out.lines, ["true", "true"]);
}

/// [`run_plain`] with a feedback vector from the first call on, and the profile records (a build
/// without the `jit` feature has none by default).
fn run_with_feedback(body: Body) -> Out {
    let c = with_hooks(IsolateConfig {
        feedback_threshold: 0,
        ..config(Dispatch::ALL[0], false)
    });
    on_big_stack(move || run_in(super::profile::isolate(c), body))
}

/// A measurement, not a check: the time of a first call without the compile, that is the request,
/// the checks and the load of the fragment. `cargo test --release -p ep9_vm --lib
/// one_load_costs -- --ignored --nocapture`.
#[test]
#[ignore = "prints times"]
fn one_load_costs() {
    let out = run_plain(|cx| {
        let letters = || (b'a'..=b'z').map(char::from);
        let mut lines = Vec::new();
        for (what, start) in [("100 names around", "#"), ("1 name around", "")] {
            for (inside, functions) in [("k{}l{}m{}n{}", 5), ("", 1)] {
                let (mut first, mut again) = (f64::MAX, f64::MAX);
                for round in 0..200 {
                    let inner: String = letters().map(|c| format!("{c}{{{inside}}}")).collect();
                    let pad = " ".repeat(100_000 + round);
                    let top = eval_text(cx, &format!("{start}{inner}{pad}"));
                    let stubs: Vec<_> = letters().map(|c| fun(cx, top, &c.to_string())).collect();
                    COMPILE.set(Duration::ZERO);
                    let begin = Instant::now();
                    for &f in &stubs {
                        call(cx, f, 1);
                    }
                    let us = |t: Duration| t.as_secs_f64() * 1e6 / stubs.len() as f64;
                    first = first.min(us(begin.elapsed().saturating_sub(COMPILE.get())));
                    let begin = Instant::now();
                    for &f in &stubs {
                        call(cx, f, 1);
                    }
                    again = again.min(us(begin.elapsed()));
                }
                let best = first - again;
                lines.push(format!("{what}, {functions} functions: {best:.2} us"));
            }
        }
        lines
    });
    for line in out.lines {
        println!("{line}");
    }
}
