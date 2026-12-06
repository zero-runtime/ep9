# M4 exit check (`cargo xtask m4-exit`)

- Items: docs/plan/09-milestones.md section 2.2, M4 exit 1-8; one column. An item's state is the worst state of its parts.
- Tree at commit `<HEAD>`.
- Parts: 16 in all; 2 PASS, 0 FAIL, 11 OPEN, 3 NOT-RUN. 12 parts have no producer yet; 8 of them have no reader either.
- Result: not every item is PASS: the M4 exit does not hold yet.

| # | M4 exit item | State | Parts |
|---|---|---|---|
| 1 | `ep9 -e 0` cold start <= 1.0x `node -e 0` | OPEN | 1 OPEN |
| 2 | Snapshot start >= 2x; warm tsc with code cache >= 1.5x | OPEN | 2a OPEN, 2b OPEN |
| 3 | tsc and prettier gates (07-runtime.md section 6) | OPEN | 3a OPEN, 3b OPEN |
| 4 | node/test subset >= 80%; WPT url and encoding >= 90% | OPEN | 4a OPEN, 4b OPEN |
| 5 | Scripted CDP session on the 4 targets; R18 probes for each tier | OPEN | 5a OPEN, 5b OPEN |
| 6 | 100k-deep JS recursion gives RangeError; the process stays alive | NOT-RUN | 6 NOT-RUN |
| 7 | P3 and P5 checked | NOT-RUN | 7 NOT-RUN |
| 8 | A1 gates (G13, invalidation tests); A1h (join, SP-HintPrecision, SP-RegionCoverage) | NOT-RUN | 8a OPEN, 8b OPEN, 8c PASS, 8d PASS, 8e NOT-RUN |

## Evidence

### 1. `ep9 -e 0` cold start <= 1.0x `node -e 0` (OPEN)

- 1 OPEN: expectations/startup-set.txt row `ep9-e-0` is TBD: no pinned input and no gate form yet
  - Line: `ep9 -e 0` cold start <= 1.0x `node -e 0` (est.)
  - Reads: row `ep9-e-0` of `expectations/startup-set.txt`
  - Producer: NOT BUILT: the gate run: a pinned STARTUP-SET row ep9-e-0 (form, host, runs) and a quiet-host run of `ep9 -e 0` and `node -e 0` after the RT S6 join (`ep9 run`). tools/bench/startup/cold.mjs makes a report, not a gate (its header)

### 2. Snapshot start >= 2x; warm tsc with code cache >= 1.5x (OPEN)

- 2a OPEN: not built: no producer and no reader yet
  - Line: Snapshot start >= 2x faster than without (est.)
  - Reads: nothing yet
  - Producer: NOT BUILT: the C1 snapshot serializer (C1-a blob format, C1-b heap writer), `ep9 snapshot build`, and a STARTUP-SET row for the snapshot start
- 2b OPEN: expectations/startup-set.txt row `tsc/small-project` is TBD: no pinned input and no gate form yet
  - Line: Warm `tsc` with code cache >= 1.5x faster than cold (est.)
  - Reads: row `tsc/small-project` of `expectations/startup-set.txt`
  - Producer: NOT BUILT: the A1 code cache (no key, cache dir or hit path yet) and the pins of the tsc compiler and project (STARTUP-SET row tsc/small-project)

### 3. tsc and prettier gates (07-runtime.md section 6) (OPEN)

- 3a OPEN: not built: no producer and no reader yet
  - Line: typescript@6.0.3 `tsc` builds a reference project; the output equals node
  - Reads: nothing yet
  - Producer: NOT BUILT: RT stages S2 and S3 (CJS loader, `fs`, `process`, `path`), a pinned typescript@6.0.3 reference project, and a run that compares the output with node
- 3b OPEN: not built: no producer and no reader yet
  - Line: prettier formats a 100-file corpus; the output equals node
  - Reads: nothing yet
  - Producer: NOT BUILT: RT stages S2 and S3, a pinned prettier and 100-file corpus, and a run that compares the output with node

### 4. node/test subset >= 80%; WPT url and encoding >= 90% (OPEN)

- 4a OPEN: not built: no producer and no reader yet
  - Line: node/test subset >= 80%
  - Reads: nothing yet
  - Producer: NOT BUILT: a pinned node tag, the exclusion list (one ADR list that the orchestrator approves at M4 start, 07-runtime.md section 6) and a node/test runner
