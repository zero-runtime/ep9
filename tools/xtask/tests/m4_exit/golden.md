# M4 exit check (`cargo xtask m4-exit`)

- Items: docs/plan/09-milestones.md section 2.2, M4 exit 1-8; one column. An item's state is the worst state of its parts.
- Tree at commit `<HEAD>`.
- Parts: 16 in all; 2 PASS, 0 FAIL, 6 OPEN, 8 NOT-RUN. 4 parts have no producer yet; 2 of them have no reader either.
- Result: not every item is PASS: the M4 exit does not hold yet.

| # | M4 exit item | State | Parts |
|---|---|---|---|
| 1 | `ep9 -e 0` cold start <= 1.0x `node -e 0` | OPEN | 1 OPEN |
| 2 | Snapshot start >= 2x; warm tsc with code cache >= 1.5x | OPEN | 2a OPEN, 2b OPEN |
| 3 | tsc and prettier gates (07-runtime.md section 6) | NOT-RUN | 3a NOT-RUN, 3b NOT-RUN |
| 4 | node/test subset >= 80%; WPT url and encoding >= 90% | OPEN | 4a OPEN, 4b OPEN |
| 5 | Scripted CDP session on the 4 targets; R18 probes for each tier | NOT-RUN | 5a NOT-RUN, 5b NOT-RUN |
| 6 | 100k-deep JS recursion gives RangeError; the process stays alive | NOT-RUN | 6 NOT-RUN |
| 7 | P3 and P5 checked | NOT-RUN | 7 NOT-RUN |
| 8 | A1 gates (G13, invalidation tests); A1h (join, SP-HintPrecision, SP-RegionCoverage) | NOT-RUN | 8a OPEN, 8b NOT-RUN, 8c PASS, 8d PASS, 8e NOT-RUN |

## Evidence

### 1. `ep9 -e 0` cold start <= 1.0x `node -e 0` (OPEN)

- 1 OPEN: expectations/startup-set.txt row `ep9-e-0` is TBD: no pinned input yet
  - Line: `ep9 -e 0` cold start <= 1.0x `node -e 0` (est.)
  - Reads: row `ep9-e-0` of `expectations/startup-set.txt`; `--g13 <target>=<json>`: a JSON of tools/bench/startup/g13.mjs with the row
  - Producer: built: `tools/bench/startup/g13.mjs`: pairs of whole processes in turn, 20 rounds or more, the rows of STARTUP-SET. No CI job runs it, because a number of a CI machine is provisional: a gate read needs a gate host (tools/bench/hosts)

### 2. Snapshot start >= 2x; warm tsc with code cache >= 1.5x (OPEN)

- 2a OPEN: not built: ep9 has no start-up snapshot. Whether M4 builds one is a question to the owner
  - Line: Snapshot start >= 2x faster than without (est.)
  - Reads: nothing yet
  - Producer: NOT BUILT: the C1 snapshot serializer (C1-a blob format, C1-b heap writer), `ep9 snapshot build`, and a STARTUP-SET row for the snapshot start
- 2b OPEN: expectations/startup-set.txt row `tsc/small-project` is TBD: no pinned input yet
  - Line: Warm `tsc` with code cache >= 1.5x faster than cold (est.)
  - Reads: row `tsc/small-project` of `expectations/startup-set.txt`; `--g13 <target>=<json>`: a JSON of tools/bench/startup/g13.mjs with the row
  - Producer: built: `tools/bench/startup/g13.mjs`: pairs of whole processes in turn, 20 rounds or more, the rows of STARTUP-SET. No CI job runs it, because a number of a CI machine is provisional: a gate read needs a gate host (tools/bench/hosts)

### 3. tsc and prettier gates (07-runtime.md section 6) (NOT-RUN)

- 3a NOT-RUN: macos-arm64 NOT-RUN: no --tools macos-arm64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. linux-x64 NOT-RUN: no --tools linux-x64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. linux-arm64 NOT-RUN: no --tools linux-arm64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. windows-x64 NOT-RUN: no --tools windows-x64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`
  - Line: typescript@6.0.3 `tsc` builds a reference project; the output equals node
  - Reads: `--tools <target>=<json>`: a report of tools/m4-tools/run.mjs (tools/m4-tools/README.md)
  - Producer: built: `tools/m4-tools/run.mjs`: tsc and prettier in ep9 and in node, and a compare of every file (lane tools-gate)
- 3b NOT-RUN: macos-arm64 NOT-RUN: no --tools macos-arm64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. linux-x64 NOT-RUN: no --tools linux-x64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. linux-arm64 NOT-RUN: no --tools linux-arm64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`. windows-x64 NOT-RUN: no --tools windows-x64=<json> input; make it with `the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")`
  - Line: prettier formats a 100-file corpus; the output equals node
  - Reads: `--tools <target>=<json>`: a report of tools/m4-tools/run.mjs (tools/m4-tools/README.md)
  - Producer: built: `tools/m4-tools/run.mjs`: tsc and prettier in ep9 and in node, and a compare of every file (lane tools-gate)

