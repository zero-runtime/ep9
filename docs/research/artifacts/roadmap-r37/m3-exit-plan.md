# R37 M3 exit: the state on 2026-12-13 and the plan for one quiet head

- Part of [R37](../../37-roadmap-r37.md) sections 3.2 and 4.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file; `cargo xtask m3-exit` was not run.
- Marks: **M** = read at the named source in this round. **D** = derived from M facts. **G** = a guess. Every aim date and box time is G unless marked.
- Short names: DL n = line n of `docs/decisions-log.md`. P09 = `docs/plan/09-milestones.md`. MX = `tools/xtask/src/m3_exit.rs`. M2X = `tools/xtask/src/m2_exit.rs`. M3H = the one head that the M3 exit read reads. M6-ORCH-n = an entry of the orchestrator log (scratch). "The forward plan" = the scratch plan of 2026-12-04 and its M3 map.

## 1. The state of each exit item

No M3 exit read row is in the decisions log (M: a search of the log; the newest M3 row is DL 7034). The reader is built (M: MX exists, 2,576 lines).

| Item | Exit line (M: P09:118-123) | State on 2026-12-13 | What is open |
|---|---|---|---|
| 1 | test262 >= 97.5% per file | 99.07% (D: 497 fail lines on each of 4 targets, M: the expectations files; 53,119 of 53,616 files) | nothing |
| 2 | intl402 >= the SpiderMonkey rate, same test262 commit; Temporal >= 97% | passes at the pin (M, the forward plan M3 map) | The SpiderMonkey rate was read at test262 e4fbf57, not at the pin d53ebc8b (M, the routes board). The line says "on the same test262 commit" (M: P09:119) |
| 3 | Every M2 gate still green | The linux-x64 lines hold at GR-9 (M: DL 7103). The Mac cells were last read in window gw13-20261203 and the Windows cells on 2026-12-03, both at `m17-p0` (M: DL 7001, 7002). **0 of 4 m2-exit reports exist at any head of today (D)** | 4 fresh m2-exit reports at M3H (section 3) |
| 4 | Nightly GC-stress test262: 0 new failures | No nightly job. The reader list `GC_FORM_ROWS` is empty, so the cell reads OPEN (M: MX:126) | a form row, a reader PR, the nightly runs to M3H, the run at M3H |
| 5 | Fuzzilli 2,000 CPU-h, 0 unique crashes | 521.17 counted CPU-h at head cfdec3e7 (D: 521.1653, M: DL 7000) | see finding 1 |
| 6 | All lone-surrogate eval cases pass | the 11 test262 files pass (M, the forward plan M3 map) | route SHIM-TOSTRING (open, due M3; M: DL 4646, 4657); a scope row |
| + | test262-full, FASTDIFF, Spike C | moved to this read by FWD-MAIN item (3) (M: DL 7028) | run at M3H |

## 2. Two findings

**Finding 1 (item 5; D from M code).** A fuzz record counts only if it is fresh: its commit is HEAD, or an ancestor with no change in 10 paths since. The first path is `crates` (M: M2X:229-240, :293). The 521.17 hours are of cfdec3e7. `crates` changed after it: 287 commits touch `crates` from cfdec3e7 to 069903f5 (M: `git log`). So at any head of today the reader counts 0 of them (D; the reader was not run). By the tool as built, 2,000 CPU-h are left, not "about 1,479" as the routes board says.
- 2,000 CPU-h at 31.6 CPU-h per wall hour on ep9-x64 (D: 521.17 CPU-h in 16.5 h; 59,400 s, M: DL 7000) = about 63 h of ep9-x64 alone (D).

**Finding 2 (item 3; M).** The reader takes one m2-exit report per target, 4 targets. Each must be fresh for 15 paths; the first is `crates` (M: MX:27, :130-146). A report that is not given reads NOT-RUN. GR-9 is 2 Path B sessions on ep9-x64: 1 input of 1 column (M: DL 7102). The M2 exit needed more (M: DL 6979, 6998, 7001, 7002, 7003): a quiet window on the owner's Mac (2 nights; 8 + 4 + 6 = 18 tries, D from M: DL 7001), 2 Windows VM sessions, the exit-inputs run, FASTDIFF, the P-gates form, the fuzz record, and the read of 4 columns on ep9-arm64. It took 2026-12-01 to 12-03 (D).

## 3. The plan: one quiet head, 4 columns, a slip rule

**The quiet-head rule.**

