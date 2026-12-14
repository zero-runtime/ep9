# R37 M4 exit: the state on 2026-12-13

- Part of [R37](../../37-roadmap-r37.md) section 3.3.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file; `cargo xtask m4-exit` was not run.
- Marks: **M** = read at the named source in this round. **D** = derived. **G** = a guess.
- Short names: DL n = line n of `docs/decisions-log.md`. P09 = `docs/plan/09-milestones.md`. Hnn = `docs/adr/Hnn-*.md`. AR = `docs/adr/README.md`. "The forward plan M4 map" = a scratch file of 2026-12-04. The reader is `tools/xtask/src/m4_exit.rs`.

## 1. The exit items (P09:128-136)

| Exit | Line | State (M, the forward plan M4 map, unless marked) | Comparator (M: P09:129-136; DL 7056) |
|---|---|---|---|
| 1 | `ep9 -e 0` <= 1.0x `node -e 0` | not read | plain node, `node -e 0`. M4-PINS does not name exit 1; the node patch version is open (`third_party/shells.toml` 24.22.0 against CI 24.22.1, the open route of DL 7056) |
| 2 | snapshot start >= 2x; warm tsc >= 1.5x | the snapshot format is merged; the writer (C1-b, class E) is not built | ep9 itself: start with no snapshot; the cold `tsc` run. No V8 term |
| 3 | the tsc and prettier gates | not read; the RT S5 hooks and the S6 join are open (on the list) | plain node 24.22.1, output equal (M4-PINS: typescript 6.0.3 on hono; prettier 3.10.2) |
| 4 | node/test >= 80%; WPT url, encoding >= 90% | not read; workers and the web API set are open | a pass rate on the node v24.22.1 test files and WPT (M4-PINS: a file that fails under plain node leaves the denominator) |
| 5 | a scripted CDP session on 4 targets | the inspector model and the CDP harness are merged; the debugger hooks (C2-b) and the CDP server are open | none (pass or fail) |
| 6 | a 100k-deep recursion gives RangeError | the test is built; not read | none (pass or fail) |
| 7 | P3 and P5 checked | not read (P3 needs L1 lazy, M: `docs/plan/01-front-end.md:170`) | none (pass or fail) |
| 8 | the A1 gates | 8c and 8d done; 8a, 8b not built; the 8e counted run not run; `ep9c` (PR #73) waits for the 12-15 batch slot (M: the orchestrator log, M6-ORCH-2794) | 8a: the ep9 cold source path (M4-PINS pins the input only: typescript.js 5.9.3). 8b-8e: none (a rate or a report) |
| scope | TS lowering (H03), `ep9 check`, the H40 Accept, H19 external strings | not built. H40 is Draft (M: H40:26). "the readers panic on kinds 6-7 today" (M: H19:75) | - |

So 2 of 14 cells are done (M, the forward plan M4 map).

## 2. What freezes at M4 exit

AR section 3.4 and H19:7 name 3 parts with the freeze point "M4 exit" (M: AR:88-89, :107; H19:7): the H03 lowering table, the H13 snapshot build, and H19 "external strings". TS lowering and external strings are not built (M). R37 adds contract item CF-7 for them: 2 weeks before the M4 exit read, each part is built, or its freeze point moves by a reviewed Accepted-state rewrite of the ADR Freeze table with data (AR section 3.2 and 3.4; an approval by a role that did not write it), with the AR section 3.4 cell note and a DL row (the H24 form of 2026-11-11; pre-freeze churn, not G8). A DL row alone moves no freeze point. The M4 exit lines stay.

## 3. What R37 adds to M4 (no gate)

- CF-7, as above.
- `cargo xtask m4-exit` is printed at each phase tag as a status record (no gate).
- The M4 exit aim moves to 2027-03 (G), because lanes L4, L5 and L6 share 1 implementer until the eval-lazy merge ([lanes.md](lanes.md) section 3; owner item OW-9).