### 4. node/test subset >= 80%; WPT url and encoding >= 90% (OPEN)

- 4a OPEN: not built: no producer and no reader yet
  - Line: node/test subset >= 80%
  - Reads: nothing yet
  - Producer: NOT BUILT: a pinned node tag, the exclusion list (one ADR list that the orchestrator approves at M4 start, 07-runtime.md section 6) and a node/test runner
- 4b OPEN: not built: no producer and no reader yet
  - Line: WPT url and encoding >= 90%
  - Reads: nothing yet
  - Producer: NOT BUILT: a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)

### 5. Scripted CDP session on the 4 targets; R18 probes for each tier (NOT-RUN)

- 5a NOT-RUN: macos-arm64 NOT-RUN: no --log macos-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh macos-arm64 <log>`)`. linux-x64 NOT-RUN: no --log linux-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-x64 <log>`)`. linux-arm64 NOT-RUN: no --log linux-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-arm64 <log>`)`. windows-x64 NOT-RUN: no --log windows-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh windows-x64 <log>`)`
  - Line: A scripted CDP session (attach, breakpoint, step in/over/out, scopes, console eval) passes on all 4 targets
  - Reads: `m4-exit.log` of the CI artifact `m0-exit-inputs-<target>` (`--log <target>=<log>`)
  - Producer: built: `crates/ep9_cli/tests/cdp.rs`: the scripts of tools/cdp against ep9 with its debugger (lane debugger); scripts/m4-exit-log.sh runs them once this file is there
- 5b NOT-RUN: macos-arm64 NOT-RUN: no --log macos-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh macos-arm64 <log>`)`. linux-x64 NOT-RUN: no --log linux-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-x64 <log>`)`. linux-arm64 NOT-RUN: no --log linux-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-arm64 <log>`)`. windows-x64 NOT-RUN: no --log windows-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh windows-x64 <log>`)`. The tiers are T0 and T1: no switch forces T2 yet
  - Line: The session runs the R18 debugger probes (B28, B28c, interrupt-poll `Runtime.evaluate`) under `--force-tier` for each tier: a local write lands in a T0 frame or returns a protocol error; no wrong-type read and no crash
  - Reads: `m4-exit.log` of the CI artifact `m0-exit-inputs-<target>` (`--log <target>=<log>`)
  - Producer: built: `crates/ep9_cli/tests/cdp.rs`: the scripts of tools/cdp against ep9 with its debugger (lane debugger); scripts/m4-exit-log.sh runs them once this file is there

### 6. 100k-deep JS recursion gives RangeError; the process stays alive (NOT-RUN)

- 6 NOT-RUN: macos-arm64, nesting log NOT-RUN: no --nesting macos-arm64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. linux-x64, nesting log NOT-RUN: no --nesting linux-x64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. linux-arm64, nesting log NOT-RUN: no --nesting linux-arm64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. windows-x64, nesting log NOT-RUN: no --nesting windows-x64=<log> input; make it with `the nesting.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")`. macos-arm64, each kind of call NOT-RUN: no --log macos-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh macos-arm64 <log>`)`. linux-x64, each kind of call NOT-RUN: no --log linux-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-x64 <log>`)`. linux-arm64, each kind of call NOT-RUN: no --log linux-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-arm64 <log>`)`. windows-x64, each kind of call NOT-RUN: no --log windows-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh windows-x64 <log>`)`
  - Line: 100k-deep JS recursion gives RangeError. The process stays alive
  - Reads: `nesting.log` of the CI artifact `m0-exit-inputs-<target>` (`--nesting <target>=<log>`); `m4-exit.log` of the CI artifact `m0-exit-inputs-<target>` (`--log <target>=<log>`)
  - Producer: built: `crates/ep9_cli/tests/cli.rs`: its tests deep_recursion_100k_through_native_frames and deep_recursion_100k_uncaught_exits_1, and tests/recursion.rs beside it (103 kinds of call, one process for each, in T0 and in T1). The CI job test262 writes their output to nesting.log and m4-exit.log of the artifact m0-exit-inputs-<target>

### 7. P3 and P5 checked (NOT-RUN)

