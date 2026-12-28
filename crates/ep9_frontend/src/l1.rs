//! Layer 1 of the depth guard (H01, H23-Q10): a stack check at each recursion entry of the oxc
//! parse, and the ep9 side of it.
//!
//! ```text
//! worker thread start (worker.rs)  sp_entry = stack_address(); limit = sp_entry - (W - RED)
//! inline entry (Stack::Inline)     the same line at the front-end entry; inline only if
//!                                  limit >= low + RED, else the worker
//! small job (LimitScope::small)     limit = sp_entry - SMALL_ROOM, here or on the worker
//! short text (short_text_here)     the same line, here only; a RangeError there: ask the worker
//! each oxc parse (regex_check)     L1Config { limit }: at each recursion entry of the patched
//!                                  oxc_parser (third_party/patches/oxc/0002), sp >= limit, else a
//!                                  sticky stop --> ParserReturn::stack_limit_hit
//!                                  --> RangeError(StackLimit)
//! each regex literal (regex_check) groups x REGEX_PER_GROUP x M > sp - limit --> StackLimit
//! after layer 2 (lib.rs check_depth) depth x PASS_PER_LEVEL x M > sp - limit --> StackLimit
//! ep9 walks (backstop)             layer 2, rewrite_completion, scope pass, BytecodeGen:
//!                                  sp < limit at a depth step --> RangeError
//! ```
//!
//! - W is the requested stack size of the thread (`stack::WORKER_STACK_BYTES` for every
//!   production job), RED is `stack::RED`. The room above the limit is `W - RED` =
//!   `stack::BUDGET_BYTES` on both paths, so the result does not depend on the caller's stack.
//!   Within the budget the check never fires, and the caps decide (H23).
//! - A small job has a text that the recognizer took (`recognize` R6), or one that it reads
//!   first: its depth is far below the caps. It runs on the thread of the caller if the host has
//!   said where that stack ends ([`run_small_jobs_here`]) and the room is there, so a function
//!   that compiles at its first call needs no other thread. The limit is [`SMALL_ROOM`] below the
//!   entry on both threads: the answer does not depend on the caller's stack. A stop is no error
//!   of the text: it takes the full path.
//! - A short text with a low estimate of layer 0 ([`short_text_here`]) takes the full path on the thread
//!   of the caller, in the same room, if it is there: an eval of 200 bytes compiles in 15 to 40 us, and the
//!   way to the worker and back took as long. The checks above stop a text that needs more stack (a long
//!   chain of operators has a low estimate). It then compiles on the worker, and that answer counts.
//! - The stop is sticky twice. oxc keeps its flag outside the checkpoint state (a rewind drops a
//!   fatal error), and [`L1Config`] sets its limit to `usize::MAX` at the first stop, so after a
//!   rewind every later site stops at once.
//! - Fail closed: a thread with no limit (not a front-end worker and not in a limit scope) parses
//!   with `limit = usize::MAX`, so its first site stops. That is a StackLimit, never an abort.
//!   The budget checks and the backstops act only where a limit is set: a pass runs on a parse
//!   result, and a thread with no limit has none.
//! - The budget checks (M = the margin of `stack.rs`, 1.5) guard the recursion that has no check
//!   of its own: the regex parser, oxc_semantic and the oxc `Visit` walks of the eval path. On the
//!   full worker they never fire (the budget holds the caps with M); on a smaller thread they stop
//!   before such a walk starts.
//! - [`stack_address`] reads the stack pointer with asm on aarch64 and x86-64 (the 4 tier-1
//!   targets): the fuzz build uses ASan, and there a local can live off the real stack. Other
//!   targets use the address of a local.

use std::cell::Cell;

use oxc_parser::config::{ParserConfig, RuntimeLexerConfig};

use crate::stack::{
    PASS_PER_LEVEL, RED, REGEX_PER_GROUP, SAFETY_DEN, SAFETY_NUM, SMALL_ROOM, WORKER_STACK_BYTES,
};
use crate::worker::{self, SpawnError};
use crate::{CodegenError, CompileError};

