# Lane L5 (RT): the `ep9_rt` skeleton design (2026-11-30)

Role: RT architect. Scope: the M4 runtime alpha, first 14 days. This file fixes the crate API, the VM host-hook contract, the files, the stages, the tests and the VM check jobs.

Marks: **M** = read in a file (the cite follows). **D** = derived from M facts. **G** = a guess, or a fact about node that no local file holds.
Cites: `path:line` with no prefix is in the ep9 tree `m2/wt/m16-base` at `f6acf74d06727699a3b9a90eda1cb0361914aca2` (M: `git rev-parse HEAD` there). `S/` is the scratch root (not in the repo). `E:` is the local engine clone root (not in the repo). `RD:` is `m2/m16/redesign/redesign.md`. `D2:` is `m2/m16/redesign/d2-engine.md`. `DL:` is `docs/decisions-log.md`. `07:`, `08:`, `09:`, `13:` are the plan files in `docs/plan/`.
No cargo command, no build and no test ran for this file. Every number about a run is a cite or a G.

Fix round (2026-11-30, after `S/m2/m16/lanes/check-rt-kset.md` §1.2). The text before the round is `design.md.pre-fix`.

| Check ID | What changed here | Where |
|---|---|---|
| RT-1 | The own workspace copies the root `[profile.release]` and `[profile.dev-opt]`; `rt-lock-eq.sh` holds the copy equal; the cold report is VOID on unequal builds | RT-D2, §3, §5.3, G-7, §9, §10, §12.2, §13 |
| RT-2 | Every turn sets the 3-hook module host `Cx::with_module_text_host`; test T1.3 (e) | §5.1, P7, §12 |
| RT-3 | 4 cites and marks: the CI lines, the gc-lint default, the warm-up runs, the pause order | §3, G-1, §9, §13 row 9 |
| RT-4 | RT-D5 is a plan reading of 07:18, not M | RT-D5, §14 |
| RT-5 | The ADR is H40, status Draft; the 02 §6 row and the filing list are named | RT-D13, §14 |
| RT-6 | Rule G-9: every `K` read is untrusted; test T1.2 (g) | §6.3, §6.4, §12.1, §13 row 4 |

Base move (M: `git diff --name-status` of the old base 99fe4ec7 against the head above, 14 files): `Cargo.lock`; `crates/ep9_frontend/Cargo.toml`, `src/lib.rs`, `src/probe.rs`, `src/hints.rs` (new); 2 test files of `ep9_builtins`; `docs/adr/H37-hint-side-table.md`; `docs/measurements/2026-10-27-spike-c-protocol.md`; the locks of `fuzz`, `spikes/spike-b`, `spikes/spike-c`; `tools/xtask/src/m1_exit.rs`; `tools/xtask/src/exit/adrline-pins.tsv`. This file has no `path:line` cite into these 14 files (M: grep of this file), so no cite moved. One fact changed: `ep9_frontend` depends on `ep9_hints` now (M: `crates/ep9_frontend/Cargo.toml:23`), so the `ep9_rt` graph and its own lock hold `ep9_hints` too (D). Rule A-2 does not change: `ep9_rt` still names only the 5 crates of `ep9_cli`.

---

## 1. One screen

```
 TODAY (M)                                   STAGE 1 (this design)                         LATER
 ep9_cli: 1 script, 1 checkpoint, exit       crates/ep9_rt  (own workspace, own lock)       S5 VM hooks (on the list, in a gate window)
 no loop, no timers, no packages             ┌────────────────────────────────────────┐     S6 join into `ep9` (on the list)
 run.rs:116-229                              │ Runtime ── Loop (timers, check, poll)  │
                                             │    │        pure Rust, no VM type      │
        the `ep9` binary and the root        │    ├─ Turn: 1 callback, then drain     │──► public ep9_vm API only
        Cargo.lock do NOT change             │    │   (ticks ► promise jobs ► kept    │    (Isolate, Cx, hooks as built)
        ─► off the switch path list          │    │    objects ► FinReg cleanup)      │    0 lines changed in crates/ep9_vm
                                             │    └─ Loader: resolve, format, graph   │
                                             │ bin `ep9rt` (dev)   tests from node    │
                                             └────────────────────────────────────────┘
```

| ID | Decision | Mark and reason |
|---|---|---|
| RT-D1 | The crate is `ep9_rt`. It is the plan row `ep9_runtime` (08:87) under the name of the redesign (RD:204). The first `node:*` modules sit in `ep9_rt/src/node/`; the split into `ep9_node` (08:88) is a later file move | M for the 2 names; D for the rest |
| RT-D2 | **Stage 1 form: an own workspace.** `crates/ep9_rt` has its own `[workspace]` and its own `Cargo.lock`. The root `Cargo.toml` gets one `exclude` entry. The root `Cargo.lock` does not change. The `ep9_rt` manifest holds a copy of the root `[profile.release]` and `[profile.dev-opt]`, so `ep9rt` and `ep9` have the same release profile (fix RT-1) | M: `Cargo.lock` is on the switch path list (DL:6928). M: the root profile is fat LTO, 1 codegen unit, `panic = "abort"` (`Cargo.toml:87-104`). D: a `[profile]` table applies only at the root of the workspace that cargo builds (the repo states this rule for `[patch]`, `Cargo.toml:109-110`), so an own workspace with no copy gets cargo's default release profile. M: the 2 own workspaces below copy it (`tools/calprobe/Cargo.toml:27-32`, `spikes/spike-c/Cargo.toml:55-61`). D: a new root member adds a `[[package]]` entry to the root lock. M: 2 crates have this form now (`spikes/spike-c/Cargo.toml:10-13`, `tools/calprobe/Cargo.toml:3`, `:34`) |
| RT-D3 | **Stages 1-4 change 0 lines in `crates/ep9_vm`, `ep9_bytecode`, `ep9_heap`, `ep9_platform` and `ep9_frontend/src/bytecodegen`.** They use the public API as built | D: section 6.1 lists the API and shows that it is enough |
| RT-D4 | The `ep9` binary (crate `ep9_cli`) does not link `ep9_rt` before the join (stage 6). Stage 1-4 code runs in a dev binary `ep9rt` | D: the gate reads the `ep9` binary; with fat LTO and 1 codegen unit (`Cargo.toml:89-90`) new callers can move handler bytes (G) |
| RT-D5 | The loop is own Rust code with the Node phases. The poll phase is a trait `Reactor`. Stage 1 has a std reactor (a queue and a condition variable). tokio (07:18) becomes the reactor at the first async I/O source (stage 4) | M: 07:18 says "tokio 1.54.0, one current-thread runtime per isolate thread" with the phases "timers (own heap, Node order), poll (I/O completions into a ready queue), check (`setImmediate`), close", milestone M4. **This decision is a plan reading (D), not M:** own phase code with tokio as the reactor of the poll phase from S4 is taken as inside that row, because tokio is in the loop before M4 exit. Its DL row says "a reading" (section 14). If the orchestrator reads 07:18 as "tokio from the first commit", only `loop_/reactor.rs` changes (D: the `Reactor` trait keeps it local). D: stages 1-3 have no async I/O. G: no reactor at start keeps `-e 0` short |
| RT-D6 | A **turn** = one callback from the loop into JS, then the drain: the nextTick list, then a microtask checkpoint; repeat until both are empty. Only the loop starts a checkpoint | M: the order is 07:19. M: the VM checkpoint runs promise jobs, then ClearKeptObjects, then FinalizationRegistry cleanup (`crates/ep9_vm/src/abi/jobs.rs:200`) and refuses to run under a JS frame (`:216-218`) |
| RT-D7 | A JS value that Rust must keep across turns lives in one JS object, the **keep table**. Rust holds only `u32` ids. `Global<T>` replaces the table at stage 5 | M: H20 rule R2 bans a `Local` in Rust heap memory, a static or a thread-local (`docs/adr/H20-builtin-abi.md:128`). M: `ep9_heap` has the handle table (`crates/ep9_heap/src/heap.rs:1294`), but `ep9_vm` exports no `Global` type (`crates/ep9_vm/src/lib.rs:145-171`) |
| RT-D8 | The VM owns module records, link and evaluate. `ep9_rt` owns names, resolution, formats, source text and a host-side graph. CJS is a wrapper script compiled by the host. A CJS or built-in module under `import` is a generated ESM text until the VM has synthetic modules | M: `crates/ep9_vm/src/module.rs:7-15`, `:71-73`. D: section 7 |
| RT-D9 | Resolution: stage 1 moves the CLI rule (relative and absolute paths) into a trait. Stage 2 puts `oxc_resolver` 11.24.3 behind the same trait for packages | M: `crates/ep9_cli/src/run.rs:323-342`; 07:20 names the crate and the version. G: the API of that version (not read here) |
| RT-D10 | Expected test output comes from node 24.22.1, as the `ep9_cli` e2e tests do | M: `crates/ep9_cli/tests/e2e.rs:1-16`; `.github/workflows/ci.yml:320` |
| RT-D11 | Cold start is a **report** in these 14 days: `ep9 -e 0` (the engine floor), `ep9rt -e 0` and `node -e 0`, by instructions and by paired wall time. The gate reading stays at M4 exit | M: 09:129; 07:165. M: the floor read 4.74 ms and 24.4 M instructions on a loaded Mac (`tools/bench/startup/README.md:41-42`) |
| RT-D12 | `ep9_rt` reads no mode name. Its caller gives it an `ExecOptions` value and `ep9_rt` passes it to `Isolate::new_with` | M: `crates/ep9_vm/src/isolate.rs:277`; 13:73 (M-R1); 13:177 (the facade builds `ExecOptions`). D: the 3 mode branches of plan 13 stay where they are |
| RT-D13 | One ADR draft is needed (`adr-draft.md`). It stays an ADR, so it has its own number: **H40** (after H38 = T1 and H39 = the x86 TS root cause), status **Draft**. The reason and the filing list are in section 14 | D for "an ADR". M: the number and the status word are orchestrator decisions (`S/m1m6/decisions.md:2376`, M6-ORCH-1972 items 2 and 3) |

