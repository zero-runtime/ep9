# ep9 plan: milestones, lanes and staffing

- Four lanes run in parallel: CORE (VM, GC, JIT), SPEC (compliance agents), RT (runtime) and the new AOT lane. CORE is the critical path. [2026-12-13: these 4 are the plan lanes. The working lanes since row FWD-MAIN are L0-L9 (rows FWD-MAIN, R37-LANES); section 9.2.] [2026-12-27: since 2026-12-22 the work runs in named lanes; see the note at the end of section 9.2.]
- M2 stays the hard gate. No JIT tier that runs JS starts before T0 reaches V8-jitless parity. [2026-12-13, decisions-log R37-ROADMAP, at the line end so no line moves: M2 closed on 2026-12-03 (tag `m2-exit`; rows XR1-READ and M2X-READ). T1 work that runs JS is unlocked by row T1-UNLOCK. The main line is M3 + M4 + M5 in lanes (row FWD-MAIN). Status: section 9.]
- The dual-mode contracts (A0) cost about 1-2 PM (est.) inside M0 and M1. After M1 exit, no H row is rewritten (G8, G11).
- The AOT lane builds A1h and A2 after M1 exit, A1 in M4, A3 with M5 and A4 with M7. It never gates M2, M5 or M7. It gates the M0 and M1 exits only through two time-boxed A0 spikes.
- v1 (M8) ships JIT mode, A1 artifacts and AOT-jitless mode. Baseline-AOT, optimized-AOT, hybrid mode and HINTED facts each ship only if their kill rule passes (K-A3, K-A4J, K-A4P, K-A4H).
- Team (D3): AI agents led by an orchestrator agent; the owner reviews at will. Total M0-M8 effort is about 285-524 PM (est.), a size of work. The calendar months in §6 are human-team figures and do not apply.