- 4b OPEN: not built: no producer and no reader yet
  - Line: WPT url and encoding >= 90%
  - Reads: nothing yet
  - Producer: NOT BUILT: a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)

### 5. Scripted CDP session on the 4 targets; R18 probes for each tier (OPEN)

- 5a OPEN: not built: no producer and no reader yet
  - Line: A scripted CDP session (attach, breakpoint, step in/over/out, scopes, console eval) passes on all 4 targets
  - Reads: nothing yet
  - Producer: NOT BUILT: the C2 interpreter debugger hooks, a CDP server (Runtime + Debugger) and a scripted CDP session that CI runs on the 4 targets
- 5b OPEN: not built: no producer and no reader yet
  - Line: The session runs the R18 debugger probes (B28, B28c, interrupt-poll `Runtime.evaluate`) under `--force-tier` for each tier: a local write lands in a T0 frame or returns a protocol error; no wrong-type read and no crash
  - Reads: nothing yet
  - Producer: NOT BUILT: the 5a session, a `--force-tier` flag (none in crates or tools yet) and the R18 probes

### 6. 100k-deep JS recursion gives RangeError; the process stays alive (NOT-RUN)

- 6 NOT-RUN: macos-arm64 NOT-RUN: no --nesting macos-arm64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. linux-x64 NOT-RUN: no --nesting linux-x64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. linux-arm64 NOT-RUN: no --nesting linux-arm64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. windows-x64: no nesting log (the CI step does not run there); 09-milestones.md M4 exit 6 names no target set
  - Line: 100k-deep JS recursion gives RangeError. The process stays alive
  - Reads: `nesting.log` of the CI artifact `m0-exit-inputs-<target>` (`--nesting <target>=<log>`)
  - Producer: built: `crates/ep9_cli/tests/cli.rs`: its tests deep_recursion_100k_through_native_frames and deep_recursion_100k_uncaught_exits_1; the CI job test262, step "nesting caps (m0-exit item 7 log)", writes their output to nesting.log of the artifact m0-exit-inputs-<target> (not on windows-x64)

### 7. P3 and P5 checked (NOT-RUN)

- 7 NOT-RUN: no --p-gates input; make it with `a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)`
  - Line: P3 and P5 checked (01-front-end.md P-gates)
  - Reads: `--p-gates <tree path>`: a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)
  - Producer: NOT BUILT: the P3 read needs L1 lazy compile (C3, not built): typescript.js compile time and retained front-end memory against V8 cold compile; the P5 read needs a pinned npm corpus and a cold-start profile (01-front-end.md P-gates)

### 8. A1 gates (G13, invalidation tests); A1h (join, SP-HintPrecision, SP-RegionCoverage) (NOT-RUN)

- 8a OPEN: expectations/startup-set.txt row `typescript-js-1-call` is TBD: no pinned input and no gate form yet
  - Line: typescript.js + 1 call loads >= 2x faster from a unit than from the ep9 cold source path (est., G13)
  - Reads: row `typescript-js-1-call` of `expectations/startup-set.txt`
  - Producer: NOT BUILT: the A1 unit writer and loader (`ep9c build --bytecode`; no `ep9c` binary yet), the typescript.js pin (STARTUP-SET row typescript-js-1-call) and the G13 bench
- 8b OPEN: not built: no producer and no reader yet
  - Line: 100% of invalidation tests pass
  - Reads: nothing yet
  - Producer: NOT BUILT: the A1 code cache and its invalidation tests
- 8c PASS: docs/measurements/2026-12-03-hint-set.json: ts-compiler 1000 / 1000 = 100.000%, vscode-base-editor 1990 / 2000 = 99.500%, hono 300 / 300 = 100.000%; line 99.5% per pinned group (value form); the run counted once at `01234567…34567` (docs/decisions-log.md A1H-HINTSET-PREREG-2, read in A1H-HINTSET-READ-2; sha256 `0bace44b…834f2` as in AOT-MERGE)
  - Line: A1h: join >= 99.5% of core node kinds
  - Reads: file `docs/measurements/2026-12-03-hint-set.json`; file `expectations/hint-set.txt`; row `A1H-HINTSET-PREREG-2` of `docs/decisions-log.md`; row `A1H-HINTSET-READ-2` of `docs/decisions-log.md`; row `AOT-MERGE` of `docs/decisions-log.md`
  - Producer: built: `scripts/hint-set-run.sh`: `bash scripts/hint-set-run.sh --min-product-share 80` (the hint_set example of ep9_frontend), counted once under DL A1H-HINTSET-PREREG-2
