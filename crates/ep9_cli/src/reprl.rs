//! `ep9 --reprl`: the Fuzzilli REPRL loop (read-eval-print-reset-loop, plan v9 §5.5, GFF-REPRL).
//!
//! Fuzzilli (Google Project Zero's JavaScript fuzzer) starts `ep9 --reprl` as a child, with four
//! fixed file descriptors, and runs many scripts in it. The protocol is the one of Fuzzilli's
//! `Sources/libreprl/libreprl-posix.c` and `Targets/README.md` at the pinned commit
//! (`third_party/fuzzilli.commit`):
//!
//! ```text
//!  Fuzzilli (parent, libreprl)                      ep9 --reprl (child)
//!  ───────────────────────────                      ───────────────────
//!  fd 100 (control, to child)    <── "HELO" ──      fd 101 (control, to parent)
//!                                ── "HELO" ──>
//!  per script:
//!    script bytes into the data file (child fd 102), file offset 0
//!                                ── "exec" + u64 size ──>
//!                                                   read size bytes from fd 102
//!                                                   a fresh isolate: compile, run, microtasks,
//!                                                   drop; flush stdout and stderr
//!                                <── status word ──  (status & 0xff) << 8: 0 ok, 0x100 JS error
//!                                                   reset the sancov edge guards
//!    fuzzilli('FUZZILLI_PRINT', s) writes s + "\n" to fd 103 (the parent reads it after the run)
//!
//!  endings with no status word (the parent reads EOF on fd 101, then waitpid):
//!    fuzzilli('FUZZILLI_CRASH', 0)   a panic -> the REPRL panic hook -> abort   SIGABRT   crash
//!    fuzzilli('FUZZILLI_CRASH', 1)   a store to address 0x41414141              SIGSEGV   crash
//!    fuzzilli('FUZZILLI_CRASH', 2)   a trap instruction (ud2 / brk)   SIGILL x86-64, SIGTRAP arm64
//!    any panic of the engine         the same hook                              SIGABRT   crash
//!    GC heap at its limit            near-limit callback: exit 71       "failed", not a crash
//!    a timeout                       the parent kills the child (SIGKILL) and counts a timeout
//! ```
//!
//! Out of memory (P3-ORCH-5, replaces the V9-A11 status-word text): H23 stays as it is (out of
//! memory is fatal after the near-limit callback). The REPRL host sets `HeapConfig::near_limit`
//! to a callback that exits the child with [`unix::EXIT_OUT_OF_MEMORY`] and writes no status word.
//! libreprl then reads EOF, waits for the child and returns `71 << 8`, which Fuzzilli counts as a
//! failed run (not a crash, no retry delay) and starts a fresh child for the next script.
//!
//! Settings come from the environment (main.rs is frozen and passes no arguments):
//! `EP9_REPRL_HEAP_MB` (GC heap limit, default 512), `EP9_REPRL_STACK_MB` (native stack of the
//! isolate thread, default 64, as `--stack-size`), `EP9_REPRL_GC_STRESS` (0 = off, n = collect
//! before every n-th allocation and verify the heap after each collection, as `--gc-stress=n`),
//! `EP9_REPRL_PRESET` (`jit` or `jitless`, the execution preset of each isolate, C-23; default
//! the build's own: `jit` with the `jit` feature, else `jitless`; `jit` in a jitless build is a
//! usage error, never a silent downgrade, M-R6), `EP9_REPRL_GENERATIONAL` (1 = S1, the
//! generational heap, the default; 0 = S0. REPRL fuzzes S1, the coming default of M5-P2, from
//! M5-P1 on: decision M5-P1-ORCH-1), `EP9_REPRL_LAZY_EVAL` (`off`, `on` or `force`, as
//! `--lazy-eval`; default the engine's, `ep9_frontend::LazyEval::DEFAULT`), and the 3 of `More` (the tier, the dispatch, lazy files). The isolate
//! config is the CLI's: no fuzz-only `IsolateConfig` field (doc 13, MC-w14). Per-isolate fuzz hooks go in the `ExecOptions` seat
//! of `ep9_vm` (w16 O7, V10-D27), never in a static here: each script gets fresh options.
//!
//! Host functions of each script: `print`, `fuzzilli` (below) and `gc(kind)`: `gc('minor')` is
//! a minor GC (`Cx::collect_garbage_minor`: S1 frees the young cells; with
//! `EP9_REPRL_GENERATIONAL=0`, an S0 heap, it runs a full collection), and `gc()`, `gc('major')` or any other argument a full one (no conversion
//! runs: an argument that is not the string `"minor"` is a major GC, so a mutated call does not
//! fail the script).
//!
//! Coverage: built with SanitizerCoverage (`infra/fuzz/build-ep9.sh`: stable rustc,
//! `-Cpasses=sancov-module` with trace-pc-guard), every edge calls
//! `__sanitizer_cov_trace_pc_guard`, defined here as in Fuzzilli's `Targets/coverage.c`: the
//! edge sets its bit in the shared memory `SHM_ID` (2 MiB) and turns its guard off until the
//! next reset. In a build without the flags nothing calls them.
//!
//! This is the one module of ep9_cli that the main.rs lint allows to use `unsafe`: fixed fd
//! numbers, the shared memory map, the exported coverage callbacks and the injected faults.
//! Windows has no REPRL ([`main`] prints a message and exits 2).

/// The REPRL entry (`ep9 --reprl`). Returns the process exit status: 0 when the parent closes
/// the control channel, 2 for a bad setting or a broken protocol.
pub fn main() -> u8 {
    #[cfg(unix)]
    {
        unix::main()
    }
    #[cfg(not(unix))]
    {
        eprintln!("ep9 --reprl: the Fuzzilli REPRL mode needs a unix target");
        crate::run::EXIT_USAGE
    }
}

#[cfg(unix)]
mod unix {
    //! The REPRL child (unix only): the settings, one fresh isolate per script, the `fuzzilli`
    //! builtin and its injected faults, and the loop on fds 100-103.

    use std::fs::File;
    use std::io::{ErrorKind, Read as _, Write as _};
    use std::os::fd::{FromRawFd as _, RawFd};
    use std::sync::OnceLock;

    use ep9_bytecode::{EvalContext, FunctionCtorKind, VerifiedUnit};
    use ep9_frontend::{CodegenError, CompileOptions, FileKind, LazyEval, SourceOpts, Strictness};
    use ep9_heap::HeapConfig;
    use ep9_vm::{
        Args, CompileFailure, CompileResult, CompilerHooks, Cx, Dispatch, ExecOptions, Isolate,
        IsolateConfig, JsResult, LazyCompileResult, LazyEvalHooks, Local, Preset,
    };

    use super::sancov;
    use crate::lazy;
    use crate::run;
    use crate::run::EXIT_USAGE;

    /// The exit status of the child when the GC heap reaches its limit (the near-limit callback).
    /// The parent sees "exited with 71", not a signal: a failed run, never a crash.
    pub const EXIT_OUT_OF_MEMORY: u8 = 71;

    /// The file name of a REPRL script in locations and stack traces.
    const SCRIPT_NAME: &str = "reprl";

    /// Largest script: libreprl's `REPRL_MAX_DATA_SIZE` (16 MiB).
    const MAX_SCRIPT_BYTES: u64 = 16 << 20;

    /// What `fuzzilli('FUZZILLI_PRINT', s)` writes to: the REPRL data channel to the parent (fd 103)
    /// once the handshake is done, stdout before (as the QJS target does without the channel).
    static FUZZ_OUT: OnceLock<std::fs::File> = OnceLock::new();