- 7 NOT-RUN: no --p-gates input; make it with `a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)`
  - Line: P3 and P5 checked (01-front-end.md P-gates)
  - Reads: `--p-gates <tree path>`: a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)
  - Producer: NOT BUILT: the P3 read needs L1 lazy compile (C3, not built): typescript.js compile time and retained front-end memory against V8 cold compile; the P5 read needs a pinned npm corpus and a cold-start profile (01-front-end.md P-gates)

### 8. A1 gates (G13, invalidation tests); A1h (join, SP-HintPrecision, SP-RegionCoverage) (NOT-RUN)

- 8a OPEN: expectations/startup-set.txt row `typescript-js-1-call` is TBD: no pinned input yet
  - Line: typescript.js + 1 call loads >= 2x faster from a unit than from the ep9 cold source path (est., G13)
  - Reads: row `typescript-js-1-call` of `expectations/startup-set.txt`; `--g13 <target>=<json>`: a JSON of tools/bench/startup/g13.mjs with the row
  - Producer: built: `tools/bench/startup/g13.mjs`: pairs of whole processes in turn, 20 rounds or more, the rows of STARTUP-SET. No CI job runs it, because a number of a CI machine is provisional: a gate read needs a gate host (tools/bench/hosts)
- 8b NOT-RUN: macos-arm64 NOT-RUN: no --log macos-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh macos-arm64 <log>`)`. linux-x64 NOT-RUN: no --log linux-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-x64 <log>`)`. linux-arm64 NOT-RUN: no --log linux-arm64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-arm64 <log>`)`. windows-x64 NOT-RUN: no --log windows-x64=<log> input; make it with `the m4-exit.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh windows-x64 <log>`)`
  - Line: 100% of invalidation tests pass
  - Reads: file `expectations/a1-invalidation.txt`; `m4-exit.log` of the CI artifact `m0-exit-inputs-<target>` (`--log <target>=<log>`)
  - Producer: built: `scripts/m4-exit-log.sh`: the tests of the list in ep9_unit, ep9_cli and ep9c, and the lock guard of rt-guards.mjs; the CI job test262, step "M4 exit log"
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
  - Producer: built: `tools/hint-set/region/run.sh`: region-facts and the CPU profiles of the HINT-SET groups (DL A1H-D7-REGION-FACTS); the steps are in tools/hint-set/region/README.md. The report and the K-A5v-cov row are written from its tables

## Missing producers

- 2a: the C1 snapshot serializer (C1-a blob format, C1-b heap writer), `ep9 snapshot build`, and a STARTUP-SET row for the snapshot start
- 4a: a pinned node tag, the exclusion list (one ADR list that the orchestrator approves at M4 start, 07-runtime.md section 6) and a node/test runner
- 4b: a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)
- 7: the P3 read needs L1 lazy compile (C3, not built): typescript.js compile time and retained front-end memory against V8 cold compile; the P5 read needs a pinned npm corpus and a cold-start profile (01-front-end.md P-gates)

## Missing inputs

- --nesting macos-arm64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --log macos-arm64=<log> (items 5, 6, 8b): the m4-exit.log of the CI artifact m0-exit-inputs-macos-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh macos-arm64 <log>`)
- --tools macos-arm64=<json> (item 3): the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")
- --g13 macos-arm64=<json> (items 1, 2b, 8a): node tools/bench/startup/g13.mjs --ep9 <ep9> --ep9c <ep9c> --starts <starts> --out <json> (its header has the steps)
- --nesting linux-x64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --log linux-x64=<log> (items 5, 6, 8b): the m4-exit.log of the CI artifact m0-exit-inputs-linux-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-x64 <log>`)
- --tools linux-x64=<json> (item 3): the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")
- --g13 linux-x64=<json> (items 1, 2b, 8a): node tools/bench/startup/g13.mjs --ep9 <ep9> --ep9c <ep9c> --starts <starts> --out <json> (its header has the steps)
- --nesting linux-arm64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --log linux-arm64=<log> (items 5, 6, 8b): the m4-exit.log of the CI artifact m0-exit-inputs-linux-arm64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh linux-arm64 <log>`)
- --tools linux-arm64=<json> (item 3): the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")
- --nesting windows-x64=<log> (item 6): the nesting.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "nesting caps (m0-exit item 7 log)")
- --log windows-x64=<log> (items 5, 6, 8b): the m4-exit.log of the CI artifact m0-exit-inputs-windows-x64 (the test262 job, step "M4 exit log"; `bash scripts/m4-exit-log.sh windows-x64 <log>`)
- --tools windows-x64=<json> (item 3): the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, "The report")
- --p-gates <tree path> (item 7): a committed docs/measurements/<date>-p-gates*.md: the first table with Gate and Result columns, one row each for P3 and P5 (Result: not tripped or tripped)