- 8d PASS: docs/measurements/2026-12-03-sp-hint-precision.md; ts-compiler: product share 99.205%, class-receiver 0.269%, class-receiver (R12) 0.405%, slot-found 0.154%, call-target 99.974%; vscode-base-editor: product share 97.578%, class-receiver 48.178%, class-receiver (R12) 59.385%, slot-found 35.933%, call-target 99.505%; hono: product share 98.868%, class-receiver 18.051%, class-receiver (R12) 21.380%, slot-found 10.416%, call-target 98.192%; D18 off-ramp (R12 form): not tripped: 1 of 3 real-app groups trip (2 needed)
  - Line: A1h: the SP-HintPrecision report exists
  - Reads: file `docs/measurements/2026-12-03-sp-hint-precision.md`; file `docs/measurements/2026-12-03-hint-set.json`; file `expectations/hint-set.txt`; row `A1H-HINTSET-PREREG-2` of `docs/decisions-log.md`; row `A1H-HINTSET-READ-2` of `docs/decisions-log.md`; row `AOT-MERGE` of `docs/decisions-log.md`
  - Producer: built: `scripts/hint-set-run.sh`: the same run as 8c; the report is written from its log and JSON
- 8e NOT-RUN: no docs/measurements/<date>-sp-region-coverage.md: no counted SP-RegionCoverage run yet (DL AOT-MERGE: route A1H-ITEM5-6-HINTSET stays open for it)
  - Line: A1h: the SP-RegionCoverage report exists, and K-A5v-cov is applied
  - Reads: file `docs/measurements/<date>-sp-region-coverage.md`; row `A1H-D7-REGION-FACTS` of `docs/decisions-log.md`
  - Producer: built: `tools/hint-set/region/setup.sh`: region-facts on the HINT-SET groups (DL A1H-D7-REGION-FACTS); the run, the report and the K-A5v-cov line are orchestrator steps (tools/hint-set/region/README.md); no counted run yet

## Missing producers

- 1: the gate run: a pinned STARTUP-SET row ep9-e-0 (form, host, runs) and a quiet-host run of `ep9 -e 0` and `node -e 0` after the RT S6 join (`ep9 run`). tools/bench/startup/cold.mjs makes a report, not a gate (its header)
- 2a: the C1 snapshot serializer (C1-a blob format, C1-b heap writer), `ep9 snapshot build`, and a STARTUP-SET row for the snapshot start
- 2b: the A1 code cache (no key, cache dir or hit path yet) and the pins of the tsc compiler and project (STARTUP-SET row tsc/small-project)
- 3a: RT stages S2 and S3 (CJS loader, `fs`, `process`, `path`), a pinned typescript@6.0.3 reference project, and a run that compares the output with node
- 3b: RT stages S2 and S3, a pinned prettier and 100-file corpus, and a run that compares the output with node
- 4a: a pinned node tag, the exclusion list (one ADR list that the orchestrator approves at M4 start, 07-runtime.md section 6) and a node/test runner
- 4b: a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)
- 5a: the C2 interpreter debugger hooks, a CDP server (Runtime + Debugger) and a scripted CDP session that CI runs on the 4 targets
- 5b: the 5a session, a `--force-tier` flag (none in crates or tools yet) and the R18 probes
- 7: the P3 read needs L1 lazy compile (C3, not built): typescript.js compile time and retained front-end memory against V8 cold compile; the P5 read needs a pinned npm corpus and a cold-start profile (01-front-end.md P-gates)
- 8a: the A1 unit writer and loader (`ep9c build --bytecode`; no `ep9c` binary yet), the typescript.js pin (STARTUP-SET row typescript-js-1-call) and the G13 bench
- 8b: the A1 code cache and its invalidation tests

## Missing inputs

- --nesting macos-arm64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --nesting linux-x64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --nesting linux-arm64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --p-gates <tree path> (item 7): a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)