IDs used here: lanes CORE, SPEC, RT, AOT; M0-M10, M1a, M5c; A0, A1h, A1, A2, A3, A4, A5; H1-H37; G1-G15; D1-D21; SP-GC, SP-VA, SP-Value, SP-Dispatch, SP-JIT-mem, Spike B, SP-Unit, Spike C, SP-Facts, SP-tsrs-win, SP-tsrs, SP-HintPrecision, SP-TypedBound, SP-RegionCoverage, SP-RegionBound; FV1-FV3; VERIFIED; K-A3, K-A4J, K-A4P, K-A4H, K-A5pre, K-A5, K-A5v-cov, K-A5v-bound, K-A5v; T0-T3; S0-S4; RX0-RX2; P1-P5; L1; HINT-SET, TYPED-KERNELS, SHORT-RUN, JITLESS-SET, STARTUP-SET, SIZE-REPORT; RK22, RK28, RK43. [2026-12-13: the ADR list is H1-H40 now (H38 Accepted; H39 and H40 Draft). Section 9 also uses GR-n, TL-138, CF-1 to CF-7, TC-1 to TC-10 and the working lanes L0-L9. A working lane is written "lane L1"; "L1" alone stays the lazy-compile stage.] [2026-12-30: H40 is Accepted since 2026-12-17, H41 (`ep9_mem`) is Accepted since 2026-12-28 (#342), H42 (Node-API) is a Draft, and H39 is still a Draft.]

Evidence tags: [R05] [R06] [R07] [R08] [R09] [R10] [R11] [R12] [R13] [R14] [R15] [R16] [R17] [R18] [P1] [T262] [TSRS]. Paths are in the table at the end.

PM means senior human person-months. "(est.)" marks a number that no research report measured. The team checks each one again at its first milestone review. Under D3 it is a size of work only; no calendar is derived from it.

---

## 1. Lanes

```
       M0          M1            M2            M4            M5           M7             M8          optional
CORE  [M0]------->[M1]--------->[M2]==gate===>(M4 items)--->[M5]-------->[M7]---------->[M8 v1]--->[M9]
3.5   contracts   perf slice    interpreter   snapshot,     T1 + S2b     T2 + facts     hardening,
FTE   +A0 part 1  +Spike C      parity        L1, debug     + RX2        +SP-TypedBound  mode gates
                  +SP-Facts     (hard gate)   hooks
                  +A0 part 2
SPEC             [M1a]------------------------>[M3 compliance]  (closes after M2; M2 gates stay green)
0.5
RT               [M1]-->[M4 runtime alpha + A1]-------------->[M6 runtime beta]----------->[M8 share]
1.0
AOT   A0 part 1 -> A0 part 2 -> A1h + A2 -----> A1 ---------> A3 ---------> A4 ---------> gates ---> [A5=M10]
1.0                            (after M1 exit) (in M4)       (with M5)     (with M7)      A3/A4 at M8 exit
```

Rules:
- No JIT tier code runs JS before the M2 gate. Spike B, Spike C, SP-JIT-mem, SP-Unit and SP-Facts are throwaway code.
- After M1 exit, two kinds of work may start: tier-agnostic JIT infra behind `jit`, and unit machinery (A2) behind `aot`. Neither contains a tier that runs JS.
- In M0 and M1 the AOT senior also works on CORE contract items: H2, H14 and Spike B.
- The AOT lane never gates M2, M5 or M7 (RK22, RK43). A4 needs T2, so the A4 gates fall at M8 exit.
- The AOT lane does gate the M0 and M1 exits, through SP-Unit and SP-Facts (A0). Each spike has a 2-week time box (est.) beyond its budget (§4).
- A3 is built with T1 in M5. Its gate is at M8 exit, or at M5 exit if D16 = yes. A K-A3 pre-check runs at M5 exit in every case. It does not gate M5.
- SPEC counts as done only while every M2 gate stays green.

---

## 2. Milestones

### 2.1 Overview

| M | Name | Lane | Effort PM (est.) | Depends on |
|---|---|---|---|---|
| M0 | Contracts, spikes, skeleton + A0 part 1 | all | 12.5-19 | none |
| M1 | Perf vertical slice + A0 part 2; checkpoint M1a | CORE (+AOT) | 12.5-22 (incl. Spike C 1.5-3, SP-Facts 0.25-0.5) | M0 |
| M2 | Interpreter parity: hard gate before any JIT tier code | CORE | 14-28 (incl. RX1 4-8, which may run into M5) | M1 |
| M3 | Compliance complete (agents) | SPEC | 22-42 | M1a; closes after M2 |
| M4 | Runtime alpha + A1; A1h due | RT (+CORE 4-8) | 18-36 (+AOT lane 2-4) | M1; parts of M3; D5 decided |
| M5 | Baseline JIT + GC S2b; A2 due at M5 start | CORE | 26-52 (T1 18-36, S2b 6-12, RX2 2-4) | M2 |
| M6 | Runtime beta | RT | 14-28 | M4 |
| M7 | Speculative mid tier + fact inputs; A4 build; SP-TypedBound | CORE (+AOT) | 120-200 (+AOT lane A4 16-32) | M5 exit (S2b functional) |
| M8 | v1 hardening and release; A3 and A4 gates | all | 18-40 (+Wasm 3-6, sandbox 6-12, PTC 2-4 if chosen) | M3, M6, M7 |
| M9 | Top tier (optional); serves JIT and optimized-AOT emit | CORE | 120-360+ | M7 |
| M10 | Sound typed code (optional) = A5; by the D17 rule at M7 exit | AOT | (c) 12-24 prototype; (d) 16-33 | M7; benefits from M9 |

### 2.2 Scope and exit criteria

All exit items of a milestone must hold. All 4 targets are tier-1 from week 1, Windows x64 included [R09]. From M2 on, speed gates hold on macOS arm64 and Linux x64, and Windows x64 stays within 10% of Linux x64 (est.). Every speed gate and spike timing follows the [10-quality](./10-quality.md) §3 speed-gate rule. Results from other hosts are provisional.

**M0. Contracts, spikes, skeleton + A0 part 1**
- Scope (v1): workspace, CI on 4 targets, perf CI, test262 runner. Value, cage, header, GC S0. Bytecode v1, VM stack, frames, limits. Dispatch DSL with 3 expansions and ≤ 4 handler arguments. Front end F1, depth layers 2-3, `CompiledUnit`. Shapes v0, named-property IC v0, strings v0. H16 slot kinds and the H29 ADR draft. All M0 spikes, incl. SP-tsrs-win. Builtin ABI frozen (H20).
- Scope (A0 part 1): ADRs for H2, H3 header fields, H5, H7, H8, H13 rules, H14, H27, H35 container spec v0 and H36. Determinism CI. SP-Unit after Spike B, on placement (b) (§4).
- Exit (how it is checked, and the status after M3-P4: §8, "M0 exit check and status"):
  1. Full test262 run (102,994 runs at d53ebc8b) ≤ 10 min. Expectations committed per target.
  2. Parse negatives 4,653/4,653 and positives ≥ 99.98% on all 4 targets.
  3. `language/` ≥ 40%.
  4. richards and deltablue run correctly, each ≥ 0.6x QuickJS (design canary).
  5. Spikes green: SP-GC, SP-VA, SP-Value, SP-Dispatch, SP-JIT-mem, Spike B (gates in §4). SP-tsrs-win result recorded.
  6. GC-stress passes every passing test.
  7. Bracket, binary, member, call, comma, template and class nesting: cap−1 compiles, cap+1 gives RangeError, the process stays alive. `throw new Error()` prints file:line:col with a UTF-16 column.
  8. Static asserts: Value, JsResult and word0 are 8 B.
  9. Every H row marked "Fix by M0" is merged as an ADR. Builtin ABI frozen.
  10. A0 part 1 ADRs merged: H2, H3 header fields, H5, H7, H8, H13 rules, H14, H27, H35 container spec v0 with header struct and golden test, H36.
  11. SP-Unit green on 4 targets.
  12. Identical bytecode hashes across two builds per target on the test262 + bench corpus.

**M1. Perf vertical slice + A0 part 2 (checkpoint M1a)**
- Scope (v1): full shapes (transitions, slack, constness, watchpoints, dictionary, validity cells). Elements kinds. CacheIR-like ICs for get/set/keyed/call/binary/compare. Megamorphic stub cache. T0 records every H16 slot kind and H29 profile. Closures with register allocation. Strings v1 (ropes, slices, thin, atoms). Generators and async. Realms and host hooks. Proxy and Reflect core ([06](./06-object-model-and-spec.md) §5): every internal method, with and without traps. M2 exit 5 needs them (built-ins/JSON 19/166, Function 14/509 and Object 51/3,411 tests use Proxy; Math 37/327 use Reflect), and the JetStream harness puts a Proxy into every workload realm. Builtins for v8-v7. RX0 regress fork. GC S1. Transition-protocol ADR (H21). oxc eval context, Function() and the depth counter for every recursive production. Fuzzilli REPRL. Spike C.
- Scope (A0 part 2): H16 frozen as the FactSnapshot schema. H29-H34 frozen. Fuse registry built in M1-M2 (H31). SP-Facts inside Spike C.
- M1a checkpoint: the M1a parts of H17-H19 frozen (H17 "layout core", H18 "elements core", H19 "strings core"; the other parts of their Freeze tables freeze at M1 exit, at a later gate or never: [ADR README §3.4](../adr/README.md#34-parts-built-after-m1-exit-p-3)), then the SPEC lane starts. Timing (plan v9 V9-D2, docs/decisions-log.md:2748): M1a is the last phase of month 5 (the second month of M1; M1 = months 4-6, V9-D1, :2747), after ELEMENTS-KINDS and SLACK are built and measured, because H17 and H18 are Draft and not built yet and a freeze before the build makes Frozen-part rewrites ([ADR README §3.2](../adr/README.md#32-who-approves-p-1)). Fallback: M6-P1: if an M1a part is not ready at M5-P5 (M1a), its Frozen step moves to the first phase of month 6, and the SPEC lane waits for it. H19 is Accepted in M4-P5 and freezes its "strings core" at M1a with H17 and H18. No M1 exit item waits for the SPEC lane.
- Exit:
  1. All 8 v8-v7 kernels and Octane-7 run correctly.
  2. Octane-7 ≥ 1.0x QuickJS. v8-v7 7-kernel geomean ≥ 0.75x node --jitless.
  3. `language/` ≥ 85%.
  4. Same pass set under GC-stress with S1 on. Verifier clean.
  5. Fuzzilli 100 CPU-h and front-end cargo-fuzz 24 CPU-h, 0 unique crashes.
  6. No H-row change without an approved ADR amendment.
  7. Spike C gate green. H2, H14 and H16 frozen (H17-H19 froze at M1a).
  8. Conditional, assignment, unary, arrow and `**` chains also pass the cap−1 / cap+1 test.
  9. H29-H34 frozen.
  10. SP-Facts green: the Spike C IR uses the fact lattice and ref nodes. Its deopt metadata is position-independent. One kernel compiled from a PROFILED FactSnapshot file gives identical output at ≥ 90% of live-feedback speed (est.). After the time box, a speed-only miss is recorded, not blocking (§4).

**M2. Interpreter parity (hard gate; unchanged)** [2026-12-13: closed. Engine line read of record: row XR1-READ (2026-12-01, tag `m17-p0`). Exit read: row M2X-READ (2026-12-03), all 4 columns exit 0; the linux-x64 and win-x64 cells read "MARGINAL (no gate host): AGREE above", and jit TS reads "by option R: profiling cost within 3% of the jitless build" (rows RD-4, RD-10). Tag `m2-exit`.]
- Scope: dispatch tuning. Wider IC coverage (proto chains, accessors, globals, arrays, strings). Human fast paths for hot builtins, each with a differential test. RX1 irregexp bytecode port starts. GC S2a. Allocation fast path.
- Exit:
  1. Octane-7 ≥ 1.33x QuickJS.
  2. v8-v7 7-kernel geomean (no RegExp) ≥ 1.0x node --jitless. Each of the 7 ≥ 0.8x, or it becomes parity debt (§5).
  3. TS workload ≤ 2.8 s. [2026-11-06, plan v12 V12-D5 (decisions-log M7-PLAN-D5): the TS workload is `octane/typescript` at the pin (`expectations/jitless-set.txt`), the benchmark's own 5 deterministic iterations, no warm-up, process wall time, class M (≥ 10 paired rounds, the load guard), with node --jitless and QuickJS as comparators. On m5max-macos it passes when the upper end of the interval of the median gross ep9 time is ≤ 2.8 s (2.8 s is the V8-jitless time on that host; an absolute time does not carry to another host). On a Linux x64 gate host it passes at ≥ 1.0x node --jitless. The net time and the paired ratio to node --jitless are always reported. Reader: `tools/bench/cross/m2gate.mjs`, reading `ts`.]
  4. Both G7 memory caps hold.
  5. `language/` ≥ 95%, `annexB/` ≥ 90%. built-ins/{Array, String, Object, Function, Math, JSON, Number, RegExp} each ≥ 95% (est.). Every human fast path matches its spec-layer path: 0 mismatches.
  6. Splay ≥ 1.0x node --jitless.
  7. The JetStream 3 M2 list runs. Its ratio to node --jitless is recorded. List rule: the M7 list minus workloads whose code uses a feature scheduled after M2: TypedArray/ArrayBuffer/DataView, BigInt, SAB/Atomics, Intl, Temporal and dynamic import (M3), Worker (M4), WebAssembly (M8). Proxy, Reflect and WeakRef/FinReg are M1 or earlier (06 §5, 03 §5), so they do not remove a workload. 34 of 63 workloads at the current pin (`expectations/jetstream-m2.txt`, regenerated by `tools/bench/jetstream/lists.mjs`).
  8. Fuzzilli 500 CPU-h, 0 unique crashes.
  9. P1, P2 and P4 checked.
  10. Gates 1-3 hold with all H16/H29 profiling on. [2026-11-30, decisions-log RD-4 (option R; the text of row M11-PRE-OPTION-R, no word changed): "item 10 on linux-x64 reads the same-round bound t(jit)/t(jitless) ≤ 1.03 on both boxes (TS, the Path B rounds), and it is read only after the jitless cell passes item 3 as written." As RD-4 reads it: "both boxes" are both sessions on ep9-x64; the pass needs the whole interval ≤ 1.030 in both sessions ([10-quality](./10-quality.md) §3, Verdict); the jit-build reading of item 3 (V12-D6) is the same cell and takes the same form. Gates 1 and 2 in the jit build and gates 1-3 in the jitless build stay as written. The status words of this cell are "by option R: profiling cost within 3% of the jitless build". The jit TS ratio to node --jitless is printed in every read and is not a parity claim. Reader: `cargo xtask m2-exit --line-r`.]

**M3. Compliance complete (agents; unchanged)** [2026-12-13, decisions-log R37-ROADMAP: the exit read is of one head. Its head, item forms and ticket come by their own decisions-log rows, before the data. Plan: research 37 section 4.] [2026-12-30: the rows are there (M3X-TICKET, M3X-FORM-2, M3X-GC-FORM), and row M3X-M18 moved the read to the line `m3/m18`. The formal exit read is not made and M3 stays open. The state of each item stands at its line below.]
- Scope: all ES2026 and ES2027-so-far builtins. Annex B. Modules (rest). Proxy and Reflect (rest of their test262 directories; core in M1). TypedArrays. SAB, Atomics, agents. WeakRef/FinReg (rest; core with the GC from S0, 03 §5 and 06 §5). ERM. Iterator helpers. Intl. Temporal. Date. BigInt (dashu). [2026-12-30: of this scope `import defer` and `import source` are not built (a SyntaxError, row MODULE-GAPS). Of the 485 failing test262 files, 248 have the tag of one of these 2 forms, 152 are N3 items (ShadowRealm, immutable ArrayBuffer, decorators), 34 are tail calls and 51 are others.]
- Exit:
  1. test262 full suite ≥ 97.5% per file, by the G1 rule (V8: 97.69%). [2026-12-30: the rate is reached on the line: 99.10% per file on each of the 4 systems, counted as row M3-G1-READING says ([PLAN](../PLAN.md) section 2, Q2). The read at the tag is open.]
  2. `intl402` ≥ the SpiderMonkey rate on the same test262 commit. Temporal (6,715 tagged tests) ≥ 97%. [2026-12-27: both rates are reached on the line: ep9 passes 3,382 of 3,382 `intl402` files, SpiderMonkey 3,377 (row M3X-SM-READ, 2026-12-25); Temporal 6,716 of 6,716 (own count, 2026-12-24). The read at the tag is open.]
  3. Every M2 gate still green. [2026-12-30: open. No M2 gate was read on `m3/m18`. The last gate read is GR-11 on tag `m17-p10` (row GR11-READ, 2026-12-18): all 16 speed intervals pass, but the memory caps of session 2 have no value, so its word is "NO LINE HOLDS". Latest MEMREAD (2026-12-30, run 52685187767, Class Mem load guard PASS on all 4 systems): G7 holds on linux-x64, macos-arm64 and windows-x64 in both `jit` and `jitless` builds (max vs `node --jitless` 0.818 / 0.771 / 0.860 <= 1.2x; max vs pointer-compressed `d8 --jitless` 1.316 / 1.249 / 1.173 <= 1.8x); on linux-arm64 the `node --jitless` cap holds (0.809/0.811 <= 1.2x) while the `d8 --jitless` half is N/A by design ([10-quality.md](./10-quality.md) §2; `mem.mjs` leaves `g7.holds = null` without `d8`; row DOCS-SYNC).]
  4. Nightly GC-stress test262: 0 new failures. [2026-12-30: the 4-night streak rule of row M3X-M18 is met on the line: 6 consecutive clean nights (2026-12-25 to 2026-12-30) with 0 new failures and 55/55 shards on the 4 systems. The formal exit read at a tag is open. The nights from 2026-12-15 to 12-23 have no run: they are missing, not green.]
  5. Fuzzilli 2,000 CPU-h, 0 unique crashes. [2026-12-30: open, 0 of 2,000 counted CPU-h. The hours of 2026-12-02 belong to the M2 head. Fuzzilli can run on GitHub machines too (`fuzz.yml`, `tool: fuzzilli`); such hours count only if a decisions-log row says so before the data.] [2026-12-31: still 0 counted. The crash af2c06e0 of 2026-12-28 came back on b6ded4a77f and is repaired: a TypedArray sort that got no memory (row FUZZ-AF2C06E0).]
  6. All lone-surrogate eval cases pass, incl. S7.4_A5/A6 [T262]. [2026-12-27: the 11 test262 files pass on the 4 systems. Row M3X-ITEM6 also asks for 6 named tests in the run on the tagged head (5 of its part (b) and 1 of its part (c), the toString of `$262.evalScript` code, built by PR #101); all 6 are in the tree, that read is open.]

**M4. Runtime alpha + A1 (A1h due)**
- Scope (v1): event loop, ESM + CJS, resolver, `node:*` M4 set, web APIs M4 set, workers. CDP Runtime + Debugger. V8 stack API. `ep9 check`. CORE-owned engine items: snapshot serializer, interpreter debugger hooks, L1 lazy compile. [2026-12-30: built: event loop, ESM and CJS, resolver, a body for each of the 14 modules of the `node:*` M4 set (with all `ep9_rt` library code in Rust, 0 JS files, 7 strict TS/MTS files; #383, row SR-END), `new Worker()` too (row NODE-WORKERS), OS signals (#317, row NODE-SIGNALS), CDP Runtime and Debugger with the interpreter hooks (row DEBUGGER), `ep9 check` (row EP9-CHECK; it starts tsrs and links nothing of it), the V8 stack API for `ep9 run` (row ERROR-STACK; its differences to node are listed in `crates/ep9_rt/README.md`), the startup snapshot serializer (#327, row SNAPSHOT), L1 for eval code (on) and for files (`--lazy-files`, off by default, row LAZY-FILES). In part: of the web APIs full `fetch()`, full WHATWG web streams and FormData are missing for exit 4.]
- Scope (new): TS lowering in BytecodeGen with per-module flags (H3). A1: code cache, startup snapshot with H13 stable indices, `ep9c build --bytecode` (bytecode + source, no machine code). A1h due: ep9-typecheck, ep9_hints schema v0, hint join, SP-HintPrecision. [2026-12-30: built: the TS lowering (`.ts`, `.mts` and `.cts` run with no build step, row TS-RUN; decorators and `.tsx` are refused, and `ep9c build` takes JavaScript only), `ep9c build --bytecode` with `ep9 --unit` and `ep9 run --unit-dir` (row AOT-RUN), the startup snapshot (`ep9 snapshot build|check`, `cargo xtask snapshot`, #327, row SNAPSHOT), and A1h (exit 8). The code cache is built and off by default (`--code-cache`, row CODE-CACHE); a program that calls `module.enableCompileCache()` under `ep9 run` turns it on for itself.]
- Exit:
  1. `ep9 -e 0` cold start ≤ 1.0x `node -e 0` (est.). [2026-12-30: met on all 4 systems (`--cold 25`, best `ep9/node`, runs 52685577562, 52685582030, 52685586909, 52685592253): plain 0.209 (linux-x64), 0.283 (linux-arm64), 0.159 (macos-arm64), 0.103 (windows-x64); snapshot (184,408 B) 0.215, 0.285, 0.144, 0.108 (warm snapshot 0.158 / 0.134 / 0.122 / 0.191; row DOCS-SYNC) (provisional: the machines are hosted ones, so `cargo xtask m4-exit` reads OPEN until a gate host reads it, row M4-READERS).]
  2. Snapshot start ≥ 2x faster than without (est.). Warm `tsc` with code cache ≥ 1.5x faster than cold (est.). [2026-12-30: startup snapshot is built (#327, row SNAPSHOT): warm `ep9 -e 0` vs `EP9_SNAPSHOT=off` is 1.00–1.17x across the 4 systems (best ratio 0.158 vs 0.168 linux-x64, 0.134 vs 0.145 linux-arm64, 0.122 vs 0.130 macos-arm64, 0.191 vs 0.189 windows-x64; process spawn/dyld dominates; provisional); M4 exit 2a still has no producer/reader wired in `tools/xtask/src/m4_exit.rs` (`snapshot()` returns OPEN). Warm tsc with `--code-cache`: M4 exit 2b checks the 1.5x threshold on pinned `tsc/small-project` (`expectations/startup-set.txt`, `tools/xtask/src/m4_exit/startup.rs`), which misses the line (plain 1.050 / 1.064 / 1.136 / 1.086x, snapshot 1.052 / 1.064 / 1.045 / 1.083x); the `tsc -v` timing ratio (5.60 / 5.85 / 5.52 / 6.10x plain and 5.80 / 5.85 / 5.10 / 6.15x snapshot, provisional; same 4 runs, row DOCS-SYNC) is report-only, though `g13.mjs` and `m4_exit/startup.rs` still require `tsc -v` output correctness and timing data to accept the row. Open for the owner: which part of startup the snapshot 2x line measures (isolate init vs whole-process `ep9 -e 0`), plus wiring the exit 2a producer/reader.]
  3. tsc and prettier gates ([07-runtime](./07-runtime.md)). [2026-12-27: met on the line: all 376 files that tsc 6.0.3 writes for its reference project (hono at the pin) and all 100 files that prettier 3.10.2 formats are equal to those of node 24.22.1 on the 4 systems, in T0 and in T1; a step of the CI job `rt` repeats it (row TOOLS-GATE, 2026-12-25).]
  4. node/test subset ≥ 80%. WPT url and encoding ≥ 90%. [2026-12-30: both remain below their M4 lines. `node/test/parallel` subset on linux-x64 (run 52685598082, native Rust `node:assert`): 513 of 788 node-passing files = 65.1% (520/942 = 55.2% total, 520/913 = 57.0% non-skipped; up from 18/788 = 2.3% on 2026-12-25; D4 exclusion list not yet made). WPT `url` + `encoding` on all 4 systems (runs 52685598082, 52685600635, 52685605104, 52685608937): 34 of 52 files = 65.4% and 8,650 of 8,911 subtests = 97.1% (`url` 22/25, `encoding` 12/27; identical on all 4 systems; row DOCS-SYNC).]
  5. A scripted CDP session (attach, breakpoint, step in/over/out, scopes, console eval) passes on all 4 targets. The session also runs the R18 debugger probes (B28, B28c, interrupt-poll `Runtime.evaluate`) under `--force-tier` for each tier: a local write lands in a T0 frame or returns a protocol error; no wrong-type read and no crash. [2026-12-27: built (row DEBUGGER). The scripted session and the 2 scripts of the R18 probes give the transcripts of node 24.22.1 on the 4 systems, in T0 and in forced T1 (`crates/ep9_cli/tests/cdp.rs`). Not run: VS Code and Chrome DevTools as clients, and the formal exit read.]
  6. 100k-deep JS recursion gives RangeError. The process stays alive. [2026-12-27: met: 103 kinds of call on the 4 systems, in T0 and with every function in T1 (row M4-E6-READ, 2026-12-25; the test is `crates/ep9_cli/tests/recursion.rs`).]
  7. P3 and P5 checked. [2026-12-30: checked on both Linux systems (provisional; row DOCS-SYNC). P3 passes with L1 (`--lazy-files=on` via `require('typescript.js')`, runs 52685625173 and 52685627278): 0.77x time / 0.76x kept memory on linux-x64 (111.6 ms / 38.9 MiB) and 0.72x / 0.76x on linux-arm64 (80.7 ms / 38.3 MiB), while eager `vm.Script` (`kit/p3.cjs`) ignores `--lazy-files` and stays over both caps (3.96x/2.33x x64, 3.02x/2.32x arm64). P5 does not trip (runs 52685614433 and 52685618848, 361 of 376 pure-JS npm packages, 364/376 = 96.8% load): 25.0% total / 4.2% median on linux-x64 and 22.4% / 3.9% on linux-arm64 (<= 25%). Numbers and rows: [01-front-end](./01-front-end.md) §7.]
  8. A1 gates: typescript.js + 1 call loads ≥ 2x faster from a unit than from the ep9 cold source path (est., G13). 100% of invalidation tests pass. A1h: join ≥ 99.5% of core node kinds, and the SP-HintPrecision report exists. The SP-RegionCoverage report exists and K-A5v-cov is applied. [2026-12-30: the unit load is met on all 4 systems (best `source/unit`, runs 52685577562, 52685582030, 52685586909, 52685592253): plain 5.19x (linux-x64), 5.98x (linux-arm64), 5.11x (macos-arm64), 6.18x (windows-x64); snapshot 5.27x, 5.90x, 5.70x, 6.20x (also 1.6–1.9x faster than `node` with V8 compile cache; row DOCS-SYNC) (provisional; the machines are hosted ones, so the exit reader says OPEN). The invalidation tests: 33 of 37 rows proved on all 4 systems, 0 failed (CI run 52673290553 `m4-exit.log`); 4 remain open (`E5` jit vs jitless, `E6` debug vs release, `F3` debugger/coverage/profile, `D1` startup snapshot). The join (100%) and the SP-HintPrecision report are met since 2026-12-03. The SP-RegionCoverage report exists and K-A5v-cov is applied: it trips, so A5 builds no regions for real applications; kernels stay possible (row M4-REGION-COV-READ).]

**M5. Baseline JIT + GC S2b (x64 and arm64, all 4 targets)**
- Scope (v1): `ep9_masm`, W^X code space, dispatch table, unwinding (DWARF and SEH), jitdump, inline TLAB allocation. M5a Sparkplug style. M5b inline ICs and int32 paths. OSR. RX1 finish. RX2 native regexp. S2b concurrent marking. [2026-12-30: T1 is built with inline ICs, int32 paths, generators (#312, row T1-GEN), direct host leaf calls (#366, row T1-HOST-CALL), shared near routines (#374, row T1-ONE-COPY-SPACE), and threaded form on Windows x64 too (#335, row T1-WIN-FLIP); it runs by flag (`--tier=baseline`) and is off by default ([PLAN](../PLAN.md) section 2, Q3). RX1 is the default backend since 2026-12-18 (row RX-SWITCH-U17); RX2 makes machine code when T1 is on (row RX2, 2026-12-23), without the linear-time fallback of [04-execution](./04-execution.md) section 3. The jitdump writer exists (`ep9_platform::perf`), but no switch of `ep9` turns it on. Not built: OSR (the hook `on_osr` has no caller), allocation in the T1 text, and S2b (design only, row S2B-DESIGN).]
- Scope (new): T1 emits through the H34 relocation kinds. A2 is due at M5 start. A3 (`ep9c build --baseline`) is built on T1. [2027-01-01, row AOT-ROADMAP: by the owner's order OA-1 (connect `ep9_opt`), OA-2 (whole-program link step) and OA-3 (optimized code first) are built in this window, with the three small tests OA-0 on the way. They are no exit line of M5 (§9.8).]
- K-A3 pre-check (whatever D16 says): when baseline-AOT first runs JITLESS-SET (target: M5 exit), record baseline-AOT vs T0. It does not gate M5. If it is < 1.3x, the D11 rule picks M5c or T0 as the jitless top tier, the D16 rule keeps iOS out, and the AOT lane builds M5c in the M7 window (§3). [2026-12-27: no value of record. A3 is not in the line: `ep9c build` has no `--baseline`, and a unit of the line holds no native code of JS functions; a first form stands on a branch and is held (row LINE-M3M18).] [2027-01-01, lane aot-units:] A3 is in the line: `ep9c build --baseline` (row AOT-UNITS). Kernels against T0: 1.45 on linux-x64 and 1.43 on linux-arm64, no gate host, and no read of JITLESS-SET yet.
- Exit:
  1. M5a: Octane-7 ≥ 2.0x QuickJS, TS workload ≤ 1.8 s. M5b: Octane-7 ≥ 3.5x, TS workload ≤ 1.1 s. [2026-12-27: open, not read in this form. The scores that exist are another measure, T1 against Sparkplug on 34 JetStream programs: [PLAN](../PLAN.md) section 2, Q3.]
  2. test262 pass set equal under `--force-tier=baseline` and in the jitless build. [2026-12-27: the T1 half holds in CI on the 4 systems, forced and sampled: the same 485 failing files as T0 (row T1-DEFAULT, job `test262 in T1`). The jitless build runs the suite on linux-x64 only. The formal read is open.]
  3. Tier-differential fuzzing 1,000 CPU-h, 0 mismatches. [2026-12-27: open, 0 of 1,000 counted CPU-h. The random programs that the lanes compare between T0 and T1 are not this run.]
  4. RX1 gate: RegExp kernel ≥ 0.8x node --jitless, in the jitless build. RX2 gate ([04-execution](./04-execution.md)). [2026-12-30: both are open, not read in gate form. Near the RX1 line: v8-v7 `regexp` in T0 against node --jitless 1.829~10.3% (linux-x64), 1.703~1.7% (linux-arm64), 1.629~9.3% (macos-arm64), 1.876~8.0% (windows-x64) (run 52685183995, row DOCS-SYNC) (hosted machines, the default build and not the jitless one).]
  5. S2b "before M7" gate ([03-gc](./03-gc.md)). [2026-12-27: open. S2b is not built; there is only its design (row S2B-DESIGN, 2026-12-08).]
  6. All M2 parity debt cleared, measured jitless. [2026-12-27: no debt: no kernel was below 0.8x at the M2 exit (the M2 exit report, row M2X-READ).]
  7. Only if D16 = yes: the A3 gate (§3). [2026-12-27: does not apply: D16 is "no" ([11-decisions](./11-decisions.md)).]

**M6. Runtime beta (unchanged)**
- Scope: Node-API. `node:*` M6 set. fetch and streams. CDP Profiler + HeapProfiler. npm corpus work. [2026-12-30: parts are built early: Node-API 10 (`ep9_napi`, #341, #362, rows NODE-API and NAPI-FAST; `rolldown-gate --native` 1,362/1,362 with 0 known failures, `tools/napi-gate` 13 known failures), `node:fs/promises` and `node:string_decoder` (row NODE-FS2), `node:child_process`, `node:stream`, `node:tty`, a part of `node:crypto` (including `argon2`/`argon2Sync`, #379), the fetch data classes and an HTTP server of our own (`Ep9.serve`); `node:http`, `node:net` and `node:zlib` have names only. Not built: full `fetch()`, full WHATWG web streams, the CDP Profiler and HeapProfiler. No exit item below was read.] [2026-12-31, row NODE-ZLIB: `node:zlib` is built, in Rust on the new crate `ep9_zlib`.]
- Exit:
  1. napi-rs suites, the D5-dependent app gate and npm top-1,000 ([07-runtime](./07-runtime.md)).
  2. node/test subset ≥ 90%. WPT streams and fetch ≥ 90%.
  3. `.cpuprofile` and `.heapsnapshot` load in Chrome DevTools.
  4. Fuzzilli + cargo-fuzz on runtime parsers (JSON, ValueSerializer, snapshot loader): 0 open crashes.

**M7. Speculative mid tier + fact inputs (A4 build)**
- Scope (v1): CFG SSA IR, feedback snapshot, off-thread compile, representation selection, shape guards, elements specialization, small inlining, linear-scan register allocation, eager + lazy deopt, OSR, watchpoints, exit counters. [2026-12-27: started early as the crate `crates/ep9_opt`, which no other crate links (row T2-CRATE); no program runs its code. The seam to the engine needs an ADR row first.] [2027-01-01, lane t2-seam:] T2 runs JavaScript in `ep9` by flag (row T2-SEAM, H43). Not built of this line: a compile on another thread.
- Scope (new): one T2 graph builder reads RUNTIME, PROFILED and HINTED FactSnapshots (H30). The AOT lane builds A4 on it. SP-TypedBound runs on TYPED-KERNELS. [2027-01-01, row AOT-ROADMAP: OA-1, OA-2 and OA-3 start before M7. What stays in M7: OA-5 `BigInt` as 64 bits, OA-4 inlining through closures and `new`, then short-lived objects, and the exits and gates (§9.8).]
- Exit:
  1. Octane-7 ≥ 10x QuickJS (aim 14x).
  2. TS workload ≤ 0.6 s.
  3. JetStream 3 M7 list (no intl, no WorkerTests workloads) ≥ 0.75 × the node --max-opt=2 / node full ratio on the same list (est.).
  4. test262 pass set equal under `--force-tier=opt`.
  5. 10,000 CPU-h of tier-differential and deopt fuzzing, 0 open bugs.
  6. test262 pass set equal when T2 compiles from PROFILED FactSnapshots.
  7. SP-TypedBound and SP-RegionBound reported (inputs to the D17 rule: K-A5pre, K-A5v-bound).

**M8. v1 hardening and release**
- Scope (v1): GC S3 (in M5 if a G7 cap failed at M2). S2b pause and TSan gates. V8 BigInt port. Security response process. Items chosen in D4-D7.
- Scope (new): A3 gate (default timing). A4 gates and kill decisions. Mode acceptance. G15 report.
- Exit:
  1. test262 ≥ 98.5% per file in every tier. `intl402` ≥ 95%.
  2. S3 gate ([03-gc](./03-gc.md)). Both G7 caps still hold.
  3. S2b "by M8 exit" gates, incl. the verifier under forced AOT modes.
  4. ≥ 50,000 cumulative fuzz CPU-h, no open high-severity bug.
  5. All gates green on every tier-1 platform.
  6. Each decided D item meets its own gate.
  7. A3 gate (FV1; K-A3), unless it already ran at M5 exit.
  8. A4 gates measured (K-A4J, K-A4P, K-A4H). The orchestrator applies the kill rules at the AOT ship review and logs them (D11, D15, D18; [11-decisions](./11-decisions.md) §2). Losers then leave the v1 build. [2027-01-01, row AOT-ROADMAP: A4-T is read here too; it stops nothing until the owner confirms its number (§9.8).]
  9. test262 pass set equal in every shipped mode x code kind (G12).
  10. Mode acceptance: tsc and prettier output equals node in each shipped mode.
  11. G15 report: per-app payload, total shipped size, startup and RSS per mode. It adds the SHORT-RUN latency metric and the AOT-vs-own-JIT speed report ([05-aot](./05-aot.md) §3).

**M9. Top tier (optional).** Own-IR passes (LICM, load elimination, escape analysis) or a Cranelift lowering. It serves JIT emit and optimized-AOT emit. Exit: Octane-7 ≥ 20x QuickJS. [2027-01-01, row AOT-ROADMAP: escape analysis comes to the end of M7 (OA-4). Two parts wait here for a decision at the M7 exit: bare double fields (OA-6a) and LLVM in `ep9c` (OA-6b) (§9.8).]

**M10. Sound typed code (optional) = A5.** The D17 rule (M7 exit) picks (d) automatic VERIFIED regions or (c) an opt-in sound subset, or drops M10. (d) stays legal in test262 mode; (c) runs outside it. Exit: FV3 (≥ 1.1x V8 full at peak on ≥ 2 of 4 TYPED-KERNELS and ≥ 1.3x ep9 A4 hinted code) and K-A5v or K-A5.

**v1 (M8) ships:**

```
always:       JIT mode (T0 -> T1 -> T2) + A1 artifacts (code cache, startup snapshot, bytecode units)
always:       AOT-jitless mode (jitless build, T0, A1 units)
conditional:  jitless top tier = baseline-AOT if K-A3 passes; else M5c if ready; else T0 only
conditional:  optimized-AOT only if K-A4J passes
conditional:  hybrid mode only if K-A4P passes;  HINTED facts only if K-A4H passes
not in v1:    T3 (M9), sound typed code (M10/A5)
```

---

## 3. AOT stages A0-A5

Detail and kill rules live in [05-aot](./05-aot.md). Benchmark sets live in [10-quality](./10-quality.md).

| Stage | Inside | Lane | Scope | Gate (est.) | Kill | PM (est.) |
|---|---|---|---|---|---|---|
| A0 Foundations | M0 (part 1), M1 (part 2) | AOT senior + CORE leads | H-row ADRs (M0 and M1 lists above), container spec v0, determinism CI, SP-Unit, SP-Facts | SP-Unit green on 4 targets. SP-Facts: Spike C IR uses fact lattice + ref nodes, PI deopt metadata, one kernel from a PROFILED FactSnapshot file gives identical output at ≥ 90% of live-feedback speed. Identical bytecode hashes across two builds per target | none (contract) | 1-2 |
| A1h Hint oracle v0 | after M1 exit, due M4 exit | AOT | tools/ep9-typecheck builds (unix), ep9_hints schema v0, join in ep9_frontend (no codegen use), SP-HintPrecision report on HINT-SET, SP-RegionCoverage (K-A5v-cov) | join ≥ 99.5% of core node kinds | early D18 off-ramp; K-A5v-cov | 1-3 [2026-12-27: gate met: join 100% (2026-12-03); K-A5v-cov trips. Numbers: M4 exit 8 (§2.2).] |
| A1 Bytecode AOT | M4 | CORE (serializer, snapshot 2-4 PM, already in v1 M4) + AOT (packaging) | code cache, startup snapshot, `ep9c build --bytecode` | typescript.js + 1 call loads ≥ 2x faster from a unit than the ep9 cold source path; snapshot start ≥ 2x; warm tsc with cache ≥ 1.5x; 100% invalidation tests | none (the runtime needs it) | 1-2 [2026-12-30: the unit load is met, provisional; the startup snapshot is built (#327, row SNAPSHOT); warm tsc and invalidation tests: M4 exits 2 and 8 (§2.2).] |
| A2 Unit machinery | after M1 exit, due M5 start | AOT (+CORE JIT lead review) | ep9_masm relocation kinds, ep9_unit writer/loader (.o + .ep9u), link table, RW cells, registry entries, unwind on 4 targets, version fallback, optional embedded stub corpus | a unit with stub calls loads as blob and .o on 4 targets; zero text relocations; 100% of header mutations end in their H35 S3 outcome; exceptions and Error.stack through AOT frames; GC-stress clean with AOT frames | none | 4-8 [2026-12-27: 5 of the 6 gate items have CI evidence; the last one, GC-stress with AOT frames, is partial and waits for A3 code (row M9-PRE-A2GATE, 2026-11-16; no later read)] |
| A3 Baseline-AOT + AOT-jitless mode | built with/after M5 (T1); gate at M8 exit, or M5 exit if D16 = yes | AOT | `ep9c build --baseline`, PGO hot-set selection, jitless load path | FV1: JITLESS-SET ≥ 1.6x node --jitless and ≥ 1.6x T0; test262 equal; TS workload ≤ 1.8 s; unit text ≤ 8x the bytecode of compiled functions | K-A3 | 6-12 (+2-4 iOS if D16 = yes) [2027-01-01, row AOT-ROADMAP: its code is built now, as the second body of an optimized unit (OA-3, §9.8)] |
| A4 Optimized-AOT, hybrid, hints | with M7; gates by M8 exit | AOT + CORE T2 owners | T2 AOT emit, guard variants (H32), PROFILED and HINTED inputs, hybrid re-tier (H33) | A4-J: optimized-AOT ≥ 1.5x baseline-AOT on JITLESS-SET. A4-P: the FV2 numbers + test262 equal. A4-H: the K-A4H keep rule | K-A4J, K-A4P, K-A4H | 16-32 (driver + PGO 3-6, T2 AOT emit 6-12, re-tier 2-4, hints 3-6, tests 2-4) [2027-01-01, row AOT-ROADMAP: the first form is built now, before M7: OA-2, the whole-program link step, and OA-3, optimized code first; new reading A4-T (§9.8)] |
| A5 Sound typed code (= M10, optional) | after M7 (+ M9 backend for FV3) | AOT | by the D17 rule: (d) automatic VERIFIED regions in `ep9c` AOT units (finder + verifier, fuses, region code + generic sibling), or (c) an opt-in sound subset (`ep9c build --sound`) | FV3; for (d) also K-A5v | K-A5pre, K-A5v-cov, K-A5v-bound, K-A5v, K-A5 | (d) 16-33 (10-21 own); (c) 12-24 prototype |

Why these gate levels (all est.):
- A1: other engines gain 2-10x from cached bytecode on large bundles. Hermes' 56x is engine-specific [R10][R17].
- A3: baseline-class AOT gives 1.6-2.8x its interpreter (Hermes native 1.6-2.0x, weval 2.77x) [R14]. T0 is gated at V8-jitless parity in M2.
- A4: optimized AOT code gives no feedback for free, so hybrid needs an instrumented re-tier (.NET never instruments R2R) [R11][R17]. Guard-removal studies give 2-8%, so hints must prove their gain [R12][R17].
- A5: scriptc ran nbody about 1.15x faster than V8 at peak. C with JS FP rules is about 1.22x, on nbody only [R10][R15][R17].

**M5c fallback (K-A3).** Hermes untyped native gives only 1.3-2.0x its interpreter, so K-A3 can trip [R15][R17].
- Trigger: the K-A3 pre-check at M5 exit (or the A3 gate) shows baseline-AOT < 1.3x T0 on JITLESS-SET.
- Work: M5c, a generated interpreter from the T1 code generator, embedded at engine build time through A2. 3-6 PM (est.).
- Owner: the AOT senior, with CORE JIT lead review, in the M7 window. Stopped A3 emit work partly offsets it (est.). It can delay A4; v1 then waits for the A4 gates (D15 timing t1).
- v1 jitless top tier: baseline-AOT if K-A3 passes; else M5c if it passes test262 equality; else T0 only.

Gate data goes to the orchestrator at the re-check points in [11-decisions](./11-decisions.md) §2. It applies the written rule and logs it. The last point is the M8 AOT ship review.

---

## 4. Spikes

Every spike is throwaway code. A failed gate reopens the named ADRs before the milestone continues.

Time box for the A0 spikes (SP-Unit at M0, SP-Facts at M1):
- Each gets 2 weeks (est.) beyond its budget. This bounds how long the AOT lane can hold the M0 or M1 exit.
- A correctness or structure failure still reopens the named ADRs: load, call, unwind, GC scan, fallback, lattice, ref nodes, PI metadata, identical output.
- If only the SP-Facts speed number (≥ 90%, est.) misses after the time box, the H30 ADR records the result. The exit proceeds, and A4 plans the fix.

| ID | Milestone | Budget PM (est.) | Gate | Owner | Reopens on fail |
|---|---|---|---|---|---|
| SP-GC | M0 wk2 | inside M0 | Spill trampolines for a64, SysV and Win64. Probe cases S1-S7 as unit tests. 0 missed live objects in 10^6 random safepoints per ABI [R05] | GC lead | H10, H9 |
| SP-VA | M0 wk2 | inside M0 | Cage below 2^47 on 4 targets, plus the code range next to it (H7) | GC lead + JIT/platform lead | H7 |
| SP-Value | M0 wk2 | inside M0 | `ep9_value` static asserts: Value, JsResult, word0 = 8 B [P1]. Barrier fast path ≤ 5 instructions on aarch64 plus the cell test (decided form: 4 plus the cell test; `ep9_probe_barrier`) | VM lead | H6, H11 |
| SP-Dispatch | M0 wk2 | inside M0 | DSL on 20 opcodes, 3 expansions. On each target, incl. Win64, over the 3 fixed kernels (loop, branchy, call), the release expansion (H15: sibling calls on every target since the T0 result of 2026-10-21) has geomean time ≤ 1.25x cgoto.c and ≤ 1.5x cgoto.c per kernel. aarch64 also: geomean match time ≥ 1.2x sibling-call time, and sibling call is never slower than match on a kernel (≥ 1.0x) [R06][P1]. x86-64 reports sibling vs match per CPU model, not gated. Match vs cgoto.c is a report on every target. Timing follows the 10-quality §3 speed-gate rule; a hosted x64 result names its CPU model and holds for that model only; hosted CI speed results do not block. 0 non-tail handler exits in release; the spike's x86-64 match loop keeps a copied dispatch jump in each arm (`xtask disasm-check --match-loop`; for T0 a report only). Status 2026-10-25: structural gates and condition 1 pass; condition 2 is open on AMD EPYC 7763 (H15-Q5; V8-A19 branch 3) | VM lead | H15 |
| SP-JIT-mem | M0 wk3 | inside M0 | One generated function per target. Toggle W^X. Call it, unwind and take a backtrace (DWARF CFI; `RtlAddGrowableFunctionTable`) on all 4 targets | JIT/platform lead | H28, H27 |
| Spike B | M0 month 2 | inside M0 | An 11-opcode template JIT (10 planned, plus AddSmi). Keep native-stack JIT frames if one T0→JIT→T0 round trip costs ≤ 18 release-expansion dispatches of the loop kernel on the same host (est.). Result: placement (a) failed in gate window 1; placement (b) passed in gate window 2. x86-64 (b) is built since M3-P0 | JIT/platform lead | H14 and D21 (ADR for one VM stack) |
| SP-Unit | M0 month 3 (M3-P1; moved from month 2 by M2-D21-FAIL) | inside M0; +0.25 | The same 11 opcodes, built on Spike B placement (b) as a unit blob: load, call, unwind, GC-scan and fall back on a version mismatch, on 4 targets. Result: GO on 4 targets (Verdict row 2026-10-25, M3-P2) | AOT senior | H34, H35 |
| Spike C (+SP-Facts) | M1 | 1.5-3; SP-Facts +0.25-0.5 | Small SSA compiler for 2-3 v8-v7 kernels on arm64. One eager deopt from a native frame to a VM-stack frame. Deopt correct under the tier-differential test. Kernels ≥ 3x faster than T0 (est.). SP-Facts: see A0 gate | JIT/platform lead; SP-Facts: AOT senior | H2, H14, H16, H17, H29; SP-Facts: H30-H34 |
| SP-tsrs-win | M0 wk1; again at A1h | 0.25 | `tsrs_cli` builds on x86_64-pc-windows-msvc and passes the `ep9 check` smoke tests with ≤ 2 local patches [TSRS]. At A1h the same check covers ep9-typecheck | Lead + platform lead | none. On fail, `ep9 check` and `ep9c build --hints` print "not supported" on Windows (D2) [2026-12-27: `ep9 check` runs tsrs on the 4 systems, Windows x64 too (row EP9-CHECK, 2026-12-26).] |
| SP-tsrs (optional) | only if D1 = B is considered | 0.25-0.5 | Apply the minimal fork patch set. Replay 4 weeks of upstream commits. Count conflicts and hours | Lead | none; data for D1 |
| SP-HintPrecision | A1h, due M4 exit | inside A1h | Report per HINT-SET group: any share, class-receiver share, slot-found share, call-target share [R13] | AOT senior + agents | D18 off-ramp: class-receiver and slot-found shares < 5% on ≥ 2 of 3 real-app groups (TS compiler, vscode, hono; [05-aot](./05-aot.md) §5). Then D18 = (c) for HINTED consumers, by the D18 rule [2026-12-27: done, read on 2026-12-03 (row A1H-HINTSET-READ-2): 1 of the 3 real-app groups is below the 2 shares (the TS compiler), 2 are needed, so the off-ramp does not trip and D18 stays (b).] |
| SP-TypedBound | M7 | ≤ 1 | T2 with guards removed (test-only trusted mode) vs normal T2 on TYPED-KERNELS | CORE T2 owner + AOT senior | D17 rule: K-A5pre (< 1.15x) → no (c) |
| SP-RegionCoverage | A1h, due M4 exit | ≤ 1 | On the pinned HINT-SET groups, TYPED-KERNELS and one vscode-diff workload: hot-time share in finder-v1 regions (lower of a V8-default and a `node --jitless` profile), in-region member-access share; reported variants: types-off, shipped bundle, allocation sites for tsc's `objectAllocator` types. Reuses [artifacts/sound-regions](../research/artifacts/sound-regions/README.md) on ep9-typecheck output | AOT lead agent | none. Result feeds K-A5v-cov (D17 rule) [2026-12-27: done on 2026-12-25 (row M4-REGION-COV-READ): 2 of the 3 real-app groups are below 15%, so K-A5v-cov trips. The variants of this row and TYPED-KERNELS were not run; the rule does not read them.] |
| SP-RegionBound | M7, with SP-TypedBound | +0.25 | Remove guards only inside finder regions, in JIT mode and in jitless mode vs A4 code. Count entry, hoisted interior and aborting checks per region. SIZE-REPORT line: unit text with the second code copy vs the A3 size gate | CORE T2 owner + AOT lead agent | none. Result feeds K-A5v-bound (D17 rule) |

---

## 5. Parity-debt rule (escape valve for M2 gate 2)

1. A kernel among the 7 that is below 0.8x at M2 exit needs a root-cause ADR. The ADR names the missing mechanism.
2. M5 may start only if the 7-kernel geomean, Octane-7, TS-workload and memory gates all pass.
3. The debt must be cleared by M5 exit, measured in the jitless build. If it is not, the orchestrator records the debt in the ADR and applies the M5 parity rule. The owner may override.
4. The RegExp kernel is not parity debt. It has its own RX1 gate, due at M5 exit.

---

## 6. Critical path and staffing

- Calendar months = PM ÷ FTE, with no ramp-up. This is a derived number, not a date. Under D3 (agents) this table is a human-team reference only.
- M0 counts as about 2.5-3.5 months in every team variant. It is bound by spikes and reviews, not headcount (est.).
- Agent compute is not counted. Agent help is already in the SPEC and RT figures [R07].

| Lane | Work in series | PM (est.) | FTE (6 seniors) | Calendar months |
|---|---|---|---|---|
| All | M0 (incl. A0 part 1) | 12.5-19 | 6 | about 2.5-3.5 |
| CORE (VM, GC, JIT) | M1 (without A0 part 2) → M2 → M4 CORE items → M5 → M7 → M8 CORE share | 12-21 + 14-28 + 4-8 + 26-52 + 120-200 + 12-30 = **188-339** | 3.5 (GC, VM, JIT + half of the lead) | **54-97** |
| SPEC (agents + reviewer) | M3 | 22-42 | 0.5 (half of the lead) | 44-84, in parallel |
| RT (runtime) | M4 runtime part → M6 | 14-28 + 14-28 = 28-56 (+D5/D6 items) | 1 (runtime lead) | 28-56, in parallel |
| AOT | A1h → A2 → A1 → A3 → A4 (A0 part 2, 0.5-1 PM, sits inside M1). + M5c 3-6 only if K-A3 trips, partly offset by stopped A3 work (est.) | 1-3 + 4-8 + 1-2 + 6-12 + 16-32 = 28-57 | 1 (AOT senior) | 28-57, inside CORE's window |
| **v1 (M8)** | CORE is the critical path | | | **about 57-100** (+0-6 est. if A4 trails M7) |

Team variants (human-team reference; D3 chose agents on 2026-10-20):

| Seniors | CORE FTE | AOT FTE | v1 calendar (months) | Note |
|---|---|---|---|---|
| 5 | 3.5 (CORE also does AOT) | 0 | about 65-117 | CORE carries 216-395 PM |
| **6 (default)** | 3.5 | 1 | **about 57-100** | lead/front end, GC, VM, JIT/platform, runtime, AOT |
| 9 | 6 | 1.5 | about 34-60 | Maglev had about 6 core people [R07] |
| 13 | 9 | 2 | about 24-41 | above about 6 on M7, the gain is less than linear |

Levers that shorten CORE without new staff:
- Tier-agnostic JIT infra may start after M1 exit (behind `jit`). This shortens M5's calendar, not its PM.
- RX1 has High agent fit ([06-object-model-and-spec](./06-object-model-and-spec.md)). Agents with a reviewer agent can take up to 4-8 PM off CORE.
- D9 (irregexp FFI) or D13 (skip T1) would remove CORE work, at the costs in [11-decisions](./11-decisions.md). Both were decided against on 2026-10-20 (pure Rust; build T1).
- The M4 engine items have named CORE owners: snapshot serializer (2-4 PM [R08]), interpreter debugger hooks, L1. Their 4-8 PM sit on CORE, not RT.
- **AOT slack goes to shared code.** When the AOT senior waits on CORE, the time goes into dual-mode work in `ep9_masm`, `ep9_baseline` and `ep9_opt`. Example: while A4 waits for T2, the AOT senior builds relocation kinds, guard variants and deopt metadata.

```
time after M0 ------------------------------------------------------------------------------>
CORE  (3.5 FTE)   |M1|M2 |M4i|-----M5-----|------------------M7------------------|M8|
AOT   (1 FTE)        |A1h+A2 ..|A1|....A3....|...........A4 (on T2)...........|gates|
                                  slack -> ep9_masm / ep9_baseline / ep9_opt
(order only, not to scale; durations are the ranges in the table above)
```

---

## 7. Effort calibration

v1 calibration [R07]:
- Interpreter at V8-jitless speed: 2-4 PY. Here M1 + M2 = 26-49 PM (A0 part 2 not counted), plus parts of M0.
- ES + Annex B ≥ 97%: 1.5-3 PY with AI help. Intl + Temporal: 0.3-1 PY. Here M3 = 22-42 PM.
- Baseline JIT: 1.5-3 PY. Here M5 = 26-52 PM, incl. S2b and RX2.
- Maglev took about 19 months with about 6 core people (about 114 PM), on top of TurboFan's deoptimizer. ep9 must also build deopt, OSR and watchpoints. Here M7 = 120-200 PM (est.).
- AI agents shrink M3 and the oracle-backed ports most. They shrink JIT and GC work little.

AOT calibration [R14][R16]:
- Static Hermes, Meta's AOT + JIT engine, still has no speculative tier after years of work.
- Dart keeps about 276 AOT branches across about 237k lines of compiler code. Dual mode adds a permanent branch cost.
- HotSpot removed jaotc (JEP 410): "little use" and significant upkeep.
- So the A-stages are estimates with kill paths: A0 1-2 PM + A1h..A4 28-57 PM = 29-59 PM (est.).

Total M0-M8: about **285-524 PM (est.)** = v1 256-465 + AOT 29-59.

---

## 8. M0 first month, week by week

Roles: lead/front end, GC, VM, JIT/platform, runtime, AOT. Agents led by an orchestrator agent fill them (D3).

| Week | Deliverables | Owner | Check at end of week |
|---|---|---|---|
| 1 | Root `Cargo.toml` with `exclude` (third_party, fuzz, tools/ep9-typecheck). `rust-toolchain.toml`. `.gitignore`. CI build + tests on macOS arm64, Linux x64, Linux arm64, Windows x64. `sync-lib.sh`, `sync-tsrs.sh`, `sync-test262.sh` (d53ebc8b), `sync-bench.sh`. **SP-tsrs-win** on the Windows runner. Reference shells pinned: node 24.22, d8 via jsvu (confirm pointer compression), QuickJS 2026-06-04, bun 1.4.3, Brimstone 64d6698. node --max-opt=2 vs node full on JetStream 3 JS workloads. M2 and M7 lists in `expectations/`. Perf CI v0: per-commit instruction counts as JSON. test262 front-matter indexer. Parse-only runner through `ep9_frontend` and oxc `=0.155.0`. ADR template; drafts of H6-H12, H26, H28. **AOT senior:** H35 spec skeleton, D15 framing, STARTUP-SET harness entries. D2, D8, D12: record their re-check data (decided 2026-10-20) | Lead, platform lead, AOT senior, agents | CI green on 4 targets. Parse runner: 4,653/4,653 negatives and the 7 known positive misses on all 4 targets. SP-tsrs-win result and the JetStream ratio recorded |
| 2 | **SP-Value**, **SP-VA**, `ep9_heap` S0 core (pages, bitmaps, bump allocation, LOS, mark-sweep, GC-stress, verifier, zapping), **SP-GC**, **SP-Dispatch** (`xtask` disassembly and argument-count checks on a64 and x64, incl. Windows). oxc track: write the drafts for #11793, #21953 and the Function() API in `docs/upstream/`; the user posts ([12-governance §5](./12-governance.md#5-upstream-contact-oxc-and-other-public-projects)). **AOT senior:** H8 ShapeId rule, H36: `clippy.toml` bans + `xtask fp-check` stub + `fp-check-allow.toml`, H7 code range inside SP-VA | GC lead, VM lead, AOT senior, agents | SP-GC, SP-Value and SP-Dispatch gates (§4). SP-VA reserves cage and code range on 4 targets |
| 3 | `ep9_frontend` F1: explicit source type, bracket pre-scan, iterative AST-depth pass, depth checks, sized-stack worker, `CompiledUnit` v0, `compile_script`/`compile_module`, scope pass v0. Bytecode v1, disassembler, verifier. VM stack frames, calls without Rust recursion, exceptions, stack-limit RangeError. test262 runner v0. **SP-JIT-mem**. Count lone-surrogate eval cases incl. S7.4_A5/A6 (P4 baseline). **AOT senior:** H2 ABI ADR + determinism CI, H14 dispatch kinds + pc→code registry trait, H3 header flags, H5 rule. D1, D7, D14: record their re-check data (decided 2026-10-20) | Lead, VM lead, JIT/platform lead, AOT senior, agents | Full run ≤ 10 min. Nesting forms at cap+1 give RangeError, not an abort. SP-JIT-mem green on 4 targets. Two builds give identical bytecode hashes |
| 4 | Shapes v0, named get/set IC v0, lazy FeedbackVector with H16 slot kinds. Strings v0. Builtin ABI v1 draft (`Cx`, `Args`, `JsResult`, `Local`, `ScratchRoots`, throw, call into JS, ObjectOps v0). 10 template builtins for agents. Lints: no `Vec<Local>`, no `Drop` in heap types. First perf report vs QuickJS and node --jitless. Spike go/no-go review. **AOT senior:** H16 slot kinds as FactSnapshot v0, H35 header struct + golden test, empty `aot` feature builds | All | Instruction counts recorded. H2 and H14-H20 drafted. `aot` feature builds on 4 targets. A failed spike gate reopens its ADR before M0 continues |

**M0, months 2-3.**
- Bytecode for the rest of the language: destructuring, classes with private names, spread, iterators, generators/async, labels, `with`/eval slow paths, Annex B semantics.
- `compile_eval` and `compile_function_ctor`, with workarounds until the oxc fixes land: eval parses the text as a Script with no wrapper and drops only the allowed nodes' errors (`eval.rs` E1); `Function()` uses a three-parse wrapper check (`function_ctor.rs` F1).
- The oxc depth-counter patch: upstream PR first, local patch if needed.
- Realms, `$262`, interrupts, and the minimal intrinsics the harness needs.
- **Spike B (month 2) + SP-Unit (month 3, M3-P1).** Spike B places the JIT frames by the D21 rule (one round trip ≤ 18 release-expansion dispatches of the loop kernel keeps native-stack JIT frames).
- ADRs H4, H13 (rules), H24, H25. Drafts of H29-H34. Freeze the builtin ABI (H20).
- D11 and D15 were decided on 2026-10-20 ([11-decisions](./11-decisions.md)). Run the M0 exit gates.

Status of these items after M3-P4 (2026-10-26; decisions-log §12-§13):

| Item | Status |
|---|---|
| Bytecode for the rest of the language | Built: destructuring, classes with private names, spread, iterators, generators, async functions, async generators and `for await`, labels, `with` and eval slow paths, Annex B functions in sloppy eval code, ES modules with `import()` and top-level await. Bytecode ABI 5 (M3-P0); corpus digest BCG-CORPUS-14 (M3-P4) |
| `compile_eval`, `compile_function_ctor` | Built with the E1 and F1 workarounds. M3-P4 built the 3 eval items that M3-P2-OPEN left open, all inside ABI 5 (M3-P4-EVAL-SCOPE): E6 (`super()` in direct eval code), E9 (a private name of the caller's class in direct eval code) and D3d (a `var` of a direct eval in a parameter list that has the name of a parameter is a SyntaxError, EvalDeclarationInstantiation step 3.d). E9 in a class heritage follows ECMA-262 §15.7.14 (the heritage sees the outer private names only), not V8 (M3-P4-HERITAGE-SPEC) |
| Realms, `$262`, interrupts, intrinsics | Built: N realms per isolate (REALM cells, the realm switch at cross-realm calls), `$262.createRealm`; the interrupt budget at calls and loop back edges (H23); a promise reaction job runs in the realm of its handler (H22-Q10) |
| Spike B + SP-Unit | Spike B: placement (b) passed in gate window 2; x86-64 (b) built in M3-P0. SP-Unit: GO on 4 targets (M3-P2). §4 and [spike review 2](../measurements/2026-10-26-m0-spike-review.md) |
| ADRs H4, H13, H24, H25; drafts of H29-H34 | H4, H13, H24 and H25 Accepted. H29-H34 are Draft (H29 and H30 need only Draft at M0; H31-H34 freeze at M1 exit) |
| Freeze the builtin ABI (H20) | M3-P3 wrote the H20 Freeze table, the R5 test with two realms and the core golden (a tripwire). M3-P4 wrote review rows 1, 2 (Codex) and 4 of H20. H20 is Draft; row 3 and the Accept and Freeze steps are M3-P5 (plan v8) [2026-12-14: M3-P5 accepted H20 and froze its core at the M0 exit (tag `m0-exit`)] |
| Run the M0 exit gates | The GATES-2 dry run ran at M3-P3 (below). The exit run is M3-P5 [2026-12-14: the exit run ran at M3-P5 (tag `m0-exit`, 2026-10-26). Item 5 stays OPEN on one named cell only: SP-Dispatch condition 2 on AMD EPYC 7763. Report: [2026-10-26 M0 milestone report](../measurements/2026-10-26-m0-milestone-report.md)] |

**M0 exit check and status** (the exit items are in §2.2):

- How it is checked: `cargo xtask m0-exit` (`tools/xtask/src/m0_exit.rs`) prints PASS, FAIL, OPEN, NOT-RUN or N/A for each item, for one host and for Windows x64 from the jobs of a CI run. It runs no test suite: it reads the outputs of a run (the test262 parse, exec and GC-stress JSON, the corpus and nesting logs with their exit-status lines, the cross-engine run, the spike Verdict tables, the ADR index). CI makes these inputs on the 4 targets: the `test262` job uploads `m0-exit-inputs-<target>`, and the `test262-gc` job runs GC-stress as n shards per target (windows-x64 8, linux-arm64 4, the others 6; `cargo xtask m0-exit --gc-shard k/n`) and uploads one JSON per shard. Item 4 is N/A on Windows by design (a gate-host speed reading). The exit holds when the tool exits 0 on mac a64, linux a64 and x86-64 Linux, with the Windows column from the CI run of the exit head (plan v8; decisions M3-P3-GATES2-DEV, M3-P3-DRYRUN-CI).
- Status at the M3-P3 head (`63f115a`, 2026-10-25; the GATES-2 dry run, [decisions-log §13.5](../decisions-log.md)): items 1-3, 6-8 and 10-12 PASS in every column (mac a64, linux a64, x86-64 Linux, the Windows CI column). Three items are OPEN (the item 9 text shows the status after M3-P4):
  - item 4 (host columns): perf run 3 passes the canary (richards 1.504x, deltablue 1.636x QuickJS, gate window 3), but it ran at `88dacff`, not this tree. Gate window 4 on the exit tree closes it (M3-P5);
  - item 5: SP-Dispatch condition 2 is open on AMD EPYC 7763 (Zen 3). The orchestrator applied the V8-A19 rule: branch 3, the gate stays (M3-P3-V8A19). Every other spike is GO, and SP-tsrs-win is recorded ([spike review 2](../measurements/2026-10-26-m0-spike-review.md));
  - item 9: at `63f115a`, 26 of 28 rows due at M0 were merged (not H16 and H20). M3-P4 accepted H16, so 27 of 28 are merged and only H20 is open: it is Draft (review rows 1, 2 and 4 written) and not Frozen. 25 ADRs are Accepted.
- Built in M0 months 2-3 ahead of the milestone that names it (decisions-log §12-§13): generators, async functions, async generators and `for await` (M1 scope); N realms per isolate and `$262.createRealm` (M1 "Realms"); ES modules with a loader API, `import()` and top-level await (M3 "Modules (rest)"; import defer and source-phase imports are not built; JSON modules and text modules came in M7-P4 SPEC-BUILTINS4 through the host text hook); Date (M3; the legacy Date.parse forms and ECMA-402 `toLocale*String` stay); JSON, Map, Set, WeakMap and WeakSet (the WeakMap ephemeron fixpoint comes in M1 with WeakRef). Also built: the facts exporter `ep9_vm::abi::export_facts` (FeedbackVector to FactSnapshot, H16-Q5; the `.ep9prof` container is H16-Q5b, A3) and `ep9 --facts-out <file>`, which writes the FactSnapshot of the main unit of a run (M3-P4); E6, E9 and D3d in direct eval code (M3-P4, above); and only the scoped embedder forms (`Isolate::with_cx`, `Isolate::with_module_host`; the raw `Isolate::{run_script, call, global, display}` are removed). test262 after M3-P4 (x86-64 Linux sandbox): all files 35,540 / 53,616, `language/` 22,819 / 23,726 (at `63f115a`: 35,323 and 22,607); under GC-stress 35,505 / 53,572 (44 skipped). [2026-12-15: MOD-P1 (PR #92, merge `b878da01`, row LANE-MERGES-13) adds `%AbstractModuleSource%` and its prototype (builtins block 48) and the test262 hook `$262.AbstractModuleSource`; 8 test262 files pass. The `import source` and `import defer` forms are still not built: bytecodegen refuses `import.source()` and `import.defer()` and records no import phase (`crates/ep9_frontend/src/bytecodegen/module.rs`), and the exec files still list the `source-phase-import` and `import-defer` tests.] [2026-12-27: since #264 (row MODULE-GAPS) the static forms `import defer` and `import source` are a SyntaxError and no longer load as a plain import. They are still not built.]

---

## Changes vs plan v1

- New AOT lane. Lanes renamed: CORE, SPEC, RT (v1 lanes A, B, C).
- M0 and M1 gain the A0 items, SP-Unit, SP-Facts and the determinism gate. Effort: M0 12-18 → 12.5-19, M1 12-21 → 12.5-22.
- M4 gains A1 and A1h. M5 notes the relocation kinds, A2, the conditional A3 gate and the K-A3 pre-check. M7 gains fact inputs and SP-TypedBound. M8 gains the A3/A4 gates, the AOT ship review, per-mode checks and the G15 report.
- New: the M5c fallback (K-A3) with effort and owner, and the A0 spike time box.
- New optional M10 (= A5).
- Default team: 6 seniors (v1: 5). Staffing variants: 5/6/9/13. Total M0-M8: 285-524 PM (v1: 256-465).
- New spike table. Contract rows renamed to H1-H37. RegExp stages renamed RX0-RX2; the RegExp gate is RX1.
- Unchanged: the M2 hard gate, parity-debt rule, M2/M3/M6 gates, the speed order and the "no JIT tier code before M2" rule.
- Decisions 2026-10-20 ([decisions-log §5](../decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction)): D3 = agents (PM is a size; calendars do not apply); Proxy/Reflect core in M1; M2 JetStream list rule; SP-Dispatch gate by geomean plus per-kernel guards; speed-gate rule; SP-RegionCoverage and SP-RegionBound; M10 by the D17 rule; gate data goes to the orchestrator, not to the user as a question.
- Clarified 2026-10-21 ([decisions-log §7](../decisions-log.md#7-2026-10-21-h15-dispatch-on-x86-64-sp-dispatch-reopen), D21-UNIT): the D21 threshold for Spike B counts release-expansion dispatches of the SP-Dispatch loop kernel on the same host, not "sibling-call dispatches". The number 18 does not change.
- Amended 2026-10-21 ([decisions-log §10](../decisions-log.md#10-2026-10-21-pr-1-review-fixes-ci-gates-and-h15-on-t0), H15-X64-T0, DISPATCH-GATE-T0): §4 SP-Dispatch gates sibling calls against cgoto.c on every target; match vs cgoto.c is a report.
- Clarified 2026-10-22 ([decisions-log §12.9](../decisions-log.md#129-p2-classes-withlookup-eval-front-end-spike-b-infra), M2-P2-D19): Spike B and SP-Unit have 11 opcodes (the planned 10 plus AddSmi), as the [Spike B protocol](../measurements/2026-10-22-spike-b-protocol.md) says. The §4 row, 02 §6 and 04 §5 say 11.
- Clarified 2026-10-22 (decisions-log §12.12 and §12.14: M2-D21-FAIL, M2-P4-W1-D21, M2-P4-SPUNIT-M3, M2-W2-D21-B): placement (a) failed the D21 rule in gate window 1, so SP-Unit moved from M0 month 2 to M0 month 3 (M3-P1) and builds on placement (b). The §4 table has separate Spike B and SP-Unit rows. 02 §6 (H14), 02 §7 and 04 §5 say the same.
- Status added 2026-10-25 (M3-P4 DOCS; decisions-log §13.2-§13.5): §2.2 M0 points to §8; §4 gets the SP-Dispatch status and the Spike B and SP-Unit results; §8 gets a status table for M0 months 2-3, how the M0 exit is checked (`cargo xtask m0-exit`), the exit-item status at the M3-P3 head and the list of items built ahead of their milestone. The A0 part 1 scope says "SP-Unit after Spike B" (it said "inside Spike B"; M2-D21-FAIL). No gate, scope or date changes.
- Status updated 2026-10-26 (M3-P4 DOCS step 2): the §8 status table is "after M3-P4" (E6, E9 and D3d built; BCG-CORPUS-14; H20 review rows 1, 2 and 4); item 9 of the exit status has only H20 open (H16 Accepted, 25 Accepted); the built list names `ep9 --facts-out` and the M3-P4 test262 numbers. The other exit items stay at the GATES-2 dry run; the M3-P5 exit run updates them. No gate, scope or date changes.

---

## Evidence tags

| Tag | Path |
|---|---|
| [R05] | [../research/05-gc-design.md](../research/05-gc-design.md) |
| [R06] | [../research/06-execution-tiers.md](../research/06-execution-tiers.md) |
| [R07] | [../research/07-rust-engine-landscape.md](../research/07-rust-engine-landscape.md) |
| [R08] | [../research/08-spec-subsystems.md](../research/08-spec-subsystems.md) |
| [R09] | [../research/09-critic.md](../research/09-critic.md) |
| [R10] | [../research/10-js-aot-precedents.md](../research/10-js-aot-precedents.md) |
| [R11] | [../research/11-dual-mode-vms.md](../research/11-dual-mode-vms.md) |
| [R12] | [../research/12-ts-type-soundness.md](../research/12-ts-type-soundness.md) |
| [R13] | [../research/13-tsrs-type-oracle.md](../research/13-tsrs-type-oracle.md) |
| [R14] | [../research/14-dual-mode-architecture.md](../research/14-dual-mode-architecture.md) |
| [R15] | [../research/15-aot-perf-reality.md](../research/15-aot-perf-reality.md) |
| [R16] | [../research/16-aot-synthesis.md](../research/16-aot-synthesis.md) |
| [R17] | [../research/17-aot-refutation.md](../research/17-aot-refutation.md) |
| [R18] | [../research/18-sound-regions.md](../research/18-sound-regions.md) |
| [P1] | Plan v1 local probe (session-local); re-checked by the named M0 spike (SP-Value, SP-Dispatch) |
| [T262] | `third_party/test262` at `test262.commit` |
| [TSRS] | `third_party/tsrs` at `tsrs.commit` |

## 9. Roadmap status (research 37; appended at the file end so no line moves)

This section is status. It changes no exit line. A gate change needs the owner's own words (decisions-log row RD-12) and a dated row. The live state (heads, aims, open routes) is not here: it is in the decisions log, the routes board and the cycle report (row RD-9). The order of work, with its aims, is in [research 37](../research/37-roadmap-r37.md).

### 9.1 Milestones

| Milestone | State | Record |
|---|---|---|
| M0 | closed 2026-10-26 | tag `m0-exit` |
| M1 | closed 2026-11-06 | tag `m1-exit` |
| M2 | closed 2026-12-03 | tag `m2-exit`; rows XR1-READ (the engine line) and M2X-READ (the exit read). The linux-x64 and win-x64 cells read "MARGINAL (no gate host): AGREE above"; jit TS reads "by option R: profiling cost within 3% of the jitless build" |
| M3, M4, M5 | open; built in parallel lanes | row FWD-MAIN. T1 work that runs JS: row T1-UNLOCK. The M3 exit read is of one head; its forms come by their own rows [2026-12-24: still open, with no exit read of any of the three. T1 runs JS code by flag and is off by default (row LINE-M3M18)] [2026-12-30: all 3 are still open; no exit is claimed. The state of each item stands at its line in §2.2. M4: exits 1, 3 and 6 are met (1 provisional), 5 is built and not read, and startup snapshot and code cache are built; exits 2, 4, 7 and 8 status in §2.2. M3: 6 clean GC-stress nights meet the streak rule; M2 gates on this line and Fuzzilli hours remain open. M5: no exit read. Finished lanes are merged and docs are synced on `m3/m18`; no new features or optimizations are starting.] |
| M6 to M10 | not started | §2.2 [2026-12-30: parts of M6 (Node-API in `ep9_napi`, some `node:*` modules, the fetch data classes) and of M7 (the crate `ep9_opt`, linked by nothing) are built early; see the scope lines of §2.2. No exit item was read] |

### 9.2 Working lanes (rows FWD-MAIN and R37-LANES)

| Lane | Goal line |
|---|---|
| L0 | records, rows, routes |
| L2 | gate reads, exit readers, pins |
| lane L1 | the V8 13.8 levers (§9.3) [2026-12-14: and the eval and `Function()` path of L1 lazy compile (rows R37-LANES, R37-EVAL-LAZY-ORDER)] [2026-12-17: the eval part is built (A1 EVAL-LAZY), `docs/research/artifacts/roadmap-r37/a1-eval-lazy-note.md`] [2026-12-27: the eval part is on by default; the part for files is built and off by default (`--lazy-files`, row LAZY-FILES)] |
| L3 | M5: the baseline tier T1 |
| L4 | M4 exit 2, 5, 6, 7 (the CORE-owned items) |
| L5 | M4 exit 1, 3, 4 (the runtime) |
| L6 | M4 exit 8 (A1), then A3 |
| L7 | M3 exit; conformance |
| L8 | the S2b gate |
| L9 | the RX1 gate, then RX2 [2026-12-27: RX1 is the default and RX2 is built for runs with T1; both gates are not read (M5 exit 4)] |

The 4 lanes of §1 are the plan lanes. The working lanes are how the agents are split. The pause order is in the 2 rows. "L1" with no word "lane" stays the lazy-compile stage of [01-front-end](./01-front-end.md) §8. [2026-12-27: since 2026-12-22 the work runs in named lanes, one pull request each into the line, for example `lazy-files` or `t1-codemem`; the names L0 to L9 are kept for the older rows. The order for M4 and T1 is in row M4-START.]

### 9.3 The V8 13.8 bar (row R37-PIN-RULE)

- TL-138 is the ratio of ep9 to d8 13.8.258.54 `--jitless` on the JetStream 3 M2 list (`expectations/jetstream-m2.txt`), in both builds. It is a tracked line. It is not a gate. [2026-12-27: the only read is of 2026-12-17 on c907d14a, linux-x64, provisional: 0.5861 in the jit build and 0.5968 in the jitless build (row V8-138-2X2-READ). It was not read again since.]
- No comparator of an exit line changes. A gate cell moves to that d8 only by a later row that quotes the owner's own words for that line.
- How a speed lever is read: rows FWD-MERGE and R37-LEVER-READ.

### 9.4 Contracts with work due before a freeze gate (CF list)

Freeze gates are those of [adr/README](../adr/README.md) §3.4.

| ID | Contract | Freeze gate | Work due before it |
|---|---|---|---|
| CF-1 | H35-Q9, the unit-data slot rule | A3 gate | a decision row with a test that loads 64 or more native units into one isolate |
| CF-2 | The lazy-deopt form (H29, H31) | A3 gate; A4 gates | one measure of the after-call read in T1 code, in M5; the decision in the T2 design ADR at M7 start |
| CF-3 | H37 Schema v0: the join key for bundles (H37-Q7) | A4 start | one text row with the 3 join forms [2026-12-27: the text row is there since 2026-12-16 (H37-Q7) with the 3 join forms; form (a), a build from the original sources, is the proposed default for v1. It is not decided.] |
| CF-4 | H33 baseline-AOT IC cells; H08 cell fill | A3 gate | a count of IC-cell fills at unit start on STARTUP-SET |
| CF-5 | H35 names and one reserved section kind | A3 gate | on the A3 list |
| CF-6 | H01 and H23 depth layers | none; only if the one-check lever is taken | a measure, then an owner call |
| CF-7 | H03 lowering table, H13 snapshot build, H19 external strings | M4 exit | each part built; or, before its freeze point, a reviewed Accepted-state rewrite of the ADR Freeze table with data ([adr/README](../adr/README.md) §3.2, §3.4: a review record; an approval by a role that did not write it), with the matching §3.4 cell note and a decisions-log row. A decisions-log row alone moves no freeze point. The M4 exit lines stay [2026-12-30: the H03 lowering table (row TS-RUN) and the H13 startup snapshot build (#327, row SNAPSHOT) are built. H19 external strings are not built] |

### 9.5 Toolchain track (TC list)

Only the owner posts (D12; [12-governance](./12-governance.md) §5). No work waits on a post.

| ID | Item |
|---|---|
| TC-1 | oxc parser depth limit: the ready check of the recursion-check draft |
| TC-2 | oxc eval parse options and `Function()` parse: the ready check on the current pin |
| TC-3 | Lazy compile of eval code (ep9 only; no oxc API) [2026-12-27: built, on by default (row A1-EVAL-LAZY has the first form, off)] |
| TC-4 | Preparse: part 1 in ep9; part 2 a draft for oxc [2026-12-27: part 1 is built (row A2-PREPARSE-1, 2026-12-18); part 2 has no draft in `docs/upstream` yet] |
| TC-5 | A1 units from Rolldown chunks, after `ep9c build --bytecode` [2026-12-27: built: `tools/rolldown-plugin-ep9` writes the units and `ep9 run --unit-dir` uses them (row AOT-RUN)] |
| TC-6 | Hint join for bundles (CF-3) |
| TC-7 | PGO on built output, with a Vite build wrapper, after A3 |
| TC-8 | Closed-world memo; due M7 exit [2027-01-01, row AOT-ROADMAP: due before OA-2 is on by default (§9.8)] |
| TC-9 | Perf lint patterns for the oxc linter; low value |
| TC-10 | Unit shape section, after the CF-4 count |

### 9.6 The URL parser (research 38; appended 2026-12-14 at the file end so no line moves)

- The WHATWG URL parser is `crates/ep9_url`, a Rust port of ada-url v4.1.1 (rows URL-ADA-PORT, URL-PORT-BASE, URL-CRATE). It is M4 exit 4 work, in lane L5 (§9.2).
- Blocks A (to the URL class), B (speed) and C (URLPattern), phases U1a to U6c, merged into the line on 2026-12-14 (row LANE-MERGES-12). `ep9_rt` holds the URL class, the WHATWG part of `node:url` and URLPattern.
- The first fuzz run of `url_parse`, `url_idna` and `url_setters` was clean (row URL-FUZZ-FIRST-READ). The speed read is row URL-SPEED-READ. Each number of these runs is provisional (no gate host). [2026-12-27: the newest speed read is row URL-SPEED-READ-3 (2026-12-17); see §9.7.]
- The M4 exit 4 read (WPT `url` and `encoding`) has no read row yet. [2026-12-27: it has one now, row M4-E4-READ (2026-12-25): not met; the numbers are at M4 exit 4 (§2.2).]
- Row URL-PORT-BASE: the port takes the M4 seat first, so RT S5, S6 and lanes L4 and L6 move later (about 5-7 weeks, G). Route ARCH-PERF-TOOLCHAIN starts when block B merges; block B merged with phase U5c. [2026-12-27: this is over: the parse route closed on 2026-12-17 (row URL-SPEED-READ-3), and the work on M4 runs since 2026-12-24 (row M4-START).]

### 9.7 The speed architecture and the toolchain seams (research 39; appended 2026-12-15)

- Route ARCH-PERF-TOOLCHAIN started on 2026-12-15, when the owner said to restart everything now (row OWNER-RESUME-1215). Research 39 is its plan.
- RA-1: no bytecode redesign. Only single targeted ABI changes, each with its own lever read. The reopen check REOPEN-BC reads 3 counters of step 0b (row ARCH-BYTECODE).
- The v1 toolchain scope is hints + units (the TC list of §9.5) plus an opt-in closed-world host mode (TC-8). Full ECMAScript and the guards stay. There is no lean profile (row ARCH-TC-SCOPE).
- The ARCH code has its own implementer seat, apart from the M4 seat, with tickets A-1 to A-6 (row ARCH-SEAT; the routes are in row ARCH-ROUTES).
- Two URL bars (row URL-BARS). Parse: `ep9_url` parse time / ada 4.1.1 at or below 1.00 on x64 and arm64, in route URL-PARSE-SPEED (row OWNER-URL-BAR). Loop: S-B, ep9rt / node `--jitless` at or below 1.00, in this route. Each number is provisional (no gate host). [2026-12-27: the parse bar is met on both hosts since 2026-12-17 (0.8192 on x64, 0.8108 on arm64) and route URL-PARSE-SPEED is closed (row URL-SPEED-READ-3, provisional). The same day the loop bar was met on arm64 (0.9367) and missed on x64 (1.1508); it was not read again in this form.]
- The line branch is `m3/m17` = dc99c69c (a `-s ours` merge of main 40120d40 into fd24ec00); side branches are `m3m17/<name>` (row LINE-M3M17). [2026-12-24: the next line branch is `m3/m18` (row LINE-M3M18)] [2026-12-31: the next line branch is `m3/m19` (row LINE-M3M19)]

### 9.8 Fast AOT code: six changes and their stages (research 44; appended 2027-01-01)

Row AOT-ROADMAP. The owner asked if compilers from TypeScript to native code are 100x faster than node, then to put the changes that follow from the answer into this roadmap, and then, for OA-1, OA-2 and OA-3: "These should be done asap. We need to make sure our AOT is working now rather than leave it as it blindly". Why, and all numbers: [research 44](../research/44-ts-aot-2026.md), sections 7 and 8. Short: no normal program is near 100x; the best tools have 2.1x to 2.6x of node 24 on 18 typed programs, ep9 T1 has 0.20x. Our design allows about 2x (computed, not measured on ep9).

**Where AOT is on 2027-01-01:** `ep9c` writes bytecode units, and `ep9 run --unit-dir` runs them. That makes the start faster, but not the program itself. Native code in a unit was built and held; `ep9_opt` compiles, and no program runs its code. So the first line below is "it runs", not "it is fast". [2027-01-01, lane aot-opt:] At the end of that day OA-1, OA-2 and OA-3 run, each off by default (rows T2-SEAM, AOT-UNITS, AOT-LINK, AOT-GATE, AOT-OPT): T2 runs by flag; a unit can hold baseline code and optimized code, and `ep9 --jitless` runs it; the link step gives the facts; a gate in the CI compares each mode with node. 18 typed programs beside node with its JIT: 0.277 on linux-x64 and 0.254 on linux-arm64. Elements, calls and named stores are generic steps in units; that is most of what is missing. [2027-01-01, lane opt-elems:] At the end of the next step elements, calls, named stores and `new` have code of their own in T2 and in units (rows OPT-CALLS, OPT-PROPS, OPT-ELEMS). The 18 typed programs beside node with its JIT: T2 0.903 on linux-x64 and 0.868 on linux-arm64; a unit with the facts of a run 0.887 and 0.855; a unit with the facts of the link step alone 0.654 and 0.652.

```
      NOW, in the M5 window                                M7                         M8              M9 (optional)
      OA-1 ep9_opt runs in ep9 run (T2, by flag) ---+---> OA-5 BigInt as 64 bits
                                                    |     OA-4 inlining -> no         gate A4-T:      OA-6a bare double fields?
      baseline code in units (second body) --+      |          short-lived objects    1.0x of node    OA-6b LLVM in ep9c?
                                             v      v                                                 goal: 2x of node
      OA-2 link step: hints ---------> OA-3 units with optimized code first
      a gate in the CI: each typed program runs in each mode, with the output of node
      OA-0 three small tests, on the way
```

| ID | Change | Stage | First line: "it works" | The number that decides later | What it moves in the plan |
|---|---|---|---|---|---|
| OA-1 | Connect `ep9_opt`: T2 code runs in `ep9 run` by flag, off by default, as T1 did | now | the 5 kernels, the 18 typed programs, the 34 JetStream programs and test262 give the same results with T2 forced [2027-01-01, lane t2-seam:] **Built** (row T2-SEAM, H43): T2 runs by flag in `ep9` and `ep9 run`; the programs of this cell give the same results with T2 forced. | at least 3x of T1 on 4 of the 5 kernels. Below: first repair the way in and out [2027-01-01, lane t2-seam:] 4 of 5 kernels at 3x or more on linux-x64, 3 of 5 on linux-arm64: there `loop` has 1.70x, because each back edge takes its budget unit in memory. | from M7 to now. No M7 exit is read before M5 exit |
| OA-2 | A link step over the whole program: kinds of fields, targets of calls, built-ins that nobody changes. Its results are hints with a guard (N11, H30 stay) | now | a wrong, a missing and a random hint change no result; seconds, not minutes, for a program of 8 MB [2027-01-01, lane aot-link:] **Built** (row AOT-LINK): `ep9c link`. 66,400 files without a fault, 0 wrong results with wrong facts, 0.92 s for `typescript.js` (2.7 MB of bytecode) and 2.1 s for a program of 6.2 MB, on linux-arm64. | OA-0 (a): 50% or more in 3 of 4 programs: go on. Below 25%: keep it small, and say that A4-T is not in reach [2027-01-01, lane aot-link:] OA-0 (a) was counted in T0 on linux-x64: reads with a field of one kind at no more than 4 shapes are 28.8% (tsc), 31.9% (prettier), 68.4% (terser) and 29.3% (hono). That is between the 2 numbers of this cell. | from A4 to now; new item of the A4 scope. TC-8 is due before it is on by default |
| OA-3 | Optimized code first: a unit holds T2 code; baseline code or bytecode is its second path, where a failed check goes | now, behind OA-1 and the native loader | the 18 typed programs run from optimized units in a process with no JIT, with the output of node [2027-01-01, lane aot-opt:] **Built** (row AOT-OPT): `ep9c build --opt`. The 18 typed programs run from optimized units in a process with no JIT, with the output of node. | K-A4J, and the table beside node [2027-01-01, lane aot-opt:] Beside node with its JIT: 0.277 on linux-x64, 0.254 on linux-arm64. Against the better of baseline-AOT and T0: 1.39 and 1.38. K-A4J has no read of record. | from A4 to now. Baseline code in units (A3) is built with it. K-A4J measures against the better of baseline-AOT and T0 [2027-01-01, lane aot-units:] Baseline code in units is built (row AOT-UNITS). |
| OA-0 | Three tests: (a) count in T0 how many named reads have a field of one kind and at most 4 shapes; (b) the kernel `solve` of `ep9_opt` with the fact "doubles only", and with bare doubles; (c) checks and poll once per 1,024 steps against each step | on the way | none of them stops a start [2027-01-01, lane aot-link:] (a) is done: the cell of OA-2 has the numbers. [2027-01-01, lane aot-opt:] (c) is done: one poll for 1,024 steps gave 1.00 to 1.13 on x64 and 1.01 to 1.12 on arm64, below the 1.2 of the rule, so it is not built. | they are the numbers of OA-2, OA-3 and OA-6 | nothing |
| OA-5 | `BigInt.asUintN(64, ..)` chains as 64-bit integers, in T2; units get it with the same code | M7, first item | - | SplitMix64 at or below node 24 in the same form (11.1 ms on linux-x64) | new item of the M7 scope |
| OA-4 | Inlining through closures and `new`; then short-lived objects stay out of the heap | M7, before exit 1 is read | - [2027-01-01, lane opt-elems:] The first half is built (rows OPT-CALLS, OPT-PROPS): methods, closures and constructors can be in the text of their caller. Of the second half only an object that an exit alone names stays out of the heap (H29:93). | inlining: 1.2x on 2 of the 4 TYPED-KERNELS. The second part only if the first one passes | "small inlining" of the M7 scope grows; escape analysis comes from M9 to the end of M7 |
| OA-6a | Fields that hold bare doubles | M9, decided at the M7 exit | - | OA-0 (b): `solve` at 65 ns or less and clearly better than "doubles only": build. Above 95 ns: never | H16, H17, H30 and the GC; so not before v1 |
| OA-6b | LLVM for loops with numbers only, in `ep9c` and never in the runtime | M9, decided at the M7 exit | - | the graphs of 3 loops written by hand: 2x or more over `ep9_opt` on 2 of 3. Else a small vector pass of our own, or nothing | N5 says no LLVM, so it needs the owner |

- **AOT must stay working:** a gate in the CI builds and runs the typed programs in each AOT mode, compares the output with node, and counts the functions that ran native code. A unit that falls back to bytecode without a word is a failure there. [2027-01-01, lane aot-bench:] Built (row AOT-GATE): `tools/aot-gate`, in the job `AOT gate` of the CI on linux-x64 and linux-arm64, and as a step of the job `rt` on macos-arm64 and windows-x64.
- **Gate A4-T (M8 exit, read with the A4 gates):** optimized-AOT at or above 1.0x of node 24.22.1 with its JIT, geometric mean of the 18 typed programs in [the programs of research 44](../research/artifacts/ts-aot-2026/README.md), with and without class field lines. **Goal (M9): 2x.** Both numbers are a proposal until the owner confirms them. Until then A4-T is read and reported, and it stops nothing.
- **What stays:** no general claim "AOT beats V8" (N10); hints are never proof (N11); every exit line of M5, M7 and M8; K-A3, K-A4P and K-A4H; no AOT mode is on by default before its gate; the AOT work never gates M5 or M7.
