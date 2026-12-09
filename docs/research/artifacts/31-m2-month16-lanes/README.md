# The month-16 lane designs of 2026-11-30: the source files

- These are the 8 files behind [R31](../../31-m2-month16-lanes.md): the T1 research (engines and ep9), the K-set design of car 3, the RT design, the M4-CORE scout, the 2 adversarial checks and the re-check of the fix round. Workflows LANES-D1 (wf_96f60552-31d) and LANES-D1-FIX (wf_2e221e2d-0c6); D M6-ORCH-1972 and -1974.
- Each file is read only work: no build, no VM job, no repo write. Marks: **M** = read in a file (a cite follows), **D** = derived, **G** = a guess.
- The files are copies. The originals stay in the orchestrator scratch root. The folders keep the lane layout, so a cite such as `lanes/rt/design.md:43` or `L/kset/design.md` names `rt/design.md` and `kset/design.md` here.
- The 3 ADR drafts of the round are not copied here: they are filed as [H38](../../../adr/H38-baseline-tier-t1.md), [H39](../../../adr/H39-x86-ts-gap-root-cause.md) (from the exit-prep lane) and [H40](../../../adr/H40-runtime-host-contract.md).

## Files

| File | Role | What it holds |
|---|---|---|
| `t1/research-engines.md` | T1 researcher A | The baseline tiers of V8 (Sparkplug), JavaScriptCore (Baseline JIT) and SpiderMonkey (Baseline Compiler): frame, IC chain, stack maps, OSR, W^X, against ep9 T0 |
| `t1/research-ep9.md` | T1 researcher B | The ep9 inventory for T1: what exists and what does not, the frozen lines the T1 ADR meets, the 18 open items it must decide |
| `t1/check.md` | T1 checker | The adversarial check of the H38 draft (MODES-CHECK w62 form): FIX B1-B7, A1-A7 |
| `kset/design.md` | K-set designer | Car 3: MEGA-LEAN, NL-1 stage 1 (the FunctionInfo word), LIST-FIT, JIT-LEAN-V2 and the THP probe; the arms, the seam rule, the R-C member list, the read flow |
| `rt/design.md` | RT architect | The `ep9_rt` skeleton (lane L5): the crate API, the event loop and the turn, the VM host-hook list HH-1 to HH-9, the keep table, the loader, the first `node:*` set, the stages S1-S6, the tests, the ADR filing list |
| `m4core/scout.md` | M4-CORE scout | The M4 CORE items (snapshot serializer, debugger hooks, L1 lazy compile), what exists and what is missing, the switch-path traps and the order |
| `check-rt-kset.md` | lane checker | The adversarial check of the RT design, the K-set design and the scout: FIX RT-1, RT-2; K-1, K-2, K-3, K-5; M-1 to M-3; cross-lane X-1, X-2 |
| `recheck-d1.md` | re-checker | The re-check after the fix round: K set ACCEPT; the fixes T1-R1 to T1-R3, RT-R1, RT-R2, M-R1, M-R2 |

## Cite forms

- `S` = the orchestrator scratch root (not in the repo); `S/m1m6/decisions.md` is the orchestrator log (rows `M6-ORCH-<n>`). `L` = `S/m2/m16/lanes` (this folder). `RD` = `S/m2/m16/redesign` (the R30 folder, [30-m2-redesign](../30-m2-redesign/README.md)).
- `T` = the ep9 tree of each file: `S/m2/wt/m16-prereg` at 99fe4ec7 (`origin/m2/m16` then) or `S/m2/wt/m16-base` at f6acf74d (99fe4ec7 + the A1H-JOIN and TEST-SPLIT merges). Each file names its own.
- `E` = the local clone root of V8, WebKit, Firefox and QuickJS (not in the repo); the heads are in `t1/research-engines.md` lines 9-15 and `kset/design.md` line 14.
- `T1A`, `RTA` = the T1 and RT ADR drafts (now H38 and H40); `draft:L` = line L of the T1 draft before its filing.

## How the copies differ from the originals

Every edit is inside a line, so each copy keeps the line count and the line numbers of its original.

| Edit | Files |
|---|---|
| The scratch root path becomes `S`, and the engine clone root becomes `E`; the definition lines say "not in the repo" | all files that name them |
| **M-R1:** the 2 cites of the RT design move to its lines after the RT fix round: RT-D2 `lanes/rt/design.md:30` -> `:43`, RT-D4 `:32` -> `:45` | `m4core/scout.md` lines 15, 24 |
| **M-R2:** "the harness proves the "same bytes" rule before any engine change" -> "the harness frame is ready before any engine change; it proves the "same bytes" rule at C3-b" (the M-7 fix at line 26 says C3-a proves nothing until C3-b) | `m4core/scout.md` line 57 |
| **RT-R2:** section 13 row 12 and the filing list items (1), (4) and (6): after the xtask PR `m2m16/l0-adr-max` (head ab1ea817) `MAX_ADR` is gone and the ADR ids come from the files. Item (1) is "none: the PR does it"; item (4) is Draft +1 for H40, and H38 and H39 go in with their files (after ADR-MAX an id after H37 must have its file); item (6) is "`ADR: H40` is good once the H40 file is in the tree" | `rt/design.md` lines 542, 548 |
| **RT-R1:** filing list item (5): the 02 section 6 heading and the README section 5 heading keep "H1-H37", because 41 + 2 links point to their anchors; the change goes in body text only, or as explicit anchors | `rt/design.md` line 548 |

T1-R1 to T1-R3 are fixes of the T1 ADR draft; they are applied in H38, not here. So the sha256 of an edited copy is not the sha256 of its original that `recheck-d1.md` lists; `recheck-d1.md` itself has one edit (its path line).

## Not here

The ADR drafts before their filing, the pre-fix copies of each design, the car-1 and car-2 tickets and read heads, the orchestrator log and the engine clones stay outside the repo.