---

## 2. Facts: how a script runs today

```
 ep9 [flags] file.js | -e code                       crates/ep9_cli/src/main.rs:29-51
   args::parse ─► Options                            args.rs:99-180
   run::main                                         run.rs:445-480
     read the file (UTF-8 only)                      run.rs:446-461
     spawn thread "ep9-isolate", 64 MiB stack        run.rs:462-467   (main.rs:13-15: same stack on every target)
       run_on_this_thread                            run.rs:116-229
         ep9_frontend::compile(source, script|module) run.rs:128
         Isolate::new(config: builtins, COMPILER)    run.rs:145-157
         register print, gc                          run.rs:164-165
         with_module_host(resolve, load, ..)         run.rs:169-175
           script: run_script + 1 checkpoint         run.rs:282-317
           module: run_module_with_text + checkpoint run.rs:250-270
         take_unhandled_rejections ─► exit 1         run.rs:187-195
         exit status 0 | 1 | 2 | 70                  run.rs:16-20
```

| Fact | Mark |
|---|---|
| The run ends after one checkpoint. There is no task queue, no timer and no second turn | M: run.rs:166-175 |
| The resolver takes `./`, `../` and `/` only. A bare specifier is an error: "the CLI has no package lookup yet (M4 runtime)" | M: run.rs:319-329 |
| A module is named by its canonical path | M: run.rs:248-259, :339 |
| The compiler reaches the VM through 3 fn pointers (`CompilerHooks`), because `ep9_vm` does not link the front end | M: run.rs:376-398; `crates/ep9_vm/src/compiler.rs:46-53` |
| `ep9_cli` depends on 5 engine crates: `ep9_builtins`, `ep9_bytecode`, `ep9_frontend`, `ep9_heap`, `ep9_vm` | M: `crates/ep9_cli/Cargo.toml:15-19` |
| No crate `ep9` (the facade of 07:148, 08:86) exists | M: `ls crates/` (18 crates, none named `ep9`) |
| `ep9 -e 0` on macOS arm64: 4.74 ms wall, 24,439,664 instructions, 5.19 MB peak RSS (a report on a loaded host) | M: `tools/bench/startup/README.md:31`, `:40-42` |
| `node -e 0` read 23.5 ms on the R17 host (another host, another date) | M: 07:173 |

---

## 3. Stage 1 is off the switch path list

The list (M: DL:6928): `crates/ep9_vm`, `crates/ep9_bytecode`, `crates/ep9_frontend/src/bytecodegen`, `crates/ep9_heap`, `crates/ep9_platform`, `Cargo.lock`, `.cargo`, `rust-toolchain.toml`, `third_party/oxc.commit`, `third_party/patches/oxc`.
The merge rule (M: RD:148): a lane PR off the list merges on green CI and review. A PR on the list merges only in the window after a gate read, with 0 changed handlers in the R-C job (RD:155); else it is a car.

| Path that stage 1 touches | On the list? | Mark |
|---|---|---|
| `crates/ep9_rt/**` (new; `Cargo.toml`, `Cargo.lock`, `src`, `tests`) | no. The list entry `Cargo.lock` is the root file; `crates/ep9_rt/Cargo.lock` is another path | D on M (the `git diff -- <paths>` form of DL:6928) |
| `Cargo.toml` (root): `exclude` gets `"crates/ep9_rt"` | no | M: the list has no root `Cargo.toml`; the member glob is `crates/*` (`Cargo.toml:3`), so the entry is needed (`Cargo.toml:15`; dep-guards check 0, `.github/scripts/dep-guards.sh:11`) |
| `.github/workflows/ci.yml` (job `rt`), `.github/scripts/*` | no | M: the list has no `.github` path. M: CI builds own-workspace crates with `--manifest-path` now (`.github/workflows/ci.yml:333` regress; `:829`, `:840` spike-b; `:1075-1076` cldr-tables) |
| `tools/bench/startup/cold.mjs` (new script) | no | D |

Proof in the PR text: the output of `git diff --stat <base> <head> -- <the 10 paths>` is empty. D: the `ep9` graph is equal before and after, so no R-C job and no gate read are needed.

What the own workspace costs (D): a second lock to keep equal to the root lock; a second `[patch.crates-io]` table (M: a patch applies only at its own workspace root, `Cargo.toml:106-122`; dep-guards check 16 holds the same rule for 4 workspaces, `dep-guards.sh:330-343`); own fmt, clippy and test steps; a second copy of the 2 profile tables. The join (stage 6) removes all 4.

The profile copy (fix RT-1). M: the root tables are `Cargo.toml:87-104`: `lto = "fat"`, `codegen-units = 1`, `debug = "line-tables-only"`, `panic = "abort"`, and `dev-opt` (inherits release; `lto = false`, 16 codegen units, incremental). D: with no copy, `ep9rt` builds with cargo's default release profile (G for the default values: no fat LTO, more than 1 codegen unit, unwind on a panic; no local file holds them). Then the cold report compares 2 profiles, and "release aborts" is false for `ep9rt`. M: dep-guards check 13 reads only the root `Cargo.toml` and `.cargo/config*` (`.github/scripts/dep-guards.sh:263`, `:269`), so it does not see the copy and does not fail on it; `rt-lock-eq.sh` holds the copy equal to the root (section 10).

Other root tables (D): `[workspace.package]` and `[workspace.lints]` (`Cargo.toml:17-22`, `:80-85`) do not reach an own workspace. So the `ep9_rt` manifest writes `edition`, `rust-version`, `publish` and `license` itself (the form of `spikes/spike-c/Cargo.toml:4-7`), and it needs no lint table: the crate has `#![forbid(unsafe_code)]`, and the 2 root lints are about unsafe code. `.cargo/config.toml` does reach it: cargo merges that file into every cargo run below the repo root (M: `.cargo/config.toml:1`), so the x86-64 align flags (`:13-17`) are equal for `ep9` and `ep9rt`.

---

## 4. The crate API (names fixed here; bodies by the implementers)

```rust
#![forbid(unsafe_code)]                     // 08:87: unsafe "no"
pub struct RuntimeOptions {
    pub exec: ep9_vm::ExecOptions,          // from the caller. ep9_rt names no preset (RT-D12)
    pub heap: ep9_heap::HeapConfig,
    pub dispatch: ep9_vm::Dispatch,
    pub feedback_threshold: u32,
    pub stack_mib: usize,                   // default 64, as ep9_cli (run.rs:462)
    pub entry: Entry,
    pub argv: Vec<String>,
    pub cwd: Option<std::path::PathBuf>,
    pub stdio: Stdio,                       // Inherit | Capture (tests)
    pub clock: ClockKind,                   // Monotonic | Test (a clock that the test moves)
}
pub enum Entry { File(PathBuf), Eval { code: String, kind: EntryKind } }
pub enum EntryKind { Script, Module }       // stage 2 adds Auto (format by rule R4, section 7.2)
pub enum RunMode { Default, Once, NoWait }
pub enum LoopState { Done, Alive }

pub struct Runtime { /* Isolate + Rc<Shared> */ }   // not Send; one per thread
impl Runtime {
    pub fn new(opts: RuntimeOptions) -> Result<Runtime, RtError>;
    pub fn run_main(&mut self) -> u8;                        // entry, loop, exit events; the exit status
    pub fn run_entry(&mut self) -> Result<(), RtError>;      // load and evaluate the entry: turn 0
    pub fn run_loop(&mut self, mode: RunMode) -> LoopState;
    pub fn waker(&self) -> Waker;                            // Send + Sync: another thread posts a completion
    pub fn isolate(&mut self) -> &mut ep9_vm::Isolate;       // CLI flags only (--facts-out, --gc-stats)
}
pub fn run(opts: RuntimeOptions) -> u8;     // spawns the isolate thread with the fixed stack, then run_main
```

