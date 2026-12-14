# R37 critic dispositions: the 31 findings of the 2 critiques and what each changed

- Part of [R37](../../37-roadmap-r37.md). Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5.
- Two critics (governance and gates; the target and the evidence) read the first roadmap design. The final design took each finding. Both critiques and both designs are scratch files of this round and are not in the repo; this file keeps the dispositions. [Changed after this record by the Codex r1 round (2026-12-13): SPEED-1 (the eval-lazy order: in a read head or after the read row), SPEED-2 (the win-x64 form is DL 6997), SPEED-9 (the eval-lazy merge aims at 01-08, the first slot after the M3 exit read row), GOV-8 (the item 4 and item 6 defaults are the strict forms; the trigger cite is P12 section 3.2). The record rows stay as written.]
- Marks: **M** = read at the named source in the revision round. **D** = derived. **G** = a guess.
- Short names: DL n = line n of `docs/decisions-log.md`. Pnn = `docs/plan/nn-*.md`. Hnn = `docs/adr/Hnn-*.md`. AR = `docs/adr/README.md`. MX = `tools/xtask/src/m3_exit.rs`. M2X = `tools/xtask/src/m2_exit.rs`. AA = [the R35 area A note](../v8-13-8/area-a-parse-compile.md). M6-ORCH-n = an entry of the orchestrator log (scratch). "The forward plan" = the scratch plan of 2026-12-04 and its maps. The routes board = the scratch routes table.
- The ids are the new ones (the map is in [README.md](README.md)): CF-n, TC-n, OW-n, RM-n, M3H, "lane L1".
- The section numbers in the last column are those of the final design (scratch). R37 sections: design 1 = R37 3; design 2.3 = R37 4; 2.4 = 5.6; 3.1 = 5.1-5.2; 3.2 = 5.3; 3.3 = 5.4; 3.4 = 5.5; 4 = 6; 5 = 7; 6 = 8; 7 = 9; 8 = 10; 9 = 11; 10 = 12 and the PR change list; 11 = 13.

One row per finding. "Re-check" = the cite that the designer read again in the revision round (M). ACCEPT = the design changed as the critic asked. PARTLY = changed, with a stated difference. No finding was rejected: each load-bearing cite held at the source. One critic cite was off by one line and is corrected here: the ep9_vm edge is at ep9_rx1 lib.rs:18 (the critic wrote :19); the fact holds.

## 1. Governance and gates (the governance critique, 17 findings)

