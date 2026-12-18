//! A1 EVAL-LAZY (lane L1, R37 section 5.6): the lazy unit U of eval code. Function 0
//! is generated as today; every other function gets a stub. The VM keeps U's stubs out of every
//! call path (its LAZY slot kind) and, at the first call of a closure that function 0 made,
//! compiles the same text eagerly (unit E) and runs E's function.
//!
//! [`LazyEval`] is the switch of the hosts, and [`LazyEval::DEFAULT`] the one place of its
//! default. `ep9_vm` does not link this crate, and its config types are Frozen (H20), so the
//! host reads the default and gives the isolate the hooks
//! (`ep9_vm::Isolate::set_lazy_eval_hooks`).
//!
//! ```text
//! generate_unit(.., Some(mode))   (mod.rs; one function: the eager unit)
//!   function 0: gen_job(Job::Program), as today
//!   Auto and function 0 holds a JS call (H-CALL, `runs_calls`) -> its child jobs go on the
//!                                                                 queue: the eager unit E
//!   else: each child job of function 0 -> stub(job_meta(job))     (exact meta: name, length,
//!                                                                  source range, flags)
//!         every other function        -> stub(function_meta(.., None, None))
//!         -> U (`true`)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | L1 | U's function 0 is E's function 0, byte for byte, with the same scope table and the same string ids for them | Both come from the same `gen_job(Job::Program)` over the same `UnitCtx`; `UnitBuilder::finish` interns the scope names, then function 0's strings, before any other function |
//! | L2 | A stub is `LdaUndefined; Throw` with the function's meta: no registers, constants, feedback slots or positions | It verifies (a terminator last), and if any path ran it, it throws (fail-loud) |
//! | L3 | A direct child of function 0 gets the meta of its job; the others get the scope-pass meta with no name and no parameters | Only function 0 runs in U, so only its children get closures (name, `length`, `toString` read the meta) |
//! | L4 | H-CALL: a `Call*`, `Construct*` or `GetIterator` op in function 0, or a `CallRuntime` of `ResolvePossiblyDirectEval` or `RunClassFieldsInitializer` | A speed rule only: a text whose top level calls its own functions would compile twice. A static block and a static field initializer run through `CallProperty0` (class_fields.rs) |
//! | L5 | MIN_TEXT: in Auto a text under [`LazyEval::MIN_TEXT`] is eager (`compile_lazy_at`, before the parse) | A speed rule only, as L4 |

use std::collections::VecDeque;

use ep9_bytecode::{
    CompiledUnit, Constant, FunctionBuilder, FunctionCode, FunctionId, FunctionMeta, Instructions,
    Opcode, OpcodeFlags, RuntimeId, StringId, UnitBuilder, VerifiedUnit,
};

use super::{
    CodegenError, CompileOptions, Job, Parsed, UnitCtx, build_error, function_meta, gen_job,
    job_meta,
};
use crate::scope::ScopeAnalysis;

/// When the lazy entries (`compile_eval_lazy`, `compile_function_ctor_lazy`) give stubs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LazyMode {
    /// Stubs, unless the text is under [`LazyEval::MIN_TEXT`] or function 0 holds a JS call
    /// (H-CALL): then the eager unit.
    Auto,
    /// Stubs whenever the unit has more than one function (tests, the information column).
    Force,
}

/// The lazy-eval switch of a host (`--lazy-eval`): which texts of an isolate go through the
/// lazy entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LazyEval {
    /// None: every eval and `Function()` unit is eager.
    Off,
    /// Eval code, in [`LazyMode::Auto`]; `Function()` bodies are eager.
    On,
    /// Eval code and `Function()` bodies, in [`LazyMode::Force`].
    Force,
}

impl LazyEval {
    /// The default of every host: `ep9`, `ep9 --reprl`, `ep9rt` and the other users of
    /// `ep9_rt`, and the test262 runner. Change it only here.
    pub const DEFAULT: LazyEval = LazyEval::Off;

    /// [`LazyMode::Auto`] takes a text of this many bytes or more; a shorter one is eager. If
    /// every function of a text is called, the text compiles twice: 1.57 times the instructions
    /// of a run with 10,000 texts of 2 small functions
    /// (`.github/scripts/eval-lazy-ir.mjs bad`, `small`). The value is a choice, not a
    /// measurement: far above such texts, and far below a bundle (2 MB).
    pub const MIN_TEXT: usize = 16 * 1024;

    /// Every value, in the order of the names in the usage texts.
    pub const ALL: [LazyEval; 3] = [LazyEval::Off, LazyEval::On, LazyEval::Force];