thread_local! {
    /// The stack limit of this thread: 0 when none is set.
    static LIMIT: Cell<usize> = const { Cell::new(0) };
    /// The lowest address of this thread's stack ([`run_small_jobs_here`]) and its end; 0: not known.
    static STACK: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// The stack of this thread ends at the address `low` (`ep9_platform`'s
/// `current_thread_stack_bounds`). The front end then compiles short eval texts, `Function()` texts,
/// lazy texts and single functions on this thread when they fit, not on its worker. A host calls it on
/// the thread of an isolate; without the call every compile uses the worker.
pub fn run_small_jobs_here(low: usize) {
    let bounds = ep9_platform::current_thread_stack_bounds();
    STACK.set(bounds.map_or((0, 0), |bounds| (low, bounds.high)));
}

/// The stack pointer at the call site (the form of `ep9_platform::stack::stack_pointer`).
#[inline(always)]
pub(crate) fn stack_address() -> usize {
    #[cfg(target_arch = "aarch64")]
    {
        let sp: usize;
        // SAFETY: the asm only copies the stack pointer into a register.
        unsafe {
            core::arch::asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags));
        }
        sp
    }
    #[cfg(target_arch = "x86_64")]
    {
        let sp: usize;
        // SAFETY: the asm only copies the stack pointer into a register.
        unsafe {
            core::arch::asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack, preserves_flags));
        }
        sp
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let marker = 0u8;
        std::hint::black_box(&raw const marker) as usize
    }
}

/// The limit of a stack of `stack_bytes` whose job starts at `sp_entry`: `stack_bytes - RED` of
/// room above it. `None` when that room reaches address 0: the stack is not where its requested
/// size says (a port where the requested size is not the real stack). Never `Some(0)` (0 means
/// "no limit").
const fn limit_below(sp_entry: usize, stack_bytes: usize) -> Option<usize> {
    let room = stack_bytes.saturating_sub(RED);
    match sp_entry.checked_sub(room) {
        Some(0) | None => None,
        limit => limit,
    }
}

/// The limit of a thread whose job starts at `sp_entry` ([`limit_below`]), or the fail-closed
/// limit `usize::MAX` (every check stops, every backstop fires) when it has none.
const fn thread_limit_at(sp_entry: usize, stack_bytes: usize) -> usize {
    match limit_below(sp_entry, stack_bytes) {
        Some(limit) => limit,
        None => usize::MAX,
    }
}

/// The limit of an inline job that starts at `sp_entry` on a caller stack whose lowest address
/// is `low` (DES section 7): the line of a worker of `WORKER_STACK_BYTES`, if it is RED above
/// `low`. `None`: the job hops to the worker.
const fn inline_limit(sp_entry: usize, low: usize) -> Option<usize> {
    match limit_below(sp_entry, WORKER_STACK_BYTES) {
        Some(limit) if limit >= low.saturating_add(RED) => Some(limit),
        _ => None,
    }
}

/// The worker thread start (worker.rs): the limit of this thread, from its own requested stack
/// size. A nested job on the thread keeps it.
pub(crate) fn start_thread(stack_bytes: usize) {
    LIMIT.with(|l| l.set(thread_limit_at(stack_address(), stack_bytes)));
}

/// The stack limit of this thread, 0 when none is set.
pub(crate) fn thread_limit() -> usize {
    LIMIT.with(Cell::get)
}

/// While it lives, this thread has the limit that it set; the old value comes back when it
/// drops (also on a panic).
pub(crate) struct LimitScope(usize);

impl LimitScope {
    fn set(limit: usize) -> Self {
        Self(LIMIT.with(|l| l.replace(limit)))
    }

    /// The limit of a thread stack of `stack_bytes` that starts here. For a thread that parses
    /// and is not a front-end worker (the probe threads, the test helpers that parse on the test
    /// thread): without it, every parse there stops at its first site.
    #[cfg(test)]
    pub(crate) fn of(stack_bytes: usize) -> Self {
        Self::set(thread_limit_at(stack_address(), stack_bytes))
    }