```text
 12-21 night   cycle-3 health fuzz (8 h, both VMs, uncounted)            D: cycle ends are 12-21, 12-28, 01-04 (M: DL 7032, cycle 2 to 2026-12-14 24:00)
 12-22 slot    LAST slot for a class E or class C merge into M3H
 12-25 slot    H0 and off-list merges only
 12-28 night   cycle-4 health fuzz on the line head                      it sees every engine path of M3H
 12-29 slot    docs and tools only: no path of the freshness lists       -> tag M3H, only if the 12-28 night reads 0 crash files
 12-29 night   counted fuzz starts on ep9-x64 alone, about 63 h (D)      the month-17 end (owner rule: counted fuzz at the month end)
```

- Why: item 5 allows 0 crashes in 2,000 CPU-h. A crash fix changes `crates`. Then every counted hour and every M3H input is stale (D from M: M2X:229-240, :293; MX:130-146). The M2 campaign had 0 crashes in 521 CPU-h (M: DL 7000); this one is 3.8 times longer (D).
- A crash file in the 12-28 night: fix it, then wait for the next clean night. The tag moves; no counted hour is lost.

**The 4 columns of item 3.** One fresh m2-exit report per target at M3H.

| Column | Inputs at M3H (the M2X-TICKET form, M: DL 6979; win-x64 as amended by M2X-WINVM-PRE, M: DL 6997) | Host and time (G unless marked) | Lane |
|---|---|---|---|
| linux-x64 | 4 Path B sessions: 2 in the GR form + 2 in the exit-read form (RD-3: a pass must hold 2 times); the exit-inputs run (`--mem`, `--jetstream`) | ep9-x64 alone, arm64 idle; about 2.8 box-h (D: 4 x about 42 min, M: M6-ORCH-2766), after the fuzz ends | L2 |
| mac-a64 | the GW13 quiet window, both builds, on the same binaries (M: DL 6998) | the owner's Mac, night hours 12-29 .. 01-02; the M2 window took 2 nights (M: DL 7001) | L2; owner item OW-11 |
| linux-a64 | the m2-exit column inputs on ep9-arm64; the speed cells and the d8 half of the cap are N/A by design (M: M2X:30, :41) | ep9-arm64, about 2 h | L2 |
| win-x64 | 2 VM sessions S1 and S2 (a rerun slot S3), each its own VM start, alone; the host stop of DL 6997. The compare is the 2-box form of the 2 sessions, with no `legs` key (M: DL 6997; read as DL 7002). Read: `cargo xtask m2-exit --host x86_64-pc-windows-msvc --pathb <compare>`, with NO `--linux-pathb`: with it a compare with no legs reads NO AGREEMENT (M: M2X:2850-2873; D); without it the cell keeps the Path B form (M: M2X:2815-2831, :2086-2096). The cross-host check is apart: I1 (`--gate` the VM session n, `--linux-gate` the Linux x64 exit-read session n at M3H), information only, with the one-way stop of DL 6997: a whole interval under 0.9 = no tag. A straddle of 0.9 is OPEN; by the strict default it is also no tag until the owner's words (it did not arise at M2, M: DL 7002) | the Windows VM in the fuzz hours: started, run, deallocated again, never deleted (owner rule); I1 after the Linux sessions | L2 |
| all | `--exec` and the GC shards from the dispatch run of `ci.yml` on the M3H tag (a tag push starts no run, M: `.github/workflows/ci.yml:95-104`); FASTDIFF and Spike C on ep9-arm64; the P-gates form; the fuzz record | CI + ep9-arm64 | L2 |
| read | `cargo xtask m2-exit` in 4 columns, then `cargo xtask m3-exit`, on ep9-arm64 | 1 day | L2, L0 |

**The rows before the data (rule 96).** The names are proposals; the orchestrator writes them. Route M3X-OPEN-ITEMS.

