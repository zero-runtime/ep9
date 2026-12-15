# The M2 redesign of 2026-11-30: the source files

- These are the 10 files behind [R30](../../30-m2-redesign.md): the 4 research files, the 3 designs, the judge, the synthesis and the owner summary of workflow M2-REDESIGN (D M6-ORCH-1944, -1946). The orchestrator accepted the synthesis in D M6-ORCH-1950, and DL section 27 holds the result (rows M16-END and RD-1 to RD-12).
- Each file is read only work: no build, no VM job, no repo write. Each file marks each claim: **M** = measured or read (a source follows), **D** = derived (the math follows), **G** = a guess.
- The files are copies. The originals stay in the orchestrator scratch root, which is not in the repo.

## Files

| File | Role | What it holds |
|---|---|---|
| `r1-history.md` | research 1 | The M2 history of months 7-16: the open cell by month, the reads by word, the merged changes, where the time and the tokens went, the loops with no progress, the 5 largest time sinks |
| `r2-gate.md` | research 2 | The M2 gate as written, the A/B read method (form F1b), its calibration on A/A data (the guard and a one-off lever-cell jump), the cost of one read, the gate options |
| `r3-engine.md` | research 3 | The engine path to clear item 3: the TS profile facts against `node --jitless`, the SET-16 members and the 2 STRONG guard cells, the other levers with their bounds, the ranked options |
| `r4-roadmap.md` | research 4 | The full goal, what is done, what the M2 gate blocks, the calendar against the real time, the cost of the serial gate |
| `d1-gate.md` | design 1 | A redesign with the lens "the gate and the read method" |
| `d2-engine.md` | design 2 | A redesign with the lens "the engine and the code first" |
| `d3-process.md` | design 3 | A redesign with the lens "the process and the throughput" |
| `judge.md` | judge | A fact check of the 3 designs against the research files and the sources, the scores, what to take and what to reject, the owner questions |
| `redesign.md` | synthesis | The one plan: the diagnosis, the decisions D-1 to D-12, the owner items, STOP / KEEP / START, the 14 days, the gate flow and DEBT-5b, the first 10 actions, the kill rule |
| `owner-summary.md` | owner summary | One page for the owner |

## Cite forms

- `S` = the orchestrator scratch root (not in the repo). `S/m1m6/decisions.md` is the orchestrator log: `OL M6-ORCH-<n>` or `D M6-ORCH-<n>` names its row n.
- `TIE` = `S/m2/m16/pathb-port/tie/compare.txt`, the HOST-TIE compare text (DL M16-P1-HOST-TIE-READ names its sha256). `RD1` = `S/m2/m16/kit-r3/reads/read-1.txt`, the SET-16 read 1 text.
- `P21`, `PV17` and the other `PVn` = the plan versions in the scratch root; plan v12 and later are not in the repo. Their decisions are in the DL as `M<n>-PLAN-D<k>` rows.
- `DL` = `docs/decisions-log.md` at the head that each file names (7a1b72cc for most files). `09`, `10Q`, `PLAN` = `docs/plan/09-milestones.md`, `docs/plan/10-quality.md`, `docs/PLAN.md`.
- `MEM` = the owner's standing rule notes (not in the repo). This copy leaves out their file names and line numbers.
- `scratchpad/...` = a session scratchpad of the research host (gone).

## How the copies differ from the originals

Every edit is inside a line, so each copy keeps the line count and the line numbers of its original. A cite such as `redesign.md:150` (DL RD-9) names the same line in the copy.

| Edit | Files |
|---|---|
| The scratch root path becomes `S`; the definition lines say "the orchestrator scratch root (not in the repo)" | all files that name it |
| The session scratchpad path becomes `scratchpad/` | `r1-history.md` |
| The local checkout path in the 2 script listings becomes `<the ep9 checkout>`, and the scratch root there becomes `<the scratch root>` | `d1-gate.md`, `r2-gate.md` |
| The full path of the plan file becomes `redesign.md` (this folder) | `owner-summary.md` |
| The file names and line numbers of the owner's rule notes become `MEM` | `redesign.md`, `judge.md`, `r4-roadmap.md`, `d1-gate.md`, `d2-engine.md`, `d3-process.md` |

So the sha256 of a copy is not the sha256 that a DL row names for its original (for example RD-1 to RD-12 name `redesign.md` sha256 3045edbe...). `r3-engine.md` needed no edit: its copy has the sha256 of its original (2df1ef14..., as H39 names it).

## Not here

The HOST-TIE compare text, the SET-16 read text, the null ledger, the orchestrator log, the usage log, the plan versions, the scripts of the session scratchpad and the box logs stay outside the repo. A clean copy of the HOST-TIE text is a later item of `docs/measurements/` (DL M16-P1-HOST-TIE-READ).
