# R30: the M2 redesign of 2026-11-30 (the speed train)

- **Date.** 2026-11-30 (+0800). Workflow M2-REDESIGN, wf_3213f602-211, 9 agents (D M6-ORCH-1944, -1946). Accepted by the orchestrator in D M6-ORCH-1950; the result is DL section 27 (rows M16-END and RD-1 to RD-12).
- **Scope.** Read only: no build, no VM job, no repo write. One new read was an input: HOST-TIE, 2 Path B sessions on ep9-x64 on tag `m15-p0` (DL M16-P1-HOST-TIE-READ).
- **Marks.** M = measured or read, D = derived, G = a guess. Each number below names the file and section that holds its source.
- **Sources.** The 10 files are in [artifacts/30-m2-redesign/](artifacts/30-m2-redesign/README.md). Each copy keeps the line numbers of its original, so the DL cites such as `redesign.md:150` name the same lines there.

## 1. The question

The owner asked: "We stucked at this phase for too long, can you revisit our full plan/goal and redesign how we push forward?" (D M6-ORCH-1944, quoted in the lead of DL section 27).

```
 M0 ── M1 ── M2 ══ OPEN on 1 cell ══► T1 (M5) ─► T2 (M7) ─► v1 (M8)
 the cell   item 3: TypeScript against node --jitless, linux-x64, gate host ep9-x64 (pass: low ends >= 1.000)
            HOST-TIE: jitless 0.977 / 0.985, jit 0.951 / 0.975 (M: TIE:29, :85)
 in hand    a TS gain of x1.062-1.065, read 2 times (SET-15 read 2, SET-16 read 1), merged 0 times
```

## 2. Method

| Step | File | Lens |
|---|---|---|
| Research 1 | [r1-history.md](artifacts/30-m2-redesign/r1-history.md) | The M2 history, months 7-16: the cell by month, the reads, the time and token use |
| Research 2 | [r2-gate.md](artifacts/30-m2-redesign/r2-gate.md) | The gate as written and the A/B read method, calibrated on A/A data |
| Research 3 | [r3-engine.md](artifacts/30-m2-redesign/r3-engine.md) | The engine path: the TS profile, the SET-16 guard cells, the levers and their bounds |
| Research 4 | [r4-roadmap.md](artifacts/30-m2-redesign/r4-roadmap.md) | The full goal, and what the M2 gate blocks |
| Design 1 to 3 | [d1-gate.md](artifacts/30-m2-redesign/d1-gate.md), [d2-engine.md](artifacts/30-m2-redesign/d2-engine.md), [d3-process.md](artifacts/30-m2-redesign/d3-process.md) | 3 redesigns: the gate first, the engine first, the process first |
| Judge | [judge.md](artifacts/30-m2-redesign/judge.md) | A fact check of the 3 designs against the sources; scores; take and reject |
| Synthesis | [redesign.md](artifacts/30-m2-redesign/redesign.md) | One plan, with the decisions D-1 to D-12 |
| Owner page | [owner-summary.md](artifacts/30-m2-redesign/owner-summary.md) | One page for the owner |

## 3. Findings

