# R31: the month-16 lane designs of 2026-11-30 (T1, the K set, RT, M4-CORE)

- **Date.** 2026-11-30 (+0800). Workflow LANES-D1 (wf_96f60552-31d) wrote the designs and 2 adversarial checks; LANES-D1-FIX (wf_2e221e2d-0c6) fixed them and ran 1 re-check (D M6-ORCH-1972, -1974).
- **Scope.** Read only: no build, no VM job, no repo write. Marks: M = read in a file, D = derived, G = a guess.
- **Sources.** The 8 files are in [artifacts/31-m2-month16-lanes/](artifacts/31-m2-month16-lanes/README.md), in the lane layout. The 3 ADR drafts of the round are filed as [H38](../adr/H38-baseline-tier-t1.md), [H39](../adr/H39-x86-ts-gap-root-cause.md) and [H40](../adr/H40-runtime-host-contract.md) (DL M16-ADR-FILE).

## 1. The question

Redesign D-7 ([R30](30-m2-redesign.md); DL RD-7) opens the lanes now: the T1 design and the tier-agnostic JIT infra (lane L3), RT (lane L5), and M4-CORE after the usage reset (lane L4). Car 3 of the speed train is the K set (RD-1). What does each lane build first, which frozen lines does it meet, and which of its PRs are off the switch path list (the merge rule of RD-7)?

## 2. Method

| Role | File | Output |
|---|---|---|
| T1 researcher A | [t1/research-engines.md](artifacts/31-m2-month16-lanes/t1/research-engines.md) | The baseline tiers of V8, JavaScriptCore and SpiderMonkey, read in their source |
| T1 researcher B | [t1/research-ep9.md](artifacts/31-m2-month16-lanes/t1/research-ep9.md) | The ep9 inventory for T1, its frozen lines and its open items F1-F18 |
| T1 architect | (the draft is now H38) | The T1 ADR draft |
| K-set designer | [kset/design.md](artifacts/31-m2-month16-lanes/kset/design.md) | Car 3: the members, the arms, the seam form, the read flow |
| RT architect | [rt/design.md](artifacts/31-m2-month16-lanes/rt/design.md) | The `ep9_rt` skeleton and its ADR draft (now H40) |
| M4-CORE scout | [m4core/scout.md](artifacts/31-m2-month16-lanes/m4core/scout.md) | The M4 CORE items and their order |
| Checkers | [t1/check.md](artifacts/31-m2-month16-lanes/t1/check.md), [check-rt-kset.md](artifacts/31-m2-month16-lanes/check-rt-kset.md) | Adversarial checks; each finding sorted (a) needed, (b) a defect, (c) neither; only (a) and (b) are fixes |
| Re-checker | [recheck-d1.md](artifacts/31-m2-month16-lanes/recheck-d1.md) | Was each finding fixed; do the 4 drafts agree |

## 3. Findings

### 3.1 T1 (lane L3)

```
 THE NAMED-LOAD CHAIN (dependent loads to the IC key)
   today    T0   [fp-4] -> FunctionInfo -> unit slot -> cell -> key        4
   step 1   T0   [fp-4] -> FunctionInfo.vector -> cell -> key              3   NL-1, car 3; no frozen line
   step 2   T0   [fp-9] -> cell -> key                                     2   the NL-2 car; 1 rewrite of H14 "frames core"
            T1   x27 / r14 = [fp-9] at entry; [x27 + 24 + 16i] = key       1
   other engines, like for like: V8 2, JSC Baseline 1, SpiderMonkey 3
```