    /// The name of the value in flags, env settings and reports.
    pub fn name(self) -> &'static str {
        match self {
            LazyEval::Off => "off",
            LazyEval::On => "on",
            LazyEval::Force => "force",
        }
    }

    /// The value of that [`name`](LazyEval::name).
    pub fn from_name(name: &str) -> Option<LazyEval> {
        LazyEval::ALL.into_iter().find(|l| l.name() == name)
    }

    /// The mode of eval code (`compile_eval_lazy`); `None`: the eager entry.
    pub fn eval_mode(self) -> Option<LazyMode> {
        match self {
            LazyEval::Off => None,
            LazyEval::On => Some(LazyMode::Auto),
            LazyEval::Force => Some(LazyMode::Force),
        }
    }

    /// The mode of `Function()` bodies (`compile_function_ctor_lazy`); `None`: the eager entry.
    pub fn function_mode(self) -> Option<LazyMode> {
        match self {
            LazyEval::Off | LazyEval::On => None,
            LazyEval::Force => Some(LazyMode::Force),
        }
    }
}

/// [`super::generate_unit`] with the register optimizer on (the eval entry, `eval.rs`).
pub(crate) fn generate_lazy(
    parsed: Parsed<'_>,
    sa: &ScopeAnalysis,
    options: CompileOptions,
    lazy: Option<LazyMode>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    super::generate_unit(parsed, sa, options, super::regopt::DEFAULT, lazy)
}

/// The lazy part of `generate_unit`: pops `Job::Program` from `queue` and sets function 0. Then
/// either (H-CALL in `Auto`) queues its child jobs and returns `false`, so the caller's loop
/// makes the eager unit, or sets a stub for every other function and returns `true` (the queue
/// is empty and `done` all true).
pub(super) fn program_then_stubs<'a>(
    cx: &UnitCtx<'_>,
    parsed: Parsed<'a>,
    unit: &mut UnitBuilder,
    queue: &mut VecDeque<Job<'a>>,
    done: &mut [bool],
    mode: LazyMode,
) -> Result<bool, CodegenError> {
    let Some(job) = queue.pop_front() else {
        return Err(CodegenError::Internal(
            "lazy unit: no function 0 job".into(),
        ));
    };
    let (id, code, jobs) = gen_job(cx, parsed, job).map_err(|e| *e)?;
    if id.0 != 0 {
        return Err(CodegenError::Internal(format!(
            "lazy unit: the first job is function {}",
            id.0
        )));
    }
    let calls = mode == LazyMode::Auto && runs_calls(&code);
    unit.set_function(FunctionId(0), code);
    done[0] = true;
    if calls {
        queue.extend(jobs);
        return Ok(false);
    }
    for job in &jobs {
        let id = match job {
            Job::Program => {
                return Err(CodegenError::Internal(
                    "lazy unit: a child job of function 0".into(),
                ));
            }
            Job::Function { id, .. }
            | Job::Arrow { id, .. }
            | Job::DefaultConstructor { id, .. } => *id,
        };
        if std::mem::replace(&mut done[id.index()], true) {
            return Err(CodegenError::Internal(format!(
                "function {} generated twice",
                id.0
            )));
        }
        unit.set_function(FunctionId(id.0), stub(job_meta(cx, job))?);
    }
    let sa = cx.sa;
    for (i, d) in done.iter_mut().enumerate() {
        if !std::mem::replace(d, true) {
            let meta = function_meta(cx, &sa.functions()[i], None, None);
            unit.set_function(FunctionId(i as u32), stub(meta)?);
        }
    }
    Ok(true)
}

/// The stub of a function that U does not compile (L2): `LdaUndefined; Throw`.
pub(crate) fn stub(meta: FunctionMeta) -> Result<FunctionCode, CodegenError> {
    let mut b = FunctionBuilder::new(meta);
    b.lda_undefined();
    b.throw();
    b.finish().map_err(build_error)
}

