# H40: Runtime host contract

<!--
Lane L5 (RT) draft of 2026-11-30, in the form of docs/adr/TEMPLATE.md; fix round of 2026-11-30 (lanes/check-rt-kset.md RT-2, RT-4,
RT-5, RT-6). File: docs/adr/H40-runtime-host-contract.md, filed 2026-12-01 by the records lane (DL M16-ADR-FILE) with the re-check fixes
RT-R1 and RT-R2. It changes no text of H01-H37. The lane design is in R31 (docs/research/artifacts/31-m2-month16-lanes/rt/design.md).
Number: H40, after H38 (T1) and H39 (the x86 TS root cause). It has its own number only because it stays an ADR. Status word: Draft.
Both are orchestrator decisions (M: S/m1m6/decisions.md:2376, M6-ORCH-1972 items 2 and 3). The lint knows 4 status words: Draft,
Not started, Accepted, Frozen (M: tools/xtask/src/exit/records.rs:665 at ab1ea817); a Status line that starts with "Proposed" is a finding (:698).
Plan row: docs/adr/README.md:3 gives one ADR to each H row of 02 §6, and the template says "Copy the decision from the plan. Do not add design"
(docs/adr/TEMPLATE.md:7). The plan has rows 1-2 of the Decision (07:18-19) and names the hooks (07:36-48). Rows 3-5 are new design from
lanes/rt/design.md: they fill a plan gap (docs/adr/README.md:15). So the filing PR adds the 02 §6 row H40 that holds them (H40-Q6; the row
text is in design.md §14; the filing wrote it as a dated note on line 154 of docs/plan/02-architecture.md, so that no line of 02 moves).
The filing list (the 02 §6 row, the README §5 rows and the Counts line, the ADR trailer for crates/ep9_rt) is in design.md §14 too.
MAX_ADR is gone (RT-R2): after the xtask PR m2m16/l0-adr-max (ab1ea817) the ADR ids come from the files docs/adr/H<nn>-<slug>.md, so the
filing needs no tool change, and `ADR: H40` is good once this file is in the tree. The headings with "H1-H37" and their anchors stay (RT-R1).
Crates row: the ADR lint reads each backticked `ep9_<name>` of that row as crates/ep9_<name>/ (tools/xtask/src/adr_lint.rs:234-241).
So the plan name of the crate has no code marks there. The tools/xtask cites name the lines at ab1ea817.
Paths with no prefix are in the ep9 tree m2/wt/m16-base at f6acf74d06727699a3b9a90eda1cb0361914aca2 (M: git rev-parse HEAD).
`E:` is the local clone root of V8, QuickJS and WebKit (not in the repo). `S/` is the orchestrator scratch root (not in the repo).
A cite with no mark is M (read in the file).
-->

| Field | Value |
|---|---|
| Status | Draft (2026-11-30): written by lane L5 from its design (stage 1 code in `crates/ep9_rt` since the RT-SKEL merge; stage 2 in the RT-S2 PR). The number H40 and the word Draft are orchestrator decisions (M6-ORCH-1972). Next: Accepted, by the review record of README §3.1 in the `## Review record` section below (the RT-S2 PR carries it: row RT-CALLS, H40-ACCEPT) |
| Fix by | Decision rows 1-4: the stage 1 merge of `ep9_rt` (aim 2026-12-05). The hook list: before the first HH PR |
| Freeze point | By part (the README §3.4 form): Decision rows 1-4 at M4 exit; the hook list is append-only with no close point (the H20 part-2 form) |
| Origin | Lane L5 design (`lanes/rt/design.md` §5, §6); plan rows 07 §1 "Event loop", "Job order", 07 §2, 07 §5 (C12); plan status N (new row: the filing PR adds the 02 §6 row H40, H40-Q6) |
| Crates | `ep9_rt` (new; the plan row ep9_runtime of 08:87; an own workspace until the join); `ep9_vm` (`abi`, `isolate.rs`, `module.rs`, `host.rs`: the hook points) |
| Owner (plan role) | Runtime lead; the VM lead for each hook in `ep9_vm` |
| Validated by | `ep9_rt` tests T1.1-T1.3, with T1.2 (g) and T1.3 (e) (design §12.1); the `rt` CI job; per hook: its ABI tests, the H20 core golden and the R-C job |
| Plan sources | `docs/plan/07-runtime.md` §1, §2, §5; `docs/plan/02-architecture.md` C12 (line 278); `docs/plan/13-execution-modes.md` §1.1 (M-R1, M-R8) |

