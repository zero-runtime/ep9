# R37 lanes: tokens, seats, pause order and the slot map

- Evidence file of decisions-log row R37-LANES. Part of [R37](../../37-roadmap-r37.md) section 6.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file.
- Marks: **M** = read at the named source in this round. **D** = derived from M facts (the step is given). **G** = a guess. Every size, seat, token number and aim date is G.
- Short names: DL n = line n of `docs/decisions-log.md`. FP = the forward plan of 2026-12-04 (a scratch file, not in the repo; the evidence file of DL 7028). M6-ORCH-n = an entry of the orchestrator log (scratch). "Lane L1" is the working lane; "L1" alone stays the lazy-compile stage of `docs/plan/01-front-end.md` section 8.

## 1. What the row changes

Row R37-LANES amends item (4) of FWD-MAIN (DL 7028) only:
- the id "lane L1" is the standing lever lane for the V8 13.8 bar (FWD-MAIN said "L1 ends with car 3", M: DL 7028);
- the eval and `Function()` path of L1 lazy compile moves from lane L4 to lane L1;
- lane L9 (RX) has 1 fixed implementer until the RX switch;
- the pause order changes (section 4).

All other FWD-MAIN items stay: no car 4, no new interpreter-speed read form, the T1 producer OFF until the M5a read row, counted fuzz on x64 alone (M: DL 7028 items (5), (6)).

Why (D from M): R35 ranks 1 and 3 sat in lanes that paused 3rd (L4) and 2nd (L9) (M: DL 7028 item 4). The built-in levers had no lane: the w8 batch (7 levers + EVC, 8 items; M: DL 7091 W8-LEVERS-BATCH, DL 7092 W8-LEVERS-EVC) ran as one batch. It was the main speed merge (D) of the span in which the JetStream list moved from 0.500 to 0.614 (M: DL 7099); other merges were in that span too (M: DL 7068-7093).

## 2. Tokens (M tokens a day; G)

The token split is G. It stays in this file and in R37, as it was in FP only.

```text
            never pause          pause last <------------------------------------------> pause first
            L0     L2            L3      lane L1    L9      L4        L5      L8       L6      L7
            orch   gate + exit   T1      13.8       RX      M4 core   RT      GC S2b   AOT     conformance
                   reads         (M5)    levers                                                (the M3 read is L0 + L2)
 was (M)    1.5    1.5           3.5     0          0.5     1.5       2.5     1.25     0.75    1.0     = 14.0
 new (G)    1.5    1.5           3.5     2.5        1.0     1.0       1.5     0.25     0.5     0.75    = 14.0
```

- "was" is FP (M, FP:143). The total 14.0 is G (M: DL 7028, Risk text "14 M tokens a day (G)").
- Lane L3 keeps 3.5. "T1 is the only path to the M5 line" (M: DL 7028).
- The 3.0 more for lane L1 (+2.5) and L9 (+0.5) come from L5 (-1.0), L4 (-0.5), L8 (-1.0), L6 (-0.25) and L7 (-0.25) (D).
- L8 waits for the M3 exit read and the M5a read anyway (M: FP section 3.1; DL 7029 Order clause).

## 3. Seats (at most 6 implementers at once; FP:148, G)

```text
                     until eval lazy merges (aim 01-08)         after it                          after the RX switch (aim 01-12)
 L3 (T1)             2                                          2                                 2
 lane L1 seat A      A1 front end (lazy.rs, eval, bytecodegen)  -> L4: lazy for scripts (C3-b),   step 4, the A8 measure
                                                                   then step 4
 lane L1 seat B      A1 VM side, then F5, batch 1, E8           levers (E8, sets)                 levers
 L9 (RX)             1 fixed: RX1 step 5                        1 fixed: the switch               -> L6 A3-thin if S4b is merged;
                                                                                                     else L8 (F1-F3) or L4 (C1-b)
 M4 seat             1: L5 (RT S5, S6), then L4, L6 by need     1                                 1
```

- Lane L9 gets 1 fixed seat. FP named the old form as a fault: S2b and RX on one implementer "made L8 the hidden long pole of the M5 exit" (M: FP:82-83).
- **The cost (G).** L4, L5 and L6 share 1 seat until eval lazy merges. They lose 1.75 of 4.75 M tokens a day (D from the G numbers above). The M4 exit aim moves to 2027-03 (G). This is owner item OW-9 (a statement with a default).
- **A3-thin.** It stays in lane L6, after T1 S4b (M: FP:134). It starts when the L9 seat is free. So the K-A3 pre-check can fall after the M5 exit; it "does not gate M5" (M: `docs/plan/09-milestones.md:141`). CF-1 and CF-4 then run at the first baseline-AOT unit. Their freeze gate is M8 (M: `docs/adr/README.md` section 3.4), so the contract is safe; the date is not.
- Compile slots: the 2 Mac slots (cargo check and fmt only) stay with L3 and L5. All other seats build and test through the arm64 VM queue (M: FP:84-85).

