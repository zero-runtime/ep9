# SCOUT 5: roadmap impact of the MVP (2026-12-16)

Read only. Line = origin/m3/m17 = cce026f8 (M: `git rev-parse`). Copies of the files read sit beside this file as `_37-roadmap-r37.md`, `_lanes.md`, `_routes-new.tsv`, `_39.md`, `_09.md` (same line numbers as the git files).
Short names: R37 = docs/research/37-roadmap-r37.md. R39 = docs/research/39-arch-perf-toolchain.md (file `39-arch-perf-toolchain.md`). P09 = docs/plan/09-milestones.md. P07 = docs/plan/07-runtime.md. OL = S/m1m6/decisions.md (OL:n = entry M6-ORCH-n; entry 3181 is file line 3585, entry 3183 is file line 3587).
Marks: M = read, D = derived, G = guess. Dates are +0800. Every aim date is G (R37:5).

MVP words (owner, OL:3587 = M6-ORCH-3183, M): "the MVP level: - Faster than node --jitless in all kinds of major benchmark we are tracking - Not necessary to have all kinds of Node ports; be able to run hono, do some kinds of basic AOT optimization/JIT optimization, faster than node in http benchmark".
Orchestrator reading (M: same row): MVP-1 every tracked workload faster than node --jitless. MVP-2 hono runs. MVP-3 basic AOT + JIT ON in the MVP build. MVP-4 hono HTTP req/s above node.

## 1. Picture

```
 TODAY (12-16)                                                               what the MVP needs on top
 -----------------------------------------------------------------------------------------------------
 T0 speed: v8-v7 1.17, TS 1.065 vs node --jitless (above 1 = faster)         JetStream M2 list = 0.614 (SLOWER) <- the big gap (MVP-1)
 T1 (baseline JIT): merged S1-S4a, producer OFF                              T1 ON needs M3 exit read + M5a read   (MVP-3)
 A1 (bytecode units): code cache merged; ep9c PR #73 waits                   units for chunks (A-4 plugin)         (MVP-3)
 node:http / stream / fetch: M6 in the plan, no item in flight               needed by hono + @hono/node-server    (MVP-2, MVP-4)
 M3 exit read: aim 2027-01-06 (G)  --> opens "class E ON" (eval lazy) and "T1 ON"
```

## 2. The MVP numbers today

| Fact | Mark | Source |
|---|---|---|
| JetStream M2 list (34 workloads), ep9 / node 24.22 --jitless = 0.614 (jit build), 0.620 (jitless build). Below 1.0 = ep9 slower | M | R37:219 (DL 7099) |
| v8-v7 vs node --jitless 1.170 / 1.192; TS workload 1.065 / 1.069; Octane-7 vs QuickJS 1.967 / 2.005 | M | R37:216-218 |
| Gate lines A and R hold 24 of 24 at GR-9; R-TS 1.0159 against the bound 1.030 | M | R37:196-212 (board) |
| R35 list: steps 1, 2, 5 give about 0.614 x 1.129 = 0.69; all 74 sized levers about 0.84. "The R35 list does not reach 1.0" | D / G | R37:400-408 |
| The part with no known cause: 11 workloads, bound +13.5% | D | R37:408, R35:58 |
| TL-138 (V8 13.8 line) is tracked, not a gate; OW-10 asks if it gets a number, default no, after 01-18 | M | R37:40-41, OW-10 |
| P09 M2 exit 7 and the M3-era gates compare to node 24.22 --jitless; the 1.8 cap uses d8 15.8.24 | M | R37:341-352 |

Reading (D): MVP-1 is not reached by the lever list on the table. 0.69 to 0.84 on JetStream is still below 1.0. MVP-1 needs a JetStream lift the plan does not name yet: the 11 no-cause workloads, a JIT build that beats T0, or a smaller "tracked" list. This is a plan point for the next scout, not a roadmap fact.
"All kinds of major benchmark we are tracking" is not defined in the files read. Tracked in the files: JetStream M2 list, Octane-7, v8-v7, TS workload, RegExp kernel (RX1 gate, 0.8x node --jitless in M5 exit 4), JetStream/TL-138 (M: P09:115-189, R37 5.1). The set must be fixed by the plan (G).

## 3. In-flight items (OL tail 3076-3183; 12-15 to 12-16)