    /// The settings of a REPRL child, from the environment (see the module doc).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Settings {
        pub(super) heap_bytes: usize,
        pub(super) stack_bytes: usize,
        pub(super) gc_stress: u32,
        /// S1, the generational heap (`EP9_REPRL_GENERATIONAL`, default on).
        pub(super) generational: bool,
        /// The execution options of each script's isolate (`EP9_REPRL_PRESET`).
        pub(super) exec: ExecOptions,
        /// The lazy compiler hooks (`EP9_REPRL_LAZY_EVAL`), the tier, the dispatch, lazy files.
        pub(super) more: More,
    }

    impl Settings {
        fn from_env() -> Result<Settings, String> {
            Settings::from_lookup(|name| std::env::var(name))
        }

        /// The settings from `get` (the environment, or a map in the tests).
        pub(super) fn from_lookup(
            get: impl Fn(&str) -> Result<String, std::env::VarError>,
        ) -> Result<Settings, String> {
            let number = |name: &str,
                          default: u32,
                          range: std::ops::RangeInclusive<u32>|
             -> Result<u32, String> {
                match get(name) {
                    Err(std::env::VarError::NotPresent) => Ok(default),
                    Ok(v) => v
                        .parse::<u32>()
                        .ok()
                        .filter(|n| range.contains(n))
                        .ok_or_else(|| {
                            format!(
                                "bad {name} value {v:?} ({}..={})",
                                range.start(),
                                range.end()
                            )
                        }),
                    Err(e) => Err(format!("bad {name} value: {e}")),
                }
            };
            let exec = match get("EP9_REPRL_PRESET") {
                Err(std::env::VarError::NotPresent) => ExecOptions::default(),
                Ok(v) => match Preset::from_name(&v) {
                    Some(p) if p != Preset::HYBRID && !p.available() => {
                        return Err(format!(
                            "EP9_REPRL_PRESET={v} needs an ep9 built with the jit feature \
                             (this one: {})",
                            ep9_vm::build_info()
                        ));
                    }
                    Some(Preset::JIT) => ExecOptions::jit(),
                    Some(Preset::JITLESS) => ExecOptions::jitless(),
                    // The hybrid preset is for units, and a script of REPRL has none: refused, never mapped.
                    Some(_) | None => {
                        return Err(format!("bad EP9_REPRL_PRESET value {v:?} (jit, jitless)"));
                    }
                },
                Err(e) => return Err(format!("bad EP9_REPRL_PRESET value: {e}")),
            };
            let lazy_eval = match get("EP9_REPRL_LAZY_EVAL") {
                Err(std::env::VarError::NotPresent) => LazyEval::DEFAULT,
                Ok(v) => LazyEval::from_name(&v).ok_or_else(|| {
                    format!("bad EP9_REPRL_LAZY_EVAL value {v:?} (off, on, force)")
                })?,
                Err(e) => return Err(format!("bad EP9_REPRL_LAZY_EVAL value: {e}")),
            };
            Ok(Settings {
                heap_bytes: (number("EP9_REPRL_HEAP_MB", 512, 8..=65536)? as usize) << 20,
                stack_bytes: (number("EP9_REPRL_STACK_MB", 64, 1..=4096)? as usize) << 20,
                gc_stress: number("EP9_REPRL_GC_STRESS", 0, 0..=u32::MAX)?,
                generational: number("EP9_REPRL_GENERATIONAL", 1, 0..=1)? == 1,
                exec,
                more: More::from_lookup(&get, lazy_eval)?,
            })
        }
    }

    /// The near-limit callback of every REPRL isolate (`HeapConfig::near_limit`, H23): the GC heap
    /// is at its limit after a full collection. Exits the child at once with
    /// [`EXIT_OUT_OF_MEMORY`] and no status word. Touches no heap and no isolate.
    fn out_of_memory(committed: usize, limit: usize) -> usize {
        let _ = std::io::stdout().flush();
        eprintln!(
            "ep9 --reprl: out of memory: {committed} bytes committed, limit {limit} (exit {EXIT_OUT_OF_MEMORY})"
        );
        std::process::exit(i32::from(EXIT_OUT_OF_MEMORY))
    }

    /// The panic hook of a REPRL child: a panic is an ep9 bug, so the child must die by a signal
    /// for Fuzzilli to count a crash (run.rs's hook exits 70, which Fuzzilli counts as a failed
    /// run). Prints the same first lines as run.rs's hook (the triage script keys on them), the
    /// backtrace when `RUST_BACKTRACE` asks for one, then aborts (SIGABRT).
    fn abort_on_panic(info: &std::panic::PanicHookInfo<'_>) {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(ToString::to_string)
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic without a message".into());
        let _ = std::io::stdout().flush();
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "ep9: internal error: {msg} (this is an ep9 bug)");
        if let Some(at) = info.location() {
            let thread = std::thread::current();
            let _ = writeln!(
                err,
                "ep9: panicked at {at} on thread '{}'",
                thread.name().unwrap_or("?")
            );
        }
        let trace = backtrace_in_time();
        if trace.status() == std::backtrace::BacktraceStatus::Captured {
            let _ = writeln!(err, "{trace}");
        }
        drop(err);
        std::process::abort();
    }

    /// The compiler hooks of every REPRL isolate: run.rs's hooks (eval, `Function()`, run-time
    /// scripts), except that an internal compiler error panics, a crash for Fuzzilli (SIGABRT
    /// through the REPRL panic hook), as on the first compile in [`execute`]. With run.rs's
    /// hooks the VM turns [`CompileFailure::Internal`] into a catchable `Error`, so a script
    /// that catches it (or a failed run) would hide the compiler bug. `ep9 <file>` keeps
    /// run.rs's hooks.
    static COMPILER: CompilerHooks = CompilerHooks {
        compile_eval,
        compile_function,
        compile_script,
    };

    fn compile_eval(source: &str, ctx: &EvalContext) -> CompileResult {
        crash_on_internal(
            test_fault(&[source]).unwrap_or_else(|| (run::COMPILER.compile_eval)(source, ctx)),
        )
    }

    fn compile_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
        crash_on_internal(
            test_fault(&[params, body])
                .unwrap_or_else(|| (run::COMPILER.compile_function)(kind, params, body)),
        )
    }

    fn compile_script(source: &str) -> CompileResult {
        crash_on_internal(
            test_fault(&[source]).unwrap_or_else(|| (run::COMPILER.compile_script)(source)),
        )
    }

    /// An internal compiler error is an ep9 bug: panic. Every other result goes to the VM.
    fn crash_on_internal(result: CompileResult) -> CompileResult {
        if let Err(CompileFailure::Internal(m)) = &result {
            panic!("internal BytecodeGen error: {m}");
        }
        result
    }

    /// The lazy compiler hooks of every REPRL isolate (`EP9_REPRL_LAZY_EVAL`): lazy.rs's, each
    /// with [`crash_on_difference`].
    pub(super) fn lazy_hooks(l: LazyEval) -> Option<&'static LazyEvalHooks> {
        static ON: LazyEvalHooks = LazyEvalHooks {
            compile_eval: lazy_eval_auto,
            compile_function: None,
            compile_one: Some(lazy::one_function),
            release: Some(ep9_frontend::release_kept),
            thread_stack: Some(ep9_frontend::run_small_jobs_here),
        };
        static FORCE: LazyEvalHooks = LazyEvalHooks {
            compile_eval: lazy_eval_force,
            compile_function: Some(lazy_function_force),
            compile_one: Some(lazy::one_function),
            release: Some(ep9_frontend::release_kept),
            thread_stack: Some(ep9_frontend::run_small_jobs_here),
        };
        match l {
            LazyEval::Off => None,
            LazyEval::On => Some(&ON),
            LazyEval::Force => Some(&FORCE),
        }
    }

    fn lazy_eval_auto(source: &str, ctx: &EvalContext) -> LazyCompileResult {
        crash_on_difference(
            &[source],
            || lazy::eval_auto(source, ctx),
            || (run::COMPILER.compile_eval)(source, ctx),
        )
    }

    fn lazy_eval_force(source: &str, ctx: &EvalContext) -> LazyCompileResult {
        crash_on_difference(
            &[source],
            || lazy::eval_force(source, ctx),
            || (run::COMPILER.compile_eval)(source, ctx),
        )
    }

    fn lazy_function_force(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult {
        crash_on_difference(
            &[params, body],
            || lazy::function_force(kind, params, body),
            || (run::COMPILER.compile_function)(kind, params, body),
        )
    }

    /// The result of the lazy entry for `texts`. An ep9 bug in it panics here, a crash for
    /// Fuzzilli: the VM would turn it into an `Error` at the first call, which a script can
    /// catch. The checks of a lazy unit U, against the eager unit E of the same texts:
    ///
    /// ```text
    /// lazy entry     Internal                    panic (as crash_on_internal)
    ///                lazy unit U   E Internal    panic
    ///                              E Syntax      panic: U lost an early error
    ///                              E Range, Unsupported    no bug: the first call throws it (R2)
    ///                              E a unit      lazy_unit_matches(U, E), else panic
    ///                              E again       the same result, else panic
    /// ```
    /// The first E of eval code comes from the parse state that U kept (A2 PREPARSE), the second
    /// one from a new compile.
    fn crash_on_difference(
        texts: &[&str],
        lazy: impl FnOnce() -> LazyCompileResult,
        eager: impl Fn() -> CompileResult,
    ) -> LazyCompileResult {
        let result = match test_fault(texts) {
            Some(Err(e)) => Err(e),
            _ => lazy(),
        };
        match &result {
            Err(CompileFailure::Internal(m)) => {
                panic!("internal BytecodeGen error: {m} (the lazy entry)")
            }
            Ok(u) if u.lazy => {
                let first = test_eager(texts, TEST_LAZY_FAULT).unwrap_or_else(&eager);
                match &first {
                    Ok(e) => {
                        if let Err(m) = ep9_frontend::lazy_unit_matches(&u.unit, e) {
                            panic!("the lazy unit differs from the eager unit: {m}");
                        }
                    }
                    Err(CompileFailure::Internal(m)) => {
                        panic!("internal BytecodeGen error: {m} (the eager unit of a lazy one)")
                    }
                    Err(CompileFailure::Syntax(m)) => {
                        panic!("the lazy entry gave no early error, the eager entry gave: {m}")
                    }
                    Err(CompileFailure::Range(_) | CompileFailure::Unsupported(_)) => {}
                }
                if test_eager(texts, TEST_KEEP_FAULT).unwrap_or_else(eager) != first {
                    panic!("the eager unit of the kept parse state differs from a new one");
                }
            }
            _ => {}
        }
        result
    }

    /// The second test-only fault: a lazy text that contains this is checked against the eager
    /// unit of another text.
    pub(super) const TEST_LAZY_FAULT: &str = "ep9-reprl-test-lazy-unit-differs";

    /// The third test-only fault: the second eager unit of a lazy text that contains this is the
    /// one of another text.
    pub(super) const TEST_KEEP_FAULT: &str = "ep9-reprl-test-kept-unit-differs";

    /// The test-only fault: a run-time source text that contains this fails as if the front end
    /// had returned an internal error (the front end has no input that does it on purpose).
    #[cfg(test)]
    pub(super) const TEST_INTERNAL_FAULT: &str = "ep9-reprl-test-internal-compile-error";

    #[cfg(test)]
    fn test_fault(texts: &[&str]) -> Option<CompileResult> {
        texts
            .iter()
            .any(|t| t.contains(TEST_INTERNAL_FAULT))
            .then(|| {
                Err(CompileFailure::Internal(
                    "injected by the reprl tests".into(),
                ))
            })
    }

    /// No fault outside the tests.
    #[cfg(not(test))]
    fn test_fault(_: &[&str]) -> Option<CompileResult> {
        None
    }

    /// Runs one REPRL script in a fresh isolate and returns its status: 0, or
    /// [`run::EXIT_JS_ERROR`] for a compile error, an uncaught exception or an unhandled
    /// rejection. An internal BytecodeGen error is an ep9 bug: it panics (a crash for Fuzzilli).
    fn execute(settings: &Settings, source: &str) -> u8 {
        let opts = SourceOpts::script(Strictness::Sloppy);
        let unit = match compile_file(settings.more.lazy_files, source, opts) {
            Ok(unit) => unit,
            Err(CodegenError::Internal(m)) => panic!("internal BytecodeGen error: {m}"),
            Err(e) => {
                eprintln!("{}", run::compile_error_text(SCRIPT_NAME, &e));
                return run::EXIT_JS_ERROR;
            }
        };
        let mut isolate = new_isolate(settings);
        let result = isolate.with_cx_checkpoint(|cx| cx.run_script(unit, SCRIPT_NAME).map(|_| ()));
        let _ = std::io::stdout().flush();
        let status = match result {
            Ok(()) => run::EXIT_OK,
            Err(e) => {
                eprintln!("{}", run::uncaught_text(&e));
                run::EXIT_JS_ERROR
            }
        };
        // As run.rs: a promise rejected with no handler fails the run (Fuzzilli's REPRLRun checks it).
        let rejections = isolate.take_unhandled_rejections();
        match rejections.first() {
            Some(e) if status == run::EXIT_OK => {
                eprintln!("{}", run::uncaught_text(e));
                run::EXIT_JS_ERROR
            }
            _ => status,
        }
    }

    /// The isolate of one script: the CLI's config with the heap settings, and the host
    /// functions `print`, `gc` and `fuzzilli`.
    pub(super) fn new_isolate(settings: &Settings) -> Isolate {
        let config = IsolateConfig {
            heap: HeapConfig {
                max_heap_bytes: settings.heap_bytes,
                near_limit: Some(out_of_memory),
                gc_stress: settings.gc_stress,
                verify_after_gc: settings.gc_stress > 0,
                generational: settings.generational,
                ..HeapConfig::default()
            },
            dispatch: settings.more.dispatch,
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&COMPILER),
            ..IsolateConfig::default()
        };

        let mut isolate = Isolate::new_with(config, settings.exec)
            .unwrap_or_else(|e| panic!("cannot create the isolate: {e}"));
        isolate.set_lazy_eval_hooks(lazy_hooks(settings.more.lazy_eval));
        isolate.set_site_text_hook(Some(ep9_frontend::site_text));
        isolate.register_host_function("print", 1, run::print);
        isolate.register_host_function("gc", 1, gc);
        isolate.register_host_function("fuzzilli", 2, fuzzilli);
        isolate
    }

    /// `gc(kind)`: `gc('minor')` runs a minor GC, any other call a full one (module doc). The
    /// argument is not converted, so no script code runs. Returns undefined.
    fn gc<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let kind = args.get(0);
        if kind.is_string() && cx.to_rust_string(kind)? == "minor" {
            cx.collect_garbage_minor();
        } else {
            cx.collect_garbage();
        }
        Ok(Local::undefined())
    }

    /// `fuzzilli(op, arg)`, the Fuzzilli builtin (Targets/README.md "Adding Custom fuzzilli
    /// Javascript Builtin"): `fuzzilli('FUZZILLI_CRASH', n)` kills the process in way `n` (0 panic,
    /// 1 wild store, 2 trap; other `n`: nothing), `fuzzilli('FUZZILLI_PRINT', s)` writes `s` and a
    /// newline to the REPRL data channel. Any other call does nothing. Returns undefined.
    fn fuzzilli<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let op = cx.to_rust_string(args.get(0))?;
        match op.as_str() {
            "FUZZILLI_CRASH" => {
                let kind = cx.to_int32(args.get(1))?;
                crash(named(kind));
            }
            "FUZZILLI_PRINT" if args.len() > 1 => {
                let mut line = cx.to_rust_string(args.get(1))?;
                line.push('\n');
                // A closed channel is not a JS error.
                let _ = match FUZZ_OUT.get() {
                    Some(mut f) => f.write_all(line.as_bytes()),
                    None => std::io::stdout().lock().write_all(line.as_bytes()),
                };
            }
            _ => {}
        }
        Ok(Local::undefined())
    }

    /// The injected faults of `fuzzilli('FUZZILLI_CRASH', kind)`: one for each way ep9 can die.
    fn crash(kind: i32) {
        match kind {
            // A Rust panic: what an engine bug (assert, unwrap, bounds check) looks like.
            0 => panic!("fuzzilli('FUZZILLI_CRASH', 0): injected panic"),
            // A store through a wild pointer: what a memory-safety bug in unsafe code looks like.
            1 => {
                // A byte store: a wider type would fail the debug-build alignment check of
                // `write_volatile` (a panic, SIGABRT) before the store.
                let wild = 0x4141_4141_usize as *mut u8;
                // SAFETY: none, on purpose: the store faults (SIGSEGV), which is the test. The
                // address is unmapped: macOS keeps the low 4 GiB as __PAGEZERO, and Linux maps
                // nothing at 1 GiB in a 64-bit process (the address Fuzzilli's C targets use).
                unsafe { wild.write_volatile(0x37) };
                std::process::abort();
            }
            // A trap instruction: what a JIT guard trap (the Spike C exit stubs) looks like.
            2 => trap(),
            _ => {}
        }
    }

    /// Executes a trap instruction: `ud2` (SIGILL) on x86-64.
    #[cfg(target_arch = "x86_64")]
    fn trap() -> ! {
        // SAFETY: `ud2` touches no memory and raises SIGILL; it never returns.
        unsafe { core::arch::asm!("ud2", options(noreturn, nomem, nostack)) }
    }

    /// Executes a trap instruction: `brk` (SIGTRAP) on arm64.
    #[cfg(target_arch = "aarch64")]
    fn trap() -> ! {
        // SAFETY: `brk` touches no memory and raises SIGTRAP; it never returns.
        unsafe { core::arch::asm!("brk #0x1", options(noreturn, nomem, nostack)) }
    }

    /// No trap instruction here: abort (SIGABRT).
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn trap() -> ! {
        std::process::abort()
    }

    /// Control channel from the parent ("HELO", "exec" + size).
    const CTRL_IN: RawFd = 100;
    /// Control channel to the parent ("HELO", status words).
    const CTRL_OUT: RawFd = 101;
    /// Data channel from the parent (the script, read from file offset 0).
    const DATA_IN: RawFd = 102;
    /// Data channel to the parent (`FUZZILLI_PRINT`).
    const DATA_OUT: RawFd = 103;

    pub(super) fn main() -> u8 {
        let settings = match Settings::from_env().and_then(with_tier) {
            Ok(s) => s,
            Err(msg) => {
                eprintln!("ep9 --reprl: {msg}");
                return EXIT_USAGE;
            }
        };
        for fd in [CTRL_IN, CTRL_OUT, DATA_IN, DATA_OUT] {
            // SAFETY: F_GETFD reads the flags of a descriptor number; it changes nothing.
            if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
                eprintln!(
                    "ep9 --reprl: fd {fd} is not open: run ep9 --reprl under a REPRL parent such as \
                     Fuzzilli (fds 100-103; sancov edges in this build: {})",
                    sancov::edges()
                );
                return EXIT_USAGE;
            }
        }
        // SAFETY: the four fds are open (checked above). They belong to the REPRL protocol:
        // the parent set them up for this process, and nothing else in ep9 uses fixed fd
        // numbers, so these `File`s are their only owners.
        let (mut ctrl_in, mut ctrl_out, data_in, data_out) = unsafe {
            (
                File::from_raw_fd(CTRL_IN),
                File::from_raw_fd(CTRL_OUT),
                File::from_raw_fd(DATA_IN),
                File::from_raw_fd(DATA_OUT),
            )
        };
        let mut helo = [0u8; 4];
        if ctrl_out.write_all(b"HELO").is_err()
            || ctrl_in.read_exact(&mut helo).is_err()
            || &helo != b"HELO"
        {
            eprintln!("ep9 --reprl: no HELO answer from the REPRL parent");
            return EXIT_USAGE;
        }
        let _ = FUZZ_OUT.set(data_out);
        no_core_dump();
        std::panic::set_hook(Box::new(abort_on_panic));
        // One isolate thread with the configured stack runs every script (a fresh isolate
        // each); the stack-limit RangeError then behaves as in `ep9 <file>`.
        let worker = std::thread::Builder::new()
            .name("ep9-reprl".into())
            .stack_size(settings.stack_bytes)
            .spawn(move || serve(&settings, ctrl_in, ctrl_out, data_in));
        match worker.map(std::thread::JoinHandle::join) {
            Ok(Ok(status)) => tier_report(&settings, status),
            // The hook aborts first; kept in case a panic skips it.
            Ok(Err(_)) => std::process::abort(),
            Err(e) => {
                eprintln!("ep9 --reprl: cannot start the isolate thread: {e}");
                EXIT_USAGE
            }
        }
    }

    /// The loop: one script per "exec". Returns 0 when the parent closes the control channel.
    fn serve(settings: &Settings, mut ctrl_in: File, mut ctrl_out: File, mut data_in: File) -> u8 {
        let mut script = Vec::new();
        loop {
            let mut action = [0u8; 4];
            match ctrl_in.read_exact(&mut action) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => return 0,
                Err(e) => return broken(&format!("cannot read the control channel: {e}")),
            }
            // libreprl writes the four bytes "exec" (the C patches compare with 'cexe').
            if &action != b"exec" {
                return broken(&format!("unknown action {action:?}"));
            }
            let mut size = [0u8; 8];
            if let Err(e) = ctrl_in.read_exact(&mut size) {
                return broken(&format!("cannot read the script size: {e}"));
            }
            let size = u64::from_ne_bytes(size);
            if size > MAX_SCRIPT_BYTES {
                return broken(&format!("script size {size} is above {MAX_SCRIPT_BYTES}"));
            }
            script.clear();
            script.resize(size as usize, 0);
            if let Err(e) = data_in.read_exact(&mut script) {
                return broken(&format!("cannot read the script: {e}"));
            }
            let status = execute(settings, &String::from_utf8_lossy(&script));
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            let word = (i32::from(status) & 0xff) << 8;
            if let Err(e) = ctrl_out.write_all(&word.to_ne_bytes()) {
                return broken(&format!("cannot write the status word: {e}"));
            }
            sancov::reset();
        }
    }

    fn broken(msg: &str) -> u8 {
        eprintln!("ep9 --reprl: {msg}");
        EXIT_USAGE
    }

    // The 2 below are here so that no cited line above moves.
    /// The eager unit of another text if a text contains `fault` ([`TEST_LAZY_FAULT`],
    /// [`TEST_KEEP_FAULT`]).
    #[cfg(test)]
    fn test_eager(texts: &[&str], fault: &str) -> Option<CompileResult> {
        texts
            .iter()
            .any(|t| t.contains(fault))
            .then(|| (run::COMPILER.compile_eval)("0", &EvalContext::default()))
    }

    /// No fault outside the tests.
    #[cfg(not(test))]
    fn test_eager(_: &[&str], _fault: &str) -> Option<CompileResult> {
        None
    }

    /// A crash of this child makes no core dump. A dump holds the program, and the dump program of a
    /// Linux host (`core_pattern`) takes most of a second, in which the child counts as running: over
    /// the time limit of Fuzzilli, which then counts a timeout and loses the crash.
    fn no_core_dump() {
        // SAFETY: PR_SET_DUMPABLE takes one number and changes a flag of this process.
        #[cfg(target_os = "linux")]
        let _ = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
    }

    /// The most time that the backtrace of a panic gets, in milliseconds. Fuzzilli gives a script
    /// 300 ms or more (its ep9 profile, `third_party/patches/fuzzilli`).
    const BACKTRACE_MS: u64 = 200;

    /// The backtrace of a panic. After [`BACKTRACE_MS`] a thread aborts the process, with a backtrace
    /// or without one: Fuzzilli kills a child at its time limit and then counts a timeout, so a crash
    /// with a slow backtrace would be lost. (The first one of a process reads the debug info of the
    /// binary: about 50 ms, and a second or more when that comes from the disk.)
    fn backtrace_in_time() -> std::backtrace::Backtrace {
        // With no thread there is only no limit.
        let _ = std::thread::Builder::new().spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(BACKTRACE_MS));
            std::process::abort()
        });
        std::backtrace::Backtrace::capture()
    }

    /// `kind` of an injected fault, after its name on stderr when it dies with no panic text (1 and 2).
    /// So a crash file says whether its crash was asked for: `infra/fuzz/shard.sh self-test` plants
    /// kind 0, a mutation of that call makes the others, and every other crash is a find.
    fn named(kind: i32) -> i32 {
        if let 1 | 2 = kind {
            eprintln!("ep9: injected fault {kind}");
        }
        kind
    }

    use ep9_tier::TierFlags;

    /// The settings that say which engine a script runs in (`infra/fuzz/shard.sh` gives each shard
    /// a set of them):
    ///
    /// | Setting | Values | Unset |
    /// |---|---|---|
    /// | `EP9_REPRL_TIER` | `interpreter`: T0 as `ep9 <file>` runs it. `baseline`: hot functions get T1 code (`--tier=baseline`). `force`: each function at its first call (`--force-tier=baseline`). With T1 on the RegExp code generator (RX2) is on too: hot programs, with `force` each one | T0 with all type feedback, which nothing reads (the options of the preset) |
    /// | `EP9_REPRL_DISPATCH` | `match`, `sibling` (`--dispatch`). T1 makes the code form of the dispatch: form T with `sibling`, form N with `match` | the default of the build: `match` with debug assertions, else `sibling` |
    /// | `EP9_REPRL_LAZY_FILES` | `off`, `on`, `force` (`--lazy-files`): the script itself is a lazy unit, checked against the eager one | `off` |
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct More {
        /// `EP9_REPRL_LAZY_EVAL`: the lazy compiler hooks of each isolate.
        pub(super) lazy_eval: LazyEval,
        /// `None`: `EP9_REPRL_TIER` is unset.
        pub(super) tier: Option<TierFlags>,
        pub(super) dispatch: Dispatch,
        pub(super) lazy_files: LazyEval,
    }

    impl More {
        fn from_lookup(
            get: &impl Fn(&str) -> Result<String, std::env::VarError>,
            lazy_eval: LazyEval,
        ) -> Result<More, String> {
            let text = |name: &str| match get(name) {
                Err(std::env::VarError::NotPresent) => Ok(None),
                Ok(v) => Ok(Some(v)),
                Err(e) => Err(format!("bad {name} value: {e}")),
            };
            let tier = match text("EP9_REPRL_TIER")?.as_deref() {
                None => None,
                Some("interpreter") => Some(TierFlags::OFF),
                Some("baseline") => Some(TierFlags {
                    t1: true,
                    force: false,
                    ..TierFlags::OFF
                }),
                Some("force") => Some(TierFlags {
                    t1: false,
                    force: true,
                    ..TierFlags::OFF
                }),
                Some("opt") => Some(TierFlags {
                    t1: true,
                    opt: true,
                    ..TierFlags::OFF
                }),
                Some("force-opt") => Some(TierFlags {
                    force: true,
                    opt: true,
                    ..TierFlags::OFF
                }),
                Some(v) => {
                    return Err(format!(
                        "bad EP9_REPRL_TIER value {v:?} (interpreter, baseline, force, opt, force-opt)"
                    ));
                }
            };
            let dispatch = match text("EP9_REPRL_DISPATCH")? {
                None => Dispatch::DEFAULT,
                Some(v) => Dispatch::ALL
                    .iter()
                    .copied()
                    .find(|d| d.name() == v)
                    .ok_or_else(|| {
                        let names: Vec<&str> = Dispatch::ALL.iter().map(|d| d.name()).collect();
                        format!("bad EP9_REPRL_DISPATCH value {v:?} ({})", names.join(", "))
                    })?,
            };
            let lazy_files = match text("EP9_REPRL_LAZY_FILES")? {
                None => LazyEval::Off,
                Some(v) => LazyEval::from_name(&v).ok_or_else(|| {
                    format!("bad EP9_REPRL_LAZY_FILES value {v:?} (off, on, force)")
                })?,
            };
            // A stub needs the lazy hooks (`ep9_frontend::set_lazy_files`, L3).
            if lazy_files != LazyEval::Off && lazy_eval == LazyEval::Off {
                return Err("EP9_REPRL_LAZY_FILES needs EP9_REPRL_LAZY_EVAL=on or force".into());
            }
            Ok(More {
                lazy_eval,
                tier,
                dispatch,
                lazy_files,
            })
        }
    }

    /// The settings with the execution options that `EP9_REPRL_TIER` asks for, as `main.rs` makes
    /// them for `ep9 <file>`. It sets the process permit (doc 13 L-P), so the child calls it once,
    /// before its first isolate. An error for a T1 value in a build with no T1 or with the preset
    /// `jitless` (M-R6: never a silent T0 run).
    fn with_tier(mut settings: Settings) -> Result<Settings, String> {
        let Some(flags) = settings.more.tier else {
            return Ok(settings);
        };
        ep9_tier::set_permit(ep9_tier::Permit::of(flags))?;
        let preset = settings.exec.preset();
        let exec = ep9_tier::exec_options_for(preset, flags, settings.more.dispatch)?;
        settings.exec = crate::needed_feedback(
            exec,
            crate::args::Tier {
                flags,
                ..Default::default()
            },
            false,
        );
        Ok(settings)
    }

    /// With T1 on, the T1 counts of the child on stderr when the parent closes the control channel
    /// (Fuzzilli kills its children, so there it prints nothing). Returns `status`.
    fn tier_report(settings: &Settings, status: u8) -> u8 {
        if settings.more.tier.is_some_and(TierFlags::on) {
            eprintln!("ep9: {}", ep9_tier::report());
        }
        status
    }

    /// The unit of a script. With `files` on it is the lazy unit, if the text has one. A lazy unit
    /// that differs from the eager unit of the same text, or a text with a lazy unit whose eager
    /// compile finds an early error, is an ep9 bug: it panics (the table of [`crash_on_difference`]).
    fn compile_file(
        files: LazyEval,
        source: &str,
        opts: SourceOpts,
    ) -> Result<VerifiedUnit, CodegenError> {
        let eager = || ep9_frontend::compile(source, opts, CompileOptions::default());
        let lazy = files
            .eval_mode()
            .and_then(|mode| ep9_frontend::compile_file_lazy(source, FileKind::Script, mode));
        let Some(unit) = lazy else {
            return eager();
        };
        let other = test_eager(&[source], TEST_LAZY_FAULT);
        match other.unwrap_or_else(|| eager().map_err(run::hook_failure)) {
            Ok(e) => {
                if let Err(m) = ep9_frontend::lazy_unit_matches(&unit, &e) {
                    panic!("the lazy unit of the script differs from the eager unit: {m}");
                }
            }
            Err(CompileFailure::Internal(m)) => {
                panic!("internal BytecodeGen error: {m} (the eager unit of a lazy script)")
            }
            Err(CompileFailure::Syntax(m)) => {
                panic!("the lazy script gave no early error, the eager entry gave: {m}")
            }
            Err(CompileFailure::Range(_) | CompileFailure::Unsupported(_)) => {}
        }
        Ok(unit)
    }
}