## 4. Pause order

```text
 old (M: DL 7028 item 4):  L7 -> L9 -> L4 -> L5 -> L6 -> L8 -> L3                  L1 "ends with car 3"
 new:                      L7 -> L6 -> L8 -> L5 -> L4 -> L9 -> lane L1 -> L3       L0 and L2 never pause
```

- R35 rank 3 (in L9) paused 2nd and rank 1 (in L4) paused 3rd (M: DL 7028; R35 section 9.2). They are now 6th and 7th of 8 (D).
- "L7 pauses first" means the conformance batches. The M3 exit read is L0 and L2 work and does not pause.

## 5. The slot map (2026-12-15 .. 2027-01-15)

Batch slots are Tue + Fri (M: DL 7029). One read holds the line for about 5 h (D from M: M6-ORCH-2766, M6-ORCH-2801). So a slot day takes at most 2 reads (G). ep9-x64 is closed for reads from the 12-29 night to about 01-02: the counted fuzz and the sessions at the M3 exit head (G).

| Slot | Read 1 | Read 2 (only if READY) | T1 (lane L3) | Not allowed |
|---|---|---|---|---|
| 12-15 Tue | the H0 batch (T1-PERF, PR 3, PR 4a, `ep9c` PR #73, MOD-P1, the CDP fix PR #74): GR-10 | - | PR 3, PR 4a, T1-PERF | - |
| 12-18 Fri | the H0 batch of the lanes; the SHIM-TOSTRING fix (M3 item 6) rides it if it is H0 (R-C 0, no engine effect) and needs no H05 row | the SHIM-TOSTRING fix if it is class E and needs no H05 row (its own read) | S4b if READY; the CALL car base is cut after the read | - |
| 12-22 Tue | DEPS-BUMP-4 (oxc first) | 1st the SHIM-TOSTRING fix if it missed 12-18 or needs an H05 row (a miss of 12-22 moves the M3H tag); 2nd the T1 CALL car (else it takes the T1 slot of 01-05); 3rd lever batch 1 (its own amend row) | the CALL car verdict merge | after this slot: no class E or class C merge into the M3 exit head |
| 12-25 Fri | the H0 batch | - | H0 parts only | class E, class C |
| 12-29 Tue | none: merges of docs and tools only, no path of the freshness lists (M: `tools/xtask/src/m3_exit.rs:130-146`); then the tag of the M3 exit head | - | - | every merge under `crates` |
| 01-01 Fri | none (ep9-x64 runs the fuzz) | - | - | every on-list merge |
| 01-05 Tue | DEPS-BUMP-5 | the T1 slot: the CALL car if it missed 12-22, or S6 parts (class C; the producer stays OFF) | yes | before the M3 exit read row: class E ON, T1 ON (FWD-MERGE); the test262 bump (R37 section 4: a head cut after it needs a new item 2 form row) |
| 01-08 Fri | eval lazy (class E, alone; after the M3 exit read row) | UNICODE18-MOVE (an H26 rewrite, the test262 bump) if READY, after the M3 exit read row; if it misses, the next free read after the read row, and the RX switch waits for it | - | - |
| 01-12 Tue | the RX switch (class E, alone) | lever batch 2 | - | - |
| 01-15 Fri | E8 | the T1 slot | yes | - |

- Read demand from 12-15 to 01-15 is 13 reads in 10 slots (D, from the table). The SHIM-TOSTRING fix adds 0 reads in the 12-18 H0 batch or in read 2 of 12-22 (the CALL car then takes the T1 slot of 01-05), and 1 in read 2 of 12-18 (D). Without the map, T1 had no named slot after 12-15.
- **M5a (G).** Lane L3 keeps its tokens and seats. It loses the 12-25, 12-29 and 01-01 slots for class C merges. The M5a aim moves from FP's "6-10 weeks" from 12-05 (01-16 .. 02-13, D) by about 1 week, to 01-23 .. 02-20 (G).
- Every date in this file is an aim (G). A missed aim moves no gate.