| # | Finding | Mark | Source |
|---|---|---|---|
| F1 | The open cell moved 24.3 points in 2 bursts (m7 to m8 end: +12.3; m10 to m13 end: +10.8), then stopped: 0 speed merges in 104.6 h of wall time after the m13 end read | M, D | r1 §0 |
| F2 | The engine is not the block. The same TS gain was read 2 times on the same code: SET-15 read 2 S / 0 0.9390 (MERGE), SET-16 read 1 0.9417. It did not merge: SET-15 stopped on a merge-head clause, SET-16 read GUARD-FAIL on 2 guard cells (1.0100, 1.0127) | M | r1 §0 items 3, 4; r2 §0 |
| F3 | Under A/A noise on ep9-x64 the guard almost never fails a null set (168 null guard cells: 0 above 1.010). But a lever cell can jump once: raytrace jit read 0.9992 in SET-15 and 1.0127 in SET-16 on the same binaries. So a set with no true cost reads GUARD-FAIL in about 22% of reads. A confirm stage cuts this to about 2% | M, D | r2 §0 items 3-5, 8 |
| F4 | Both STRONG guard cells come from the S / P members (CHARCODE, TO-BOOL), not from P (CTOR-FIT, SHAPE-CACHE, SRC-HASH). The code cause is the seam: arm S runs side handler copies and an out-of-line arm hop that the merge head does not ship. The fix puts each seam after its member's trigger test | D | r3 §0, §2 |
| F5 | The gate host changed. On ep9-x64 (EPYC 9V45) the gap is 2-6 points, not 0.4-1.7 points as on the earlier boxes; the need table of the plan was 3.5-4.7 times too small | M, D | redesign §1, §2.1; r3 §0 |
| F6 | Records grew and engine code shrank: about 39% of the logged tokens of months 8-16 (122.6 M of 317 M) went to records, rows and checks; in month 16, 60% went to records and 0% of the added bytes were engine code | D | r1 §0 items 5, 6; §6 |
| F7 | M2 is 2.7%-9.8% of the total work and took 59% of the project days. Work that PLAN allows waited behind the cell by orchestrator rows, not by PLAN (the RT lane, M4 CORE, T1 prep); each week that M2 stays open moves v1 by one week | D | r4 §0 |
| F8 | No design wins alone (judge totals 39, 40, 39). Each has one part to take and one to reject. Defects: 2 designs claim that the merge head drops the CHARCODE hop (false); all 3 change option R beyond its registered words; a gate read after every merge raises the false-pass odds with each look (3 looks under the GC-4 rule of design 1: 14.5%) unless the exit read of the frozen candidate is the read of record | M, D | judge §0, §1 |

## 4. Decisions taken

The orchestrator accepted the synthesis (D M6-ORCH-1950). Each decision is one row of DL section 27.

| ID | Decision (short) | DL row |
|---|---|---|
| D-1 | The speed train: a lever or a small set is a car, read when it is ready; car 1 = P, car 2 = C' (+ T'), car 3 = the K set + JIT-LEAN-V2 | RD-1 |
| D-2 | The read form AB-STD-1: form F1b with 6 changes, among them a confirm stage for a STRONG or WEAK guard cell | RD-2 |
| D-3 | A gate read after each merged speed head (GR-n); a pass must hold 2 times (GR-n and the exit read of record) | RD-3 |
| D-4 | What ends the M2 engine line: the jitless build as written; the jit TS cell by option R in its registered words | RD-4 |
| D-5 | DEBT-5b, one dated door on 2026-12-10 24:00: T1 work that runs JS may start under a named x86 TS debt; M2 stays OPEN | RD-5 |
| D-6 | When T1 code that runs JS may start on the pass path | RD-6 |
| D-7 | The lanes open now (T1 design and JIT infra, RT, AOT; M4-CORE and SPEC later), with the switch-path merge rule | RD-7 |
| D-8 | The VMs: one queue file per VM, VM check jobs for lanes with no Mac compile slot | RD-8 |
| D-9 | Records: DL row form v2 (at most 1,500 B, one evidence file with one sha256); no plan v22 | RD-9 |
| D-10 | The host: ep9-x64 stays the protocol host; no purchase now | RD-10 |
| D-11 | The 2 open product items of the set: C' with the stack test; the CTOR-FIT leave rule as built | RD-11 |
| D-12 | The guard on this redesign: the kill rule (redesign §9.2) and MODES-CHECK at every phase tag | RD-12 |

The 4 owner items run on their defaults until the owner strikes one: Q1 T1 work under a named debt from 12-10, YES; Q2 option R for the jit build, YES; Q3 a bare-metal EPYC 7763 gate host, NO PURCHASE NOW; Q4 MODES-CHECK at each merge tag, YES (redesign §3.2; DL section 27 lead).

## 5. What came next

- The lane designs of D-7 are [R31](31-m2-month16-lanes.md). Their ADRs are H38 (T1), H39 (the root cause of the x86 TS gap, for DEBT-5b F5) and H40 (the runtime host contract); see DL M16-ADR-FILE.
- The odds in redesign §6.4 and the owner page are guesses (G): a speed merge by 12-02 about 85%; the engine line by 12-10 about 30-40%; T1 code that runs JS by 12-11 about 85-90%.

## 6. Limits

- Each design and the synthesis plan dates after 2026-11-30; every such date is G (redesign §5).
- The cause of the one-off lever-cell jump (raytrace jit, F3) is not known (r2 §3.5).
- The C3 to C4 link of H39 (the named-load stall slots come from the 4-load chain) is not measured; the cycle shares are Zen 4 shares, because ep9-x64 has no vPMU (r3 §1; H39).