/// The SanitizerCoverage trace-pc-guard callbacks, as Fuzzilli's `Targets/coverage.c`.
///
/// The functions that the instrumentation calls are named `__sanitizer_*`, which LLVM's
/// SanitizerCoverage pass does not instrument, and their bodies use only raw loads, stores and
/// integer arithmetic (no call into instrumented code, which would recurse).
#[cfg(unix)]
mod sancov {
    use core::ptr::null_mut;

    /// The shared memory size Fuzzilli maps (`SHM_SIZE`): a u32 edge count, then one bit per
    /// edge.
    const SHM_SIZE: usize = 0x20_0000;
    const MAX_EDGES: usize = (SHM_SIZE - 4) * 8;

    // Written once by `__sanitizer_cov_trace_pc_guard_init` (a module constructor, before
    // `main` and before any other thread exists), then only read. Plain statics (no atomics):
    // `__sanitizer_cov_trace_pc_guard` must not call a function, and an atomic load is one
    // until it is inlined.
    static mut SHMEM: *mut u8 = null_mut();
    static mut EDGES_START: *mut u32 = null_mut();
    static mut EDGES_STOP: *mut u32 = null_mut();

    /// The number of edge guards: 0 in a build without coverage.
    pub(super) fn edges() -> usize {
        // SAFETY: plain reads of statics written only before `main` (see above).
        let (start, stop) = unsafe { (EDGES_START, EDGES_STOP) };
        (stop as usize - start as usize) / 4
    }