Seat key: URL = L5 URL seat. L1 = V8 13.8 lever lane (seats A, B). L3 = T1. L9 = RX. ARCH = R39 ticket seat. M4 seat = L5 runtime.

| Item | What | Seat | Date / state | MVP |
|---|---|---|---|---|
| URL PR A-F (#104, #105, #109), PR D read (#113) | ada-url port; parse at 0.93 (x64) / 0.86 (arm64) of ada 4.1.1, x64 ds3 1.0238 misses | URL (L5) | merged to 58a15251; OL:3141, 3157 | MVP-4 by D (hono calls `new URL` per request; G). none for MVP-1 |
| URL PR G (#118) | 3 levers, UP-32 dropped; CI watched | URL | pushed 12-16; OL:3178-3179 | MVP-4 (D) |
| ARCH A-1 (#107), A-2 (#112) | URL host-boundary split read + JS shape of URL class (S-B falls 0.77 / 0.79) | ARCH | both MERGED; OL:3125, 3154 | MVP-4 (D) |
| ARCH A-3 | HH-10: `set_index_numbers` kept, B-2 reverted; class E; merges after the M3 exit read | ARCH | close-out done 12-16; OL:3182, R39:A-3 | MVP-4 and MVP-1 by D; R39 gives the class E rule |
| ARCH A-4 (TC-5 plugin, H37-Q7 text) | Rolldown writeBundle plugin runs `ep9c build --bytecode` | ARCH | dispatched 12-16; OL:3181 (1) | MVP-3 (units) |
| T1 #98 + #110 (entries 20, 21) | T1 Construct and unwind entries; H13 row 4 | L3 | 12-18 batch; OL:3116, 3169 | MVP-3, MVP-4 |
| T1 CALL car | class C, GUARD form | L3 | dispatched 12-16; OL:3181 (6) | MVP-3 |
| #116 ci-release-jit | release JIT tests in CI | L3 | MERGED cce026f8; OL:3174 | MVP-3 (safety) |
| #117 t1-perf-tests | test code; batch 12-22 | L3 | green; OL:3170 | MVP-3 (small) |
| RX1 PR 2 (#106), PR 3 (#108), PR 4 (#115) | RegExp engine, switch OFF; batch from 12-22 | L9 | CI green but adr-lint Pending Approval; OL:3096, 3124, 3165 | MVP-1 (RegExp kernel); hono RegExpRouter by G |
| UNICODE18-MOVE (u18-move bfff777e) | Unicode 18 tables, test262 bump; H26 Frozen rewrite | L9 | built; merge after M3 exit read row; OL:3175 | none directly: it only unblocks the RX switch (R37:44) |
| RX switch PR + kit | class E, own read; aim 01-12 | L9 | dispatched 12-16; OL:3181 (4) | MVP-1 |
| A1 EVAL-LAZY prototype | +8.94% on the list, line first-inspector-code-load at least 0.176; class E; slot 01-08 | L1 A+B | prototype done bf391124; read 12-17; OL:3168 | MVP-1 (top lever) |
| STEP-F5 GC-PHASE-STATS | a measure, H0 if OFF | L1 B | dispatched; OL:3181 (2) | MVP-1 (support) |
| STEP-6 batch 1 (B1, B2; D2 after 0a) | R35 small levers | L1 A (lent) | dispatched; OL:3181 (3) | MVP-1 |
| Step 0a (5-cell d8 run) | sets TL-138 line; moves no gate | L2 | 12-16 night; read 12-17; OL:3142 | MVP-1 (data) |
| Step 0b kit | profiles of 12 no-cause workloads, megamorphic counters | L1 + L2 | run 12-17; OL:3149 | MVP-1 (data: the +13.5% pool) |
| RT S5 (+S6) | M4 runtime seat | M4 seat (L5) | dispatched 12-16; OL:3181 (5) | MVP-2 / MVP-4 only by G (what S5 holds was not read) |
| DEPS-BUMP-4 (oxc first) | scout on x64, bump slot 12-22 | timers | OL:3181 (7) | none (hygiene); oxc pin matters for the front end only |
| Routes batch ROUTES-1215B, #114 | docs | records | MERGED; OL:3145, 3153 | none |
| e2e listener order fix #111 | flaky test fix | - | MERGED; OL:3128 | none |
| Data pack page (new slug) | owner data page | orchestrator | done; OL:3180 | none |
| Cycle G8 cap rows C4..C7 | before each 7-day cycle | L0 | C4 by 12-21; R37:529-537 | none (a gate form), but a hard stop for ADR lines |
| GR-10, GR-11 gate reads | after merged speed heads, x64 alone | L2 | GR-11 kit ready; OL:3156 | none (guard) |

## 4. Planned items to 01-15 and beyond (R37, R39, routes-new.tsv)

| Item | What | Seat | Aim (G) | MVP |
|---|---|---|---|---|
| SHIM-TOSTRING fix | M3 item 6 (lone surrogate eval); due M3 | L3 / L4 | 12-18 or 12-22 | none for speed; blocks the M3 exit read (fixed gate) |
| M3X-FORM-2, M3X-GC-FORM (+ reader PR), M3X-ITEM6, M3X-TICKET rows | forms before the data | L0, L2 | by 12-22; 12-29 | gate; opens class E ON and T1 ON |
| Nightly GC-stress dispatch | from 12-22 to M3H | L2 | 12-22 | gate |
| Tag M3H | quiet head | L0 | 12-29 | gate |
| Counted fuzz 2,000 CPU-h | ep9-x64 alone, about 63 h | L2 | from 12-29 night | gate (M3 item 5) |
| M3 exit 4 columns (linux-x64, mac-a64, linux-a64, win-x64) | m2-exit reports at M3H, then `xtask m3-exit` | L0, L2 | 12-30 .. 01-05; read row 01-06 | gate; Mac window = OW-11 |
| Class E eval lazy ON | alone, own read | L1 | 01-08 | MVP-1 |
| UNICODE18-MOVE read 2 | test262 bump | L9 | 01-08 if READY; fall-back checkpoint 2027-01-04 (option C = flip RX at UCD 17) | none directly (OL:3158) |
| E8 PRIVATE-NAME-IC (step 5) | H16 fill row, +1.20% | L1 B | 01-15 | MVP-1, MVP-4 (URL class uses private names: R39 A-1 premium 76 vs 13.6 ns) |
| A8 DEPTH-ONE-CHECK (step 3) | needs owner yes OW-3 and 2 Frozen rewrites | L1 A | measure after 01-05 | MVP-1 (+1.99%), needs an owner word |
| A2 PREPARSE part 1 (step 4), part 2 (step 7) | lazy scope pass; oxc API part is cross-project | L1 A | after 01-15 | MVP-1 (a part of +3.63%) |
| Levers batch 1, 2; sets of 3-4 | each set needs its own amend row | L1 B | 12-22 or 01-12 | MVP-1 |
| PERF3, PERF4 reads (TL-138 cells) | after steps 1, 2, 5 | L2 | 01-08; 01-16 .. 01-18 | MVP-1 (measure only) |
| M5a read (T1 ON gate) | T1 producer stays OFF until this row (FWD-MAIN) | L3 | 01-23 .. 02-20 | MVP-3 (the JIT gate) |
| M5b, M5 exit | inline ICs, OSR, S2b, RX2 | L3, L8 | after M5a | MVP-3 later; MVP-1 if JIT build is the comparator winner (G) |
| M4 exit read | 8 items incl. cold start, tsc/prettier gates, node/test 80%, CDP, A1 gates | M4 seat | 2027-03 | MVP-3 only for item 8 (A1 gates); rest none |
| CF-7 | 2 weeks before M4 exit: H03 lowering, H13 snapshot, H19 external strings built or freeze moved | L4 + L5 | M4 read minus 2 weeks | only if the M4 exit read is kept |
| CF-1, CF-4, CF-5 | A3 container rules | L6 | K-A3 pre-check; M8 | MVP-3 only if baseline-AOT (A3) is in the MVP |
| CF-2, CF-3 | deopt form; hint join | L3 / L6 | M7 start | none (T2 not in MVP; D) |
| CF-6 | A8 Frozen rewrites | L1 A | after 01-05 | MVP-1, only on OW-3 yes |
| TC-1, TC-2 (oxc asks) | the owner posts; no work waits | L1 | week of 12-14 | none |
| TC-3, TC-4 | eval lazy in ep9, preparse | L1 | 01-08; later | MVP-1 |
| TC-5 (A-4 plugin) | A1 units from Rolldown chunks | L6 / ARCH | with A1 | MVP-3 |
| TC-6, TC-7, TC-8, TC-9, TC-10 | hint join, PGO, closed-world, perf lint, unit shape | L6 / L1 | M7 .. after A3 | none |
| R39 A-5 CF-1 test, A-6 TC-8 seat | test and seat | ARCH | later | none (A-5 if A3 in MVP) |
| M6 (stream, http/https, net, dns, child_process, crypto, zlib, fetch, napi) | P07:22; P09 M6 | not started | after M5 | MVP-2 and MVP-4 NEED the http, stream, fetch part; the rest none |
| M7 (T2), M8 (hardening, A3 and A4 gates), M9, M10 | P09:162-189 | not started | - | none for the MVP as worded (D; "basic" JIT = T1) |

Gap (M): no in-flight or planned item names hono, `node:http`, `@hono/node-server`, an HTTP load tool, or a req/s benchmark. grep for "hono" in docs/plan finds only the HINT-SET group (05-aot.md:179, 10-quality.md:96) and a hint pin dir (08-repo.md:28). The routes board copies read (m2/routes.tsv, 1,008 rows; m1m6/routes.tsv, 159 rows) have no row for http or hono (grep, M). The live board has 1,003 rows (OL:3145) and was not read here.

## 5. What the MVP can pause or drop

Each one is a pause only when no gate line is touched. A gate line moves only by the owner's own words (RD-12, DL 6962; R37:76). An MVP word from the owner is a new goal, but it does not by itself rewrite P09 exit lines (D). The plan must ask for that as a statement.

| Candidate | What it holds today | Saves (D / G) | Cost / risk |
|---|---|---|---|
| Node port breadth | P07:22: M6 set (stream, net, dns, child_process, crypto subset, zlib, napi); M4 exit 4 node/test 80%; M6 exit 2 90% | whole M6 minus http, stream, fetch, Buffer, events, URL | hono needs stream, http, fetch, Headers, Request/Response (G) |
| TS lowering in BytecodeGen (H3) and `ep9 check` | M4 scope "new"; H03 lowering freezes at M4 exit (R37:250) | CF-7 for H03; large agent time | hono runs as JS from npm; TS source of apps cannot run without it (G) |
| tsc and prettier gates | M4 exit 3; M8 exit 10; P07:163-164 | tsc/prettier output-equals-node work | TS workload stays a speed bench only |
| M4 exit items 5, 6 (CDP session, 100k recursion) and workers | M4 scope | CDP debugger on 4 targets | none for the MVP (G); recursion limit may be needed for safety |
| Windows column (win-x64) of the M3 exit read | 2 VM sessions (R37:307) | about 2 VM sessions | Gate item 3 reads every M2 gate. Dropping the column is a softer form: needs the owner's own words (RD-12). The VM is never deleted (memory rule) |
| Mac window (OW-11) | the owner's Mac, nights 12-29 .. 01-02 | the owner's Mac time | if struck, mac-a64 reads NOT-RUN and M3 stays OPEN (R37:OW-11) |
| intl402 / Temporal / Intl in M3 | M3 scope, item 2 passes at the pin | none now (done) | keep: already passes |
| M3 item 6, SHIM-TOSTRING | blocks the read | 1 engine fix | cannot drop without owner words (OW-12 default strict) |
| A8 depth check, preparse part 2, oxc asks | steps 3, 7, TC-1, TC-2 | agent time; no owner post needed | A8 +1.99% is a real lever for MVP-1 |
| M6 beyond http, M7 (T2), M8, M9, M10 | P09 | all of it (until after MVP) | "faster than node HTTP, JIT on" may need T2 for hot JS (G); hono request path is mostly host calls, so first the host boundary (A-1..A-3) |
| TC-7 to TC-10, CF-2, CF-3, closed-world, hybrid | R39 sec. 4 | agent time | none for the MVP (D) |
| URL parse beating ada 4.1.1 (PR D done line) | owner wants it (memory) | stop at "bar met on arm64" and take x64 ds3 as is? G | owner words on 12-15; do not drop without the owner |
| Data pack page, 12-16 reads of the page | owner rule | tokens | owner rule; keep |

Freeze points that fall outside the MVP if the MVP does not claim the exit (D, R37:514-527): M4 exit (H03, H13, H19), M5 exit (H38 T1 body rules), M7 start (H21, H37), M7 exit (H34), A3 gate and A4 gates at M8 exit. A freeze point is tied to the exit it names; if the MVP skips M4 exit read it also skips CF-7, but then the H13 snapshot and the A1 code cache that MVP-3 uses are not frozen yet (D; risk for churn).

## 6. Fixed gates the MVP cannot skip

| Gate | Why fixed | Source |
|---|---|---|
| The M3 exit read of one quiet head (M3H) | "class E ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read" (DL 7029). MVP-1 (eval lazy) and MVP-3 (T1 ON) both sit behind it | R37:78, :39 (RM-3), :43 |
| M3 items 3, 4, 5, 6 as strict forms; 4 columns; about 63 h counted fuzz; quiet-head dates 12-22 last class E/C merge, 12-29 tag | owner words needed for softer forms (OW-12, RD-12). Strict stands by default | R37:278-326, :606 |
| Class E rule: 1 merge = 1 gate read (GR-n), no batch; class C only in the GUARD form; at most 1 class C head; at most 1 car in flight; no car 4 | FWD-MERGE (DL 7029), FWD-MAIN (DL 7028). Slots Tue + Fri; 2 reads a slot; 13 reads in 10 slots to 01-15 | R37:78-79, :481-484 |
| Class E slots in the order: 12-22 last into M3H; 01-08 eval lazy alone; 01-12 RX switch alone; E8 01-15; A-3 after the M3 read | the slot map | _lanes.md section 5; R37:481-484 |
| Pin rule: no gate comparator moves; TL-138 is not a gate | RM-4, RM-5; MVP-1 comparator stays node 24.22 --jitless | R37:40-41, :341-352 |
| G8 cap row before each 7-day cycle; H04 0/+4 for eval lazy, H26 +1 for U18, H01 B1/B4 for step 4; no raise after a verdict | DL 7032 | R37:529-537 |
| M5a read row before T1 producer ON | FWD-MAIN item 5 (DL 7028) | R37:4 (M), P09:143 |
| Contract freezes that the MVP touches: H04 (eval lazy; Frozen), H26 (U18; Frozen), H20 and H40 rows (A-3; fill), H16 (E8; fill), H13 (T1 entries; fill); CF-7 before M4 exit; CF-1, CF-4, CF-5 before the A3 gate if A3 is in | Frozen rewrites count in G8; kind in dispute = rewrite | R37:498-527, :529-537 |
| Per-merge gate reads (GR-n: lines A and R 24 of 24, 4 caps, R-TS bound 1.030), R-C 0 check, release-profile test check | gate form | R37:196-212, :410-426 |
| Only the owner posts upstream (oxc) | governance | R37:542, 569 |

## 7. What MVP adds that no item covers (D, from the gap in section 4)

1. hono run (MVP-2): web Request/Response/Headers/fetch, streams, `node:http`, `node:stream` for @hono/node-server. All M6 in P07:22 and P09:151-157. No row.
2. A hono HTTP bench (MVP-4): a load tool, a fixed host, node comparator default JIT. No harness exists in the read files (G). The bench host list (R39 sec. 2 host boundary) is URL only.
3. MVP-1 gap: JetStream at 0.62 against the 1.0 line; the R37 list reaches 0.69 to 0.84 (G). The 11 no-cause workloads (+13.5%) and the 0b note are the first data.
4. "Tracked benchmark list" for MVP-1 is not fixed in a plan row.
5. MVP-3 wording: "basic AOT" = A1 bytecode units (M4 exit 8) or A3 baseline-AOT (M8)? A1 needs no CF; A3 needs CF-1, CF-4, CF-5 (R39 RA-5, RA-6).

## 8. Facts for the plan (each marked)

See the structured summary. Paths: R37 `docs/research/37-roadmap-r37.md`; lanes `docs/research/artifacts/roadmap-r37/lanes.md`; routes `docs/research/artifacts/roadmap-r37/routes-new.tsv`; R39 `docs/research/39-arch-perf-toolchain.md`; P09 `docs/plan/09-milestones.md`; P07 `docs/plan/07-runtime.md`; OL above.
