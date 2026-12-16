# SCOUT 4: the shortest path to "basic AOT + JIT" in an MVP build

Date 2026-12-16. Line: `origin/m3/m17` = `cce026f8` (M: `git rev-parse`). Read only: no build, no run, no VM, no push.
Marks: **M** = read in a file, commit, PR or clone; **D** = derived from M; **G** = guess.
Short names (all at `cce026f8` unless named):
T1D = `docs/plan/notes/t1-s4-design.md`; A1D = `docs/plan/notes/a1-design.md`; P04, P05, P09, P10, P13 = `docs/plan/04-execution.md`, `05-aot.md`, `09-milestones.md`, `10-quality.md`, `13-execution-modes.md`;
R35, R37, R39 = `docs/research/35-v8-13-8-optimizations.md`, `37-roadmap-r37.md`, `39-arch-perf-toolchain.md`;
DL = `docs/decisions-log.md` (line no.); OL = `S/m1m6/decisions.md` (row id);
HONO = `S/m3/m17/mvp/hono-src/pkg/package/dist` (hono 5.0.3); V8 = clone `E:v8` at tag `13.6.233.17` (node 24.22's V8).

---

## 0. The answer

```text
            TODAY (cce026f8)                               NEXT STEP FOR THE MVP                     EARLIEST (G)
 JIT  T1   translator NOT on the line (#98 open)      ->   #98 + #110 merge (12-18 slot)        ->   12-18
           0 JS runs in T1 code; 0 gain measured           PRODUCER PR (not in the car list):        flag ON: 12-25 .. 01-05
           no --force-tier flag in ep9                     exec_options + hooks + on_hot + flag
                                                           CALL car (in flight), S6 inline ICs  ->   gain: after S6 (Jan-Feb)
                                                           M5a read row                         ->   default ON: 2027-01-23 .. 02-20
 AOT  A1   ep9c build --bytecode works (1 file)       ->   PR-C `ep9 --unit`, PR-E (ep9rt)      ->   1-2 weeks of 1 seat
           no binary opens a unit or a cache
      C1   snapshot: container + validator only       ->   C1-b (heap walk, loader)             ->   not sized in my reads
      A3   A2 native-unit loader built; no JS emitter  ->   A3-thin after S4b (lane L6)          ->   seat after 01-12
```

1. **T1 is OFF and cannot run JS from any binary today.** No gain is measured (M: DL 7099 "no cell has ep9 JIT code"; e6add786 message "The producer stays off: no library code calls the translator").
2. **Default ON** waits for 2 rows: the M3 exit read (aim 2027-01-06, G) and the M5a read (aim 2027-01-23 .. 02-20, G). Earliest default ON: **2027-01-23 (G)**; February is more likely (G).
3. **"T1 ON in the MVP build" can be a flag, not the default.** FWD-MAIN item 5 keeps "hooks by a flag only" (M: DL 7028). That needs one PR nobody has written: the producer (the `ep9_tier::exec_options` builder, the hook table, `on_hot`, a CLI flag).
4. **For MVP-1 (benchmarks vs node --jitless), T1 and AOT are weak levers.** The JetStream gap groups are compile, regexp, JSON and promise work, which T1 does not touch (D). And the plan's rule says a speed cell passes only if both builds pass; the jitless build has no T1 (M: P10:154; T1D section 12).
5. **For MVP-4 (hono req/s vs node with JIT), AOT bytecode and the snapshot give 0 req/s** (D: they only skip start-time work). T1 helps sync JS only: async functions are refused (M), and the `ep9rt` binary has no T1 edge (M).
6. **Cheapest honest "basic AOT"**: precompiled bytecode units of the app and its `node_modules` (A1, the bun `--bytecode` / Hermes `.hbc` class, P05 section 2). Real native AOT (A3-thin) is the only AOT form that adds run speed, and only matters if the jitless build must pass.

---

## 1. What T1 is today

### 1.1 State of the pieces

| Piece | State | Mark and cite |
|---|---|---|
| S1-S4a, PR 3 (`ep9_tier`: code space, publish, behind `jit`), PR 4a (RuntimeTable entries 14-19) | merged | M: T1D:3; DL 7121 (LANE-MERGES-13) |
| `ep9_baseline` at the line head | empty: "until then this crate is empty" | M: `crates/ep9_baseline/src/lib.rs:7-8` |
| PR #98 S4b translator (head `e6add786`) | OPEN; class H0; rides the 12-18 batch with an R-C read | M: `gh pr view 98`; OL M6-ORCH-3055 |
| PR #110 entries 20 `construct`, 21 `unwind_frame`, T1-OFF-START (head `4338b4f3`, stacked on #98) | OPEN; same 12-18 batch | M: `gh pr view 110`; OL M6-ORCH-3161 (3) |
| PR #116 release `jit` CI tests | MERGED 2026-12-16 = the line head | M: `gh pr view 116`; `git log -1 cce026f8` |
| PR #117 perf-map tests (`ep9_platform`, test code only) | OPEN; 12-22 batch | M: OL M6-ORCH-3170 |
| CALL car (form T, class C guard form) | started 2026-12-16 on #110 head (wf_5a318491-93b); no branch pushed | M: OL M6-ORCH-3181 (6); `git branch -r` |
| Producer: `exec_options` builder, TierHooks table, library `on_hot`, `--force-tier=baseline`, T262 under the forced tier, the share report | **not written** | M: `crates/ep9_tier/src/lib.rs:23` ("not yet"); e6add786 message ("Open, for later PRs: the forced tier ..."); route MC-w72-1 ("Due with the PR that first links ep9_tier from ep9_cli") |
| `ep9` CLI flags | no `--force-tier`, no `--unit`; has `--facts-out`, `--feedback-threshold` | M: `crates/ep9_cli/src/args.rs:9-35` |
| Who may install hooks | only the `jit` preset; a jitless isolate refuses them | M: `crates/ep9_vm/src/exec.rs:244-245` |

### 1.2 What T1 compiles (as built in #98 + #110)

```text
 class I  inline machine code     27 opcodes: constants and moves, jumps, JumpLoop (budget + poll),
                                  Add / AddSmi / Inc / TestLessThan on int32 (miss -> family entry)
 class F  1 table call            number family (other int32 math and compares),
                                  access family (named load/store, global load, context slots, LdaConstant)
                                  the entry reads the instruction again and runs the T0 body
 class S  1 table call (step1)    every other opcode: the T0 arm of 1 instruction
 seams                            calls: rt.call_any, nested (1 native level); Construct: entry 20;
                                  Throw/ReThrow; Return
 refused (whole function)         no vector; generator, ASYNC, async generator; class constructor;
                                  debug session; form T (until the CALL car); bad bytecode; emit error
```

- M: `crates/ep9_baseline/src/classes.rs` at `origin/m3m17/t1-entries` (the `class_of` match); refusals `crates/ep9_baseline/src/request.rs:196-213` (same ref); T1D:132.
- M: "a class F call costs a little more than a class S call (the family test)" (T1D:133, the 2026-12-10 note). So at S4b, T1 is mostly "T0 bodies without the dispatch jump" (D).
- M: the install path refuses generators and, for `install_code`, async and async generator functions, for both `Baseline` and `AotBaseline` slots (`crates/ep9_vm/src/native.rs:670-673`, `:764`).

### 1.3 Measured gain: none

- M: no T1 speed number exists. PERF2 (the newest speed read) says "no cell has ep9 JIT code" (DL 7099, Risk C5). The share report is not built (e6add786 message).
- Reference ratios (M: P04:21-24, research machine [R06]); D = the ratio:

| Engine | Octane-7 x QuickJS | TS workload, s | Baseline over interpreter (D) |
|---|---|---|---|
| V8 jitless (Ignition) | 1.33 | 2.80 | |
| V8 + Sparkplug | 2.08 | 1.75 | 1.56x Octane, 1.60x TS |
| JSC LLInt | 1.48 | 3.32 | |
| JSC + Baseline | 3.90 | 1.06 | 2.64x Octane, 3.13x TS |

- ep9 lines (M: P09:143): M5a Octane-7 >= 2.0x QuickJS and TS <= 1.8 s; M5b >= 3.5x and <= 1.1 s.
- ep9 T0 today: Octane-7 1.967 (jit build) / 2.005 (jitless) x QuickJS on ep9-x64 (M: DL 7099). So T0 alone is near the M5a Octane line on that box (D; a box, not a gate host). M5b needs 3.5 / 1.967 = 1.78x over T0 (D).
- G: S4b-form T1 gains less than Sparkplug: class F re-reads the instruction at run time, calls are nested, and the named load (34.3% of TS cycles, M: H38:40) stays a table call until S6. The CALL car and S6 inline ICs are where the T1 gain is planned (M: DL 7057 "the call path is the T1 gain"; T1D section 4 table, S6 column).

---

## 2. Turning T1 ON by default

### 2.1 The rows that hold it OFF (all M)

| Row | Text | Cite |
|---|---|---|
| FWD-MAIN (5) | "The T1 producer is OFF by default in `ep9` (hooks by a flag only) until the M5a read row; GR-n and the M3 exit read run T0." | DL 7028 |
| FWD-MERGE Order | "class E ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read" | DL 7029 |
| R37 read root | "Class E ON and T1 ON stay OFF on the line from the M3H tag to the read row" | R37:308 |
| T1D section 12 | "The default returns no hooks until the M5a read row (AR A2). `TierFlags.force` turns them on." | T1D:335 |
| M5 exit 2 | "test262 pass set equal under `--force-tier=baseline` and in the jitless build" | P09:144 |
| M5 exit 3 | "Tier-differential fuzzing 1,000 CPU-h, 0 mismatches" | P09:145 |
| Class C cap | at most 1 class C head in flight; lane L3 has the slot first | R37 5.5 (M: DL 7029) |

### 2.2 The cars and PRs still needed

```text
 12-18 slot      #98 translator + #110 entries (class H0, R-C read)              M: OL 3055, 3161
 not planned     PRODUCER PR: ep9_tier::exec_options + TierHooks table;           D: the CALL car reads
                 on_hot = request -> translate -> finalize_jit -> publish;           "T262 set equal under the
                 ep9_cli -> ep9_tier edge (Cargo.lock = switch list);                forced tier" (T1D sec 5),
                 --force-tier=baseline; T262 dirs; share report                     so this PR comes first
 12-22 (last C into M3H) / 01-05 / 01-15 "the T1 slot"
                 CALL car: form T seams, rt.call_push, 0xFB/0xFD stubs              M: T1D sec 5; R37:629, :635, :640
 after S4b       A3-thin (lane L6; seat only after the RX switch, aim 01-12)        M: T1D sec 14; R37 sec 6.2
 then            S6 inline ICs (named load on the data register), int32 paths        M: T1D sec 16
 01-23 .. 02-20  M5a read row (aim)  -> default ON                                   G: R37:263
 later           M5 exit: forced-tier test262 equal, 1,000 CPU-h tier-diff fuzz      M: P09:144-145
```

T1D's own order (M: T1D:19): S4a, S4b, A3-thin, CALL car, S6, M5a read, S5a + S5b, inline allocation, S2b gate.

### 2.3 Earliest dates

| Form | Needs | Earliest (G) |
|---|---|---|
| T1 runs JS in tests only | #98 + #110 | 12-18 |
| T1 by a flag in `ep9` (the MVP form) | + the producer PR, class H0 (default OFF, R-C 0) in a batch slot | 12-25 (H0 slot) if written now; 01-05 more likely |
| T1 with a real gain | + CALL car + S6 | late January (G) |
| T1 default ON | + M3 exit read row (aim 01-06) + M5a read row | **2027-01-23 at the earliest; February likely** |

- A fuzz crash in the M3 counted campaign moves the M3 read by weeks (M: R37 section 4, slip rule). That moves default ON too (D).
- The 12-29 slot is docs and tools only, and 12-22 is the last class E or C slot into M3H (M: R37:286, :629).

---

## 3. What AOT ep9 can do today

| Artifact | Built at `cce026f8` | Does a binary use it? | Cite |
|---|---|---|---|
| A1 code cache (`.ep9cc`): key, lookup, store, sweep | yes (PR #70, merge `23e9f594`) | **no**: "No binary opens a cache yet" | M: `crates/ep9_unit/src/cache.rs:1-3`; A1D:3 |
| A1 bytecode unit (`.ep9u` = bytecode + source) and `ep9c build --bytecode`, `ep9c inspect` | yes, single files; `ep9c` is `aot` only, its own workspace (PR #73, `74d90c8c`) | **no**: `ep9` has no `--unit`; `ep9rt` has no `ep9_unit` dependency | M: `crates/ep9c/src/lib.rs:1-24`; `crates/ep9_cli/src/args.rs:9-35`; `crates/ep9_rt/Cargo.toml:32-38` |
| Startup snapshot | C1-a only: format v1 header, section table, validator. No heap walk, no loader (C1-b) | no | M: `crates/ep9_unit/src/snapshot.rs:1-16`; A1D:32 |
| A2 native-unit machinery (`.ep9u` and `.o`, RW cells, link table, unwind on 4 targets, version fallback) | yes, tested with stub code; the loader is in every build | tests only: no JS emitter feeds it | M: P13 section 14; `crates/ep9_vm/src/lib.rs:123` (no cfg) |
| baseline-AOT (`ep9c build --baseline`, A3) | no | - | M: P05 section 12; T1D section 14 (A3-thin list) |
| Training facts | `ep9 --facts-out <file>` writes a FactSnapshot v0 | yes | M: `crates/ep9_cli/src/args.rs:27-28` |

Not built yet (M: A1D section 9, 10; R39 section 6): PR-C (`ep9 --unit`, `--code-cache`, `--load-stats`), PR-C2 (isolate first; class E), PR-E (`ep9rt --code-cache` provider), PR-F (cache ON by default; class E after the M3 exit read), S8 (many modules in 1 unit). The TC-5 Rolldown plugin (R39 A-4, build half) was dispatched 12-16 (M: OL M6-ORCH-3181 (1)); its run half needs PR-C2 (M: R39 section 6).

---

## 4. What "basic AOT" could mean for the MVP

| # | Form | What it is | Work left (sizes G, from A1D section 10 and R39 section 6) | What it gives |
|---|---|---|---|---|
| B1 | **Bytecode units of the app + `node_modules`** | `ep9c build --bytecode` over each file, or over Rolldown chunks (TC-5); the runtime opens units instead of compiling | PR-C 2 d + a slot; PR-C2 0.5 d + 1 class E read; for `ep9rt`: PR-E 1-2 d, plus a unit-dir read (TC-5 run half +2 d) or S8 (3-5 d) | cold start only: parse + compile skipped. Plan line: typescript.js load >= 2x (M: P09:136, est.). No ep9 number yet (A1 S0 probe: no result found, M: search of `docs/measurements` and OL) |
| B2 | Code cache ON | the same units, written at the first run | PR-C + PR-F (class E, after the M3 exit read) | second-run start only |
| B3 | Startup snapshot | builtins heap from a blob | C1-b: heap walk, pointer rewrite, loader, root slots (size not in my reads) | process start only; M4 exit 2 "Snapshot start >= 2x" (M: P09:130, est.) |
| B4 | **baseline-AOT thin** (real native AOT) | T1 text through `finalize_unit`; the A2 loader installs kind 3 slots | #98 + `ep9c --baseline` request filler + a CLI run path + MC-w40-7-ROOT (root walk proof) + K-A3 read; lane L6 seat after 01-12 (M: R37 6.2) | run speed in the **jitless** build. Plan range 1.6-2.8x T0, kill below 1.3x (M: P04 section 1, baseline-AOT row; [R14][R17]); for ep9's S4b form G (lower) |

- Bytecode AOT is a known class: Hermes `.hbc`, bun `--bytecode` 2.1x, V8 cache 2.0x, qjsc 10x on load (M: P05 section 2, last AOT row [R10][R17]).
- Eval and `new Function` code is never compiled ahead of time in any mode (M: P05 section 9, H5).
- An A1 unit holds no machine code and no snapshot binding: it loads in every process of one engine build (M: `crates/ep9c/src/lib.rs:23-24`).

---

## 5. Which of these help which MVP item

```text
                          MVP-1: tracked benchmarks vs node --jitless     MVP-4: hono req/s vs node (JIT on)
 T1 (jit build, flag)     + JS-bound workloads only (G size; Sparkplug     + sync JS on the request path only;
                            ref 1.56x); 0 for compile, regexp, JSON,         async functions refused; ep9rt has
                            promise groups; cannot pass a jitless cell        no T1 edge today
 B1/B2 bytecode units     ~0 (G)                                           0 req/s (start only)
 B3 snapshot              0 (D)                                            0 req/s (start only)
 B4 baseline-AOT          + JS-bound workloads in the jitless build;       like T1, also refuses async (M)
                            never eval code
```

### 5.1 MVP-1 (benchmarks vs node --jitless)

- Today (M: DL 7099, ep9-x64, jit / jitless build, > 1 = ep9 faster): v8-v7 1.170 / 1.192; TS 1.065 / 1.069; JetStream M2 list 0.614 / 0.620. So JetStream is the gap (D).
- The JetStream gap groups (M: R35:52-62, group set to 1.0, list bound): code load 0.735 (+19.7%), 11 with no cause found 0.697 (+13.5%), promise 0.664 (+8.3%), regexp 0.659 (+7.4%), JSON 0.622 (+1.3%).
  - Code load = compile of eval / `Function()` text (M: R35 section 1). T1 does not compile faster; AOT units never hold string compiles (KR-2, M: A1D section 8). **No help** (D).
  - Regexp runs in the regexp engine (RX0 now, RX1 next), not in T1 (D). **No help**.
  - JSON is Rust built-in code (D). **No help**.
  - Promise work is async functions (refused by T1) and Rust built-ins (D). **No help**.
  - The 11 with no cause (hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner, ML, Sunspider, Basic, mobx-startup, cdjs, Babylon; M: R35:83) may hold JS-bound time that T1 helps (G).
- **The both-builds rule.** "From M2, every speed reading runs in two builds, the jit preset ... and the jitless build ... A gate cell passes only if both builds" pass (M: P10:154, V12-D6). The jitless `ep9` links no `ep9_baseline` (M: T1D section 12; dep-guards check 5) and refuses tier hooks (M: `exec.rs:244-245`). So if MVP-1 uses that rule, T1 cannot carry it (D). Only B4 (native units) adds speed to the jitless build (D).
- The V8 side: node 24.22's V8 turns Sparkplug, Maglev and TurboFan off under `--jitless` (M: V8 `src/flags/flag-definitions.h:833`, `:835`, `:839` at 13.6.233.17). So a T1-ON ep9 against node --jitless is a JIT against an interpreter. Whether MVP-1 may count that is a plan or owner call (G).
- Compile time inside JetStream's timed part: not checked. ep9 compiles scripts eagerly (M: R37 5.6, OW-15), so B1 would cut only a load step that may sit outside the timed iterations (G).

### 5.2 MVP-4 (hono HTTP req/s vs node default)

- B1, B2, B3 move only start-time work. A steady req/s run compiles each file once (D). **0 req/s.**
- Hono's request path (M: HONO, hono 5.0.3):
  - `compose` builds `async function dispatch(i)` (`compose.js:7`): every middleware chain runs async code.
  - `#dispatch` has a sync fast path when 1 handler matches (`hono-base.js:151-160`); else it returns an async closure (`hono-base.js:163-171`).
  - So with middleware (in the MVP-2 reading), the chain is async and stays in T0 (D from `request.rs` Refusal::Generator and `native.rs:670-673`).
- node's JIT does compile these: V8's baseline compiler has `VisitSuspendGenerator` and `VisitResumeGenerator` (M: V8 `src/baseline/baseline-compiler.cc:2379`, `:2400` at 13.6.233.17). So on hono's async JS, ep9 T0 meets node's JIT tiers (D).
- `ep9rt` has no T1 edge: its dependencies are 5 engine crates, `ep9_url` and `oxc_resolver` (M: `crates/ep9_rt/Cargo.toml:32-38`); `ep9_rt` never calls the builder (M: T1D:334, H40 rule 6); open item O-8 (M: T1D:429). So T1 reaches hono only through `ep9 run` (RT stage 6; the M4 seat has RT S5 + S6 since 12-16, M: OL M6-ORCH-3181 (5)) or an H40 change (D).
- The host boundary is a large cost now: `new URL(s).href` is 1.49x slower than node --jitless on x64 and 1.20x on arm64; 64% of it is the JS constructor side (M: R39 section 2.1; DL 7118). T1 at S4b runs those ops as class F/S table calls (G: little change). R39's B-1 to B-3 forms target it, not T1 (M: R39 RA-2).
- No HTTP server file exists in `ep9_rt/src` (M: `git ls-tree` has no http/net/server file). Other scouts own that path.
- G: the req/s race with node will be decided by the native HTTP path and the host boundary, not by T1.

---

## 6. Shortest path (a proposal for the plan; sizes are G)

```text
 step  what                                                            size (G)      slot / gate (G)
 1     merge #98 + #110 (planned)                                      0             12-18 batch, R-C read
 2     PRODUCER PR "T1 by flag": ep9_tier::exec_options, the hook       3-5 agent-d   H0 batch slot: 12-25 or 01-05
       table, on_hot -> translate -> finalize_jit -> publish, the                     (default OFF; R-C 0; MC-w72-1 due)
       ep9_cli edge, --force-tier=baseline + a plain T1 flag,
       T262 dirs under the forced tier, the share report run form
 3     CALL car (in flight)                                            in flight     01-05 or 01-15 T1 slot (class C guard)
 4     S6 inline named-load IC + int32 paths (the TS cost center)      1-2 weeks     before any gain claim
 5     MVP "JIT ON" = the MVP build runs with the T1 flag; report the T1 share and forced-tier test262 equal
 6     MVP "AOT" = B1: PR-C (`ep9 --unit`), PR-C2; for hono: `ep9 run` (RT S6) + a unit dir (TC-5 run half) or PR-E
 7     only if MVP-1 must pass in the jitless build: B4 A3-thin (L6 seat after 01-12) and a K-A3 read
```

- Step 2 is the one item not in any car list I read (D). Without it, no binary runs T1 code, and the CALL car cannot run its forced-tier reads (D: T1D section 5 reads list).
- Steps 2 and 6 keep every default OFF, so they fit FWD-MAIN and FWD-MERGE with no gate change (D).

---

## 7. Gaps (not found or not checked)

1. No T1 speed number exists anywhere; the first one comes from the share report or the CALL car round-trip read (M: none found).
2. Sizes of the producer PR and of S6 are not in any file I read (G above).
3. The C1-b snapshot size and plan date were not in my reads.
4. Whether MVP-1 reads the jit build only, or both builds as P10:154 says: a plan or owner call.
5. Whether "JIT ON in the MVP build" may be a flag or preset, not the default (FWD-MAIN allows a flag): a plan call.
6. Whether JetStream's timed part includes ep9's eager compile of the workload file (G; affects B1's value for MVP-1).
7. The JS vs native share of a hono request on node and on ep9: not measured.
8. The A1 S0 probe (`crates/ep9_unit/examples/a1_probe.rs`) exists; no result was found in `docs/measurements` or the OL.