Inside the crate (not public API):

```rust
// loop_/  : no `ep9_vm` import in this module tree (a grep check in CI)
pub(crate) enum Task { Timer(u32), Immediate(u32), Completion { op: u32, result: OpResult }, Close(u32) }
pub(crate) trait TurnHost {                 // the product impl calls JS; the test impl records the order
    fn run_task(&mut self, task: Task) -> Turn;   // 1 callback + the drain
}
pub(crate) enum Turn { Continue, Exit(u8) }
pub(crate) trait Reactor { fn wait(&mut self, timeout: Option<Duration>, out: &mut Vec<Task>); fn waker(&self) -> Waker; }
pub(crate) trait Clock { fn now_ms(&self) -> u64; }
// module/
pub(crate) trait Resolve { fn resolve(&mut self, referrer: &ModuleNode, specifier: &str, kind: Kind) -> Result<Resolved, ResolveError>; }
pub(crate) enum Kind { Import, Require }
pub(crate) enum Format { Esm, Cjs, Json, Text, Builtin }
```

Rules of the API:

| Rule | Check |
|---|---|
| A-1. One `Runtime` per thread. A second `Runtime::new` on the thread is an error | unit test. Basis (M): an isolate runs only on the thread that made it (`docs/adr/H22-isolates-and-realms.md:53`); the VM keeps its own per-thread tables the same way (`crates/ep9_vm/src/host.rs:58-64`) |
| A-2. `ep9_rt` imports only the 5 engine crates of `ep9_cli`, public items only. No `runtime-internal` feature (07:149) in stages 1-4 | a `deps_within` line for `ep9_rt` in the `rt` CI job (the form of `dep-guards.sh:102-103`) |
| A-3. Features mirror `ep9_cli`: `default = ["jit"]`, `jit = ["ep9_vm/jit"]` | M: `crates/ep9_cli/Cargo.toml:27-31`. The `rt` job builds both |
| A-4. Exit status: 0, 1 (uncaught error or unhandled rejection), 2 (usage, I/O), 70 (panic), as the CLI | M: run.rs:16-20. Stage 3 adds the node codes that JS can see (13 for a main promise that never settles: G) |

---

## 5. The event loop

### 5.1 One iteration

```
 run_main
   turn 0: load + evaluate the entry ─► drain
   while alive():
     now = clock                                   (one read per iteration, one more after poll)
     1 TIMERS    every timer with due <= now, in (due, seq) order ─► one turn each
     2 PENDING   completions left from the last poll                          (stage 4)
     3 POLL      timeout = 0            if immediates or closing handles wait
                         = next due-now if a timer is set
                         = none         if only ref'd handles or ops remain
                 reactor.wait(timeout) ─► completions ─► one turn each
     4 CHECK     the immediates that were queued when the phase began ─► one turn each
     5 CLOSE     close callbacks ─► one turn each
   not alive ─► 'beforeExit' (stage 3; new work restarts the loop) ─► 'exit' ─► status

 alive() = ref'd timers + immediates + ref'd handles + pending ops + Atomics.waitAsync waiters > 0

 TURN = with_cx(|cx|                               the scope for Locals
          cx.with_module_text_host(resolve, load, text, |cx| {     3 hooks: import() of JS, JSON and text works in callbacks and jobs
            call the callback;                     a throw ─► the uncaught path (5.3)
            DRAIN: loop {
              take K.ticks; call each              (process.nextTick; every K read is checked: G-9)
              cx.perform_microtask_checkpoint()    promise jobs ─► ClearKeptObjects ─► FinReg cleanup (in the VM)
              if K.ticks is empty: break } }))
        then: unhandled rejections (5.3); their extra checkpoint runs inside the same host form
 Never the 2-hook Isolate::with_module_host in ep9_rt: it sets no text hook (isolate.rs:507).
```

| Fact that the loop stands on | Mark |
|---|---|
| The phases and the job order are the plan's | M: 07:18-19 |
| `Isolate::with_cx` gives the scope for `Local`s; `Cx::perform_microtask_checkpoint` may run inside it once the JS stack is empty | M: `crates/ep9_vm/src/isolate.rs:397`; `abi/jobs.rs:216-218` |
| A job that throws stops the checkpoint and leaves the jobs behind it queued. So the drain reports the error and calls the checkpoint again | M: `abi/jobs.rs:210-211` |
| A module host lives only for the length of the call that sets it. Today's CLI has one for one run; the runtime sets one for every turn | M: `isolate.rs:497-510`, `:1035-1038`; run.rs:169 |
| The turn uses the 3-hook form `Cx::with_module_text_host(resolve, load, text, f)` (fix RT-2). The 2-hook `Isolate::with_module_host` sets `text: None`; then `import(x, { with: { type: "json" } })` throws the v0 not-implemented `Error` and `type: "text"` throws a `TypeError`, in every turn after turn 0. The CLI uses the 3-hook form for its script and its jobs for this reason | M: `isolate.rs:1039-1053`; `:507`; `:1011-1012`; run.rs:272-275, :288-299 |
| Turn 0. A script entry: `Cx::run_script`, then the drain, both inside the host (the form of run.rs:288-299). A module entry: `Cx::run_module_with_text` with the 3 hooks, inside the same host, so the drain after it has the hooks too. The 3 hooks are thin closures over `Rc<Shared>` that take one short borrow per call (G-5), so 2 sets of them can exist at the same time | M: `isolate.rs:1013-1028`; the host goes when `f` returns, `:1035-1038`. D: the closure form |
| `Cx::run_module` runs a checkpoint of its own. So for an ESM entry, promise jobs run before the first nextTick drain | M: `crates/ep9_vm/src/module.rs:15`. G: node has the same order for an ESM entry; test T1.2-e pins it against node |
| `Atomics.waitAsync` waiters are counted by `Isolate::async_waiter_count`; the only wait call blocks the thread | M: `isolate.rs:1175`, `:1186`. D: stage 1 counts them in `alive()` and polls with a short timeout; hook HH-6 gives a wake later |
| Other engines' shells have the same shape: run all jobs, check rejections, then poll the OS | M: QuickJS `E:quickjs/quickjs-libc.c:4395-4416`; d8 pumps a message loop per isolate, `E:v8/src/d8/d8.cc:7978-8000` |
| Other embedders decide when a checkpoint runs; the engine does not | M: V8 `MicrotasksPolicy { kExplicit, kScoped, kAuto }`, `E:v8/include/v8-microtask.h:28`; `PerformMicrotaskCheckpoint`, `E:v8/include/v8-isolate.h:1433`. JSC `VM::drainMicrotasks`, `E:webkit/Source/JavaScriptCore/runtime/VM.cpp:1480`. SpiderMonkey `js::RunJobs`, `E:firefox/js/src/vm/JSContext.cpp:838` |

### 5.2 Timers

| Item | Rule | Mark |
|---|---|---|
| Store | A binary heap in Rust keyed by `(due_ms, seq)`. The callback and its arguments are in the keep table under the timer id | D (07:18: "own heap, Node order") |
| Delay | `ToNumber`; a value below 1, above 2^31-1 or NaN becomes 1 | G (node rule; the e2e tests read it from node) |
| Order | by due time, then by start order | G: node can differ on ties between lists of different delays; the tests pin the common cases |
| `setInterval` | the next due time is set from the start of the callback | G |
| `ref` / `unref` | an unref'd timer does not count in `alive()` | G (node rule) |
| Return value | stage 1: an int32 id. Stage 3: a `Timeout` object (`ref`, `unref`, `hasRef`, `refresh`, `close`, `Symbol.toPrimitive`) | D: the object needs `node:timers` code |
| `setImmediate` | a FIFO list in Rust (ids); runs in CHECK | M: 07:18 |
| `queueMicrotask(f)` | `Cx::enqueue_job(f, undefined)` | M: `abi/jobs.rs:185` |
| `process.nextTick(f, ...a)` | pushes `[f, ...a]` on `K.ticks`; no checkpoint from the host function | M: a checkpoint from a host function throws (`abi/jobs.rs:218`) |

### 5.3 Errors in a turn