    /// The limit of a small job that starts here ([`SMALL_ROOM`]); on the worker, or in a job of
    /// this thread, not below its limit.
    pub(crate) fn small() -> Self {
        let limit = stack_address().saturating_sub(SMALL_ROOM).max(1);
        Self::set(limit.max(thread_limit()))
    }

    /// [`LimitScope::small`] for a job on the thread of an isolate. `None`: the job goes to the
    /// worker, because the host did not say where the stack ends, the room is not there, or the code
    /// runs on another stack than that of the thread (a fiber of the host).
    pub(crate) fn small_here() -> Option<Self> {
        let sp = stack_address();
        Self::has_room(sp, STACK.get()).then(Self::small)
    }

    fn has_room(sp: usize, (low, high): (usize, usize)) -> bool {
        low != 0 && sp < high && sp.saturating_sub(low) >= SMALL_ROOM + RED
    }

    /// Test only: a limit `room` bytes below this point, to reach the backstops of the passes on
    /// a big stack.
    #[cfg(test)]
    pub(crate) fn room(room: usize) -> Self {
        Self::set(stack_address().saturating_sub(room).max(1))
    }
}

impl Drop for LimitScope {
    fn drop(&mut self) {
        LIMIT.with(|l| l.set(self.0));
    }
}

/// The stack is below this thread's limit (never when it has none).
#[inline]
pub(crate) fn below_limit() -> bool {
    stack_address() < thread_limit()
}

/// AST levels between 2 stack reads of a pass backstop. The frames of that many levels lie in
/// RED (BytecodeGen, the largest pass, is below 16 KiB per level in debug).
pub(crate) const BACKSTOP_STEP: u32 = 16;

/// The backstop of an ep9 walk at its depth step (layer 2, the scope pass, BytecodeGen): true
/// when the walk must stop, because the stack is below this thread's limit. It reads the stack
/// at every [`BACKSTOP_STEP`]-th level only. On the full worker within the caps it never fires;
/// it matters on a thread smaller than the budget.
#[inline]
pub(crate) fn backstop(depth: u32) -> bool {
    depth.is_multiple_of(BACKSTOP_STEP) && below_limit()
}

/// `levels` x `per_level` with the margin fits the stack above this thread's limit (always,
/// when it has none).
fn fits(levels: usize, per_level: usize) -> bool {
    let limit = thread_limit();
    if limit == 0 {
        return true;
    }
    let need = levels.saturating_mul(per_level).saturating_mul(SAFETY_NUM) / SAFETY_DEN;
    stack_address().saturating_sub(limit) >= need
}

/// The run-time budget check, once after layer 2 (DES section 3.3): the walks that follow
/// (oxc_semantic, the oxc `Visit` walks of the eval path, the scope pass) fit `depth` AST levels
/// at `PASS_PER_LEVEL` with the margin. oxc_semantic and the oxc walks have no backstop of their
/// own, so on a thread smaller than the budget this is their stop.
pub(crate) fn passes_fit(depth: u32) -> bool {
    fits(depth as usize, PASS_PER_LEVEL)
}

/// The per-literal regex budget check (`regex_check`): the regex parser recurses `groups` levels
/// at `REGEX_PER_GROUP`, and it has no check of its own (the regex crate is not patched).
pub(crate) fn regex_fits(groups: u32) -> bool {
    fits(groups as usize, REGEX_PER_GROUP)
}

/// Run `f` with the limit of [`LimitScope::of`]`(stack_bytes)`.
#[cfg(test)]
pub(crate) fn with_limit<R>(stack_bytes: usize, f: impl FnOnce() -> R) -> R {
    let _scope = LimitScope::of(stack_bytes);
    f()
}

/// The oxc parser config of every production parse (`regex_check::parse_with`, the shim reparse):
/// with or without a token list, and the stack check of layer 1.
///
/// The token list is a run-time choice, not a const parameter: a second copy of the parser is about
/// +337 KB. The test is one branch per token. A parse without the list writes no tokens and does
/// not reserve their room, which is 16 bytes for each byte of the text.
pub(crate) struct L1Config {
    limit: Cell<usize>,
    lexer: RuntimeLexerConfig,
}

