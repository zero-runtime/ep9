# LANES-D1-FIX re-check (wf_2e221e2d-0c6, last agent; copied from its journal by the orchestrator)

T1: FIX T1-R1 T1-R2 T1-R3
RT: FIX RT-R1 RT-R2
K-set: ACCEPT
M4-CORE: FIX M-R1 M-R2

Paths: L = S/m2/m16/lanes. T = S/m2/wt/m16-base at f6acf74d06727699a3b9a90eda1cb0361914aca2 (M: git rev-parse). Marks: M = read, D = derived, G = guess. I edited nothing, so the sha256 values below are unchanged.

## Was each finding fixed

| Lane | Findings | Result | Evidence I opened |
|---|---|---|---|
| T1 | B1-B7, A1-A7, X-1, X-2 | all fixed | M: P13:193, :196, :348, :700-711, :758, :808, :842 notes (10) and (11); call.rs:70, :94-106, :163, :946, :1059, :1071-1078, :1913; construct_ic.rs:203, :215-230 (4 CALLER_FP stores in 3 functions, grep); tests/calls.rs:776, :2246, :2299; tests/construct.rs:575, :582 (the MARK fill); dsl.rs:94-97, :813-817, :825; frame.rs:46, :70-72; ops.rs:523, :1790-1798, :2219; exec.rs:76, :149, :231 (the only 3 jit cfg lines outside tests); native.rs:1-2; H14:22-137 rows; H23:31; h20-core.txt:458-466; DL:6927, :6928, :6955-6957; ep9_vm/Cargo.toml:11; feedback.rs:82, :112, :133, :183; versions.rs:109-112; layout.rs:209-222; layout5.rs:377-385; interp/mod.rs:141; records.rs:690; adr_lint.rs:55; exit/adr.rs:31, :53; OD rows decisions.md:2373 and :2376 |
| RT | RT-1 to RT-6 | all fixed | M: Cargo.toml:87-104, :95-97, :109-110; calprobe Cargo.toml:27-32; spike-c Cargo.toml:55-61; dep-guards.sh:263, :269; ci.yml:333, :829, :840, :1075-1076; gc_lint.rs:76, :116-120; startup README.md:33-42; RD:247; 07-runtime.md:18; isolate.rs:497-509, :1011-1012, :1033-1053; run.rs:272-299, :413-416; H20:88 (it names "IsolateConfig and its pub fields"); host.rs:109; records.rs:709-713 |
| K-set | K-1 to K-7, K-9 (K-8 moved to X) | all fixed | M: stub_cache.rs:147, :158, :181, :192; ic.rs:651, :655, :674, :678, :688-689, :1496, :1601, :1615, :1632, :1809, :1837, :2181, :2197, :2200, :2506, :2522, :2597, :2623-2635, :2829, :2849, :2914. property.rs:320-322, :334, :360, :381, :409, :413, :425, :436-439, :453. dsl.rs:848, :862, :902, :1130, :1252, :1324-1325. mega_load and mega_store have only the 3 cold callers (grep). R3:99, :102, :112, :196, :336; RD:95, :101, :436, :459-462. set_arm.rs:2 at 82d5acb8 (git show) |
| M4 | M-1 to M-7 | all fixed | M: RD:148, :206, :237; H24:75, :83; README:109; 09:130, :133, :134; H14:138; cli.rs:125; 5 range_error_*.js files; Cargo.toml:15 |

## Do the 4 drafts agree

- **NL-1 / NL-2 form, T1 vs K-set:** they agree. Step 1 = NL-1 (the FunctionInfo word, UNDEFINED when empty), step 2 = FRAME 3 with fp-9. There is no VM_LAYOUT move. NL-2 is a car after car 3, not before 12-08. G8 +1 is spent only at the MERGE word. The K-9 fallback (the word moves into the NL-2 car) is in both (M: KS:494-519; draft:71-76). The one mismatch is the stale KS line cites (T1-R1).
- **Dates against redesign §5.1:** RT S1 merges 12-05 (RD:379) and the 3-module graph runs by 12-14 (RD:386). M4 code starts 12-06 (RD:206, :237). The H38 accept is 12-03 (RD:377). The NL-2 build is from 12-08 (RD:195). All agree (M).
- **ADR numbers:** H38 = T1, H39 = the x86 TS root cause (L/exit/adr/adr-draft.md:1), H40 = RT. This matches the orchestrator decision M6-ORCH-1972 item (3) (M: decisions.md:2376).

## Fixes (new findings, only kinds (a) and (b))