| Event | Stage 1 | Stage 3 |
|---|---|---|
| The callback or a job throws | print as the CLI does (`run.rs:102-114`), status 1, the loop stops | `process.emit('uncaughtException')`; no listener ─► print, status 1 |
| A promise is rejected with no handler when the drain ends | `Isolate::take_unhandled_rejections` (M: `isolate.rs:581`), then one more checkpoint inside the 3-hook host (M: its doc says the call can queue jobs); the first one prints, status 1 | `'unhandledRejection'`, then the default mode `throw` (G: node default) |
| Termination (`TerminateHandle`, `process.exit` at stage 3) | the loop stops; no more turns | `process.exit(n)`: the host function sets the status, calls `TerminateHandle::terminate` and `Cx::poll_interrupt` until it gives `Err` (M: `isolate.rs:165-172`; `abi/index.rs:93`) |
| A panic in `ep9_rt` | the process ends with status 70 by the panic hook form of `run.rs:413-442` (M: the hook exits, so the status is 70 with unwind and with abort, `:413-416`). The release `ep9rt` aborts on a panic because `crates/ep9_rt/Cargo.toml` copies `panic = "abort"` (root `Cargo.toml:97`; RT-D2). D: with no copy it would unwind | same |

---

## 6. The VM host-hook contract

### 6.1 What crosses the boundary today (stages 1-4 use only this)

| # | From `ep9_rt` into the VM | Cite (M) |
|---|---|---|
| P1 | `Isolate::new_with(IsolateConfig { heap, dispatch, feedback_threshold, builtins, compiler, promise_rejection_tracker, .. }, ExecOptions)` | `isolate.rs:52-75`, `:277` |
| P2 | `Isolate::with_cx(f)`: the only way to hold a JS value in Rust; a `Local` cannot leave `f` | `isolate.rs:370-397` |
| P3 | `Cx::call`, `Cx::get`, `Cx::set`, `Cx::new_object`, `Cx::new_string`, `Cx::symbol_for`, `Cx::catch_exception`, `Cx::new_error_object`, `Cx::promise_state` | `abi/mod.rs:583`, `:974`, `:1006`, `:761`, `:693`, `:834`; `abi/jobs.rs:105`, `:828`, `:465` |
| P4 | `Isolate::register_host_function`; `Cx::new_builtin_closure(behaviour, name, length, data)` and `Cx::closure_data` (a host function with one JS value of data) | `isolate.rs:518`; `abi/jobs.rs:123`, `:140` |
| P5 | `Cx::enqueue_job`; `Cx::perform_microtask_checkpoint` | `abi/jobs.rs:185`, `:220` |
| P6 | `Isolate::take_unhandled_rejections`; the tracker fn type | `isolate.rs:581`; `abi/jobs.rs:73-74` |
| P7 | Module host: `Isolate::with_module_host(resolve, load, f)`, `Cx::with_module_text_host`, `Cx::run_module_with_text`. `resolve(referrer, specifier) -> Result<String, String>`; `load(name) -> CompileResult`; `text(name, type) -> Result<String, String>`. The hooks get no `Cx`. Every turn of `ep9_rt` uses the 3-hook `Cx` form (5.1); `ep9_rt` never calls the 2-hook `with_module_host` (a grep line in the `rt` job) | `isolate.rs:497`, `:1013`, `:1039`; `docs/adr/H20-builtin-abi.md:106` |
| P8 | `Cx::run_script(unit, file)` and `Cx::evaluate_script(source, file)`: a host script with a file name | `isolate.rs:931`; `abi/script.rs:65` |
| P9 | `TerminateHandle` and `InterruptHandle` (both `Send`); an interrupt callback gets no `Cx` and runs no JS | `isolate.rs:165`, `:182`, `:205`; `docs/adr/H23-limits-and-failure-policy.md:34` |
| P10 | `Isolate::set_compile_strings_hook` | `crates/ep9_vm/src/host.rs:109` |
| P11 | `Isolate::set_can_block`, `async_waiter_count`, `block_for_async_waiters` | `isolate.rs:1169-1186` |
| P12 | `Cx::check_native_stack` (a host function that recurses, for example `require`) | `abi/index.rs:107` |

From the VM into `ep9_rt`: host functions (`HostFn`, a plain fn pointer with no captured state, `host.rs:6`), the 3 module hooks, the 3 compiler hooks, the rejection tracker, the compile-strings hook. Nothing else (D).

### 6.2 What is missing: the hook list HH (stage 5; each one is a PR on the list)

Each row is an append to the H20 part-2 lists (M: an append is a "fill" on an Accepted part, not a rewrite: `docs/adr/H20-builtin-abi.md:89`). Each PR needs the R-C job with 0 changed handlers and a merge window (RD:148). None is needed before 2026-12-14 (D: section 11).

| ID | Hook (proposed form) | Why | What stages 1-4 do without it | Order |
|---|---|---|---|---|
| HH-1 | `Global<T>` and a weak form: `Cx::new_global(Local) -> Global<T>`, `Global::get(&self, &Cx) -> Local<'s, T>`, release on drop | The H10 decision names `Global<T>` as the runtime's precise root (M: `docs/adr/H10-rooting.md:23`, `:32`); the heap has the table (M: `heap.rs:1294-1312`); 07:46 lists it for Node-API. V8, JSC have the same type (M: `E:v8/include/v8-persistent-handle.h:353`; `E:webkit/Source/JavaScriptCore/heap/Strong.h:47`) | the keep table (6.4) | 2 |
| HH-2 | `Isolate::set_import_meta_hook(Option<fn(&mut Cx, meta: Local<JsObject>, module_name: &str)>)`, called when `import.meta` is first made | M: `import.meta` is an empty object; "no host hook adds any yet" (`module.rs:322-333`); 07:39 lists HostGetImportMetaProperties as not built. QuickJS and d8 set `url` this way (M: `E:quickjs/quickjs-libc.c:551-596`; `E:v8/src/d8/d8.cc:2007`) | `import.meta.url` is `undefined`. This breaks real ESM packages (G), so HH-2 is first | 1 |
| HH-3 | Synthetic modules: `Cx::new_synthetic_module(name, export_names, evaluate: HostFn)` | `node:*` and CJS modules under `import` with true live records. V8 has it (M: `E:v8/include/v8-script.h:371`) | a generated ESM text (7.4) | 4 |
| HH-4 | `Cx::module_namespace(name) -> Option<Local<JsObject>>` and a status read | `require(esm)` (M: 07:20 names it) needs the namespace in the same turn | `require` of an ES module throws `ERR_REQUIRE_ESM` | 5 |
| HH-5 | `Cx::compile_function(params: &[&str], body: &str, file: &str) -> JsResult<Local<JsFunction>>` | The CJS wrapper with true line and column numbers. Today a `Function()` unit is named `<anonymous>` (M: `abi/script.rs:51`); the hook exists only for the VM's own callers (M: `compiler.rs:53`; 07:38). V8 has `CompileFunction` (M: `E:v8/include/v8-script.h:983`) | a wrapper script through P8; columns on line 1 are off by the wrapper length | 3 |
| HH-6 | A wake for async waiters: the agent calls a `Waker` when a waiter ends | M: 07:48 (HostEnqueueTimeoutJob plus cross-thread notify); today only a blocking wait exists (`isolate.rs:1186`) | poll with a short timeout while `async_waiter_count() > 0` | 6 |
| HH-7 | External-memory accounting; a finalizer on a weak `Global` | M: 07:46 (M6). V8: `E:v8/include/v8-isolate.h:1118` | Rust tables own off-heap data; `FinalizationRegistry` from the ABI (M: `abi/weakref.rs:100`) | M6 |
| HH-8 | A host data slot on the isolate | removes the thread-local of rule A-1 | a thread-local with no JS value | low |
| HH-9 | A module-host form whose errors carry a kind and a `code` | node error codes on `import` (`ERR_MODULE_NOT_FOUND`); today `Err(text)` throws a plain `Error` (M: H20:106). A new entry point, because `with_module_host` is in the frozen core (M: H20:88) | the text holds the code; the property is missing | low |

### 6.3 GC rules for `ep9_rt`