| # | Finding | Mark | Source |
|---|---|---|---|
| T-1 | In all 3 engines the interpreter frame is the baseline frame, so OSR into the baseline tier is a jump with no frame copy | M | research-engines §0 item 1, §2-§4 |
| T-2 | No engine has stack maps in its baseline tier: V8 and SpiderMonkey trace each frame slot as a value; JSC scans conservatively | M | research-engines §0 item 2, §5 |
| T-3 | Each engine walks the long chain to its IC data once per frame entry and keeps a short handle (a frame slot in V8 and SpiderMonkey, a pinned register in JSC). ep9 T0 walks its chain at each named load | M | research-engines §0 item 3, §6 |
| T-4 | "4 loads vs 1" (r3-engine of R30) compares 2 different points. Counted to the IC key, ep9 has 4 loads and V8 has 2, so NL-2 removes 2 loads, not 3. The NL-2 bound x1.018-x1.032 on TS was set on "4 vs 1" | M, D | research-engines §0 item 4, §6.2; research-ep9 §0 |
| T-5 | `ep9_baseline` does not exist, and `ep9_masm` has no encoder (its tests write the instruction bytes by hand). Code memory, W^X, unwind info and unit text exist in `ep9_platform` | M | research-ep9 §0, §1 |
| T-6 | The T1 half of NL-2 fits inside the frozen lines; the T0 half (a frame slot fp-9, FRAME 3) is 1 rewrite of the Frozen H14 "frames core" (G8 +1). It does not touch H15 or the handler ABI | D | research-ep9 §0; H38 D3, "G8 status" |
| T-7 | The first T1 PR (the encoder in `ep9_masm`) is off the switch path: no crate links `ep9_masm`. The stub runner adds a `Cargo.lock` line and a jitdump writer in `ep9_platform`, so it merges only in a window | M, D | H38 Validation S1, S2 |

The H38 draft took these facts as D1-D9: the shared frame, no GC stack map in v1, one IC address form for T0 and T1 in 2 steps (NL-1, then NL-2), the OSR entry of doc 13 note (10), write-once code memory, no mode branch in T1 or in its `ep9_vm` wiring, a sample at the T0 budget poll as the v1 trigger, and an own encoder.

### 3.2 The K set (car 3)

| # | Finding | Mark | Source |
|---|---|---|---|
| K-a | Car 3 = MEGA-LEAN (a probe hash with no multiply, and load and store regions with one cache line per probe) + NL-1 stage 1 (the FunctionInfo word: 4 to 3 loads at the 4 ring handlers) + LIST-FIT + JIT-LEAN-V2, with a THP probe | M | kset/design §0, §1 |
| K-b | Seam rule: no run-time arm test in a function that is inlined into an `ep9h__` handler, hot or cold. Each changed handler gets a side copy in the dispatch table at start. The first form put a run-time test in `stub_cache::probe`, which is inlined into the base cold handlers of 0x24 and 0x25, so the R-C job would fail (check finding K-1) | M, D | kset/design §2.1; check-rt-kset §0 |
| K-c | NL-1 is step 1 of NL-2: its word is UNDEFINED when the function has no vector (never 0), and it moves no VM_LAYOUT version, because no `FI_VECTOR` export lands | M, D | kset/design §4, §5; H38-Q8 |
| K-d | Arms: K = all code members, L = K without NL-1 (the fallback), H = the THP probe only. One ticket, then the THP session, then the car read (2 sessions x 31 rounds) | M | kset/design §0, §1.4 |

The lever bounds of car 3 are in the lever table of H39 (NL-1 x1.000 / 1.005 / 1.012, MEGA-LEAN x1.004 / 1.008 / 1.012 on the TS A/B, both G).

### 3.3 RT (lane L5)

| # | Finding | Mark | Source |
|---|---|---|---|
| R-a | Today `ep9_cli` runs 1 script and 1 microtask checkpoint, then exits. There is no event loop, no timers and no packages | M | rt/design §1, §2 |
| R-b | Stage 1 is `crates/ep9_rt` in its own workspace with its own `Cargo.lock`: the root lock and the `ep9` binary do not change, so stages 1-4 are off the switch path list and change 0 lines of `crates/ep9_vm` | D | rt/design §1 (RT-D2, RT-D3, RT-D4), §3 |
| R-c | A turn is one callback, then the drain (the nextTick list, then the checkpoint) until both are empty; only the loop starts a checkpoint. A JS value kept across turns lives in one JS keep table with `u32` ids until `Global<T>` is in the ABI | D | rt/design §5, §6.4 (RT-D6, RT-D7) |
| R-d | The VM hooks the runtime needs later are the list HH-1 to HH-9; each is an append to the frozen H20 core (a new entry point, never a new `IsolateConfig` field) and merges only in a window with 0 changed handlers | M, D | rt/design §6.2; H40 rules 7, 8; H40-Q2 |
| R-e | These rules are in no H row, so the design asks for one ADR: H40 | D | rt/design §14 |