| Row | Holds | Due |
|---|---|---|
| M3X-FORM-2 | Item 2: run the SpiderMonkey intl402 rate at the pin d53ebc8b on a VM. The e4fbf57 number is not accepted: the line says "on the same test262 commit" (M: P09:119) | 12-22 |
| M3X-GC-FORM + a reader PR | Item 4, in the M3-G1-READING form with the words "No gate line moves" (M: DL 7034). Default, the strict form by the words of P09:121 ("Nightly GC-stress test262"): one GC-stress test262 run (the `test262-gc` shards of `ci.yml`, 4 targets) of the line head each night from this row to M3H, started by `workflow_dispatch` on the line ref. Facts (M: `.github/workflows/ci.yml:95-104`, :588-591; `docs/plan/12-governance.md` section 3.2): no `schedule` trigger; a push to the line and a tag push start no run; a PR into the line runs the shards on its merge ref unless it is docs only. A night is skipped only if the head did not move since the last green nightly run (the planned rule of section 3.2). The reader input is the dispatch run on the M3H tag. A new failure in any run must be closed (fixed or reverted) before the M3H tag, and the next nightly run must be green; one that is open at M3H fails the item. The row names who starts the runs and the series file (1 line per night: date, run id, head commit, shards per target, new failures, closing commit). The read row holds that table; a missing night reads OPEN. The reader PR adds the row id to `GC_FORM_ROWS` and a required series input with a shape check (each commit an ancestor of the read head, every shard present, 0 open failures; the code review rules of `12-governance.md` section 4.2); 0.5-1 agent-day (G). Both must be in the read root (M: MX:1146-1160). The soft form (the CI shards of each PR into the line in place of a nightly run) is owner statement OW-12 and is not used without the owner's words (RD-12) | 12-22 |
| M3X-ITEM6 | Item 6, default the strict form by the words "All lone-surrogate eval cases pass" (M: P09:123; H05:69 "every"): the 11 files of the reader list (M: MX:30) AND route SHIM-TOSTRING, which stays due M3 (M: DL 4646, 4657): `Function.prototype.toString` of eval code with a lone surrogate gives the source text, not U+FFFD, and the same for `$262.evalScript` (M: DL 4646). No test262 file sees the case (D), so the fix PR adds workspace tests; the read row names them with their result in the CI run on the M3H tag. The fix is engine code: it merges by the 12-22 slot, or the M3H tag moves. First a design note with the change kind against H05 A2 (Frozen; G: a VM store of the original string); if it needs a rewrite of a Frozen H05 part, that goes to the owner as a statement then (RD-12). Size G: 2-4 agent-days, VM role. The soft form (the 11 files only, by the tag [T262]; SHIM-TOSTRING due M4) is owner statement OW-12 and is not used without the owner's words (RD-12) | 12-22 |
| M3X-FUZZ-PRE | Item 5 by the tool as built: 2,000 counted CPU-h of campaigns fresh at M3H, 0 open unique crashes; x64 alone (M: DL 7028 item (6)); arm64 hours count only after their own row | before the campaign |
| M3X-TICKET | The inputs per column (table above); PASS = every cell PASS; the read root; the slip rule below | at the tag |
| M3X-MAC-PRE, M3X-WINVM-PRE | The M2X forms at M3H: M2X-MAC-PRE (M: DL 6998); M2X-WINVM-PRE (M: DL 6997, read as DL 7002): `--pathb` only, no `--linux-pathb`, I1 apart with its stop | before each window |

**The read root.** Default: no hold of the line. The read runs in a records branch cut at M3H that takes only free paths (`docs`, `tools/xtask`; M: DL 6979 "free: ... tools/xtask, docs"). The tag `m3-exit` names that branch head; the branch then merges into the line. Why: a hold from 12-29 to the read would stop every on-list merge (at aim, all at 01-05: DEPS-BUMP-5, the T1 slot, and RX1 step 5 code if it missed 12-25) for a week (D). Class E ON and T1 ON stay OFF on the line from the M3H tag to the read row (FWD-MERGE; row R37-EVAL-LAZY-ORDER). The read row names the line head of its day and each on-list merge after M3H with its gate word; the PASS is of M3H. These merges keep the test262 pin, so the form rows still fit a new head cut after them on a slip (all inputs again; D). The test262 bump (UNICODE18-MOVE) does not: M3X-FORM-2 names the pin d53ebc8b, and MX item 2 reads OPEN for a rate of another pin (M: MX:26). So the bump waits for the read row (R37 5.3, RM-8). The ticket row says this before the data. Fall-back: the M2 form (a hold and a fast-forward). The M3 lane must dry-run the reader on that branch before the tag (R37 section 13, limit 7).

**The slip rule (in M3X-TICKET, before the data).**

```text
 event                                    act                                                       cost
 a crash in the counted campaign          fix; new head M3H' after a clean health night;            about 63 h of ep9-x64 per campaign (D)
                                          ALL inputs again at M3H'. One more counted campaign
                                          may start in the same month-end window if it starts
                                          by 01-09; else at the month-18 end (owner item OW-14)
 no VALID Mac window by 01-05             the mac-a64 column reads NOT-RUN; the exit stays OPEN;    nights
                                          next free night. No softer form (RD-12)
 one input fails for a host reason        only that input runs again, at M3H                        hours
 an M3 item fails on engine code          the read fails at M3H; new head; all inputs again         as line 1
 no read row by 2027-01-19                the orchestrator writes an order row for the RX switch:   1 row
                                          form (a) of R37-EVAL-LAZY-ORDER (into a new read head, all inputs again), else it waits (b)
```

Aim: 2027-01-06 (G), if the fuzz and every column are valid on the first try, and the SHIM-TOSTRING fix is merged by the 12-22 slot.