impl Default for L1Config {
    /// Fails closed: the first site stops. oxc 0.164 builds no default config, but a later
    /// release may.
    fn default() -> Self {
        Self {
            limit: Cell::new(usize::MAX),
            lexer: RuntimeLexerConfig::new(true),
        }
    }
}

impl L1Config {
    /// The config of one parse on this thread: this thread's limit, or the fail-closed limit
    /// when it has none. `tokens`: the parse gives its token list.
    pub(crate) fn for_this_thread(tokens: bool) -> Self {
        let limit = match thread_limit() {
            0 => usize::MAX,
            limit => limit,
        };
        Self {
            limit: Cell::new(limit),
            lexer: RuntimeLexerConfig::new(tokens),
        }
    }

    /// `may_recurse`: the stack is at or above the limit. The first `false` is sticky.
    #[inline(always)]
    fn above_limit(&self) -> bool {
        if stack_address() >= self.limit.get() {
            return true;
        }
        self.limit.set(usize::MAX);
        false
    }
}

impl ParserConfig for L1Config {
    type LexerConfig = RuntimeLexerConfig;

    const CHECKS_RECURSION: bool = true;

    #[inline(always)]
    fn lexer_config(&self) -> RuntimeLexerConfig {
        self.lexer
    }

    #[inline(always)]
    fn may_recurse(&self) -> bool {
        self.above_limit()
    }
}

/// Where a front-end job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stack {
    /// On this thread's front-end worker, with a stack of this size: `WORKER_STACK_BYTES` for
    /// every public entry, a small one in the small-stack tests.
    Worker(usize),
    /// DES section 7: on the caller's thread when its stack has the room of a worker, else on the
    /// worker (`WORKER_STACK_BYTES`). `low` is the lowest address of the caller's stack
    /// (`ep9_platform::stack::current_thread_stack_bounds`).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no public entry yet (H01 B1); T-INLINE tests it")
    )]
    Inline { low: usize },
    /// In the job on the caller's thread that asks, with the limit of that job ([`short_text_here`]).
    Here,
}

/// The stack of every public entry.
pub(crate) const WORKER: Stack = Stack::Worker(WORKER_STACK_BYTES);

/// Run the front-end job `job` where `stack` says.
///
/// The inline rule: `limit = sp_entry - (W - RED)` with `sp_entry` here and W =
/// `WORKER_STACK_BYTES`, the line of a worker thread start. The job runs inline only if
/// `limit >= low + RED`, so the room above the limit is `W - RED` on both paths, never more. A
/// thread that has a limit already (a worker, or an inline job) hops or runs nested as before.
///
/// # Errors
///
/// Returns [`SpawnError`] if the worker thread cannot be created.
pub(crate) fn run<R, F>(stack: Stack, job: F) -> Result<R, SpawnError>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
{
    match stack {
        Stack::Worker(stack_bytes) => worker::run(stack_bytes, job),
        Stack::Inline { low } => {
            if thread_limit() == 0
                && let Some(limit) = inline_limit(stack_address(), low)
            {
                let _scope = LimitScope::set(limit);
                return Ok(job());
            }
            worker::run(WORKER_STACK_BYTES, job)
        }
        Stack::Here => Ok(job()),
    }
}

/// The longest text of [`short_text_here`]: the compile of a longer one takes more than 30 times as long as
/// the way to the worker, and its tables stay out of the heap of the isolate's thread.
pub(crate) const SHORT_TEXT: usize = 16 << 10;
/// The highest layer 0 estimate of [`short_text_here`], in units of the pre-scan. Usual code is below 60. A
/// text of this depth touches less than 0.6 MB of the stack in a release build.
pub(crate) const SHORT_DEPTH: u32 = 200;

// [`SMALL_ROOM`] holds the parse of such a text with the margin. The passes have their checks.
const _: () = assert!(SHORT_DEPTH as usize <= crate::stack::SMALL_PARSE);