**T1-R1 (b, kind-set round).** The draft cites K-set lines of the pre-fix copy, and the K-set fix round moved them (M: both files; KS:777 item 13 says the same).
- Cites to remap: draft:45, :57, :68, :71, :72, :75, :76, :128, :157, :199.
- Map old to new: 80-81 → 91-92, 138 → 224, 302 → 416, 339-340 → 453-454, 342 → 456, 343 → 458, 345 → 460, 346 → 461, 347 → 462, 348 → 463, 350-374 → 465-490, 368 → 484, 392 → 511, 395 → 514, 396 → 515.

**T1-R2 (a).** D5 (draft:47) and the S0 row (draft:147) add "a row T12" to the doc 13 §3.3 table. A new row after T11 (P13:340) moves lines 341-943 of doc 13. P13:842 says new §11A text goes in "notes on this line, not new table rows, so that no line of this file moves". That is because dated decisions-log rows and the H35 review record cite lines 919-942 (M). The draft's own P13:820-842 cites would also move (D).
- Fix: write T12 as a dated note in an existing line (the T7 row at P13:336, or note (10) at P13:842), and add "no line of P13 moves" to the S0 list.

**T1-R3 (a, low).** S0 row 3 (draft:165) is missing the README §5 heading "Index of H1-H37" (AR:126).
- Fix: add it, and say that no heading that links point to may change. `#6-hard-to-change-decisions-h1-h37` has 41 links in 39 files, 37 of them ADR files. `#5-index-of-h1-h37` has 2 links (M: grep in T).
- Put the new range in body text, or add an explicit anchor.

**RT-R1 (b).** Filing item (5) (rt/design.md:548) changes the words "H1-H37" in `02-architecture.md:152` and README:126. Both are section headings, so the change breaks the 41 + 2 links above (M: grep).
- Fix: item (5) keeps both headings (or adds explicit anchors) and changes body text only.

**RT-R2 (b, low).** Text affected: rt/design.md §13 row 12, §14 items (1), (4), (6), and rt/adr-draft.md:13. The in-flight PR `m2m16/l0-adr-max` removes MAX_ADR (M: worktree m16-adrmax at 7f6b3f7f).
- With the PR, ids come from the files: `adr_ids` and `top_id` in `exit/adr.rs`, `for id in 1..=top` in `records.rs`, and `good_value(v, ids)` in `adr_lint.rs`.
- So an id after H37 is good only when `docs/adr/H<nn>-*.md` is in the tree (G: the PR can still change before it merges).
- Item (1): "none, the PR does it."
- Item (6): "`ADR: H40` is good once the H40 file is in the tree."
- Item (4): "Draft +1, and Not started +1 for each of H38 and H39 that has no file at that merge."

**M-R1 (b, RT round).** scout.md:15 and :24 cite `lanes/rt/design.md:30` (RT-D2) and `:32` (RT-D4). The RT fix round moved them to `:43` and `:45` (M).

**M-R2 (b, low).** scout.md:57 says the C3 harness "proves the same bytes rule before any engine change". The M-7 fix at scout.md:26 says C3-a proves nothing until C3-b.
- Fix: "the harness frame is ready before any engine change; it proves the rule at C3-b."

## Answers to the T1 fixer's 5 open items

1. **S4 split holds.** The sample goes in `interrupt_at`, which is `#[cold] #[inline(never)]` and is not an `ep9h__` handler (M: slow/mod.rs:158-160). The byte effect stays G until the R-C job runs.
2. **The jitdump writer in `ep9_platform` in the S2 window holds** (M: H24:9).
3. **The PR also covers `exit/adr.rs:31`, `:53` and the real-index test `m0_exit.rs:1578-1581`** (M: m16-adrmax diff). S0 row 4 is right, and its G can become M.
4. **The "every handler" scope of the NL-2 car stays D**, as marked.
5. **Resolved.** The K-set design now uses `interp/mod.rs:141` (KS:433, :462).

## sha256 (unchanged; I edited nothing)

| File | sha256 |
|---|---|
| L/t1/adr-draft.md | `7d1692458c0fd4c3420d3e2bc80d4c4726e43ddc484b970a22de8af722b01ac1` |
| L/t1/summary.md | `edddc6ced5d62e37c54fadf31ada4e863578a98042ae92f4820b47f637d1194c` |
| L/rt/design.md | `67ffda9384cd29d818380b69b29c8fa60c505625a9563aa2970bec434c10e912` |
| L/rt/adr-draft.md | `cf93bd44187f97146505cd1e228199a8d7deb0ff8fd5f833f69c50c8a3257b56` |
| L/kset/design.md | `a93220985597c1d94b07e0577a1546eb195d035ea80192d08fc57150dfada825` |
| L/m4core/scout.md | `405939d0533b16fd40a8a4129f88da4d944886d278c467ed5b0eaba06b15d1c8` |