## Context

- The runtime needs an event loop on top of the VM. The VM has a job queue and a microtask checkpoint; it has no tasks, no timers and no loop (`crates/ep9_cli/src/run.rs:166-175` runs one script and one checkpoint).
- H10, H20, H22 and H23 fix the types and the scopes: `Local` is stack-only (H20 R2), `Global<T>` is the precise root of the runtime (H10), an isolate stays on its thread (H22), an interrupt callback runs no JS (H23). No row says who drains the job queue, how the runtime keeps a JS value across turns, or which host hooks the runtime may ask the VM for.
- Every missing hook is a change in `crates/ep9_vm`, which is on the switch path list (DL M16-PRE-SWITCH). The lanes need one fixed list to plan the merge windows of redesign D-7.
- Depends on: H10, H20, H22, H23; C12; D4 (node depth), D14 (isolate per thread). Depended on by: `ep9_node`, workers, the inspector, Node-API (M6), A1 (the code-cache key comes from the loader).
- Goals: G-level items of M4 exit (09:129-132). Non-goal N1: no stable embedding API; this contract is internal.

## Decision

1. **Job order (plan, 07:19).** After every callback from the loop: the nextTick list, then promise jobs, then ClearKeptObjects, then FinalizationRegistry cleanup. The last 3 steps are one VM call, `Cx::perform_microtask_checkpoint`.
2. **Loop (plan, 07:18).** The event loop is tokio 1.54.0, one current-thread runtime per isolate thread, with the Node phases: timers (own heap, Node order), poll (I/O completions into a ready queue), check, close. *A lane reading, not plan text (H40-Q5):* the phase code is own Rust code, and tokio becomes the reactor of the poll phase at the first async I/O source (lane stage 4, inside M4). [2026-12-16, DL RT-NET-DEPS (MVP item W4-2), on this line so no line moves: built. The pin is tokio =1.54.2 (the newest 1.54 patch of the plan's 1.54.0) with the features net, rt and time and no other. The first async I/O source is the first listen: crates/ep9_rt/src/loop_/reactor.rs makes the current-thread runtime then, and a run with no listen makes none. The sockets are in crates/ep9_rt/src/net/, which names no ep9_vm type. Lane rule A-2 (rt-guards DEPS) reads: the 5 engine crates, ep9_url, oxc_resolver =11.24.3, tokio =1.54.2 with that feature list; item W4-3 adds ep9_http (path).]
3. **Turn rule (new).** A turn is one callback, then the drain of row 1, repeated until the nextTick list and the job queue are both empty. Only the loop starts a checkpoint. A host function never does. Every turn runs inside the 3-hook module host (`Cx::with_module_text_host`), so `import()` of a JS, JSON or text module works in every callback and job.
4. **Hold rule (new).** Rust state of the runtime holds no `Local` and no `Value`. A JS value that lives across turns is in a `Global<T>`; until `Global<T>` is in the ABI it is in one JS object (the keep table) and Rust holds a `u32` id. User code can reach the keep table, so Rust reads it as untrusted data.
5. **Hook list (new).** The runtime reaches the VM only through the public ABI of H20 and the hooks below. A new hook is an append: a new entry point, never a changed signature. Each hook PR shows 0 changed interpreter handlers.

```
 ep9_rt ──────────────────────────────────────────────► ep9_vm
   Isolate::new_with, with_cx; Cx::with_module_text_host   (built)
   Cx: call, get, set, enqueue_job, checkpoint, closures   (built)
   TerminateHandle, InterruptHandle                        (built)
   HH-1 Global<T> / weak    HH-2 import.meta hook    HH-3 synthetic modules
   HH-4 module namespace    HH-5 compile_function with a file name
   HH-6 async-waiter wake   HH-7 external memory    HH-8 host data slot    HH-9 module errors with a code
 ep9_vm ──────────────────────────────────────────────► ep9_rt
   HostFn (no captured state), module hooks (no Cx), CompilerHooks, rejection tracker, compile-strings hook
```

## Rules

| Rule | Check | From |
|---|---|---|
| 1. Only the loop calls `perform_microtask_checkpoint` | one call site in `crates/ep9_rt/src/turn.rs` (grep in CI); the VM throws when a JS frame is on the stack (`crates/ep9_vm/src/abi/jobs.rs:216-218`) | stage 1 |
| 2. After each callback the nextTick list runs before promise jobs. A throw from a callback, a tick or a job with no `uncaughtException` listener ends the run with status 1: the runtime sets `process.exitCode` to 1 before the `exit` event, and the status is the low 8 bits of `process.exitCode` after that event, so an `exit` listener can change it (node's form); in the `--script` entry turn and for a termination from another thread the status is 1. No tick, job or callback behind it runs (node's form). From stage 3 a listener catches it and the jobs behind it still run | `ep9_rt` tests T1.2 (a), (b); e2e twins `turn/job_throw_ends_the_run.js`, `turn/callback_throw_ends_the_run.js`, `node/exit_code_after_uncaught.js`, `node/exit_code_after_rejection.js`; the code `crates/ep9_rt/src/turn.rs:205-237` (`failed`, `error_status`); expected output from node 24.22.1 | stage 1; the listener: stage 3 |
| 3. No `Local`, `Args`, `Rest` or `Value` in `ep9_rt` heap memory, statics or thread-locals | `cargo xtask gc-lint crates/ep9_rt/src`; the debug on-stack check of `Local` | stage 1 |
| 4. The callback slots of the keep table (`K.cb`, `K.ticks`) are empty when the loop ends. The require cache (`K.cjs`, node's `require.cache`) lives as long as the runtime | test T1.2 (d) | stage 1; the cache: stage 2 |
| 5. One runtime per thread; other threads use only `Waker`, `TerminateHandle`, `InterruptHandle` | unit test; `Isolate` is not `Send` (compiler) | stage 1 |
| 6. `ep9_rt` reads no mode name; it passes an `ExecOptions` value to `Isolate::new_with` | grep row in the `rt` job (the M-R1 form, 13:73) | stage 1 |
| 7. A hook PR adds entry points only; `crates/ep9_vm/tests/golden/h20-core.txt` gets added lines only | `tests/h20_core.rs` | each HH PR |
| 8. A hook PR changes 0 of the `ep9h__` handlers and merges only in a window after a gate read | the R-C job (redesign §3.1) | each HH PR |
| 9. Every Rust read of the keep table tests the value before use. A wrong type or a missing entry throws a `TypeError`; it never panics (a release build aborts on a panic) | `ep9_rt` test T1.2 (g): programs that overwrite `K.ticks` and `K.cb` end with status 1, never 70 and never a signal | stage 1, until HH-1 |
| 10. Every turn sets the 3-hook module host. `ep9_rt` never calls the 2-hook `Isolate::with_module_host`, which sets no text hook (`crates/ep9_vm/src/isolate.rs:508`) | grep in the `rt` job (0 hits); test T1.3 (e): a JSON and a text `import()` in a timer callback and in a later job | stage 1 |
| 11. An `Atomics.waitAsync` waiter does not keep the loop alive (node's form: node exits with a waiter pending). While something else keeps the loop alive, the poll phase waits at most 5 ms while a waiter is pending, then runs a drain turn, so a waiter that a notify ended resolves. HH-6 (a wake) can replace the 5 ms wait | `ep9_rt` loop tests `a_waiter_alone_does_not_keep_the_loop_alive`, `waiters_get_a_drain_turn_per_slice_while_a_timer_keeps_the_loop_alive`; turn test `r3_a_waiter_does_not_keep_the_run_alive`; e2e twins `turn/waiter_does_not_keep_the_run_alive.js`, `turn/waiter_notified_by_a_timer.js` against node 24.22.1 | stage 2 |

## Consequences

- **Gains.** The runtime starts with 0 lines changed in `ep9_vm` (stages 1-4 of the lane). Each later VM change is small, named and planned into a gate window. T1 and T2 see host functions only through the host-call stub of H20; this row adds no tier demand.
- **Costs.** Until HH-1 the keep table is reachable from user code through `Symbol.for("ep9.rt")` (debt KEEP-SYM); rule 9 holds the crash risk until then. Until HH-2 `import.meta.url` is `undefined`. Until HH-3 a CJS or built-in module under `import` has copied bindings, not live ones. Until HH-5 the CJS wrapper moves the columns of line 1.
- **Follow-ups.** H20 gets one part-2 change-log row per hook. H10 gets a clarify row when `Global<T>` is built in `ep9_vm`. 08-repo names `ep9_rt`.

## Evidence

| Tag | Claim used here | Link |
|---|---|---|
| [P07] | The loop phases and the job order | `docs/plan/07-runtime.md:18-19` |
| [P07] | The host hooks the runtime needs, and which are built | `docs/plan/07-runtime.md:36-48` |
| [H20] | `Local` is stack-only (R2); part 2 takes appends as a fill; `IsolateConfig` and its pub fields are in the core | `docs/adr/H20-builtin-abi.md:128`, `:89`, `:88` |
| [H10] | `Global<T>` is the precise root of the embedder and the runtime | `docs/adr/H10-rooting.md:23`, `:32` |
| [code] | The checkpoint runs promise jobs, ClearKeptObjects and FinalizationRegistry cleanup; a throwing job leaves the rest queued | `crates/ep9_vm/src/abi/jobs.rs:200`, `:210-211` |
| [code] | `ep9_vm` exports no `Global` type; `ep9_heap` has the handle table | `crates/ep9_vm/src/lib.rs:147-173`; `crates/ep9_heap/src/heap.rs:1294` |
| [code] | `import.meta` has no host hook | `crates/ep9_vm/src/module.rs:322-333` |
| [code] | The 2-hook module host sets `text: None`; then a JSON import throws the not-implemented `Error` and a text import a `TypeError`. The 3-hook form exists, and the CLI uses it | `crates/ep9_vm/src/isolate.rs:508`, `:1012-1013`, `:1040-1054`; `crates/ep9_cli/src/run.rs:272-275` |
| [V8] | The embedder picks the checkpoint policy; `Global`, synthetic modules and `CompileFunction` are embedder API | `E:v8/include/v8-microtask.h:28`; `E:v8/include/v8-persistent-handle.h:353`; `E:v8/include/v8-script.h:371`, `:983` |
| [QJS] | The shell loop: run all jobs, check rejections, poll | `E:quickjs/quickjs-libc.c:4395-4416` |
| [JSC] | The shell gives resolve, fetch and import-meta hooks | `E:webkit/Source/JavaScriptCore/jsc.cpp:1040-1042` |

## Validation

- Stage 1 of the lane: tests T1.1-T1.3 in debug and release, plain and with GC stress; the `rt` CI job on 4 targets. T1.2 (g) runs on the release binary too (the abort build).
- Stage 2 of the lane: the T2 tests (resolver fixtures R4-R11, the CommonJS loader, rule 11) and the e2e groups `cjs`, `packages`, `typemod` and the rule 11 twins, each `.out` checked against node 24.22.1, in debug and release.
- Each hook: ABI tests in `ep9_vm`, GC stress, the H20 core golden, the R-C job with 0 changed handlers.
- No spike. No speed gate reads this row; the M4 cold-start gate (09:129) reads the runtime as a whole.

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H40-Q1 | The form of `Global<T>`: how drop reaches the heap of an isolate that is not `Send` | HH-1 | an index plus a shared handle to the table; drop on another thread is a compile error |
| H40-Q2 | CLOSED (2026-11-30). Is `IsolateConfig` (a pub struct with pub fields) part of the frozen H20 core, so that a new hook must be a setter method? Answer: yes. The H20 core holds "the types that the entry points name, to the end, with their public fields, variants, methods and trait impls", and it names "`IsolateConfig` and its pub fields" (`docs/adr/H20-builtin-abi.md:88`). So a hook is never a new `IsolateConfig` field. It is a new entry point, as `Isolate::set_compile_strings_hook` (`crates/ep9_vm/src/host.rs:109`), and the core golden takes it as an added line (`H20-builtin-abi.md:89`, `:141`). D: part 2 names "the `Cx` method list"; a new `Isolate` setter follows the same append rule by the precedent above | HH-2 | closed: a setter |
| H40-Q3 | Does the runtime call `ep9_vm` or the `ep9` facade (C12)? The facade crate does not exist | the join of `ep9_rt` into `ep9` | `ep9_vm` public items until the facade exists |
| H40-Q4 | The timer order on equal due times against node | stage 3 | by start order; tests read node |
| H40-Q5 | CLOSED (2026-12-03). 07:18 says the event loop is "tokio 1.54.0, one current-thread runtime per isolate thread". Is own phase code, with tokio as the poll reactor only from the first async I/O source, inside that plan row? Answer (decisions-log row H40-Q5): yes, as a plan reading, not plan text. The phase code (timers, poll, check, close) is own Rust code, and tokio becomes the reactor of the poll phase at the first async I/O source (lane stage 4, inside M4), so tokio is in the loop before the M4 exit. Stage 1 merges under this reading. If the reading is later refused, stage 1 changes one file (`crates/ep9_rt/src/loop_/reactor.rs`) [2026-12-16, DL RT-NET-DEPS: the reading is built (item W4-2): tokio is the POLL reactor from the first listen; with no listen the stage 1 condvar wait runs as before.] | the stage 1 merge | closed: yes, as a plan reading |
| H40-Q6 | Decision rows 3-5 are in no 02 §6 row (`docs/adr/README.md:3`, `:14-15`). Which plan row do they copy? | the filing of H40 | the filing PR adds the 02 §6 row H40 and the README §5 row (text and list: `lanes/rt/design.md` §14); until then rows 3-5 are the lane's proposal. **Filled 2026-12-01 by the filing:** the 02 §6 row H40 is a dated note on line 154 of `docs/plan/02-architecture.md` (a new table line would move the lines of 02 that doc 13 cites), and the README §5 row H40 is below the Counts line. The 02 §6 and README §5 headings keep "H1-H37" (RT-R1) |

## Reopens if

- A hook cannot be added as an append (it needs a changed signature in the frozen H20 core).
- The R-C job shows changed handlers for a hook PR 2 times; then the hooks ride as cars and the order is planned again.
- D4 changes (node depth), or the plan moves the job order of 07:19.

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2026-11-30 | draft | First text from the lane L5 design; not filed in `docs/adr/` | RT architect |
| 2026-11-30 | draft | Fix round (`lanes/check-rt-kset.md`): the number H40 and the status Draft (M6-ORCH-1972); Decision row 2 marks the tokio timing as a lane reading (RT-4; H40-Q5); the 3-hook module host in row 3, rule 10 and its evidence row (RT-2); untrusted keep-table reads in row 4 and rule 9 (RT-6); H40-Q2 closed with H20:88, H40-Q6 names the 02 §6 row (RT-5); the Crates row drops the code marks of the plan name ep9_runtime (the lint reads them) | RT architect |
| 2026-12-01 | draft | Filed in `docs/adr` by the records lane (DL M16-ADR-FILE), with the re-check fixes of 2026-11-30: RT-R1 (the headings with "H1-H37" and their anchors stay; the new rows go in body text and below the Counts line), RT-R2 (MAX_ADR is gone after ADR-MAX: the ids come from the files). The tools/xtask cites name their lines at ab1ea817; H40-Q6 is filled by the filing; the header names S/ and E: without host paths. No Decision or Rules row changed | records lane |
| 2026-12-01 | clarify | ADRLINE: the car 1 merge (AB1-CAR1, arm P) adds 1 line above the cited lines of `isolate.rs` and 2 lines above those of `lib.rs`, so the cites of rule 10 and of 2 [code] Evidence rows move with their lines: `isolate.rs` 507 -> 508, 1011-1012 -> 1012-1013, 1039-1053 -> 1040-1054; `lib.rs` 145-171 -> 147-173. Each cite names the same line text as before. No Decision or Rules text changed | car 1 merger |
| 2026-12-01 | clarify | Lane L5 stage 1 (RT-SKEL) is built: crates/ep9_rt (own workspace and lock, the root release and dev-opt profiles copied) with the loop core, the turn, the keep table, the Loader (PathResolver) and the dev binary ep9rt. The checks of rules 1, 3-6, 9 and 10, and of the first half of rule 2 (the nextTick list before promise jobs, checked against node 24.22.1), exist: the rt CI job (rt-guards.mjs, gc-lint of crates/ep9_rt/src, the clippy deny lines of keep.rs and turn.rs) and the tests T1.1-T1.7 in debug and release. The second half of rule 2 (a throwing job does not lose the jobs behind it) is not true in stage 1: a throwing job ends the run, as node does with no uncaughtException listener (test T1.2 (b)); the rule text is an orchestrator item. H40-Q5 stays open until its decisions-log row. No Decision or Rules text changed | RT implementer |
| 2026-12-03 | fill | H40-Q5 is closed by its decisions-log row H40-Q5 (yes, as a plan reading), the precondition of the stage 1 merge; the Open-questions cell holds the answer. The stage 1 merge (lane head 8934b3aa, with the 7 Codex round 1 fixes) is in the same line push (decisions-log row RT-MERGE). H40 stays Draft: rule 2 against test T1.2 (b) (S4) and the `Atomics.waitAsync` waiters (R3) are open owner calls. No Decision or Rules text changed | records agent |
| 2026-12-04 | rewrite | Rule 2 follows the code and node (RT call S4, row RT-CALLS): a throw from a callback, a tick or a job with no `uncaughtException` listener ends the run with status 1, and nothing behind it runs (test T1.2 (b) as is). The old second half ("a job that throws does not lose the jobs behind it") comes back in stage 3 as the listener form. H40 is Draft, so the author changes it (README §3.2); G8 does not count it | RT implementer (RT-S2) |
| 2026-12-04 | fill | Rule 11 (RT call R3, row RT-CALLS): an `Atomics.waitAsync` waiter does not keep the loop alive, as node; the 5 ms poll slice and its drain turn stay while something else keeps the loop alive. The stage 2 code (`loop_/mod.rs` `alive()`) and its tests are in the same PR | RT implementer (RT-S2) |
| 2026-12-04 | clarify | Rule 4 names the callback slots `K.cb` and `K.ticks`: the require cache `K.cjs` of stage 2 (node's `require.cache`) is not empty at the end, as in node. The check (test T1.2 (d)) reads the same 2 slots as before | RT implementer (RT-S2) |
| 2026-12-16 | rewrite | Rule 2 names the exitCode form (review record row 3, the gap of sort (b)): after an uncaught error or an unhandled rejection with no listener, the runtime sets `process.exitCode` to 1 before the `exit` event, and the status is the low 8 bits of `process.exitCode` after that event, so an `exit` listener can change it (node's form; e2e `node/exit_code_after_uncaught.js`, `node/exit_code_after_rejection.js`); the `--script` entry turn and a termination from another thread keep 1. The code is as it was at the review (`turn.rs` `failed`, `error_status`); no test changes. H40 is Draft, so the author changes it (README §3.2); G8 does not count it | RT implementer (RT-S5) |
| 2026-12-16 | fill | Decision row 2 and H40-Q5 get in-line notes: the tokio reactor of the POLL phase is built (MVP item W4-2, DL RT-NET-DEPS): tokio =1.54.2 with the features net, rt and time, one current-thread runtime made at the first listen in crates/ep9_rt/src/loop_/reactor.rs, the TCP sockets in crates/ep9_rt/src/net/. Lane rule A-2 (the list that rt-guards DEPS checks) adds tokio with that feature list. Rules 1-11 and their checks keep their results. H40 is Draft: the Author approves (README §3.2); G8 does not count it (no Frozen part) | M4 seat (W4-2 implementer) |
| 2026-12-17 | fill | The request turn is built (MVP item W4-4, DL SERVE-CUT-1): one `Task::Io` turn runs at most 16 pipelined requests of one connection; each request is one callback and its drain (rule 1); a handler that gave a promise gets its answer after that drain, if the promise is fulfilled, and then a second drain. The timer of the servers runs Rust only; when a stopped server has no connection left, it runs one turn that drops the JS record of that server. crates/ep9_rt/src/serve.rs keeps no JS value (rule 3); its JS record is `K.mods["ep9:serve"]`, read as untrusted data (rule 9). With `RuntimeOptions::port` the keep table also has `K.serveMain`. Lane rule A-2 adds the path dependency `ep9_http` (DL RT-NET-DEPS). rt-guards FORBID allows the fixed `unsafe` lines of one test file, crates/ep9_rt/tests/serve_alloc.rs (its counting allocator); `src/` has none. Rules 1-11 and their checks keep their results. H40 is Draft: the Author approves (README §3.2) | ARCH seat (W4-4 implementer) |

## Review record

The Accept record (README §3.1; row RT-CALLS, H40-ACCEPT: the RT-S2 PR carries the S4 and R3 text, and this record is its Accept record). Row 4 is the writer's data. Rows 1-3 were written on 2026-12-05 for the PR of stages 2 and 3 (one PR: the RT-S2 and RT-S3 branches) by agents that wrote none of the H40 text. Open: the run id of the `rt` CI job in row 4, and the Approval (the orchestrator, below).

| Part (README §3.1) | Who | Result | Ref |
|---|---|---|---|
| 1 Reviewer | records writer (the RT PR records, 2026-12-05; wrote none of the H40 text) | Decision rows 1-5 did not change. Rules 2, 4 and 11 agree with the plan rows (07:18-19: the job order stays) and with the 02 §6 H40 note (line 154); each cites its tests, and the tests exist at 101ad669. The kinds (README §3.3): rule 2 rewrite: confirmed (a Rules row changes). Rule 4 clarify: not confirmed: its Rules row narrows from the whole keep table to `K.cb` and `K.ticks`, and §3.3 makes a changed Rules row a rewrite. Rule 11 fill: not confirmed: H40 had no Open question on waiters, and the stage 1 test `a_termination_from_another_thread_ends_the_loop` changed its waiter-only program (a waiter alone now ends the run), so a test result changed. By §3.3 (author and reviewer disagree) rules 4 and 11 are rewrite. No effect on who approves (H40 is Draft: the Author for every kind, §3.2) and none on G8 (Draft, before the freeze point). The Change-log kind cells stay as the author wrote them; the orchestrator can correct them at the Accept | README §3.1 item 1; §3.3 |
| 2 Codex | the RT-S2 Codex round 1 and the RT-S3 Codex round 1 (Codex adversarial review; read only) | RT-S2 Codex round 1 (the diff b95769db..1231707c): 7 findings (3 high, 4 medium). The verifier sorted 4 as (b), fixed in 4b9f82c2: F2 (a `\\?\` path from `require.resolve` failed in `require`), F3 (the format came from a link's name, not its target), F4 dir part (an `import` of a directory with a `main` loaded a file), F6 (a resolver miss stayed cached). 3 as (c), routed: F1 (VM units are never freed: the ep9_vm owner), F5 (JSON import and require give 2 objects: HH-3), F7 (`lock-extra.txt` reachability: the stage 6 join); the F4 exports-probing part goes to oxc_resolver upstream. RT-S3 Codex round 1 (the diff 1231707c..d576de3c): 9 findings (6 high, 3 medium). The verifier sorted 8 as (a), fixed in 3ccda9e7: F1 `wx`/`ax` flags and `mode`, F2 non-boolean `recursive`, F3 relative fs paths and the runtime cwd, F4 write encodings and typed-array bytes, F5 jobs after a fatal exit event, F6 the exception monitor order, F7 a `createRequire` anchor and detection, F8 `process.exit(undefined)`. 1 as (c), routed: F9 (inspect lists every index key: stage 4 and the ep9_vm owner). F5 and F6 are on rule 2 (after a fatal error no job runs; the listener decides); both are fixed. No finding is on the H40 text. Codex did not read 4b9f82c2, the merge 469ad5ac, 15619a85, 3ccda9e7 or 101ad669: the recheck of each round read the fix commits up to 3ccda9e7 (both PASS); job rts3p1 and the push gate checked 101ad669 (2 fixture lines) | README §3.1 item 2 |
| 3 Verifier | the verifier and recheck agents of the 2 Codex rounds (read only; wrote none of the code); the H40 text check: records writer | The Codex findings: each verified through the code and against node 24.22.1 (the sorts in row 2). VM jobs on ep9-arm64, rc 0: rts2c1-1 and rts2c1-2 at 4b9f82c2; rts3c1-3 (the tree of 3ccda9e7) and rts3c1-4 at 3ccda9e7 ("node v24.22.1 agrees with all 74 expectations"); rts3k1 at 3ccda9e7. The H40 text against the code at 101ad669: rule 1, one `perform_microtask_checkpoint` call (`turn.rs`); rule 4, `d_the_keep_table_is_empty_after_the_run` reads `K.cb` and `K.ticks` as empty; rule 9, the keep.rs deny lints and the G-9 tests of the stage 2 and 3 slots; rule 10, no call of `with_module_host`; rule 11, `alive()` counts timers, immediates and pending ops only, `WAITER_SLICE` is 5 ms, the named tests and twins exist; Decision row 5, 0 changed files in `crates/ep9_vm`. One gap, sort (b) (stage 3 code that the rule 2 text does not say): after an uncaught error or an unhandled rejection with no listener, the runtime sets `process.exitCode` to 1 before the `exit` event, and the status is the low 8 bits of `process.exitCode` after that event, so an `exit` listener can change it (node's form; e2e `node/exit_code_after_uncaught.js`); the `--script` entry turn keeps 1. Rule 2 says "status 1". The fix is one rule 2 text row by the author, before the Accept; this record does not change the text. Notes, no change: the Status line names only stage 2; Validation names the stage 2 tests only | README §3.1 item 3 |
| 4 Data | RT implementer (RT-S2; wrote the rule 2, 4 and 11 text above) | At 3fabae9c (the RT-S2 code commit; VM check job rts2-1 on ep9-arm64, rc 0): `cargo fmt --check`; `cargo test` debug, `--release` and `--no-default-features` of `crates/ep9_rt`: 82 tests each (lib 38, cli 5, e2e 6, modules 16, turn 17), 0 failed; the e2e lines "node v24.22.1 agrees with all 36 expectations", "36 programs passed [plain]", "36 programs passed [gc-stress]", "340 ep9 CLI programs passed [plain]"; clippy `-D warnings` (default and jitless); rustdoc `-D warnings`; `cargo xtask gc-lint crates/ep9_rt/src`: 23 files, 0 findings; `rt-guards.mjs`: 13 of 13. Rule 2: T1.2 (b) and the twins `turn/job_throw_ends_the_run.js`, `turn/callback_throw_ends_the_run.js`. Rule 4: T1.2 (d). Rule 11: the loop tests `a_waiter_alone_does_not_keep_the_loop_alive`, `waiters_get_a_drain_turn_per_slice_while_a_timer_keeps_the_loop_alive`, the turn test `r3_a_waiter_does_not_keep_the_run_alive` and the twins `turn/waiter_does_not_keep_the_run_alive.js`, `turn/waiter_notified_by_a_timer.js`. No spike (Validation). Open: the `rt` CI job on 4 targets of the RT-S2 PR (its run id goes here) | README §3.1 item 4; H40 Validation ("No spike") |
| Approval | open (the orchestrator, README §3.2; it wrote none of the H40 text) | open | README §3.2 |