| ID | Sev. | Verdict | Re-check (M) | What changed |
|---|---|---|---|---|
| GOV-1 | high | ACCEPT | DL 6962 (RD-12 words); M6-ORCH-2782 (the owner sentence: "soon", "learn", no line); P09:146; P02:20, :32; AR:67 | No gate cell moves. OW-8 default is "no move", as a statement. Row 4 clause (3) rewritten. `V8-138-PIN-LIVE` dropped. The P10:138 note says "no comparator of this list changes" (3.1, 8, 10.2 row 8, 10.4) |
| GOV-2 | high | ACCEPT | MX:27 (item 3 text), :130-146, :1080-1130; DL 6979, 6998, 7001, 7002, 7003; DL 7102 | Item 3 state corrected (1.1, finding 2). 4 columns, a ticket row, the Mac and Windows inputs, 4 Path B sessions; aim 01-06 (2.3, 9) |
| GOV-3 | medium | ACCEPT | P09:107; M2X:274 (`d8-jitless`, 1.8); DL 7103; P02:25; `shells.toml:23-26` | The 1.8 cap is out of the moved set; it keeps d8 15.8.24 in every read. One table line per open speed line (3.1) |
| GOV-4 | medium | ACCEPT | P02:28 (G10); DL 6998 | "2 pin hosts" is tied to "tracked line only". Row 4 clause (3): a cell moves only when the pin runs on every hard host (3.1) |
| GOV-5 | medium | ACCEPT | DL 7029 (GUARD "with no gain claim"; class E "never in a batch"; "at most 1 car in flight"); DL 7028; DL 7091 | New row 5, `R37-LEVER-READ`; 1 amend row per lever set; the class C slot order (3.4, 10.4, 10.5) |
| GOV-6 | medium | ACCEPT | DL 7032 (cycle 2 dates; "needs its own cap row first"); DL 6316; AR:74-80; M6-ORCH-2768 (cycle-3 cap has no H04 line) | 1 cap row before each of cycles 4-7; A8 +2, CF-2 +2, H08 0 / +1; H04 0 / +4 (5.3, 10.5) |
| GOV-7 | medium | ACCEPT | H04:5, :49, :53, :72, :78-81, :86, :100; AR:64; `lazy.rs:19-21`; DL 7029 (append ledger) | The design note is early and changes no ADR. The H04 rows land in the A1 PR with gate output. H04-Q4, the H14 append and the P3 cell are named (2.4) |
| GOV-8 | medium | PARTLY | P09:121, :123; MX:126, :1146-1160; the routes board; DL 7034; P12 section 4.1 (CI runs every job on a push that is not docs only) | Item 4 form = CI shards of each line push + the M3H run, in the M3-G1-READING form, with a 1-line reader PR. One difference: the critic wrote "any new failure from the form row to the head fails the item"; the design says such a failure must be closed before the tag, and an open one fails the item (a red night that is fixed does not fail a nightly form for ever, D). Item 6 has its reason. Both are owner statement OW-12 (2.3, 8) |
| GOV-9 | medium | ACCEPT | DL 6953 (RD-3 "a revert commit of that merge"); MX:130-146; M2X:229-240, :293 | A lazy-path failure fails the read at that head; all inputs again. The revert stays a revert commit. The cost is in the Risk cell (2.4, row 3) |
| GOV-10 | medium | ACCEPT | AR section 3.4 table (H03, H13, H17-H19, H21, H24, H29, H31-H35, H37 rows); H19:7, :75; H38:196 | CF-7 gets H19 external strings. Section 5.2 lists every freeze point from M4 exit to M8 exit |
| GOV-11 | medium | ACCEPT | `docs/upstream/README.md` (rules and both rows); `docs/upstream/oxc-parser-recursion-check.md:6`, :13-17; P12 section 5; P11:98 | TC-1 = a ready check by a second agent, then "ready to post" as a statement. No date on the owner. "With no post: patch 0002 stays". TC-2 gets a ready check on the pin 0.160.0 (the designer's addition) (6, 8, 9) |
| GOV-12 | low | ACCEPT | P09:10 ("T0-T3", "L1"); DL 6998 ("Owner O1"); grep of `docs/` for the new prefixes: 0 hits | RM-, CF-, TC-, OW- ids; "lane L1" in full. Also "H3" -> "M3H" (the designer's addition: H3 is ADR H03) |
| GOV-13 | low | ACCEPT | M6-ORCH-2794, M6-ORCH-2801 (rule 110 hold); DL 7064, 7098 (a row before each PERF read) | Row `V8-138-2X2-PREREG` with a line that decides; "the sessions do not start before the rows are on the line"; PERF3 and PERF4 rows; "the file end at merge time" (3.1, 9, 10.5, 10.7 check 13) |
| GOV-14 | low | ACCEPT | H01:5, B1 and B4 rows; P01:181-182; P02:40 (N7) | Step 4 has a design note, a kind review and a P01 note before it is a route; every early-error check stays eager (3.2, 5.3) |
| GOV-15 | low | ACCEPT | DL 6959 (RD-9 "one board"); DL 7003 (status words); DL 6978 (row id XR1-READ); DL 7023 (T1-UNLOCK) | P09 section 9 holds facts that do not move; no date or head in the P09:115 note; the 2 status phrases are in the P09:101 note; row ids fixed; the 3 drift notes leave the PR (10.2, 10.3, 7) |
| GOV-16 | low | ACCEPT | P02:25, :39; DL 6045 (rule 100); DL 7079, 7090 (line R missed, no act) | N6 has no trigger here; data goes to the owner as a statement. T0 layout keeps rule 100 and the RD-3 revert line only (7, OW-13) |
| GOV-17 | low | ACCEPT | DL header line 6; DL 7028, 6975 (rows that quote the words); the original `verify.md:53`, :183 (cleaned in the copy); the R35 and R36 `README.md` diffs (35 and 34; both add a row at line 61) | Rows 1 and 4 quote the owner sentence. Row 1 points to the M3 rows. The 2 name rules are in the clean rules. Merge order and count 37 are in 10.1 and 10.2 |

## 2. The target and the evidence (the speed critique, 14 findings)

| ID | Sev. | Verdict | Re-check (M) | What changed |
|---|---|---|---|---|
| SPEED-1 | high | PARTLY | M2X:229-240, :293, :3075-3088 (fresh; `crates`); MX item 5 text; DL 7000 (0 crashes in 521 CPU-h); AA:443-446; M6-ORCH-2764 (a slot ran 2 days late) | Fixes 1-3 taken: the quiet-head rule; eval lazy in M3H only if merged at the 12-22 slot; health fuzz nights in the calendar. Fix 4 differs in place: the slip rule is in M3X-TICKET and the R37 doc, not in DL row 1 (GOV-17 asks the opposite; limit 13). Fix 5 differs in form: a fall-back date (01-19) and a named row form, written then (2.3, 2.4, 9) |
| SPEED-2 | high | ACCEPT | as GOV-2; DL 7001 (2 nights, 18 tries); DL 7002 (2 Windows sessions, each its own VM start) | The 4-column table; OW-11 for the Mac window; Windows sessions in the fuzz hours (the pair compare needs the Linux sessions, so it comes after); aim 01-06 (2.3, 8, 9) |
| SPEED-3 | medium | ACCEPT | the forward plan :82-83, :148 and its L9 row ("1 impl + 1 check") | Lane L9 has 1 fixed seat until the RX switch. The lanes without a seat are named; the M4 aim moves to 2027-03 (4.2) |
| SPEED-4 | medium | ACCEPT | DL 7028 ("T1 is the only path to the M5 line"); DL 7029; M6-ORCH-2768 (the CALL car in the cycle-3 cap) | Lane L3 keeps 3.5 M tokens. A slot map with named T1 slots. The M5a aim moves by about 1 week (G), stated (4.1, 4.4) |
| SPEED-5 | medium | ACCEPT | DL 7028, 7029; R35 ranks 5, 13, 32; R35 "no area note has a technique" text | Row `R37-LEVER-READ`, before the 0b note. F7 and F8 trigger rewritten (3.4, 7) |
| SPEED-6 | medium | ACCEPT | R35:535-575 (the 4-cell table, 3 repetitions, kAuto against kExplicit); P10:147 (JetStream at least 7 repetitions); `shells.toml:25` | 5 cells and 3 effects; a line that decides; 3 repetitions with the word "provisional" and a second read with class M counts before any cell can move; the arm64 fall-back; OW-8 default "no move" (3.1) |
| SPEED-7 | medium | ACCEPT | `shells.toml:23-30` (d8 15.8.24; a Mac d8 exists); DL 7103; P09:107 | The cap is split out: d8 15.8.24 stays in GR-n, M2 exit 4, M3 exit 3 and M8 exit 2; the d8 13.8 RSS is printed beside (3.1) |
| SPEED-8 | medium | ACCEPT | AA:383-391 (7 + 6 + 6 + 6 + 5.6 ms); AA:543 ("prescan 5.5% and check_depth + post_checks 5.6%"); R35 ranks 1-5; the designer's product: 1.0894 x 1.0241 x 1.0120 = 1.129 | Step 4 pool = 7 of 31 ms. 2 sums (0.69 and 0.73) and the expected TL-138 range (3.2, 3.3) |
| SPEED-9 | medium | ACCEPT | the forward plan M4 map :104, :158 (8-14 agent-days); `lazy.rs:1-2`, Z5; H04:49; M6-ORCH-2768; the routes board | A1 is 10-16 agent-days; a prototype line fixed now; the bump first; the merge aims at 01-05; the H04 design choice is named and counted (2.4, 5.3) |
| SPEED-10 | medium | ACCEPT | DL 7006 ("Path B sessions and clause jobs keep arm64 idle"); DL 7098 (PERF2: arm64 idle + queue pause) | Builds after GR-10 on x64; the 2x2 at night; step 0b on ep9-x64 untimed; the 12 h a day rule for lane L1 (4.5) |
| SPEED-11 | medium | ACCEPT | AA:447; R35:623 | The class E read of lazy-for-scripts prints 3 workloads and TL-138, eager against lazy; default "scripts stay eager" is OW-15 (2.4) |
| SPEED-12 | low | ACCEPT | the forward plan :114, :134 (A3-thin after S4b); P09:141; P05 A3 row (6-12 PM) | A3-thin is named in lane L6 with its start. The pre-check can fall after the M5 exit; CF-1 and CF-4 then run at the first baseline-AOT unit (4.2, 5.1) |
| SPEED-13 | low | ACCEPT | P10:138; P05:378 (K-A3 has no node term); R35:574 | JIT-mode comparators stay on node 24.22 until the T2 design ADR. K-A3 is out of the list. The R35:574 comparator is routed to L3 as information (3.1) |
| SPEED-14 | low | ACCEPT | the forward plan :86-87 (`ep9_heap` on the list); ep9_rx1 lib.rs:18; R35 table (C1 is M; E3 is S-M, rank 33; ranks 11-18) | F5 and RX1 step 5 are "on list". C1 moves to the M-size group. E3 and C6 are in step 6. 1 amend row per lever set. A defer row for the M-size levers (3.2, 7, 10.5) |

## 3. Counts

```text
 31 findings   ACCEPT 29   PARTLY 2   REJECT 0
   PARTLY: SPEED-1 (2 of its 5 fixes taken in another place or form); GOV-8 (the item 4 failure rule)
 high 4: all taken.   The 1 conflict between the critics (the place of the slip rule: SPEED-1 fix 4 against GOV-17) is decided in limit 13.
```