    /// Turns every edge guard back on (after each script).
    pub(super) fn reset() {
        // SAFETY: the guard section [EDGES_START, EDGES_STOP) as the linker gave it (or empty).
        unsafe { __sanitizer_cov_reset_edgeguards() }
    }

    /// Gives guard `i` the value `i + 1` (0 = off), up to the bitmap size.
    ///
    /// # Safety
    /// `EDGES_START..EDGES_STOP` is the guard section (or both are null).
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __sanitizer_cov_reset_edgeguards() {
        // SAFETY: see the function contract; the loop stays inside the section.
        unsafe {
            let mut n: usize = 0;
            let mut x = EDGES_START as usize;
            let stop = EDGES_STOP as usize;
            while x < stop && n < MAX_EDGES {
                n += 1;
                *(x as *mut u32) = n as u32;
                x += 4;
            }
        }
    }

    /// Called by each instrumented module's constructor with the whole guard section.
    ///
    /// # Safety
    /// `start..stop` is the sancov guard section (the instrumentation's contract).
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __sanitizer_cov_trace_pc_guard_init(start: *mut u32, stop: *mut u32) {
        // SAFETY: `start..stop` is the guard section; the statics are written before any
        // other thread exists (module constructors run before `main`).
        unsafe {
            // Each module of the binary calls this with the same section: only the first does
            // the work (its guards are nonzero after it).
            if start == stop || *start != 0 {
                return;
            }
            if !EDGES_START.is_null() || !EDGES_STOP.is_null() {
                fail(b"ep9 sancov: coverage is only supported for one guard section\n");
            }
            EDGES_START = start;
            EDGES_STOP = stop;
            let key = libc::getenv(c"SHM_ID".as_ptr());
            let map = if key.is_null() {
                // No Fuzzilli parent: a private bitmap, so the guards still work.
                libc::mmap(
                    null_mut(),
                    SHM_SIZE,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            } else {
                // Open only (no O_CREAT), so no mode argument is needed; macOS declares
                // shm_open variadic, Linux with a mode_t.
                #[cfg(target_vendor = "apple")]
                let fd = libc::shm_open(key, libc::O_RDWR);
                #[cfg(not(target_vendor = "apple"))]
                let fd = libc::shm_open(key, libc::O_RDWR, 0);
                if fd < 0 {
                    fail(b"ep9 sancov: cannot open the shared memory SHM_ID\n");
                }
                libc::mmap(
                    null_mut(),
                    SHM_SIZE,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            if map == libc::MAP_FAILED {
                fail(b"ep9 sancov: cannot map the coverage bitmap\n");
            }
            SHMEM = map.cast::<u8>();
            __sanitizer_cov_reset_edgeguards();
            let edges = (stop as usize - start as usize) / 4;
            *(SHMEM as *mut u32) = edges as u32;
        }
    }

    /// Called on each instrumented edge: sets the edge's bit once, then turns the guard off.
    ///
    /// # Safety
    /// `guard` is a guard of the section given to `__sanitizer_cov_trace_pc_guard_init`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __sanitizer_cov_trace_pc_guard(guard: *mut u32) {
        // SAFETY: `guard` is in the section; a nonzero guard means the init mapped SHMEM, and
        // the reset keeps every index below MAX_EDGES, so the byte is inside the bitmap. Two
        // threads on one edge at once may both set the bit (same result), as in coverage.c.
        unsafe {
            let index = *guard;
            if index == 0 {
                return;
            }
            let byte = (SHMEM as usize + 4 + (index / 8) as usize) as *mut u8;
            *byte |= 1 << (index % 8);
            *guard = 0;
        }
    }

    /// Writes `msg` to stderr and exits at once (`_exit(-1)`, as coverage.c's CHECK).
    fn fail(msg: &[u8]) -> ! {
        // SAFETY: write(2) of a valid buffer, then _exit; no Rust runtime state is touched.
        unsafe {
            libc::write(2, msg.as_ptr().cast(), msg.len());
            libc::_exit(-1)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    //! A fake REPRL parent: the libreprl side of the protocol on fds 100-103 against a child
    //! that is this test binary, re-run with only [`child_entry`] and `EP9_REPRL_TEST_CHILD`
    //! set (unit tests have no path to the `ep9` binary). The child runs [`super::main`].

    use std::fs::File;
    use std::io::{PipeReader, PipeWriter, Read as _, Seek as _, SeekFrom, Write as _};
    use std::os::fd::{AsRawFd as _, RawFd};
    use std::os::unix::fs::FileExt as _;
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::unix::EXIT_OUT_OF_MEMORY;

    const CHILD_ENV: &str = "EP9_REPRL_TEST_CHILD";

    /// The child end of the fake parent. Without `EP9_REPRL_TEST_CHILD` it does nothing.
    #[test]
    fn child_entry() {
        if std::env::var_os(CHILD_ENV).is_some() {
            let code = super::main();
            std::process::exit(i32::from(code));
        }
    }

    /// How one "exec" ended, as libreprl reports it.
    #[derive(Debug, PartialEq, Eq)]
    enum Outcome {
        /// A status word arrived (`exit status << 8`).
        Status(i32),
        /// EOF on the control channel, then the child exited with this code.
        Exited(i32),
        /// EOF on the control channel, then the child died by this signal.
        Signaled(i32),
    }

    fn temp_file() -> File {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "ep9-reprl-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let f = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        f
    }

    struct FakeParent {
        child: Option<Child>,
        to_child: PipeWriter,
        from_child: PipeReader,
        data_to_child: File,
        data_from_child: File,
        stderr: File,
    }

    impl FakeParent {
        /// Starts a child with `env` added, and does the HELO handshake.
        fn spawn(env: &[(&str, &str)]) -> FakeParent {
            let (ctrl_in_r, to_child) = std::io::pipe().unwrap();
            let (from_child, ctrl_out_w) = std::io::pipe().unwrap();
            let data_to_child = temp_file();
            let data_from_child = temp_file();
            let stderr = temp_file();
            let sources: [RawFd; 4] = [
                ctrl_in_r.as_raw_fd(),
                ctrl_out_w.as_raw_fd(),
                data_to_child.as_raw_fd(),
                data_from_child.as_raw_fd(),
            ];
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "reprl::tests::child_entry",
                "--nocapture",
                "--test-threads=1",
                "-q",
            ])
            .env(CHILD_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr.try_clone().unwrap());
            for (k, v) in env {
                cmd.env(k, v);
            }
            // SAFETY: the closure runs in the forked child before exec and calls only fcntl
            // and dup2 (async-signal-safe) on fds that the parent keeps open until spawn
            // returns.
            unsafe {
                cmd.pre_exec(move || {
                    // Move each source above 103 first, so a dup2 never overwrites a source
                    // that happens to sit on 100-103 (libreprl reserves those fds instead).
                    let mut high = [0; 4];
                    for (h, fd) in high.iter_mut().zip(sources) {
                        *h = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 200);
                        if *h < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    for (i, h) in high.iter().enumerate() {
                        if libc::dup2(*h, 100 + i as RawFd) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().unwrap();
            drop((ctrl_in_r, ctrl_out_w));
            let mut p = FakeParent {
                child: Some(child),
                to_child,
                from_child,
                data_to_child,
                data_from_child,
                stderr,
            };
            let mut helo = [0u8; 4];
            p.wait_readable();
            p.from_child.read_exact(&mut helo).unwrap();
            assert_eq!(&helo, b"HELO");
            p.to_child.write_all(b"HELO").unwrap();
            p
        }

        /// Polls the control channel (60 s), so a hung child fails the test instead of
        /// hanging it.
        fn wait_readable(&mut self) {
            let mut fds = libc::pollfd {
                fd: self.from_child.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            let n = unsafe { libc::poll(&mut fds, 1, 60_000) };
            if n != 1 {
                let _ = self.child.as_mut().unwrap().kill();
                panic!("the REPRL child gave no answer in 60 s");
            }
        }

        /// One "exec", as libreprl's `reprl_execute` does it.
        fn exec(&mut self, script: &str) -> Outcome {
            for f in [
                &mut self.data_to_child,
                &mut self.data_from_child,
                &mut self.stderr,
            ] {
                f.seek(SeekFrom::Start(0)).unwrap();
            }
            self.data_to_child.write_all(script.as_bytes()).unwrap();
            self.data_to_child.seek(SeekFrom::Start(0)).unwrap();
            self.to_child.write_all(b"exec").unwrap();
            self.to_child
                .write_all(&(script.len() as u64).to_ne_bytes())
                .unwrap();
            self.wait_readable();
            let mut word = [0u8; 4];
            let mut got = 0;
            while got < 4 {
                match self.from_child.read(&mut word[got..]).unwrap() {
                    0 => break,
                    n => got += n,
                }
            }
            if got == 4 {
                return Outcome::Status(i32::from_ne_bytes(word));
            }
            let status = self.child.take().unwrap().wait().unwrap();
            match (status.code(), status.signal()) {
                (Some(code), _) => Outcome::Exited(code),
                (None, Some(sig)) => Outcome::Signaled(sig),
                _ => panic!("odd exit status {status:?}"),
            }
        }

        /// What the child wrote to `file` during the last exec (up to the shared offset).
        fn written(file: &File) -> String {
            let mut f = file;
            let end = f.stream_position().unwrap() as usize;
            let mut buf = vec![0u8; end];
            file.read_exact_at(&mut buf, 0).unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        }

        fn fuzz_out(&self) -> String {
            Self::written(&self.data_from_child)
        }

        fn stderr(&self) -> String {
            Self::written(&self.stderr)
        }

        /// Closes the control channel: the child must exit 0.
        fn finish(mut self) {
            let child = self.child.take().unwrap();
            drop(self);
            let status = child.wait_with_output().unwrap().status;
            assert_eq!(status.code(), Some(0), "{status:?}");
        }
    }

    impl Drop for FakeParent {
        fn drop(&mut self) {
            if let Some(c) = self.child.as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    const OK: Outcome = Outcome::Status(0);
    const FAILED: Outcome = Outcome::Status(1 << 8);

    /// 200 scripts in one child: results, JS errors, compile errors, FUZZILLI_PRINT, print,
    /// gc, promise jobs, and state that must not survive into the next script (a fresh
    /// isolate per exec). Each status word is checked.
    #[test]
    fn two_hundred_scripts_with_status_words() {
        let mut p = FakeParent::spawn(&[]);
        for i in 0..200 {
            let (script, want) = match i % 10 {
                0 => (
                    "var a = [1, 2, 3].map(x => x * 2); a.join()".to_string(),
                    OK,
                ),
                1 => ("throw new Error('e' + 1)".to_string(), FAILED),
                2 => ("let a; let a;".to_string(), FAILED),
                3 => (format!("fuzzilli('FUZZILLI_PRINT', 'line ' + {i})"), OK),
                4 => (
                    "if (globalThis.leak !== undefined) throw new Error('leak');\
                     globalThis.leak = 1; Object.prototype.polluted = 1;"
                        .to_string(),
                    OK,
                ),
                5 => (
                    "if (({}).polluted !== undefined || typeof leak !== 'undefined') throw 1"
                        .to_string(),
                    OK,
                ),
                6 => ("Promise.reject(42)".to_string(), FAILED),
                7 => (
                    "async function f() { throw 1 } f().catch(() => {}); 1".to_string(),
                    OK,
                ),
                8 => (
                    "gc(); print('out', 1); fuzzilli('nothing', 0)".to_string(),
                    OK,
                ),
                _ => (
                    // A crash kind out of range does nothing.
                    "fuzzilli('FUZZILLI_CRASH', 7); undefinedName".to_string(),
                    FAILED,
                ),
            };
            assert_eq!(p.exec(&script), want, "script {i}: {script}");
            if i % 10 == 3 {
                assert_eq!(p.fuzz_out(), format!("line {i}\n"), "script {i}");
            } else {
                assert_eq!(p.fuzz_out(), "", "script {i}");
            }
            if want == FAILED {
                assert!(!p.stderr().is_empty(), "script {i}: no error text");
            }
        }
        p.finish();
    }

    /// A script of the fuzzer reaches nothing that loads native code (`tests/no_addons.rs`).
    #[test]
    fn a_script_reaches_no_loader() {
        let mut p = FakeParent::spawn(&[]);
        let outcome = p.exec(include_str!("../tests/host_walk/walk.js"));
        assert_eq!((outcome, p.stderr()), (OK, String::new()));
        p.finish();
    }

    /// The three crash kinds end the child by a signal, with no status word. Kind 0 (a
    /// panic) prints the panic text the triage script keys on.
    #[test]
    fn three_crash_kinds_end_by_a_signal() {
        let trap = if cfg!(target_arch = "x86_64") {
            libc::SIGILL
        } else if cfg!(target_arch = "aarch64") {
            libc::SIGTRAP
        } else {
            libc::SIGABRT
        };
        for (kind, signals) in [
            (0, vec![libc::SIGABRT]),
            (1, vec![libc::SIGSEGV, libc::SIGBUS]),
            (2, vec![trap]),
        ] {
            let mut p = FakeParent::spawn(&[]);
            assert_eq!(p.exec("1 + 1"), OK);
            match p.exec(&format!("fuzzilli('FUZZILLI_CRASH', {kind})")) {
                Outcome::Signaled(sig) => assert!(signals.contains(&sig), "kind {kind}: {sig}"),
                other => panic!("kind {kind}: {other:?}"),
            }
            if kind == 0 {
                let err = p.stderr();
                assert!(
                    err.contains(
                        "ep9: internal error: fuzzilli('FUZZILLI_CRASH', 0): injected panic"
                    ),
                    "{err}"
                );
            } else {
                // `infra/fuzz/shard.sh self-test` reads this line in a crash file.
                let line = format!("ep9: injected fault {kind}\n");
                assert!(p.stderr().contains(&line), "{}", p.stderr());
            }
        }
    }

    /// An internal compiler error at run time (direct and indirect eval, `Function()`) ends the
    /// child by SIGABRT with no status word, whether the script catches the error or not (the
    /// test-only fault of the REPRL compiler hooks makes the error). A run-time SyntaxError
    /// stays a catchable JS error.
    #[test]
    fn runtime_internal_compile_errors_abort() {
        let fault = super::unix::TEST_INTERNAL_FAULT;
        for script in [
            format!("eval('{fault}')"),
            format!("try {{ eval('{fault}') }} catch (e) {{}} 1"),
            format!("try {{ (0, eval)('{fault}') }} catch (e) {{}} 1"),
            format!("Function('{fault}')"),
            format!("try {{ new Function('a', '{fault}') }} catch (e) {{}} 1"),
        ] {
            let mut p = FakeParent::spawn(&[]);
            assert_eq!(
                p.exec(
                    "try { eval('let a; let a;') } catch (e) {} eval('1') + Function('return 1')()"
                ),
                OK
            );
            match p.exec(&script) {
                Outcome::Signaled(sig) => assert_eq!(sig, libc::SIGABRT, "{script}"),
                other => panic!("{script}: {other:?} (stderr: {})", p.stderr()),
            }
            let err = p.stderr();
            assert!(
                err.contains("ep9: internal error: internal BytecodeGen error: injected"),
                "{script}: {err}"
            );
        }
    }

    /// The R2 probe of lazy eval: an inner function that BytecodeGen does not support. The eager
    /// entry throws at the eval, the lazy one at the first call. Prints `eager` or `lazy`.
    const LAZY_PROBE: &str = "var r = 'eager';\
        try { (0, eval)('function g() { class C { accessor x = 1 } }' + ' '.repeat(65536));\
              r = 'no error'; try { g() } catch (e) { r = 'lazy' } } catch (e) {}\
        fuzzilli('FUZZILLI_PRINT', r)";

    /// `EP9_REPRL_LAZY_EVAL`: unset gives the default of the engine; the 3 words parse; any
    /// other value is refused.
    #[test]
    fn the_lazy_eval_setting() {
        use super::unix::Settings;
        use ep9_frontend::LazyEval;

        let with = |v: Option<&str>| {
            Settings::from_lookup(|name| match (name, v) {
                ("EP9_REPRL_LAZY_EVAL", Some(v)) => Ok(v.to_string()),
                _ => Err(std::env::VarError::NotPresent),
            })
        };
        assert_eq!(with(None).unwrap().more.lazy_eval, LazyEval::DEFAULT);
        for l in LazyEval::ALL {
            assert_eq!(with(Some(l.name())).unwrap().more.lazy_eval, l);
            // Both tables drop the kept parse state at a collection (lazy.rs tests the hook).
            let release = super::unix::lazy_hooks(l).map(|h| h.release.is_some());
            assert_eq!(release, l.eval_mode().map(|_| true), "{l:?}");
        }
        for bad in ["", "1", "On", "force "] {
            let e = with(Some(bad)).unwrap_err();
            assert!(
                e.starts_with("bad EP9_REPRL_LAZY_EVAL value"),
                "{bad:?}: {e}"
            );
        }
    }

    /// The setting reaches the isolates of the child: the probe prints `lazy` with lazy hooks
    /// and `eager` without; unset is the default of the engine. An Unsupported eager unit of a
    /// lazy one is no crash (R2).
    #[test]
    fn the_lazy_eval_setting_reaches_eval() {
        use ep9_frontend::LazyEval;

        let mut cases = vec![(None, LazyEval::DEFAULT)];
        cases.extend(LazyEval::ALL.map(|l| (Some(l.name()), l)));
        for (set, l) in cases {
            let env: Vec<(&str, &str)> = set
                .map(|v| ("EP9_REPRL_LAZY_EVAL", v))
                .into_iter()
                .collect();
            let mut p = FakeParent::spawn(&env);
            assert_eq!(p.exec(LAZY_PROBE), OK, "{set:?}: {}", p.stderr());
            let want = if l.eval_mode().is_some() {
                "lazy\n"
            } else {
                "eager\n"
            };
            assert_eq!(p.fuzz_out(), want, "{set:?}");
            // The functions of lazy units run (and U matches E, or the child is gone).
            let ok = "(0, eval)('function f(a) { return a + 1 }'); if (f(1) !== 2) throw 1;\
                      if (Function('a', 'return a * 2')(4) !== 8) throw 2";
            assert_eq!(p.exec(ok), OK, "{set:?}: {}", p.stderr());
            p.finish();
        }
    }

    /// With lazy hooks, an internal error of the lazy entry, a lazy unit that differs from the
    /// eager unit, and two eager units of one text that differ (the kept parse state against a
    /// new compile) end the child by SIGABRT, also when the script catches every error.
    #[test]
    fn a_lazy_unit_that_differs_aborts() {
        let internal = super::unix::TEST_INTERNAL_FAULT;
        let differs = super::unix::TEST_LAZY_FAULT;
        let kept = super::unix::TEST_KEEP_FAULT;
        for (script, want) in [
            (
                format!("try {{ (0, eval)('{internal}') }} catch (e) {{}} 1"),
                "injected by the reprl tests (the lazy entry)",
            ),
            (
                format!("try {{ Function('{internal}') }} catch (e) {{}} 1"),
                "injected by the reprl tests (the lazy entry)",
            ),
            (
                format!(
                    "try {{ (0, eval)('function f() {{}} /* {differs} */') }} catch (e) {{}} 1"
                ),
                "the lazy unit differs from the eager unit: ",
            ),
            (
                format!("try {{ Function('/* {differs} */') }} catch (e) {{}} 1"),
                "the lazy unit differs from the eager unit: ",
            ),
            (
                format!("try {{ (0, eval)('function f() {{}} /* {kept} */') }} catch (e) {{}} 1"),
                "the eager unit of the kept parse state differs from a new one",
            ),
        ] {
            let mut p = FakeParent::spawn(&[("EP9_REPRL_LAZY_EVAL", "force")]);
            match p.exec(&script) {
                Outcome::Signaled(sig) => assert_eq!(sig, libc::SIGABRT, "{script}"),
                other => panic!("{script}: {other:?} (stderr: {})", p.stderr()),
            }
            let err = p.stderr();
            assert!(
                err.contains("ep9: internal error: ") && err.contains(want),
                "{script}: {err}"
            );
        }
    }

    /// A script that fills the GC heap ends the child by the near-limit callback: exit 71
    /// and no status word (a failed run for Fuzzilli, not a crash). A fresh child then runs.
    #[test]
    fn out_of_memory_exits_71_without_a_status_word() {
        let mut p = FakeParent::spawn(&[("EP9_REPRL_HEAP_MB", "16")]);
        assert_eq!(p.exec("var small = []; small.push({}); 1"), OK);
        let script = "var keep = []; for (;;) keep.push([1.5, 2.5, 3.5, {}, 'x' + keep.length]);";
        assert_eq!(
            p.exec(script),
            Outcome::Exited(i32::from(EXIT_OUT_OF_MEMORY))
        );
        assert!(
            p.stderr().contains("ep9 --reprl: out of memory"),
            "{}",
            p.stderr()
        );
        let mut fresh = FakeParent::spawn(&[("EP9_REPRL_HEAP_MB", "16")]);
        assert_eq!(fresh.exec("1"), OK);
        fresh.finish();
    }

    /// `gc('minor')`, `gc('major')`, `gc()` and `gc` with any other argument run in a child
    /// with each preset this build has, also under GC stress (each collection verifies the
    /// heap). Objects made before the collections keep their values; an argument is never
    /// converted (its `toString` would throw).
    #[test]
    fn gc_kinds_under_each_preset() {
        let script = "var keep = []; for (var i = 0; i < 2000; i++) keep.push({ i, s: 'v' + i });\
                      gc('minor'); keep.push([1.5, 'young']); gc('minor'); gc('major'); gc();\
                      gc(undefined); gc('MINOR'); gc(1); gc({ toString() { throw 1 } });\
                      gc(Symbol()); gc('minor', 'extra');\
                      if (gc.length !== 1) throw new Error('gc.length ' + gc.length);\
                      if (keep[1999].s !== 'v1999' || keep[2000][1] !== 'young') throw 2;\
                      if (gc('minor') !== undefined) throw 3;";
        let mut presets = vec![None, Some("jitless")];
        if cfg!(feature = "jit") {
            presets.push(Some("jit"));
        }
        for preset in presets {
            for stress in ["0", "13"] {
                let mut env = vec![("EP9_REPRL_GC_STRESS", stress)];
                if let Some(p) = preset {
                    env.push(("EP9_REPRL_PRESET", p));
                }
                let mut p = FakeParent::spawn(&env);
                for _ in 0..3 {
                    assert_eq!(
                        p.exec(script),
                        OK,
                        "preset {preset:?}, stress {stress}: {}",
                        p.stderr()
                    );
                }
                assert_eq!(p.exec("gc('minor'); throw 1"), FAILED);
                p.finish();
            }
        }
    }

    /// `EP9_REPRL_PRESET`: unset gives the build's default options; `jit` needs the `jit`
    /// feature (else a usage error that names the build, M-R6); any other value is refused.
    #[test]
    fn the_preset_setting() {
        use ep9_vm::ExecOptions;

        use super::unix::Settings;

        let with = |preset: Option<&str>| {
            Settings::from_lookup(|name| match (name, preset) {
                ("EP9_REPRL_PRESET", Some(v)) => Ok(v.to_string()),
                _ => Err(std::env::VarError::NotPresent),
            })
        };
        let unset = with(None).unwrap();
        assert_eq!(unset.exec, ExecOptions::default());
        assert_eq!(
            (
                unset.heap_bytes,
                unset.stack_bytes,
                unset.gc_stress,
                unset.generational
            ),
            (512 << 20, 64 << 20, 0, true)
        );
        assert_eq!(with(Some("jitless")).unwrap().exec, ExecOptions::jitless());
        if cfg!(feature = "jit") {
            assert_eq!(with(Some("jit")).unwrap().exec, ExecOptions::jit());
        } else {
            let e = with(Some("jit")).unwrap_err();
            assert!(e.contains("needs an ep9 built with the jit feature"), "{e}");
            assert!(e.contains("preset jitless"), "{e}");
        }
        for bad in ["", "JIT", "hybrid", "jitless "] {
            let e = with(Some(bad)).unwrap_err();
            assert!(e.starts_with("bad EP9_REPRL_PRESET value"), "{bad:?}: {e}");
        }
    }

    /// `gc('minor')` in a REPRL isolate is an S1 minor GC: generational is on by default (M5-P1
    /// decision M5-P1-ORCH-1: REPRL fuzzes the coming M5-P2 default; Codex r1 reprl2), and
    /// `EP9_REPRL_GENERATIONAL=0` turns it off (an S0 heap: `gc('minor')` is a full GC). Other
    /// values are refused. In process, with the isolate the child makes for each script.
    #[test]
    fn gc_minor_is_a_minor_gc_with_generational_on_by_default() {
        use super::unix::{Settings, new_isolate};

        let with = |v: Option<&str>| {
            Settings::from_lookup(|name| match (name, v) {
                ("EP9_REPRL_GENERATIONAL", Some(v)) => Ok(v.to_string()),
                _ => Err(std::env::VarError::NotPresent),
            })
        };
        let minors = |s: &Settings| {
            let unit = ep9_frontend::compile(
                "var keep = [{}]; gc('minor'); gc('minor'); keep.push({});",
                ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy),
                ep9_frontend::CompileOptions::default(),
            )
            .expect("compiles");
            let mut iso = new_isolate(s);
            let before = iso.gc_stats().minor_collections;
            iso.with_cx_checkpoint(|cx| cx.run_script(unit, "reprl").map(|_| ()))
                .expect("runs");
            iso.gc_stats().minor_collections - before
        };
        assert_eq!(minors(&with(None).unwrap()), 2, "the default (S1)");
        assert_eq!(
            minors(&with(Some("1")).unwrap()),
            2,
            "EP9_REPRL_GENERATIONAL=1"
        );
        assert_eq!(
            minors(&with(Some("0")).unwrap()),
            0,
            "EP9_REPRL_GENERATIONAL=0 (S0)"
        );
        for bad in ["", "2", "yes", "on"] {
            let e = with(Some(bad)).unwrap_err();
            assert!(
                e.starts_with("bad EP9_REPRL_GENERATIONAL value"),
                "{bad:?}: {e}"
            );
        }
    }

    /// A bad setting stops the child before the handshake.
    #[test]
    fn a_bad_setting_is_a_usage_error() {
        let run = |v: &str| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "reprl::tests::child_entry", "--nocapture", "-q"])
                .env(CHILD_ENV, "1")
                .env("EP9_REPRL_HEAP_MB", v)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .unwrap()
        };
        let out = run("0");
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("bad EP9_REPRL_HEAP_MB value"));
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "reprl::tests::child_entry", "--nocapture", "-q"])
            .env(CHILD_ENV, "1")
            .env("EP9_REPRL_PRESET", "hybrid")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("bad EP9_REPRL_PRESET value"));
    }

    /// `EP9_REPRL_TIER`, `EP9_REPRL_DISPATCH` and `EP9_REPRL_LAZY_FILES`: their values, their
    /// defaults, and an error for every other value and for lazy files with no lazy hooks.
    #[test]
    fn the_engine_settings() {
        use super::unix::Settings;
        use ep9_frontend::LazyEval;
        use ep9_tier::TierFlags;
        use ep9_vm::Dispatch;

        let with = |set: &[(&str, &str)]| {
            Settings::from_lookup(|name| {
                let v = set.iter().find(|(n, _)| *n == name);
                v.map(|(_, v)| (*v).to_string())
                    .ok_or(std::env::VarError::NotPresent)
            })
        };
        let more = with(&[]).unwrap().more;
        assert_eq!(more.tier, None);
        assert_eq!(more.dispatch, Dispatch::DEFAULT);
        assert_eq!(more.lazy_files, LazyEval::Off);
        for (v, t1, force, opt) in [
            ("interpreter", false, false, false),
            ("baseline", true, false, false),
            ("force", false, true, false),
            ("opt", true, false, true),
            ("force-opt", false, true, true),
        ] {
            let more = with(&[("EP9_REPRL_TIER", v)]).unwrap().more;
            assert_eq!(more.tier, Some(TierFlags { t1, force, opt }), "{v}");
        }
        for d in Dispatch::ALL {
            let more = with(&[("EP9_REPRL_DISPATCH", d.name())]).unwrap().more;
            assert_eq!(more.dispatch, *d);
        }
        for l in LazyEval::ALL {
            let more = with(&[("EP9_REPRL_LAZY_FILES", l.name())]).unwrap().more;
            assert_eq!(more.lazy_files, l);
        }
        for name in [
            "EP9_REPRL_TIER",
            "EP9_REPRL_DISPATCH",
            "EP9_REPRL_LAZY_FILES",
        ] {
            for bad in ["", "1", "Force", "match "] {
                let e = with(&[(name, bad)]).unwrap_err();
                assert!(e.starts_with(&format!("bad {name} value")), "{bad:?}: {e}");
            }
        }
        let e = with(&[
            ("EP9_REPRL_LAZY_FILES", "force"),
            ("EP9_REPRL_LAZY_EVAL", "off"),
        ]);
        assert!(e.unwrap_err().contains("needs EP9_REPRL_LAZY_EVAL"));
    }

    /// `EP9_REPRL_TIER` reaches the isolates of the child, with each dispatch: T1 compiles
    /// functions with `baseline` (hot ones) and `force` (all), and the report on stderr says so;
    /// `interpreter` prints no report. The results are the same, over 2 isolates, with GC stress in
    /// one run. With no T1 in the build, or with the preset `jitless`, a T1 value is a usage error.
    #[test]
    fn the_tier_reaches_the_isolates() {
        // Few calls of `f` with a long loop: that gets code at the second sample in each form
        // (crates/ep9_tier/src/choose.rs).
        let hot = "function f(s, n) { for (let i = 0; i < n; i++) s = (s ^ i) & 1023; return s }\
                   var s = 0; for (var i = 0; i < 4; i++) s = f(s + i, 30000);\
                   var r = 0; for (var i = 0; i < 300; i++) r += 'aab12xx'.replace(/b(\\d+)x/, '$1').length;\
                   if (s !== 6 || r !== 1500) throw new Error(s + ' ' + r)";
        let has_t1 = cfg!(all(
            feature = "jit",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ));
        for d in ep9_vm::Dispatch::ALL {
            // The sibling loop needs tail calls, and a build of the tests with debug assertions has
            // none (the coverage build has both: it is optimized).
            if cfg!(debug_assertions) && *d == ep9_vm::Dispatch::Sibling {
                continue;
            }
            for (tier, stress) in [
                ("interpreter", "0"),
                ("baseline", "0"),
                ("force", "0"),
                ("force", "997"),
            ] {
                if tier != "interpreter" && !has_t1 {
                    continue;
                }
                let what = format!("{tier}, {}, stress {stress}", d.name());
                let mut p = FakeParent::spawn(&[
                    ("EP9_REPRL_TIER", tier),
                    ("EP9_REPRL_DISPATCH", d.name()),
                    ("EP9_REPRL_GC_STRESS", stress),
                ]);
                for _ in 0..2 {
                    assert_eq!(p.exec(hot), OK, "{what}: {}", p.stderr());
                }
                let stderr = p.stderr.try_clone().unwrap();
                p.finish();
                let err = FakeParent::written(&stderr);
                let compiled = err
                    .split_once("ep9: t1 compiled=")
                    .map(|(_, t)| t.split(' ').next().unwrap().parse::<u32>().unwrap());
                if tier == "interpreter" {
                    assert_eq!(compiled, None, "{what}: {err}");
                } else {
                    // `f` (and with `force` the script code) in each of the 2 isolates.
                    assert!(compiled >= Some(2), "{what}: {err}");
                }
            }
        }
        let mut bad = vec![vec![("EP9_REPRL_TIER", "fast")]];
        for tier in ["baseline", "force"] {
            bad.push(vec![
                ("EP9_REPRL_TIER", tier),
                ("EP9_REPRL_PRESET", "jitless"),
            ]);
            if !has_t1 {
                bad.push(vec![("EP9_REPRL_TIER", tier)]);
            }
        }
        for env in bad {
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "reprl::tests::child_entry", "--nocapture", "-q"])
                .env(CHILD_ENV, "1")
                .envs(env.iter().copied())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{env:?}");
        }
    }

    /// `EP9_REPRL_LAZY_FILES`: the script is a lazy unit (its functions compile at their first
    /// call), a difference from the eager unit ends the child by SIGABRT, and a script with an
    /// error fails as before.
    #[test]
    fn the_script_is_a_lazy_unit() {
        let differs = super::unix::TEST_LAZY_FAULT;
        let text = "function f(a) { return a + 1 } var g = () => f(1); if (g() !== 2) throw 1";
        for files in ["off", "on", "force"] {
            let mut p = FakeParent::spawn(&[
                ("EP9_REPRL_LAZY_FILES", files),
                ("EP9_REPRL_LAZY_EVAL", "force"),
            ]);
            assert_eq!(p.exec(text), OK, "{files}: {}", p.stderr());
            assert_eq!(p.exec("function f() {} let a; let a"), FAILED, "{files}");
            assert_eq!(p.exec("function f() { throw 1 } f()"), FAILED, "{files}");
            // Only a script with a lazy unit is compared.
            let script = format!("{text} // {differs}");
            if files == "force" {
                assert_eq!(p.exec(&script), Outcome::Signaled(libc::SIGABRT));
                let err = p.stderr();
                assert!(
                    err.contains("the lazy unit of the script differs from the eager unit: "),
                    "{err}"
                );
            } else {
                assert_eq!(p.exec(&script), OK, "{files}: {}", p.stderr());
                p.finish();
            }
        }
    }

    /// A panic ends the child by SIGABRT soon, also when its backtrace takes long: here the first one
    /// of the process, with the debug info of the test binary. The panic text comes in any case.
    #[test]
    fn a_panic_with_a_backtrace_ends_in_time() {
        let mut p = FakeParent::spawn(&[("RUST_BACKTRACE", "full")]);
        assert_eq!(p.exec("1"), OK, "{}", p.stderr());
        let start = std::time::Instant::now();
        assert_eq!(
            p.exec("fuzzilli('FUZZILLI_CRASH', 0)"),
            Outcome::Signaled(libc::SIGABRT),
            "{}",
            p.stderr()
        );
        let took = start.elapsed();
        assert!(p.stderr().contains("injected panic"), "{}", p.stderr());
        // The limit is 0.2 s; a full test machine gets 10 times that.
        assert!(took.as_millis() < 2000, "{took:?}");
    }

    /// What a random program can reach: the globals of ECMA-262 and ECMA-402, and `print`, `gc`
    /// and `fuzzilli`. No worker, no module of node, no file, no process, no network, no timer; and
    /// `import()` has no module host, so it opens no file. A new global here is a decision: a random
    /// program must never touch the machine.
    #[test]
    fn a_script_sees_only_the_language() {
        const GLOBALS: &str = "AggregateError Array ArrayBuffer AsyncDisposableStack Atomics BigInt \
            BigInt64Array BigUint64Array Boolean DataView Date DisposableStack Error \
            EvalError FinalizationRegistry Float16Array Float32Array Float64Array Function \
            Infinity Int16Array Int32Array Int8Array Intl Iterator JSON Map Math NaN \
            Number Object Promise Proxy RangeError ReferenceError Reflect RegExp Set \
            SharedArrayBuffer String SuppressedError Symbol SyntaxError Temporal TypeError \
            URIError Uint16Array Uint32Array Uint8Array Uint8ClampedArray WeakMap WeakRef \
            WeakSet decodeURI decodeURIComponent encodeURI encodeURIComponent escape eval \
            fuzzilli gc globalThis isFinite isNaN parseFloat parseInt print undefined \
            unescape";
        let mut p = FakeParent::spawn(&[]);
        let list = "var n = Object.getOwnPropertyNames(globalThis).sort();\
                    fuzzilli('FUZZILLI_PRINT', n.join(' '))";
        assert_eq!(p.exec(list), OK, "{}", p.stderr());
        let got = p.fuzz_out();
        let want: Vec<&str> = GLOBALS.split_whitespace().chain(["n"]).collect();
        let mut got: Vec<&str> = got.split_whitespace().collect();
        got.sort_unstable();
        let mut want = want;
        want.sort_unstable();
        assert_eq!(got, want);
        // This file exists on every unix; an import of it fails before any file is read.
        for spec in ["/etc/hosts", "node:fs", "fs", "./reprl"] {
            let script = format!(
                "var e; try {{ import({spec:?}).then(() => fuzzilli('FUZZILLI_PRINT', 'loaded'),\
                 (x) => fuzzilli('FUZZILLI_PRINT', 'rejected')) }}\
                 catch (x) {{ fuzzilli('FUZZILLI_PRINT', 'thrown') }}"
            );
            assert_eq!(p.exec(&script), OK, "{spec}: {}", p.stderr());
            let got = p.fuzz_out();
            assert!(
                ["thrown\n", "rejected\n"].contains(&got.as_str()),
                "{spec}: {got}"
            );
        }
        p.finish();
    }
}