/// H-CALL (L4): whether `code` holds an op that runs JS of the unit. A decode error counts as a
/// call (the eager unit).
pub(crate) fn runs_calls(code: &FunctionCode) -> bool {
    for insn in Instructions::new(code.bytecode()) {
        let Ok(insn) = insn else {
            return true;
        };
        if !insn.opcode.info().flags.contains(OpcodeFlags::CALL) {
            continue;
        }
        match insn.opcode {
            Opcode::CallRuntime | Opcode::CallRuntimeForPair => {
                let id = u16::try_from(insn.operand(0))
                    .ok()
                    .and_then(RuntimeId::from_u16);
                if matches!(
                    id,
                    Some(
                        RuntimeId::ResolvePossiblyDirectEval | RuntimeId::RunClassFieldsInitializer
                    )
                ) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

/// The U-against-E check (the tests, and the fuzz host `ep9 --reprl`; the VM checks the scope
/// table and the meta again at a resolve):
/// `lazy` is the lazy unit of the text and `eager` its eager unit. The header, the source, the
/// scope table and function 0 are equal (with the same strings at the ids they use, L1); each
/// direct child of function 0 (a `Function` constant of it) has the same meta, with the same
/// name text; the function counts are equal; every other function of `lazy` is a stub.
///
/// # Errors
///
/// The first difference, as text.
pub fn lazy_unit_matches(lazy: &CompiledUnit, eager: &CompiledUnit) -> Result<(), String> {
    if lazy.header != eager.header {
        return Err("headers differ".into());
    }
    if lazy.source != eager.source {
        return Err("sources differ".into());
    }
    if lazy.scopes != eager.scopes {
        return Err("scope tables differ".into());
    }
    if lazy.functions.len() != eager.functions.len() {
        return Err(format!(
            "function counts differ: {} and {}",
            lazy.functions.len(),
            eager.functions.len()
        ));
    }
    let (Some(u0), Some(e0)) = (lazy.functions.first(), eager.functions.first()) else {
        return Err("no function 0".into());
    };
    if u0 != e0 {
        return Err("function 0 differs".into());
    }
    let text = |u: &CompiledUnit, id: StringId| u.strings.get(id.index()).cloned();
    let mut ids: Vec<StringId> = lazy
        .scopes
        .iter()
        .flat_map(|s| s.slots.iter().map(|slot| slot.name))
        .collect();
    ids.extend(u0.name);
    for c in &u0.constants {
        match c {
            Constant::String(id) => ids.push(*id),
            Constant::TemplateObject(t) => {
                for (raw, cooked) in t.iter() {
                    ids.push(*raw);
                    ids.extend(*cooked);
                }
            }
            _ => {}
        }
    }
    for id in ids {
        if text(lazy, id).is_none() || text(lazy, id) != text(eager, id) {
            return Err(format!("string {} differs", id.index()));
        }
    }
    let children: Vec<usize> = u0
        .constants
        .iter()
        .filter_map(|c| match c {
            Constant::Function(id) => Some(id.index()),
            _ => None,
        })
        .collect();
    for (i, (u, e)) in lazy
        .functions
        .iter()
        .zip(&eager.functions)
        .enumerate()
        .skip(1)
    {
        let meta = |f: &ep9_bytecode::Function, unit: &CompiledUnit| {
            (
                f.kind,
                f.flags,
                f.parent,
                f.outer_scope,
                f.source_start,
                f.source_end,
                f.parameter_count,
                f.length,
                f.name.and_then(|n| text(unit, n)),
            )
        };
        if children.contains(&i) && meta(u, lazy) != meta(e, eager) {
            return Err(format!("the meta of function {i} differs"));
        }
        if !is_stub(u) {
            return Err(format!("function {i} of the lazy unit is not a stub"));
        }
    }
    Ok(())
}

/// Whether `f` is a stub (L2).
fn is_stub(f: &ep9_bytecode::Function) -> bool {
    let ops: Vec<Option<Opcode>> = Instructions::new(&f.bytecode)
        .map(|i| i.ok().map(|i| i.opcode))
        .collect();
    ops == [Some(Opcode::LdaUndefined), Some(Opcode::Throw)]
        && f.register_count == 0
        && f.constants.is_empty()
        && f.feedback_slots.is_empty()
        && f.handlers.is_empty()
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ep9_bytecode::EvalContext;

    use super::*;

    fn eager(src: &str) -> Result<VerifiedUnit, CodegenError> {
        crate::compile_eval(src, &EvalContext::default(), CompileOptions::default())
    }

    fn lazy(src: &str, mode: LazyMode) -> Result<(VerifiedUnit, bool), CodegenError> {
        crate::eval::compile_lazy_at(
            src,
            &EvalContext::default(),
            CompileOptions::default(),
            crate::l1::WORKER,
            Some(mode),
        )
    }

    /// The names go round, and each value has its 2 modes. The default is one of the values;
    /// no test names which (a revert of the default must not need a test change).
    #[test]
    fn lazy_eval_names_and_modes() {
        for l in LazyEval::ALL {
            assert_eq!(LazyEval::from_name(l.name()), Some(l));
        }
        for bad in ["", "On", "yes", "off "] {
            assert_eq!(LazyEval::from_name(bad), None, "{bad:?}");
        }
        assert_eq!(
            LazyEval::ALL.map(|l| (l.name(), l.eval_mode(), l.function_mode())),
            [
                ("off", None, None),
                ("on", Some(LazyMode::Auto), None),
                ("force", Some(LazyMode::Force), Some(LazyMode::Force)),
            ]
        );
        assert!(LazyEval::ALL.contains(&LazyEval::DEFAULT));
    }

    /// A stub verifies and has the meta it was given.
    #[test]
    fn a_stub_verifies_with_its_meta() {
        let src = "function f(a, b = 1) { return a; } var g = (x) => x; class C { m() {} }";
        let e = eager(src).expect("compiles");
        let (u, stubs) = lazy(src, LazyMode::Force).expect("compiles");
        assert!(stubs);
        lazy_unit_matches(&u, &e).expect("U matches E");
        // f: length 1 (the default stops the count), 2 parameters.
        let named = |name: &str| {
            u.functions
                .iter()
                .find(|f| f.name.map(|n| u.string(n)) == Some(&ep9_bytecode::UnitString::new(name)))
                .expect("a function of that name")
        };
        let f = named("f");
        assert_eq!((f.parameter_count, f.length), (2, 1));
        assert!(is_stub(f));
    }

    /// H-CALL: a call at the top level keeps the unit eager in Auto, not in Force; a text
    /// without one is lazy in both.
    #[test]
    fn h_call_keeps_a_calling_top_level_eager() {
        for (src, auto) in [
            ("(function () { return 1; })()", false),
            ("function t() { return 1; }", true),
            ("function t() {} t();", false),
            ("function t() {} new t();", false),
            ("function t() {} for (var x of [1]) {}", false),
            ("function t() {} eval('1');", false),
            ("class C { static x = 1; }", false),
            ("var o = { m() { return 2; } };", true),
        ] {
            let long = padded(src, LazyEval::MIN_TEXT);
            let (_, a) = lazy(&long, LazyMode::Auto).expect(src);
            assert_eq!(a, auto, "{src}");
            let (u, f) = lazy(src, LazyMode::Force).expect(src);
            assert!(f, "{src}");
            lazy_unit_matches(&u, &eager(src).expect(src)).expect(src);
        }
    }

    /// MIN_TEXT (L5): in Auto a text of one byte less is the eager unit and a text of that length
    /// is lazy; Force has no limit. The limit counts bytes, not characters.
    #[test]
    fn auto_takes_texts_from_the_size_limit_on() {
        let src = "function t() { return 1; }";
        for (bytes, auto) in [
            (src.len(), false),
            (LazyEval::MIN_TEXT - 1, false),
            (LazyEval::MIN_TEXT, true),
            (LazyEval::MIN_TEXT + 1, true),
        ] {
            let text = padded(src, bytes);
            let (u, a) = lazy(&text, LazyMode::Auto).expect(src);
            assert_eq!(a, auto, "{bytes} bytes");
            let e = eager(&text).expect(src);
            if a {
                lazy_unit_matches(&u, &e).expect("U matches E");
            } else {
                assert_eq!(u, e, "{bytes} bytes");
            }
            assert!(lazy(&text, LazyMode::Force).expect(src).1, "{bytes} bytes");
        }
        let wide = format!("{src} /*{}*/", "\u{e9}".repeat(LazyEval::MIN_TEXT / 2));
        assert!(wide.chars().count() < LazyEval::MIN_TEXT);
        assert!(lazy(&wide, LazyMode::Auto).expect(src).1);
    }

    /// `src` with spaces at the end, `bytes` long.
    fn padded(src: &str, bytes: usize) -> String {
        format!("{src}{}", " ".repeat(bytes - src.len()))
    }

    /// One function: never lazy; the unit is the eager one.
    #[test]
    fn one_function_is_the_eager_unit() {
        let (u, lazy_now) = lazy("1 + 2", LazyMode::Force).expect("compiles");
        assert!(!lazy_now);
        assert_eq!(u, eager("1 + 2").expect("compiles"));
    }

    /// The corpus lazy check alone (26 s in release, against 3 min for the whole corpus run).
    #[test]
    #[ignore = "corpus lazy check; needs third_party checkouts; run on demand"]
    fn corpus_lazy_units_match_the_eager_units() {
        let files = super::super::corpus::corpus_files();
        check_corpus(files.iter().map(|(p, _, _)| p.as_path()).collect());
    }

    /// The corpus lazy check (H04-Q2; the release run of `bytecodegen::corpus` calls it, so CI
    /// runs it): every corpus file as an indirect eval text, eager against Force. (a) both Err:
    /// the same error; (b) eager Unsupported, Limit or Internal and lazy Ok: counted (R2,
    /// allowed); (c) eager Ok and lazy Err: a failure; (d) both Ok: `lazy_unit_matches`, and
    /// lazy exactly when E has more than one function. Then the eager entry once more, after the
    /// lazy one: its unit (from the kept parse state, keep.rs) has the bytes of the first eager
    /// unit, or the same error. `kept` counts these units; `over-cap` the lazy texts with no state
    /// (a large arena), at most 1 in 100. A test build also runs each walk that eval code skips
    /// and compares (`check_skip` in eval.rs): another result is a panic, so a failure.
    pub(in super::super) fn check_corpus(files: Vec<&Path>) {
        let next = AtomicUsize::new(0);
        let bad = Mutex::new(Vec::<String>::new());
        let counts = Mutex::new([0usize; 4]);
        let (kept, over_cap) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(12);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = files.get(i) else {
                            break;
                        };
                        let Ok(src) = std::fs::read_to_string(path) else {
                            continue;
                        };
                        let e = std::panic::catch_unwind(|| eager(&src));
                        let u = std::panic::catch_unwind(|| lazy(&src, LazyMode::Force));
                        let resumed = crate::keep_counts().resumed;
                        let k = std::panic::catch_unwind(|| eager(&src));
                        let resumed = crate::keep_counts().resumed - resumed;
                        kept.fetch_add(resumed as usize, Ordering::Relaxed);
                        if resumed == 0 && matches!(&u, Ok(Ok((_, true)))) {
                            over_cap.fetch_add(1, Ordering::Relaxed);
                        }
                        let again = match (&e, &k) {
                            (Ok(Ok(a)), Ok(Ok(b))) => a.to_bytes() == b.to_bytes(),
                            (Ok(Err(a)), Ok(Err(b))) => a == b,
                            _ => false,
                        };
                        let name = path.display().to_string();
                        let (class, problem) = match (e, u) {
                            (Err(_), _) | (_, Err(_)) => (3, Some("panic".to_string())),
                            (Ok(Err(a)), Ok(Err(b))) => {
                                (0, (a != b).then(|| format!("errors differ: {a:?} / {b:?}")))
                            }
                            (Ok(Err(a)), Ok(Ok(_))) => match a {
                                CodegenError::Unsupported(_)
                                | CodegenError::Limit(_)
                                | CodegenError::Internal(_) => (1, None),
                                CodegenError::Compile(_) => {
                                    (3, Some(format!("eager early error, lazy Ok: {a:?}")))
                                }
                            },
                            (Ok(Ok(_)), Ok(Err(b))) => (3, Some(format!("lazy Err: {b:?}"))),
                            (Ok(Ok(e)), Ok(Ok((u, l)))) => {
                                let mut p = if l {
                                    lazy_unit_matches(&u, &e).err()
                                } else {
                                    (u != e).then(|| "an eager lazy unit differs".to_string())
                                };
                                let want = e.functions.len() > 1 && !src.contains('\u{FDD0}');
                                if p.is_none() && l != want {
                                    p = Some(format!(
                                        "lazy {l} with {} functions",
                                        e.functions.len()
                                    ));
                                }
                                (2, p)
                            }
                        };
                        let problem = problem.or_else(|| {
                            (!again)
                                .then(|| format!("eager after lazy differs (resumed {resumed})"))
                        });
                        counts.lock().unwrap()[class] += 1;
                        if let Some(p) = problem {
                            bad.lock().unwrap().push(format!("{name}: {p}"));
                        }
                    }
                });
            }
        });
        let counts = counts.into_inner().unwrap();
        let bad = bad.into_inner().unwrap();
        println!(
            "EVAL-LAZY-CORPUS files {} both-err {} r2-eager-err-lazy-ok {} both-ok {} kept {} \
             over-cap {} bad {}",
            files.len(),
            counts[0],
            counts[1],
            counts[2],
            kept.load(Ordering::Relaxed),
            over_cap.load(Ordering::Relaxed),
            bad.len()
        );
        for b in bad.iter().take(40) {
            println!("EVAL-LAZY-CORPUS BAD {b}");
        }
        assert!(bad.is_empty(), "{} files differ", bad.len());
        let (kept, over_cap) = (kept.into_inner(), over_cap.into_inner());
        assert!(
            files.is_empty() || kept > 0 && over_cap * 100 <= kept,
            "{over_cap} lazy texts kept no state, {kept} did: see KEEP_MAX_ARENA"
        );
    }
}