/// Runs `job` on this thread as a small job: every step after layer 0 for a text of `bytes` bytes with the
/// layer 0 estimate `depth`, that of the full path.
///
/// `None`: the caller asks its worker. Either the job has not run, or its result is a RangeError. That can
/// be a stop of this stack, and the worker has the room for every text within the caps. So a result never
/// depends on the stack of the caller.
pub(crate) fn short_text_here<R>(
    bytes: usize,
    depth: u32,
    job: impl FnOnce() -> Result<R, CodegenError>,
) -> Option<Result<R, CodegenError>> {
    if bytes > SHORT_TEXT || depth > SHORT_DEPTH || worker::on_worker() {
        return None;
    }
    let _limit = LimitScope::small_here()?;
    let made = job();
    let range = matches!(made, Err(CodegenError::Compile(CompileError::Range(_))));
    (!range).then_some(made)
}

#[cfg(test)]
impl L1Config {
    /// A config that checks and never stops, for a test that gives oxc alone a deep chain: with
    /// the check on, oxc runs no walk over the built AST (patch 0002). Each of them recurses once
    /// per level.
    pub(crate) fn unlimited() -> Self {
        Self {
            limit: Cell::new(1),
            lexer: RuntimeLexerConfig::new(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::bytecodegen::{CodegenError, CompileOptions};
    use crate::forms::FORMS;
    use crate::stack::BUDGET_BYTES;
    use crate::{CompileError, RangeErrorKind, SourceOpts, Strictness};

    fn opts(module: bool) -> SourceOpts {
        if module {
            SourceOpts::module()
        } else {
            SourceOpts::script(Strictness::Sloppy)
        }
    }

    /// The unit bytes of `source` compiled with the job on `stack`, and whether the job ran on
    /// the calling thread.
    fn compile_on(
        source: &str,
        opts: SourceOpts,
        stack: Stack,
    ) -> (Result<Vec<u8>, CodegenError>, bool) {
        let caller = thread::current().id();
        let result = crate::with_front_end_at(source, opts, stack, move |fe| {
            let here = thread::current().id() == caller;
            let analysis = crate::scope::analyze(fe)?;
            Ok((
                crate::bytecodegen::generate(fe, &analysis, CompileOptions::default()),
                here,
            ))
        });
        match result {
            Ok((unit, here)) => (unit.map(|u| u.unit().to_bytes()), here),
            Err(e) => (Err(CodegenError::Compile(e)), false),
        }
    }

    /// The stack bounds of this thread (T-RED, T-INLINE).
    fn low() -> usize {
        ep9_platform::stack::current_thread_stack_bounds()
            .expect("the stack bounds of this thread")
            .low
    }

    /// A thread whose stack can hold the inline job: W of room above the entry and RED more.
    fn on_big_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        thread::Builder::new()
            .stack_size(WORKER_STACK_BYTES + 2 * RED)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn a_thread_with_no_limit_stops_at_the_first_site() {
        assert_eq!(thread_limit(), 0, "a test thread has no limit");
        let allocator = crate::buffers::arena(0);
        let result = crate::regex_check::parse(&allocator, "[[0]]", oxc_span::SourceType::script());
        assert!(
            matches!(result, Err(crate::regex_check::Stopped::StackLimit(_))),
            "{:?}",
            result.err()
        );
        // With a limit the same parse runs.
        let _scope = LimitScope::of(2 << 20);
        assert!(
            crate::regex_check::parse(&allocator, "[[0]]", oxc_span::SourceType::script()).is_ok()
        );
    }

    /// T-INLINE (DES section 7): the inline path and the worker path give one result. (1) The
    /// same bytecode for a sample (every form at a small size, both goals). (2) One form above
    /// the budget, on a thread larger than W: StackLimit on both paths (the room above the limit
    /// is `W - RED` on both, so a bigger caller stack gives no deeper parse).
    #[test]
    fn inline_and_worker_give_one_result() {
        on_big_thread(|| {
            let low = low();
            let mut sample: Vec<(String, SourceOpts)> = FORMS
                .iter()
                .map(|f| ((f.build)(7), opts(f.module)))
                .collect();
            sample.push((
                "function f(a, ...b) { return [a, ...b].map(x => x * 2); } f(1, 2)".into(),
                opts(false),
            ));
            sample.push((
                "export const x = class { #p = 1; m() { return this.#p; } };".into(),
                opts(true),
            ));
            for (src, opts) in &sample {
                let (inline, here) = compile_on(src, *opts, Stack::Inline { low });
                assert!(here, "the job did not run inline: {src}");
                let (worker, there) = compile_on(src, *opts, WORKER);
                assert!(!there, "the worker job ran on the caller: {src}");
                match (&inline, &worker) {
                    (Ok(a), Ok(b)) => assert!(a == b, "inline and worker bytecode differ: {src}"),
                    (a, b) => assert_eq!(format!("{a:?}"), format!("{b:?}"), "{src}"),
                }
            }
            // Above the budget: a pre-scan hole (PCHK K2, the TS type sites from a Script
            // parse), 2,000,000 levels, which needs far more than W - RED.
            let deep = format!(
                "x as {}B{}",
                "A<B!,".repeat(2_000_000),
                ">,B".repeat(2_000_000)
            );
            for stack in [Stack::Inline { low }, WORKER] {
                let result = crate::with_front_end_at(&deep, opts(false), stack, |_| Ok(()));
                let kind = result
                    .as_ref()
                    .err()
                    .and_then(CompileError::as_range)
                    .map(|r| r.kind);
                assert_eq!(
                    kind,
                    Some(RangeErrorKind::StackLimit),
                    "{stack:?}: {result:?}"
                );
            }
        });
    }

    /// The T-RED inputs: forms that stop on a small worker within the caps (the pre-scan lets
    /// them reach oxc), each with its level count. The T-A worst forms of the 4 targets
    /// (`spread-args` debug; `bracket-function` and `function-body-list-first` release), an
    /// array nest, and a class method nest (a class body, a method and a function body per
    /// level: the largest step between 2 checks).
    fn red_forms() -> Vec<(&'static str, String)> {
        let form = |name: &str, n: usize| {
            let f = FORMS.iter().find(|f| f.name == name).expect("a form");
            (f.name, (f.build)(n))
        };
        vec![
            (
                "bracket-array",
                format!("{}0{}", "[".repeat(20_000), "]".repeat(20_000)),
            ),
            form("spread-args", 20_000),
            form("bracket-function", 20_000),
            form("function-body-list-first", 20_000),
            (
                "class-method",
                format!("{}{}", "class A{m(){".repeat(5_000), "}}".repeat(5_000)),
            ),
        ]
    }

    /// T-RED: (1) the limit lies in the real stack with room: `limit - low` on the worker and
    /// on the inline path is at least RED / 2. (2) The deepest point that a stopped parse
    /// touches below the limit (the leaf calls after the last check that passed, and the
    /// unwind) is at most RED / 2, for each form of [`red_forms`].
    #[test]
    fn the_red_zone_holds() {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        // (1) The worker of every public entry.
        let (limit, low_w) = worker::run(WORKER_STACK_BYTES, || (thread_limit(), low())).unwrap();
        println!(
            "T-RED {target} {profile}: worker limit - low = {} B (RED / 2 = {} B)",
            limit as isize - low_w as isize,
            RED / 2
        );
        assert!(
            limit >= low_w + RED / 2,
            "worker: the limit is not RED / 2 above low"
        );
        // (1) The inline path on a thread of W + 2 RED.
        let (inline_limit, low_i, ran_inline) = on_big_thread(|| {
            let low = low();
            let caller = thread::current().id();
            let (limit, here) = run(Stack::Inline { low }, move || {
                (thread_limit(), thread::current().id() == caller)
            })
            .unwrap();
            (limit, low, here)
        });
        assert!(ran_inline, "the inline job hopped to the worker");
        println!(
            "T-RED {target} {profile}: inline limit - low = {} B (RED / 2 = {} B)",
            inline_limit as isize - low_i as isize,
            RED / 2
        );
        assert!(
            inline_limit >= low_i + RED / 2,
            "inline: the limit is not RED / 2 above low"
        );
        // (2) A small worker (a new caller thread, so the worker is new and has this size); a
        // parse of each form that stops (below the pre-scan cap).
        let small = 4 << 20;
        let mut deepest_below = isize::MIN;
        for (name, deep) in red_forms() {
            let job = move || {
                let limit = thread_limit();
                let low = low();
                // Paint from here down to 256 KiB above the end (the guard pages lie below).
                let bytes = stack_address() - (low + (256 << 10));
                let (deepest, result) = crate::probe::deepest_point(bytes, || {
                    let allocator = crate::buffers::arena(deep.len());
                    crate::parse(&allocator, &deep, SourceOpts::script(Strictness::Sloppy))
                        .map(|_| ())
                });
                let kind = result.err().and_then(|e| e.as_range().map(|r| r.kind));
                (limit as isize - deepest as isize, kind)
            };
            let (below, kind) = thread::spawn(move || worker::run(small, job).unwrap())
                .join()
                .unwrap();
            assert_eq!(
                kind,
                Some(RangeErrorKind::StackLimit),
                "{name}: the parse did not stop"
            );
            println!(
                "T-RED {target} {profile}: {name}: deepest point below the limit = {below} B (RED / 2 = {} B)",
                RED / 2
            );
            deepest_below = deepest_below.max(below);
        }
        println!(
            "T-RED {target} {profile}: deepest point below the limit, all forms = {deepest_below} B"
        );
        assert!(
            deepest_below <= (RED / 2) as isize,
            "a stopped parse went {deepest_below} B below the limit (RED / 2 = {} B)",
            RED / 2
        );
        // The budget is a share of the reservation without RED (T-BUDGET).
        assert_eq!(BUDGET_BYTES + RED, WORKER_STACK_BYTES);
    }

    /// Review V2: a limit whose room reaches below address 0 fails closed on a thread (not the
    /// limit 1, which no check ever reaches), and the inline path hops to the worker.
    #[test]
    fn a_limit_below_address_0_fails_closed() {
        let room = WORKER_STACK_BYTES - RED;
        assert_eq!(thread_limit_at(1_000, WORKER_STACK_BYTES), usize::MAX);
        assert_eq!(thread_limit_at(room, WORKER_STACK_BYTES), usize::MAX);
        assert_eq!(thread_limit_at(room + 5, WORKER_STACK_BYTES), 5);
        assert_eq!(limit_below(1_000, WORKER_STACK_BYTES), None);
        assert_eq!(limit_below(room, WORKER_STACK_BYTES), None);
        assert_eq!(limit_below(room + 5, WORKER_STACK_BYTES), Some(5));
        assert_eq!(inline_limit(1_000, 0), None);
        assert_eq!(inline_limit(room + 5, 0), None, "below low + RED");
        assert_eq!(inline_limit(room + RED, 0), Some(RED));
        // A thread with the fail-closed limit: its first site stops, a backstop fires.
        let _scope = LimitScope::set(thread_limit_at(1_000, WORKER_STACK_BYTES));
        let allocator = crate::buffers::arena(0);
        let result = crate::regex_check::parse(&allocator, "[[0]]", oxc_span::SourceType::script());
        assert!(
            matches!(result, Err(crate::regex_check::Stopped::StackLimit(_))),
            "{:?}",
            result.err()
        );
        assert!(below_limit() && backstop(0));
    }

    /// Which stacks have the room of a small job. A stack pointer outside of the stack of the thread is that
    /// of a fiber, and nobody knows where that one ends.
    #[test]
    fn a_small_job_needs_room_on_the_stack_of_its_thread() {
        let (start, high) = (1 << 30, (1 << 30) + (64 << 20));
        let least = start + SMALL_ROOM + RED;
        let has = |sp| LimitScope::has_room(sp, (start, high));
        assert!(has(least) && has(high - 1));
        for sp in [
            0,
            start - 1,
            start,
            least - 1,
            high,
            high + (1 << 30),
            usize::MAX,
        ] {
            assert!(!has(sp), "{sp:#x}");
        }
        assert!(
            !LimitScope::has_room(high - 1, (0, 0)),
            "the host said nothing"
        );
        assert!(
            !LimitScope::has_room(high - 1, (0, high)),
            "the host does not know"
        );
        // The real thing: this thread, then a host that names another stack.
        on_big_thread(|| {
            assert!(LimitScope::small_here().is_none());
            run_small_jobs_here(low());
            assert!(LimitScope::small_here().is_some());
            run_small_jobs_here(stack_address() - (1 << 20));
            assert!(LimitScope::small_here().is_none());
            run_small_jobs_here(0);
            assert!(LimitScope::small_here().is_none());
        });
    }

    /// The child env var of the layer-1 tests (depth_tests.rs uses it with its own test names).
    const CHILD: &str = "EP9_L1_CHILD";

    /// The T-HOLES row of the regex budget edge test: its parts in tests/stack_holes.tsv.
    const D5: &str = "D5-regex-groups-after-misread-block";

    /// The D5 text at `n` groups, from the T-HOLES table (prefix, open, mid, close, suffix).
    fn d5_text(n: usize) -> String {
        let table = include_str!("../tests/stack_holes.tsv");
        let row = table
            .lines()
            .find(|l| l.split('\t').next() == Some(D5))
            .expect("the D5 row of the T-HOLES table");
        let cols: Vec<&str> = row.split('\t').collect();
        // The only escape of this row is `\n` in the prefix.
        let prefix = cols[4].replace("\\n", "\n");
        assert_eq!(prefix, "x={}\n{}\n/\"", "the D5 prefix");
        let [open, mid, close, suffix] = [cols[5], cols[6], cols[7], cols[8]];
        assert_eq!(
            (open, mid, close, suffix),
            ("(", "", ")", "\"/"),
            "the D5 parts"
        );
        format!("{prefix}{}{mid}{}{suffix}", open.repeat(n), close.repeat(n))
    }

    /// Review V1: T-HOLES D5 (a regex whose groups the pre-scan does not see, so the regex budget
    /// check of layer 1 is its only bound) at the edge of that check on the real worker:
    /// N = (BUDGET_BYTES - 64 KiB) / (1.5 x REGEX_PER_GROUP) groups (12,168 debug, 47,659
    /// release). The check passes (the regex parse then must fit) or stops: Ok or StackLimit,
    /// never an abort. A child process runs it, so an abort fails only the child and the parent
    /// names it. The size depends on the units of the profile, so this test is here and not in
    /// tests/stack_holes.rs (an integration test cannot read them).
    #[test]
    fn a_regex_at_the_budget_edge_does_not_abort() {
        const TEST: &str = "l1::tests::a_regex_at_the_budget_edge_does_not_abort";
        let n = (BUDGET_BYTES - (64 << 10)) * SAFETY_DEN / (SAFETY_NUM * REGEX_PER_GROUP);
        if std::env::var(CHILD).as_deref() == Ok("l1-regex-edge") {
            let result = crate::compile(
                &d5_text(n),
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            );
            let word = match result {
                Ok(_) => "Ok".to_owned(),
                Err(CodegenError::Compile(e)) => match e.as_range() {
                    Some(r) => format!("Range({:?})", r.kind),
                    None => "Syntax".to_owned(),
                },
                Err(e) => format!("Other({e})"),
            };
            println!("L1-EDGE {D5} n {n} -> {word}");
            return;
        }
        assert!(
            std::env::var_os(CHILD).is_none(),
            "{CHILD} is set in the parent"
        );
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD, "l1-regex-edge")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mark = format!("L1-EDGE {D5} n {n} -> ");
        let word = stdout.lines().find_map(|l| {
            l.find(&mark)
                .map(|at| l[at + mark.len()..].trim().to_owned())
        });
        let tail: Vec<&str> = stderr.lines().rev().take(20).collect();
        assert!(
            out.status.success() && word.is_some(),
            "{D5} n {n}: {:?}, no result line\nstderr tail:\n{}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        );
        let word = word.unwrap();
        println!("{D5} n {n} -> {word}");
        assert!(
            word == "Ok" || word == "Range(StackLimit)",
            "{D5} n {n}: {word}"
        );
    }
}