| Rule | Check | Basis (M) |
|---|---|---|
| G-1. No `Local`, `Args`, `Rest` or raw `Value` in a struct field, a `Box`, a `Vec`, a static or a thread-local of `ep9_rt` | `cargo xtask gc-lint crates/ep9_rt/src` in the `rt` job (the lint takes paths: `tools/xtask/src/gc_lint.rs:72-75`; its default is 3 crates, `:116-120`; the usage text at `:75-76` still names 2); the debug on-stack check of `Local` | H20 R2 (`H20-builtin-abi.md:128`); H10 (`H10-rooting.md:50`) |
| G-2. A JS value that lives across turns is in the keep table (stages 1-4) or a `Global` (stage 5). Rust holds its `u32` id and removes the entry when the timer fires once, is cleared, or the handle closes | leak test: after the run the table is empty | RT-D7 |
| G-3. Every entry from Rust into JS is inside `Isolate::with_cx`. Every host function is a GC point | review; GC-stress runs of all e2e tests | `isolate.rs:370-376`; H20 R1 (`:127`) |
| G-4. Only the loop starts a microtask checkpoint | grep check: one call site in `turn.rs` | `abi/jobs.rs:216-218` |
| G-5. No `RefCell` borrow of the runtime state is held across a call that can run JS or a VM hook (`require` runs a script; a script runs `import()`; `import()` runs the resolve hook) | debug builds panic on a double borrow; a test with `require` inside `import()` inside `require` | D |
| G-6. Other threads reach the loop only through `Waker` (a `Send` queue) and the VM only through P9 | the compiler (`Isolate` is not `Send`: `isolate.rs:246`) | H22 (`H22-isolates-and-realms.md:16`, `:39`) |
| G-7. A host function does not panic on user input; it throws a JS error | review now; test T1.2 (g) for the keep table; fuzz later | abort on a panic: `panic = "abort"` in `crates/ep9_rt/Cargo.toml`, a copy of root `Cargo.toml:97` (RT-D2); the root line itself after the join |
| G-8. Off-heap resources (fds, later buffers) are in Rust tables by id; the JS wrapper holds the id as closure data | unit tests | P4 |
| G-9. Every read of the keep table `K` from Rust is a read of untrusted data. User code can write `K.ticks`, `K.cb`, `K.cjs`, `K.mods` and every entry (KEEP-SYM, 6.4). Rust tests each value before use and uses no `unwrap`, `expect`, slice index or `unreachable!` on a value that comes from `K`. A bad or missing value throws a `TypeError`: in a host function by `Cx::throw_type_error`; in the drain by the uncaught path of 5.3 (status 1). It never panics. Rust removes the id from its own tables before it calls JS, so the Rust state stays right | test T1.2 (g); review; a clippy deny line for `unwrap` and `expect` in `keep.rs` and `turn.rs` (G: the lint names) | `Local::downcast`, `Local::is_callable` (`crates/ep9_vm/src/abi/local.rs:202`, `:240`); `Cx::throw_type_error`, `Cx::is_callable` (`abi/mod.rs:567`, `:1232`); G-7 |

### 6.4 The keep table (stages 1-4)

```
 globalThis[Symbol.for("ep9.rt")] = K        not enumerable, not writable, not configurable
   K.cb     id ─► [callback, ...args]        timers, immediates, later op callbacks
   K.ticks  array of [fn, ...args]           process.nextTick
   K.cjs    id ─► module object              the require cache
   K.mods   name ─► built-in module object
   K.main   the entry module's promise
 Rust: the id allocator, the heap of (due, seq, id), `ticks_pending: Cell<bool>`
 Host functions find K by Cx::closure_data(callee). The loop finds K by one Cx::get on the global per turn.
```

Known cost (D): user code can see and reach `K` through `Symbol.for`. This is a debt with the name KEEP-SYM. HH-1 removes it. There is no sandbox in v1 (M: `docs/plan/11-decisions.md:92`, D6), so it is a compatibility debt, not a security hole.

The rule for `K` until HH-1 (fix RT-6; rule G-9). Only the global property is locked. The slots of `K` and their contents are not: `K.ticks = 1`, `K.cb = null`, `K.cb[id] = "x"`, `K.ticks.push(42)` and `Object.freeze(K.ticks)` are legal JS. So Rust trusts no value that it reads from `K`: a wrong type or a missing entry throws a `TypeError`, and it never panics. A release `ep9rt` aborts on a panic (RT-D2), so a missing type test here is a crash that user code can cause; for that reason test T1.2 (g) is in S1. A lock on the slots (`Cx::define_own_property`, `abi/mod.rs:1083`) is not part of the design: it does not cover the contents (D), and G-9 must hold with it or without it.

---

## 7. Resolver, loader and module graph

### 7.1 Who does what

```
 import "x" from module R          VM: load_graph (module.rs:10-11)
   resolve(R.name, "x") ──────────► ep9_rt Loader: graph[R] ─► dir, format ─► Resolve trait ─► name N, format F
   load(N) ───────────────────────► ep9_rt Loader: F = Esm     read file ─► ep9_frontend::compile(module) ─► unit
                                                   F = Cjs|Builtin  generated ESM text (7.4) ─► unit
   text(N, "json"|"text") ────────► ep9_rt Loader: read file, drop one BOM (as run.rs:363-372)
 VM: record in the realm's module map (one per name), Link, Evaluate, TLA, cycles      (module.rs:12-15, :71-73)

 require("x") in module R (stage 2)   host function, closure data = R's id
   Resolve(kind Require) ─► cache hit: K.cjs[id].exports
                          ─► miss: read ─► wrapper script ─► Cx::run_script ─► Cx::call(fn, exports, require, module, __filename, __dirname)
```

