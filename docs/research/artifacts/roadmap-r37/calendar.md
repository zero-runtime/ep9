# R37 near calendar (2026-12-14 .. 2027-01-18) and VM hours

- Part of [R37](../../37-roadmap-r37.md) sections 6.5 and 11.
- Date 2026-12-13 (a Sunday, D). ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file.
- Marks: **M** = read at the named source in this round. **D** = derived. **G** = a guess. **Every date after 12-15 is an aim (G).** An aim is no gate. All times +0800.
- Short names: DL n = line n of `docs/decisions-log.md`. M3H = the one head that the M3 exit read reads. M6-ORCH-n = an entry of the orchestrator log (scratch). The lanes L0-L9 and "lane L1" are those of [lanes.md](lanes.md).

## 1. VM hours

```text
 12-15  GR-10: ep9-x64 alone, arm64 idle, queue paused (M: DL 7006: Path B sessions keep arm64 idle). THEN the d8 builds on x64 (untimed).
 12-16  day: the arm64 queue is open for the lanes. Night (+0800): the 2x2 sessions on x64 alone; arm64 idle and the queue paused (the PERF2 form, M: DL 7098).
 12-17  step 0b on ep9-x64, untimed. The arm64 queue stays open.
 rule   timed x64 jobs run in the +0800 night where they can. Lane L1 needs the arm64 queue at least 12 h a day (G).
        If a day gives less, the A1 prototype date (12-19) moves by that day.
```

## 2. The calendar

| Date | Day | What | Lanes |
|---|---|---|---|
| 12-14 | Mon | FUZZ-H-C2: start 06:00-08:00, 8 h, both VMs. No VM job and no queue job until the run ends (M: DL 7080; M6-ORCH-2766). The REVIEW 2 row (RD-12, M: DL 6962). The G8-CAP-C3 row is appended by 24:00 (M: M6-ORCH-2766, M6-ORCH-2768). No VM needed: the R37 PR text; the eval-lazy design note; the 2x2 job and its row draft; the M3 form row drafts; TC-1 step (a). The R37 PR is pushed after the fuzz run ends (the push gate uses the arm64 VM) and before the 12-15 batch push; if it misses that, after the GR-10 hold ends (rule 110, M: M6-ORCH-2794) | L0, L2 |
| 12-15 | Tue | Slot 1: the H0 batch; GR-10 on x64 alone. After GR-10: the d8 source fetch and the 4 builds on ep9-x64 (untimed; no data) | L2, lanes |
| 12-16 | Wed | Row V8-138-2X2-PREREG on the line. Night: the 2x2 sessions. The A1 prototype starts | L2, lane L1 |
| 12-17 | Thu | Step 0b on ep9-x64 (untimed). Row V8-138-2X2-READ. MODES-W72 due (the routes board). The owner status with the statements OW-8, OW-11, OW-12 | L0, L2 |
| 12-18 | Fri | Slot 2: the H0 batch of the lanes (T1 S4b if READY); the SHIM-TOSTRING fix, in the batch if H0, else read 2 (only with no H05 row); the CALL car base is cut after the read | L2, L3 |
| 12-19 | Sat | The A1 prototype number against its line. The 0b note in `docs/measurements/` | lane L1 |
| 12-21 | Mon | The G8-CAP-C4 row by 24:00. Night: the cycle-3 health fuzz (its own row) | L0, L2 |
| 12-22 | Tue | Slot 3: DEPS-BUMP-4; then the SHIM-TOSTRING fix if it missed 12-18 or needs an H05 row, else the T1 CALL car or lever batch 1. **The last slot for class E or C into M3H.** The M3 form rows are due (items 2, 4 with the reader PR, 6); the nightly GC-stress dispatch starts. The SpiderMonkey intl402 run at the pin | L2, L3, L7 |
| 12-24 | Thu | The MODES check (7 days after W72) | L0 |
| 12-25 | Fri | Slot 4: H0 and off-list merges only (RX1 step 5 code if it is H0) | lanes |
| 12-28 | Mon | The G8-CAP-C5 row by 24:00. Night: the cycle-4 health fuzz on the line head | L0, L2 |
| 12-29 | Tue | Slot 5: docs and tools merges only. If the night is clean: **tag M3H**; rows M3X-TICKET, M3X-FUZZ-PRE, M3X-MAC-PRE, M3X-WINVM-PRE. Night: the counted fuzz starts on ep9-x64 alone | L2, L0 |
| 12-30 .. 01-01 | | The counted fuzz, about 63 h (D). In these hours: the CI run on the tag, by dispatch (exec + GC shards, 4 targets); FASTDIFF, Spike C, test262-full on ep9-arm64; 2 Windows VM sessions (the 2-box form, DL 6997); the Mac window at night (OW-11). The MODES check by 12-31. The 01-01 slot 6: off-list merges only | L2 |
| 01-01 .. 01-02 | | The fuzz ends (D); its read row. Then x64 alone: 4 Path B sessions at M3H and the exit-inputs run | L2 |
| 01-03 .. 01-05 | | `xtask m2-exit` in 4 columns, then `xtask m3-exit`, in the records branch. 01-04: the G8-CAP-C6 row by 24:00; night: the cycle-5 health fuzz | L2, L0 |
| 01-05 | Tue | Slot 7: DEPS-BUMP-5; the T1 slot (the CALL car if it missed 12-22, or S6 parts). No class E ON, T1 ON or test262 bump before the read row (FWD-MERGE; row R37-EVAL-LAZY-ORDER; R37 section 4) | L2, L3 |
| 01-06 | Wed | **The M3 exit read row** (aim). From here: GR-n for speed heads and class C only; eval lazy at the next slot; S2b ON and lazy for scripts each by their own class E read | L0 |
| 01-08 | Fri | Slot 8: **eval lazy ON** (class E, alone, its own read; only if the read row is in the log); UNICODE18-MOVE if READY (read 2; also only after the read row). F5. The A8 measure. Row PERF3-PREREG, then PERF-3 at the tag after it: the first TL-138 cell with the lever | lane L1, L7, L9 |
| 01-11 | Mon | The G8-CAP-C7 row by 24:00 | L0 |
| 01-12 | Tue | Slot 9: **the RX switch** (class E, alone); lever batch 2 | L9, lane L1 |
| 01-15 | Fri | Slot 10: E8; the T1 slot | lane L1, L3 |
| 01-16 .. 01-18 | | Row PERF4-PREREG, then PERF-4: TL-138 after steps 1, 2, 5 and the sets. Re-rank the list with the 0b note and the pin data. `xtask m4-exit` as a status record | L2, lane L1 |

After that: the step 4 design note and build; the M5a read (aim 01-23 .. 02-20, G); the M4 exit read (aim 2027-03, G).