### 3.4 M4-CORE (lane L4)

| # | Finding | Mark | Source |
|---|---|---|---|
| M-a | The CORE items are the snapshot serializer (C1), the interpreter debugger hooks (C2) and L1 lazy compile (C3) | M | m4core/scout §2 (09:126) |
| M-b | A new crate in the root workspace changes `Cargo.lock`, which is on the switch path list; new M4 code goes in an existing off-list crate, or in an own workspace (the RT form) | D | m4core/scout §1 |
| M-c | Order: C3 first (no RT or T1 need; the frontend part is off the list), then C1 (the spec and the validator first), then C2 (it needs the T1 tier probes). Each on-list step (C1-b, C2-b, C3-b) waits for a window with 0 changed handlers | D | m4core/scout §5 |

### 3.5 The checks

| Design | First check | After the fix round (re-check) |
|---|---|---|
| T1 (H38 draft) | FIX B1-B7, A1-A7 (text fixes; D1, D3, D4 hold) | all fixed; new T1-R1 (K-set cites), T1-R2 (T12 must not move a line of doc 13), T1-R3 (keep the linked headings) |
| RT | FIX RT-1 (the release profile of the own workspace), RT-2 (the text hook of the module host) | all fixed; new RT-R1 (keep the linked headings), RT-R2 (the MAX_ADR text after ADR-MAX) |
| K set | FIX K-1 (the seam in base cold handlers), K-2, K-3, K-5 | ACCEPT |
| M4-CORE scout | FIX M-1 (a date), M-2 (H24-Q3 exists), M-3 (opcode appends are allowed) | all fixed; new M-R1, M-R2 (2 cites, 1 claim) |
| Cross-lane | X-1 (the empty value of the FunctionInfo word is UNDEFINED), X-2 (no VM_LAYOUT move for NL-1) | fixed in H38 and the K-set design |

The 4 drafts agree on NL-1 then NL-2, on the dates of redesign §5.1 and on the ADR numbers (recheck-d1 "Do the 4 drafts agree").

## 4. Decisions taken

| Decision | Where |
|---|---|
| The NL-2 product call: ACCEPT. NL-2 is a car after car 3, not before 2026-12-08, with a KILL line; G8 +1 is spent only at a MERGE word | D M6-ORCH-1972 (1); DL M16-ADR-FILE; H38 D3 |
| A merged ADR uses the status word Draft; the numbers are H38 (T1), H39 (the x86 TS root cause), H40 (RT) | D M6-ORCH-1972 (2), (3); DL M16-ADR-FILE |
| The design review loop stops after the re-check; the R fixes go into the filing | D M6-ORCH-1974 |
| The filing: H38, H39, H40 as Draft, the README index rows, the Counts line, and dated notes in doc 13 and 02 (no line moves) | DL M16-ADR-FILE; the commit that adds the 3 files |

## 5. Fixes applied in this record

- In the ADR files: T1-R1 to T1-R3 (H38), RT-R1 and RT-R2 (H40).
- In the copies here: M-R1 and M-R2 (`m4core/scout.md` lines 15, 24, 57), RT-R1 and RT-R2 (`rt/design.md` lines 542, 548). The [artifacts README](artifacts/31-m2-month16-lanes/README.md) lists each edit.

## 6. Limits

- No design ran a build or a count. The handler counts of the NL-2 car (about every handler that decodes a register operand) and of the K-set arms are D, until the R-C job reads them.
- The node rules of the RT design (timers, the ESM entry order) are G until tests take their expected output from node 24.22.1 (rt/design §13).
- The scout sizes are guesses (m4core/scout §6).