The host graph (`ModuleGraph`) is Rust data only: `ModuleId(u32)`, name (the VM module-map key), path, format, package scope id, state, edges `(specifier, kind, ModuleId)`. Uses: the referrer lookup for `resolve` (the VM gives only the referrer's name: `isolate.rs:499`), the format for `load`, the `require` cache key, a `--trace-modules` print, later the code-cache key of A1 (07 §3). It holds no JS value (G-1).

### 7.2 The node rules that matter first

No local file holds node's resolver, so every node rule here is G. Each rule has fixtures whose expected result comes from node 24.22.1 (RT-D10).

| # | Rule | Stage |
|---|---|---|
| R1 | A `node:` id, or a bare name that is in the built-in table, is a built-in. An unknown `node:` id is `ERR_UNKNOWN_BUILTIN_MODULE` | 1 (ids), 3 (bodies) |
| R2 | `./`, `../`, `/`: join with the referrer's directory. `import` takes the exact file: no extension search, no directory index. The result is the real path | 1 (M: the CLI does this, run.rs:330-341) |
| R3 | A `file:` URL specifier is its path. The module name stays the canonical path; the URL form appears only in `import.meta.url` (HH-2) | 1 |
| R4 | Format: `.mjs` ESM; `.cjs` CJS; `.json` JSON; `.js` by the `type` of the nearest `package.json` (default CJS). Stage 1 has no `package.json` reader: `.mjs`, `--module` or `Entry::Module` give ESM, any other file runs as today's classic script | 1 (extension), 2 (`type`), 3 (syntax detection for `.js` with no `type`) |
| R5 | A bare specifier: `node_modules` lookup from the referrer's directory up to the root; scoped names; subpaths | 2 |
| R6 | `exports`: string form, subpath map, `*` patterns, conditions. `import` uses `node`, `import`, `default`; `require` uses `node`, `require`, `default` | 2 |
| R7 | `imports` (`#name`) of the nearest package | 2 |
| R8 | A package can import itself by its name when it has `exports` | 2 |
| R9 | No `exports`: `main`, then `index.js` | 2 |
| R10 | `require` search: the exact file, then `.js`, `.json`, `.node`; a directory: `package.json` `main`, then `index.*` | 2 |
| R11 | Errors carry node's codes: `ERR_MODULE_NOT_FOUND`, `MODULE_NOT_FOUND`, `ERR_PACKAGE_PATH_NOT_EXPORTED`, `ERR_UNSUPPORTED_DIR_IMPORT`, `ERR_UNKNOWN_FILE_EXTENSION` | 2 (text), HH-9 (the `code` property on `import`) |
| Not first | `NODE_PATH`, `require.extensions`, loader hooks (`module.register`), import maps, `data:` and `https:` imports, `--preserve-symlinks`, Yarn PnP, `.wasm` (M: D5 is "after v1", `docs/plan/11-decisions.md:91`), `.node` addons (M6), `.ts` (M: TS lowering is a CORE item of M4, 09:127) | after stage 4 |

Stage 2 uses `oxc_resolver` 11.24.3 (M: 07:20) behind `Resolve`, with 2 option sets (import, require). G: its API gives the path and the package `type`; the first task of stage 2 reads the crate and writes down what `ep9_rt` must add (error codes, the built-in table, the format). Other engines' shells keep the same split, a resolve hook and a load hook: M: QuickJS `JS_SetModuleLoaderFunc(normalize, loader)`, `E:quickjs/quickjs.h:1017-1019`; JSC `moduleLoaderResolve` and `moduleLoaderFetch`, `E:webkit/Source/JavaScriptCore/jsc.cpp:1040-1041`; SpiderMonkey `JS::SetModuleLoadHook`, `E:firefox/js/src/vm/Modules.cpp:102`.

### 7.3 The CJS loader (stage 2)

| Item | Form | Mark |
|---|---|---|
| Wrapper | the text `(function (exports, require, module, __filename, __dirname) { ` + source + `\n})`, compiled by `ep9_frontend::compile` as a sloppy script, run with `Cx::run_script(unit, filename)`; the result is the function | D on P8. G: node used this text before `compileFunction` |
| Hashbang | the first 2 bytes `#!` become `//` (no offset moves) | D |
| `require` | one built-in closure per module; its data is the module id (an int32) | P4 |
| Cache | `K.cjs[id]`; a cycle gives the partial `exports` | G (node rule) |
| JSON | `JSON.parse` of the text; one BOM dropped | D |
| Depth | `Cx::check_native_stack` at each nested `require` | P12 |
| `import()` in CJS | works as built: the referrer is the script's file name | M: `module.rs:96-99`; run.rs:166-168 |
| `require(esm)` | `ERR_REQUIRE_ESM` until HH-4 | D |

### 7.4 A CJS or built-in module under `import` (stage 3, until HH-3)

`load(N)` returns the unit of a generated ESM text:

```js
const m = globalThis[Symbol.for("ep9.rt")].load(/* module id */ 17);
export default m;
export const join = m.join, resolve = m.resolve /* , ... one per export name */;
```

Export names: a built-in module has a fixed list. A CJS module gets `default` only at stage 3; a static scan for names comes at stage 4 (G: node uses a lexer for this). The bindings are copies, not live (a known difference; HH-3 fixes it).

---

## 8. The first `node:*` set

Plan M4 set (M: 07:22): process, buffer, events, timers, path, fs, url, util, os, module, assert, console, vm, worker_threads.

| Stage | Module or global | Form | Why first |
|---|---|---|---|
| 1 | globals `setTimeout`, `clearTimeout`, `setInterval`, `clearInterval`, `setImmediate`, `clearImmediate`, `queueMicrotask`; `print`, `gc` (kept for tests) | Rust host functions | they are the loop's test surface |
| 3 | `process` (global and `node:process`): `argv`, `env`, `cwd()`, `exit()`, `exitCode`, `platform`, `arch`, `pid`, `version`, `versions`, `nextTick`, `hrtime`, `stdout.write`, `stderr.write` (sync), `on` / `emit` for `exit`, `beforeExit`, `uncaughtException`, `unhandledRejection` | Rust + `events` | every script touches it |
| 3 | `console` (global): `log`, `error`, `warn`, `info`, `debug` with `%s %d %i %f %j %o %%` and a small inspect (primitives, strings, errors, arrays and plain objects to depth 2) | Rust | the tests move from `print` to `console.log` |
| 3 | `node:timers` | re-export + the `Timeout` object | 5.2 |
| 3 | `node:path` (posix; win32 on Windows) | Rust | pure; used by all tools |
| 3 | `node:events` | embedded JS (`src/node/lib/events.js`), compiled at first use | user code subclasses `EventEmitter`; JS is the simple and exact form (D) |
| 3 | `node:module`: `builtinModules`, `isBuiltin`, `createRequire` | Rust | cheap with the resolver; many ESM packages call `createRequire` (G) |
| 3 | `node:fs` sync subset: `readFileSync`, `writeFileSync`, `existsSync`, `statSync`, `readdirSync`, `mkdirSync`, `realpathSync`, `rmSync` | Rust | tsc and prettier read files this way (G) |
| 3 | `node:os`: `EOL`, `platform()`, `homedir()`, `tmpdir()`, `cpus().length`, `arch()` | Rust | small |
| 4 | `node:util` (`format`, `inspect`, `promisify`, `inherits`, `types`), `node:assert`, `node:url` (`fileURLToPath`, `pathToFileURL`), `node:buffer`, `fs.promises` and async `fs` on a thread pool with the tokio reactor | Rust + JS | next by use |
| later | `vm` (M: realms are built, 07:37), `worker_threads`, the web API set (07:23), CDP | | M4 scope (09:126) |

Rules: (1) Rust first: a host function costs no compile at start. JS only where user code needs JS behaviour. (2) Every built-in is made at first use (`require`, `import`, or a first read of a lazy global), never at start. (3) Embedded JS is `include_str!` text; the A1 snapshot and code cache take it over later (07 §3).

---

## 9. The `ep9 -e 0` cold-start measure

Gate text (M: 09:129; 07:165): "`ep9 -e 0` cold start ≤ 1.0x `node -e 0` (est.)", JIT mode, at M4 exit. STARTUP-SET holds `ep9 -e 0` (M: `docs/plan/10-quality.md:100`). In these 14 days the number is a report (RT-D11).

| Item | Form | Mark |
|---|---|---|
| Subjects | A = `ep9 -e 0` (the CLI as built: the engine floor). B = `ep9rt -e 0` (the runtime). N = `node -e 0`, node 24.22.1 | M: the node pin, `ci.yml:320` |
| Equal builds | A and B are release builds with the same profile: fat LTO, 1 codegen unit, `panic = "abort"`. A comes from the root workspace, B from the own workspace with the profile copy (RT-D2). The job runs `rt-lock-eq.sh` first; if the profile or a package version differs, the report is VOID and prints no ratio. Also equal: the rustflags (`.cargo/config.toml` reaches both workspaces) and the features (rule A-3) | M: `Cargo.toml:87-97`; `.cargo/config.toml:1`. D: with unequal profiles, B - A reads the profile and not the runtime (fix RT-1) |
| Counter 1 | instructions per run with `ep9-bench` (M: `tools/bench/README.md:8`); A is already the perf CI row `startup` (M: `tools/bench/startup/README.md:54`) | M |
| Counter 2 | wall time: 201 paired rounds, the order alternates, `EP9_HASH_SEED=1`; the result is the median of the pair ratios B/N and A/N with a 95% interval. 5 warm-up runs come before round 1 | M: the form of `tools/bench/startup/README.md:33-35`, `:42`. G: the 5 warm-up runs (that file names none) |
| Counter 3 | peak RSS and page reclaims | M: same table, `:39-40` |
| Tool | `tools/bench/startup/cold.mjs` (new): runs the 3 subjects, prints one TSV row per subject and the 2 ratios | D |
| Phase trace | `EP9_RT_TRACE=startup` makes `ep9rt` print ns per phase to stderr: args, thread start, `Isolate::new_with`, bootstrap (globals), compile, run, loop, exit | D |
| Where | a VM check job on ep9-arm64 and on ep9-x64. Instructions are stable beside other jobs; the wall number is information until it runs alone on the VM | M: a timed job stays alone on its VM (RD:149) |
| Line for stage 3 | B - A ≤ 3.0 M instructions and B/N ≤ 1.0 by wall. The line is read only on equal builds (the row above) | G (a target, not a gate) |
| First read | by 2026-12-14: "1 run, 1 number" | M: D2:455 |

What can make B slower than A, and the rule against it (all G until measured): global install (rule: lazy, section 8 rule 2); a reactor (rule: none before the first async source, RT-D5); `process.env` (rule: read at first use); the isolate drop at exit (rule: `ep9rt` flushes stdio and calls `std::process::exit` after the `exit` event unless `--verify-heap` is set).

---

## 10. Files

```
 Cargo.toml                         exclude += "crates/ep9_rt"                                    S1
 crates/ep9_rt/
   Cargo.toml                       [workspace]; path deps on the 5 engine crates; [patch.crates-io] as the root (regress, icu_calendar, oxc_parser)
                                    [profile.release], [profile.dev-opt]: a copy of the root tables (Cargo.toml:87-104); edition, rust-version, publish, license written out
   Cargo.lock                       own; a subset of the root lock in S1
   README.md                        build and test commands; the stage table
   src/lib.rs                       the public API of section 4
   src/options.rs  src/error.rs
   src/runtime.rs                   Runtime: Isolate + Rc<Shared>; bootstrap; run_main
   src/state.rs                     the thread-local Shared (no JS value); rule G-5
   src/turn.rs                      the TurnHost impl: with_cx entry, the drain, rejections, the uncaught path
   src/keep.rs                      the keep table: ids in Rust, K in JS
   src/globals.rs                   timers, queueMicrotask, print, gc
   src/hooks.rs                     CompilerHooks (a copy of run.rs:380-411; ep9_cli does not change)
   src/loop_/mod.rs                 Loop, phases, alive()            ─┐
   src/loop_/timers.rs              the (due, seq) heap, ref/unref    │ no ep9_vm import
   src/loop_/reactor.rs             Reactor, ParkReactor, Waker       │
   src/loop_/clock.rs               Clock, MonotonicClock, TestClock ─┘
   src/module/mod.rs                Loader: the 3 VM hooks
   src/module/resolve.rs            Resolve, PathResolver (S1); NodeResolver (S2)
   src/module/format.rs  graph.rs  builtin.rs
   src/module/cjs.rs  package.rs    S2
   src/module/facade.rs             S3
   src/node/*.rs  src/node/lib/*.js S3, S4
   src/bin/ep9rt.rs                 the dev binary: -e, a file, --module, --gc-stress, --stack-size
   tests/loop_core.rs  tests/turn.rs  tests/modules.rs  tests/resolve.rs
   tests/e2e.rs  tests/e2e/**       programs + .out from node; tests/node_driver.mjs
 tools/bench/startup/cold.mjs       section 9
 .github/workflows/ci.yml           job `rt`
 .github/scripts/rt-lock-eq.sh      LOCK: every package of crates/ep9_rt/Cargo.lock that the root lock has ─► the same version and checksum
                                    PROFILE: the [profile] tables of crates/ep9_rt/Cargo.toml and of the root Cargo.toml are equal, key by key
                                    (python3 -I with tomllib, the form of tools/calprobe/lockcheck.py); one mutant self-test per check
 .github/scripts/dep-guards.sh      check 16 also reads crates/ep9_rt
```

---

## 11. The stages

```
 date (G)  12-01      12-02..12-04        12-05      12-06..12-09      12-10..12-14        after a gate read      after tag m2-exit (default)
 S0 design ■ (this file; check by 1 opus checker)
 S1 RT-SKEL            ████████████ PR ──► merged (RD:379)
 S2 RT-PKG                                 ██████████████ PR ─► merged
 S3 RT-NODE-A                                                  ████████████ PR ─► cold report 1 (D2:455)
 S4 RT-NODE-B                                                                      ─────────►
 S5 RT-HOOKS (on the list)                                                         HH-2, HH-1, HH-5 ... one PR each, in a window
 S6 RT-JOIN  (on the list)                                                                                 ██ root member; `ep9 run`
```

| Stage | Content | On the list? | Merge rule | Exit of the stage |
|---|---|---|---|---|
| **S1 RT-SKEL** | The own workspace with the profile copy; the loop core; timers, immediates, `queueMicrotask`; the turn and the drain; the keep table; the Loader with `PathResolver`, format by extension, the built-in id table, the host graph; `ep9rt`; the `rt` CI job; `cold.mjs` | **no** (section 3) | green CI + review (1 Codex adversarial round in the background, then only fixes of kind (a) and (b): RD:243) | a 3-module ESM graph runs; timers fire in node's order; `ep9rt -e 0` exits 0; the tests of 12.1 pass in debug and release |
| S2 RT-PKG | `NodeResolver` on `oxc_resolver` (R5-R11); the `package.json` scope and `type`; the CJS loader (7.3); `Entry::Auto`; the own lock gains crates (a list file names each; cargo-deny runs on the `ep9_rt` graph with the root `deny.toml`) | no | as S1 | the resolver fixtures equal node; a CJS graph with a cycle runs; ESM `import()` from CJS runs |
| S3 RT-NODE-A | the set of section 8 stage 3; lazy globals; the ESM text for CJS and built-ins (7.4); the exit events and the exit codes; a helper `ep9_frontend::detect` for R4 (outside `src/bytecodegen`, so off the list; D) | no | as S1 | each module's e2e group equals node; cold report 1 |
| S4 RT-NODE-B | the set of section 8 stage 4; the tokio reactor and a thread pool for `fs`; signals | no | as S1 | the event-order test with I/O equals node |
| **S5 RT-HOOKS** | HH-2, HH-1, HH-5, HH-3, HH-4, HH-6: one small PR each in `crates/ep9_vm`, with an H20 part-2 change-log row and ABI tests; then `ep9_rt` moves to the hook (off the list) | **yes** (`crates/ep9_vm`) | only in the window after a gate read and before the next car's base is cut; the R-C job shows 0 changed handlers; never while a candidate is frozen; else it is a car (RD:148) | the hook's tests; `h20-core.txt` has only added lines; KEEP-SYM is gone after HH-1 |
| **S6 RT-JOIN** | `ep9_rt` becomes a root member (remove the `exclude` entry, the own `[workspace]`, the own lock, the profile copy and `rt-lock-eq.sh`); `ep9_cli` gets `ep9 run` through `ep9_rt`; dep-guards checks 5, 9 and 12 read the new graph (M: `dep-guards.sh:144`, `:161`, `:192`) | **yes** (`Cargo.lock`; the `ep9` binary changes) | default: after the tag `m2-exit`. Before it only in a window, with R-C 0 changed handlers, the perf CI `startup` row within budget, and a gate read after it. The default path `ep9 file.js` keeps its present code until M2 exits | the root CI is green on 4 targets |

Why S5 and S6 are apart from S1-S4 (D): they are the only stages that can move a gate cell. S1-S4 cannot: they change no file that the `ep9` binary is built from, except `ep9_frontend::detect` in S3, which `ep9` does not call (LTO drops it; G until the R-C job of the next car confirms 0 effect).

People (M: RD:235): 1 architect (this file), then 2 implementers and 1 checker (opus) after car 1 merges. Split for S1: implementer A = `loop_/`, `turn.rs`, `keep.rs`, `globals.rs`; implementer B = `module/`, `ep9rt`, the CI job, `cold.mjs`. They share only `runtime.rs` and `state.rs`; A owns both files.

---

## 12. Tests and VM check jobs

### 12.1 Tests of each stage

| ID | Test | Stage |
|---|---|---|
| T1.1 | Loop core, no VM (a recording `TurnHost`, `TestClock`): (a) order by (due, seq); (b) equal due keeps start order; (c) a timer set in a callback runs in a later iteration; (d) clear in a callback; (e) interval reschedule; (f) an unref'd timer does not keep the loop alive; (g) immediates run in CHECK, and one queued in CHECK runs in the next iteration; (h) `Once` and `NoWait`; (i) a completion posted from another thread wakes POLL; (j) 10,000 random timers equal a sorted model | S1 |
| T1.2 | Turn, with the VM: (a) nextTick-list entries run before promise jobs after a callback; (b) a job that throws does not lose the jobs behind it; (c) an unhandled rejection gives status 1; (d) the keep table is empty after the run; (e) the ESM-entry order of 5.1; (f) 10,000 timers with closures under `--gc-stress`; (g) the keep table is untrusted (G-9): one program each for `K.ticks = 1`, `K.ticks = [42]`, `K.ticks = [[42]]`, `K.cb = null`, `K.cb[id] = "x"` and `delete K.cb[id]` for a live timer, and `Object.freeze(K.ticks)`. Each one runs through the `ep9rt` binary and must end with status 1 and a `TypeError` on stderr. Status 70 (the panic hook) or a signal fails the test | S1 |
| T1.3 | Modules: (a) a 3-module ESM graph and a cycle; (b) JSON and text imports (the 3 tests of run.rs:545-612, copied; `ep9_cli` does not change); (c) `import()` from a timer callback (the hooks live in every turn); (d) a top-level await that a timer settles; (e) `import("./x.json", { with: { type: "json" } })` and a `type: "text"` import, each in a timer callback and in a promise job of a later turn (fix RT-2: the 3-hook host lives in every turn; the CLI has this test for its one run, run.rs:545-546) | S1 |
| T1.4 | Resolver: fixtures for R1-R4 and the error texts | S1 |
| T1.5 | e2e: `tests/e2e/**/*.js|.mjs` + `.out`; each program runs plain and with `--gc-stress`; `expected_outputs_match_node` runs every program in node 24.22.1 through `node_driver.mjs` | S1 |
| T1.6 | Differential: every program of `crates/ep9_cli/tests/e2e` (150 or more, M: e2e.rs:24) prints the same stdout and status through `ep9rt` | S1 |
| T1.7 | `ep9rt -e 0`: status 0, no output, the phase trace has every phase | S1 |
| T2.x | Resolver fixtures for R5-R11 with results written by a node script; CJS: cache identity, a cycle, `module.exports` replaced, JSON, `__filename`, `require.main`, a top-level `return`, a hashbang, a BOM, G-5 (the nested test) | S2 |
| T3.x | One e2e group per module against node; exit codes; the event-order program (nextTick, promise, timeout, immediate) | S3 |
| T5.x | Per hook: ABI tests in `ep9_vm`, GC stress, the H20 core golden (M: H20:141), R-C | S5 |
| All | Every test passes in the release profile too; no test compares feedback facts across a GC | all (the project's release-profile rule) |

### 12.2 CI and VM check jobs

GitHub CI is the gate. The Mac runs only `cargo check` and `cargo fmt` for this lane; the RT implementers have no compile slot and send VM check jobs (M: RD:235, RD:243).

| Job | Where | What the job script runs | Stage |
|---|---|---|---|
| CI `rt` (new job, 4 targets) | GitHub | with `--manifest-path crates/ep9_rt/Cargo.toml --locked`: fmt check, clippy `-D warnings`, test (debug), test `--release`, test `--no-default-features`; `rt-lock-eq.sh` (the lock and the profile copy); `cargo xtask gc-lint crates/ep9_rt/src`; the `loop_/` grep (no `ep9_vm`); the host grep (0 hits of `with_module_host` in `crates/ep9_rt/src`); the off-list diff of section 3 | S1 |
| VC-RT-1 `rt-test` | ep9-arm64, ep9-x64 | input: a pushed sha and a test filter. `scripts/sync-regress.sh`, `sync-icu4x.sh`, `sync-oxc.sh` (M: `Cargo.toml:106-122`), then `cargo test` debug and release for `crates/ep9_rt`; `CARGO_TARGET_DIR` = one shared dir per VM (disk) | S1 |
| VC-RT-2 `rt-gc` | ep9-arm64 | the e2e and turn tests with GC stress, release | S1 |
| VC-RT-3 `rt-node` | ep9-arm64 | `expected_outputs_match_node` with node 24.22.1; with `BLESS=1` it writes the `.out` files and prints the diff | S1 |
| VC-RT-4 `rt-cold` | ep9-arm64, ep9-x64 | `rt-lock-eq.sh` first (a FAIL makes the report VOID); release builds of `ep9` (root workspace) and `ep9rt` (own workspace, the copied profile); `cold.mjs`; `ep9-bench` instruction counts; the phase trace; test T1.2 (g) on this `ep9rt` (the abort build) | S1 (A and B), S3 (report 1) |
| VC-RT-5 `rt-deny` | either | cargo-deny on the `ep9_rt` graph with the root `deny.toml` | S2 |
| VC-RT-6 `rt-rc` | ep9-x64 | the R-C job (the disasm diff of the 596 `ep9h__` handlers, RD:155) on base and head | S5, S6 |

The queue rule (M: RD:149): the orchestrator runs the scripts; no RT job runs on a VM beside a timed job until BESIDE-AA reads PASS.

---

## 13. Risks and things not verified

| # | Item | Mark | What holds it |
|---|---|---|---|
| 1 | No command ran. The claim "the public API is enough for S1-S4" is from reading signatures | D | S1 day 1: a 50-line probe of the turn (callback, tick list, checkpoint, keep table) before the rest |
| 2 | The `oxc_resolver` 11.24.3 API and its dependency list | G | first task of S2; the `Resolve` trait keeps the choice local |
| 3 | Every node rule in 5.2, 5.3, 7.2, 7.3 | G | tests whose expected output node writes (RT-D10) |
| 4 | KEEP-SYM: `K` is reachable from user code | D | HH-1; the node/test subset does not run before S5. Until then rule G-9 and test T1.2 (g): a bad `K` value throws and never panics |
| 5 | The join can move handler bytes under fat LTO | G | S6 default is after `m2-exit`; else R-C and a gate read |
| 6 | The own lock or the profile copy drifts from the root (DEPS-BUMP-3 is due 2026-12-08: RD §8) | D | `rt-lock-eq.sh` in CI (lock and profile); the bump PR updates both locks; a root profile change updates both manifests |
| 7 | `Cx::run_module` drains promise jobs itself; node's order for an ESM entry is taken as equal | G | T1.2-e |
| 8 | The `ep9` facade crate (07:148) does not exist; `ep9_rt` imports the 5 engine crates | M | rule A-2; the facade is a question for the join, not for S1 |
| 9 | The lane pauses third in the token pause order (L7, L4, L5, L6, L3) | M: RD:247 | S1 is small on purpose; each stage ends in a merged PR |
| 10 | Node 24.22.1 on the 2 VMs was not checked | G | the first VC-RT-3 run prints `node --version` |
| 11 | A test build can keep unwind for the crates under test when the profile says abort, so `cargo test --release` may not show the abort form of `ep9rt` | G (a cargo rule; no local file holds it). M: the root comment says test harnesses keep unwinding (`Cargo.toml:95-96`) | VC-RT-4 runs T1.2 (g) on the `ep9rt` of `cargo build --release`; the panic hook gives status 70 in both forms (run.rs:413-416), so the test result does not depend on the form |
| 12 | `MAX_ADR` was 37 in the base (`tools/xtask/src/adr_lint.rs:55`, `tools/xtask/src/exit/records.rs:66`). The xtask PR `m2m16/l0-adr-max` (`S/m1m6/decisions.md:2373`; head ab1ea817) removes it: the ADR ids come from the files (`exit::adr::adr_ids`), so an id after H37 is good only when its file `docs/adr/H<nn>-*.md` is in the tree (re-check fix RT-R2) | M for the 2 base cites and for ab1ea817 | section 14, filing list items 1, 4 and 6 |

## 14. Why one ADR draft, and what the orchestrator must log

- **Why an ADR.** Three rules of this design are in no H row: the turn rule (RT-D6: only the loop starts a checkpoint; the drain order), the hold rule (RT-D7, G-1, G-2) and the hook list HH with its merge rule. H10, H20, H22 and H23 cover the types and the scopes, and they stay as they are; none says who drains the queue or which hooks the runtime may ask for. `ep9_node`, workers, the inspector and Node-API (M6) will all depend on these rules, and each HH row is a change on the switch path list, so the lanes need one fixed list to plan the gate windows. The draft is `adr-draft.md`, in the TEMPLATE form; it changes no frozen or accepted text.
- **Number and status (orchestrator decisions; M: `S/m1m6/decisions.md:2376`, M6-ORCH-1972 items 2 and 3).** The text stays an ADR, so it has its own number: **H40**, after H38 (T1) and H39 (the x86 TS root cause). Planned file: `docs/adr/H40-runtime-host-contract.md`. The status word is **Draft**: the lint knows only Draft, Not started, Accepted and Frozen (M: `tools/xtask/src/exit/records.rs:690`), and a Status line that starts with another word is a finding (`:709-713`). If the orchestrator makes it a plain design note instead, it takes no number and items 1-6 below fall away.
- **The filing list (the orchestrator's PR; each cite is M; the tools/xtask lines are those of the base f6acf74d).** (1) None: the xtask PR `m2m16/l0-adr-max` (head ab1ea817) removes `MAX_ADR`, and the ADR ids come from the files `docs/adr/H<nn>-<slug>.md`, so the PR does it (re-check fix RT-R2). (2) A 02 §6 row H40 (`docs/plan/02-architecture.md:152`, after row H37 at `:194`): `docs/adr/README.md:3` gives one ADR to each H row of 02 §6, and an ADR copies its plan row (`README.md:14`). The proposed row is below. (3) A README §5 row H40 after `README.md:168`, with rows H38 and H39 before it: the index must hold one row per id, in order (`adr_lint.rs:16`). (4) The Counts line (`README.md:170`): Draft +1 for H40. After ADR-MAX an id after H37 must have its file (only H1-H37 can be Not started with no file), so H38 and H39 go in with their files, each Draft +1 (RT-R2). (5) The words "H1-H37" (`README.md:3`, `:126`; `02-architecture.md:152`). `README.md:126` and `02-architecture.md:152` are section headings: 41 + 2 links point to their anchors `#6-hard-to-change-decisions-h1-h37` and `#5-index-of-h1-h37`, so both headings keep their text; the change goes in body text only, or as explicit anchors (re-check fix RT-R1). (6) The Crates row of H40 names `ep9_rt` in code marks, so `crates/ep9_rt/` becomes an H-row crate: from that merge on, every commit that touches it needs an `ADR:` trailer (`adr_lint.rs:20-26`, `:241-248`), and `ADR: H40` is good once the H40 file is in the tree (RT-R2). The RT implementers write `ADR: H40` on each `crates/ep9_rt` commit from the first one (D: the lint reads the range `<rev>..HEAD` with the Crates rows of the work tree, `adr_lint.rs:513-522`, so a commit from before the filing is read again after it; a commit that touches no H-row crate is not read, `:546-548`).
- **Proposed 02 §6 row** (the columns of `02-architecture.md:156`): `| H40 | Runtime host contract | One loop per isolate thread. Only the loop starts a microtask checkpoint; after each callback: the nextTick list, then the checkpoint, until both are empty. Runtime Rust state holds no Local and no Value: a Global, or one JS keep table with u32 ids until Global is in the ABI. The runtime reaches the VM through the public H20 ABI and a named hook list (HH-1 to HH-9); a hook is an append with 0 changed interpreter handlers | ep9_node, workers, the inspector and Node-API build on the turn and hold rules; each hook is a switch-path change that needs a gate window | [P07]; [H20]; [H10] | Rules: the ep9_rt stage 1 merge; hook list: before the first hook PR | Lane L5 design 2026-11-30 | N |`
- **Why not more.** The crate API, the resolver rules and the `node:*` set are ordinary design inside one crate with no frozen format; they change by PR.
- **Rows for the decisions log** (form v2, one row each, at most 1,500 B): RT-D1 (name), RT-D2 + RT-D4 (own workspace; the `ep9` binary stays), RT-D3 (no VM change in S1-S4), RT-D5 (a reading of 07:18, logged with the word "reading": own phase code, tokio as the reactor from S4, inside M4), RT-D7 (keep table, KEEP-SYM debt), RT-D9 (resolver), RT-D11 (cold start is a report), the HH order (HH-2 first).
- **Plan text.** 08:87-88 and 08:104 name `ep9_runtime`; one docs line there names `ep9_rt` when S1 merges (a clarify).
