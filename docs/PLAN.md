# ep9 plan v2: one engine, JIT and AOT

Date: 2026-10-20. This overview replaces the JIT-only plan v1. Detail: [plan/](plan/). Evidence: [research/](research/README.md). [2026-12-30: M0, M1 and M2 are closed; M3, M4 and M5 are open, and the formal exit of none of the three is claimed. The state of each: section 7 and plan/09 section 9. The speed on this date: section 2, Q3. No new features or optimizations are starting on `m3/m18`; finished work is merged and docs are synced.] [2026-12-31: the line `m3/m18` goes into `main` with oxc 0.165.1, Rust 1.101.0 and newer crates (row LINE-M3M19); the work goes on in `m3/m19`.]

- **One engine, three modes, one optimizer.** JIT mode, AOT-jitless mode and hybrid mode share the bytecode ABI, frames, ICs, deopt metadata, GC and optimizer. The dual-mode contracts cost about 1-2 PM (est.) in M0/M1.
- **Honest AOT line.** The JIT owns peak on general JS. AOT owns startup, warm-up, jitless speed, predictable latency and no JIT compile CPU. "Faster than V8" means only FV1-FV3, each gated.
- **TS types are guarded hints.** `ep9-typecheck` (tsrs, offline) writes them. A4 measures them, and K-A4H removes them if the gain is small. Sound facts exist only in the gated stage A5 (D17 rule: automatic VERIFIED regions or an opt-in subset).
- **Speed order is unchanged.** Contracts (M0) -> T0 parity (M2 hard gate) -> T1 (M5) -> T2 (M7) -> v1 (M8).
- **Parser.** oxc runs behind `CompiledUnit`. tsrs runs only for `ep9 check` and as the offline oracle. It is never in the engine graph.
- **Team (D3).** AI agents led by an orchestrator agent; the owner reviews at will. Effort is in PM as a size of work. Calendar months do not apply.
- **Decisions.** All 21 open items were decided on 2026-10-20 under your instruction (§10).

IDs used here: G1-G15, N1-N13; H1-H37; D1-D21; M0-M10, M1a, M5c; A0-A5, A5v; T0-T3; FV1-FV3; K-A3, K-A4J, K-A4P, K-A4H, K-A5pre, K-A5, K-A5v-cov, K-A5v-bound, K-A5v; SP-RegionCoverage, SP-RegionBound; VERIFIED; V1-V3 (barrier verifiers); P1-P5; S0-S4; RK1-RK44. OA-0 to OA-6, A4-T (plan/09 section 9.8).

## 1. The core idea

You asked: can one engine be optimized for both JIT and AOT? JIT for small size and V8-class peak; AOT for more speed from a TS-typed optimizer.

### 1.1 Short answer

1. Yes: ep9 can be one engine with three modes (JIT, AOT-jitless, hybrid), and the plan makes this an architecture goal from M0.
2. Like Dart, Graal, .NET, ART and HotSpot Leyden, ep9 uses one optimizer for both modes and changes only fact sources and guard policy [R11][R14].
3. No measured JavaScript AOT system beats V8 on general code; the JIT owns peak there, so ep9 makes no general "AOT beats V8" claim [R15][R17]. [2027-01-01, row AOT-ROADMAP: out of date as a fact. Bun AOT 1.5 is 3.5x faster than node 26 on tsc with types and 1.4x without; on other untyped programs it has 0.07x to 2.0x. The rule stays, with a new reason: one program can be 3x faster and the next 15x slower [R44].]
4. Today's only sound-typed JS AOT (Static Hermes) is 1.5-3.2x slower than V8, but its notes show missing work, not a hard limit [R15][R17].
5. One typed-subset compiler (scriptc) ran nbody about 1.15x faster than V8 at peak, but it refuses eval and changes JS semantics [R10][R17].
6. TypeScript types are unsound by design, so in full-ECMAScript mode ep9 uses them only as guarded hints, never as proof [R12][R13].
7. Nobody has measured what guarded hints buy; guard-removal studies give 2-8%, so stage A4 measures the gain and removes hints if it is small [R12][R17]. [2027-01-01, row AOT-ROADMAP: measured now, by Bun: 2.55x on tsc from types alone, nothing on 20 small programs [R44]. A4 still measures it for ep9.]
8. AOT gives clear value in four places: no warm-up on short runs, speed where JIT is forbidden, predictable latency, and no JIT compile CPU [R15].
9. A representative training profile lets AOT match or beat its own JIT (Graal), but a replayed profile can also lock in slower code [R11][R17].
10. Runtime feedback therefore always overrides a training profile.
11. "JIT for smaller size" holds for the per-app payload (bytecode is 6-19x smaller than baseline and mid-tier native code), not always for total shipped size [R14][R17].
12. Hello-world startup and memory gaps come from runtime bootstrap, not from AOT, so ep9 measures size, startup and memory in its own runtime [R17].
13. "Faster than V8" is credible in three cases only, each with a numeric gate and a kill criterion.
14. The cases are: against V8 --jitless where JIT is forbidden, short runs before V8 warms up, and sound typed numeric class code (A5, TYPED-KERNELS only).

- **JIT speed in v1.** T2 targets 10-14x QuickJS on Octane-7, about 39-55% of V8 full. On the TS workload it targets about V8 speed (≤ 0.6 vs 0.55 s). Near-V8 Octane peak needs the optional T3 (M9): ≥ 20x QuickJS, about 78% [R06].
- **Where hints can pay.** JIT mode: cold sites and fused facts. Hybrid mode: warm-up and fused facts. AOT-jitless mode: every site. On a conflict, runtime feedback wins (H30 merge rule).

### 1.2 What "faster than V8" means (all gates est.)

| Case | Comparator | Stage | Gate | Evidence | Kill |
|---|---|---|---|---|---|
| FV1 jitless | node --jitless; ep9 T0 | A3; gate at M8 exit (M5 exit if D16 = yes) | JITLESS-SET ≥ 1.6x node --jitless and ≥ 1.6x T0 | Baseline-class AOT gives 1.6-2.8x its interpreter [R14] | K-A3 |
| FV2 short runs | node with a warm compile cache (cold node reported too); ep9 JIT-only with code cache | A4 hybrid; gate by M8 exit | SHORT-RUN wall ≤ 0.9x cached node; time-to-peak ≥ 15% better; steady state within 2%; needs G4 | tsc warm-up 26-30% of 1.6 s; 1.58 s compile CPU [R15]; Maglev-class = V8 on TS workload [R06]; node's cache alone 2.0x on typescript.js load [R17] | K-A4P |
| FV3 sound typed | V8 full; ep9 A4 hinted code | A5 = M10; needs a D17 build choice ((c) or (d)) and a T3-class backend | ≥ 1.1x V8 full on ≥ 2 of 4 TYPED-KERNELS; ≥ 1.3x A4 hinted | scriptc about 1.15x on nbody; C with JS FP rules about 1.22x [R15][R17]. Only nbody has supporting data (richards ≈ Maglev; raytracer 1.54x slower; deltablue none) [R10][R15] | K-A5pre, K-A5v-cov, K-A5v-bound, K-A5v, K-A5 |
| Not claimed | - | - | Peak on general, polymorphic, untyped JS; hello-world startup and RSS as AOT effects | Static Hermes untyped 10-13x slower; Dart poly 1.94x; .NET NativeAOT 2.1-5.3x [R11][R15][R17] | N10 |

- At its floor (0.085 of V8 full), FV1 still sits below Static Hermes untyped native (0.094) and Hermes JIT (0.117) [R15].
- A4 also reports optimized-AOT against ep9's own T2 (no gate). This tests "AOT for even faster performance" directly. It is D15 input at M8.

### 1.3 Evidence at a glance

| Finding | Number | Tags |
|---|---|---|
| Static Hermes typed native vs V8 full | 1.5-3.2x slower (geomean about 2.1x); nbody 1.42x faster than Maglev cap; gap = implementation debt | [R15][R17] |
| scriptc typed subset, nbody | About 1.15x faster than V8 peak; 1.25-1.28x incl. V8 warm-up; refuses eval | [R10][R17] |
| Naive untyped AOT | Static Hermes untyped 10-13x slower than V8, 1.3-2.0x its interpreter; Porffor 11-18x slower | [R15][R17] |
| Hopc (untyped AOT + inference) | Many JetStream tests 1-2x slower than V8 6.8 (2018); current V8 likely widens the gap. Far ahead of naive untyped AOT; ≥ 3x less memory | [R10][R11][R17] |
| Graal PGO native-image | AWFY time vs C2: JIT 0.92, native-image 1.02, PGO 0.89-0.91 (trained on the same benchmarks) | [R11][R17] |
| Leyden profile replay | First iteration -31%; steady state 20-40% slower (Havlak) | [R11] |
| Native code vs bytecode bytes | Sparkplug 6.9x, Maglev 11.6-19x, TurboFan 11.9-28.6x, Static Hermes typed 3.4-4.7x | [R14] |
| Warm-up share | tsc: 26-30% of a 1.6 s run. V8 kernels reach peak in 2-3 ms | [R15] |

Full answer, ladders, trust levels, unit format and stages: [plan/05-aot.md](plan/05-aot.md).

## 2. Answers to your questions

**Q1. Use: embeddable engine plus a Node/Deno-like runtime?** Yes ([plan/07-runtime.md](plan/07-runtime.md)).
- Embedders use an unstable `ep9` facade (N1). Units and snapshots also load through it. [2026-12-30: the facade crate does not exist yet. The runtime uses the public API of `ep9_vm`; bytecode units load by `ep9 run --unit-dir`, and the startup snapshot is built (`ep9 snapshot build|check`, `cargo xtask snapshot`, `EP9_SNAPSHOT=off`, #327, row SNAPSHOT).]
- Runtime: tokio loop per isolate thread, ESM + CJS + `.ts`, `node:*`, web APIs, workers, inspector (M4), Node-API (M6). [2026-12-30: built are the event loop, ESM, CommonJS, `.ts`, `.mts` and `.cts` files (#256, #262, #264), the inspector (#267), MessageChannel, MessagePort and BroadcastChannel (#272), `new Worker()`, a thread and an isolate of its own (#283), OS signals (#317), Node-API 10 (`ep9_napi`, #341, #362; `ep9 run` loads `.node` addons unless `--no-addons`), and all `ep9_rt` library code in Rust (0 JS files, 7 strict TS/MTS files; #383, row SR-END). The list of the `node:*` modules and the web APIs: crates/ep9_rt/README.md.]
- Gates: tsc and prettier output equals node in each shipped mode. node/test ≥ 80% (M4), ≥ 90% (M6). `ep9 -e 0` ≤ 1.0x node (est.). [2026-12-30: read on 2026-12-30: `ep9 -e 0` is 0.103–0.283x node plain (0.108–0.285x with startup snapshot) across the 4 systems (provisional); the tsc and prettier gates are met in T0 and in T1 and run in CI (the jitless build is not checked); node/test is 513 of 788 = 65.1% of node-passing files on linux-x64 with native Rust `node:assert` (up from 18/788 = 2.3%; 520/942 = 55.2% total; below the 80% line). Numbers and rows: plan/09 section 2.2, M4 exits 1, 3 and 4.]

**Q2. Spec: full ECMAScript incl. Intl and Temporal?** Yes ([plan/06-object-model-and-spec.md](plan/06-object-model-and-spec.md), [plan/10-quality.md](plan/10-quality.md)).
- The SPEC lane uses agents with test262 as the oracle. Intl uses ICU4X 2.3; Temporal uses temporal_rs 0.2.6 [R08]. [2026-12-14: the ICU4X pins are `=2.4.0` and icu_experimental is `=0.7.0` since INTL W2-0 (row INTL-V2-D4; root `Cargo.toml`).]
- test262 per file: ≥ 97.5% at M3, ≥ 98.5% at v1, in every tier and shipped mode. V8 is at 97.69% [R07]. [2026-12-30: ep9 passes 53,131 of 53,616 files = 99.10% on each of the 4 targets, in T0 and in T1; the jitless build has the same result on linux-x64. The 485 known failures are in `expectations/test262.*.jit.txt`, and each file counts by its real result (row M3-G1-READING). This is no exit read of M3 (section 7).] [2026-12-31: 486 known failures = 99.09%: `intl402/Temporal/ZonedDateTime/links.js` came in with newer time zone data (row DEPS-BUMP-6-CRATES).]
- eval, `new Function` and `toString` work in every mode, so the compiler and T0 are always linked (H5).

**Q3. Speed: can ep9 reach V8 class?** Close on the TS workload. Not on general JS (Octane-7) in v1 ([plan/04-execution.md](plan/04-execution.md)).
- v1 JIT mode targets about 39-55% of V8 full on Octane-7 (T2 = 10-14x QuickJS) and about V8 speed on the TS workload. Near-V8 Octane peak needs the optional T3 (M9, ≥ 20x QuickJS = about 78%).
- Contracts first (M0). Then T0 must reach V8-jitless parity: the M2 hard gate (Octane-7 ≥ 1.33x QuickJS). [2026-12-14: M2 is closed (tag `m2-exit`, 2026-12-03). The speed work now aims at d8 13.8.258.54 `--jitless` as the tracked line TL-138 (row R37-PIN-RULE). TL-138 is not a gate, and no gate comparator changes. Status: plan/09 section 9.3.] [2026-12-30: T0 against node 24.22.1 `--jitless`, JetStream 3 M2 list, 34 programs, median of GitHub machines (no gate host, so provisional): geomean 1.586 on linux-x64 (34/34 >= 1.0, lowest `Basic` 1.173~5.8%), 1.665 on linux-arm64 (34/34, lowest `octane-code-load` 1.186~3.5%), 1.617 on macos-arm64 (34/34, lowest `octane-code-load` 1.196~11.2%) and 1.545 on windows-x64 (34/34, lowest `mobx-startup` 1.109~5.4%; overall lowest across all 136 cells; run 52685183800, row DOCS-SYNC). TL-138 has one read, of 2026-12-17 on linux-x64, provisional: 0.586 in the jit build and 0.597 in the jitless build (row V8-138-2X2-READ).]
- T1 at M5 (≥ 3.5x QuickJS). T2 at M7 (≥ 10x, aim 14x; TS workload ≤ 0.6 s). Optional T3 at M9 (≥ 20x). [2026-12-30: T1 runs JS code by flag (`--tier=baseline`) and is off by default. Row T1-DEFAULT (2026-12-25) lists what must come before that changes; parts of that list are done since then (rows T1-FIRST, T1-WIN, T1-CODEMEM, T1-GEN, T1-FAR-JUMPS, T1-WIN-FLIP, T1-RECORDS, T1-HOST-CALL, T1-ONE-COPY-SPACE). The two T1 lines against QuickJS are not read. T1 against Sparkplug (`node --no-maglev --no-turbofan`), the list and kind of machines of the line above, provisional: geomean 1.388 on linux-x64 (32/34 >= 1.0; lowest `mobx-startup` 0.806~16.4%), 1.424 on linux-arm64 (31/34; lowest `OfflineAssembler` 0.939~2.5%), 1.669 on macos-arm64 (33/34; lowest `mobx-startup` 0.912~9.3%) and 1.332 on windows-x64 (27/34; lowest `mobx-startup` 0.663~15.1%; runs 52685180610 and 52685187702, row DOCS-SYNC). T2 is the crate `ep9_opt`, which no other crate links yet (row T2-CRATE).]
- T2 is the tier that matters: Maglev/DFG reach about 54% of V8 full on Octane and match V8 on the TS workload (0.53 vs 0.55 s) [R06].
- AOT adds start, warm-up and jitless speed. It does not replace T2.

**Q4. tsrs as the JS/TS parser?** Not as the engine parser ([plan/01-front-end.md](plan/01-front-end.md)).
- tsrs catches 26.8% of test262 early errors (oxc: 100%). Its binder is always strict (868-889 false errors) [R01][R02][R04].
- Linked in process, it reserves a fixed 32 GiB. Its Unicode 15.1 pin makes oxc fail 16 test262 tests [R02][R09].
- Yes for `ep9 check` (tsrs CLI, out of process) and as the offline type oracle `ep9-typecheck`: 99.94% span join on 556,724 nodes [R13]. [2026-12-27: `ep9 check` is built on the 4 targets (#279, row EP9-CHECK; how to use it: README.md). If a release carries tsrs is open for the owner.]
- The gap is by design: TypeScript reports most early errors in the checker, and tsrs is a faithful port [R01][R09].

**Q5. GC: "hybrid like V8"?** Hybrid like JSC, not V8 ([plan/03-gc.md](plan/03-gc.md)).
- Generations through sticky mark bits, concurrent retreating-wavefront marking (JSC Riptide, not SATB), non-moving first. Stages S0 -> S1 -> S2 -> S3 (opportunistic evacuation). [2026-12-27: S0, S1 (the default) and S2a (parallel marking in the pause, one sweeper thread) are built. S2b, the concurrent marking, has a design only (row S2B-DESIGN), and S3 is not built.]
- Conservative scan of Rust, JIT and AOT frames; precise heap. Objects never move under live Rust pointers [R05][R09].
- V8's own young generation is still the copying Scavenger; MinorMS and sticky marks are experimental there [R05]. AOT changes no GC algorithm.

**Q6. Where is `unsafe`, and how is it contained?** ([plan/08-repo.md](plan/08-repo.md), [plan/10-quality.md](plan/10-quality.md))
- `unsafe` lives in reviewed crates: `ep9_platform`, `ep9_value`, `ep9_heap`, `ep9_vm`, `ep9_snapshot`, `ep9_masm`, `ep9_baseline`, `ep9_opt`, the `ep9_unit` loader, `ep9_napi`. `ep9_frontend` and `ep9_regexp` hold small contained parts. [2026-12-15: 4 more crates hold `unsafe` under `#![deny(unsafe_code)]`: in one module each `ep9_math` (the FMA dispatch of `exact.rs`), `ep9_cli` (`reprl`, the Fuzzilli REPRL mode) and `ep9_url` (`simd`, since phase U5b; row URL-CRATE); and `ep9_tier` in 2 modules (`space` and `vm`, since T1 PR 3, PR #94). `ep9_masm` has `#![forbid(unsafe_code)]` today, and `ep9_baseline` has no `unsafe` today (the code space moved to `ep9_tier`).] [2026-12-30: 2 more reviewed `unsafe` crates exist: `ep9_mem` (H41, #325) and `ep9_napi` (H42, #341). 3 more crates hold `unsafe` in named modules under `#![deny(unsafe_code)]`: `ep9_os` (calls of the system), `ep9_rx1` (`simd`) and `ep9_rx2` (`enter`, the way into machine code for RegExp); `ep9_tier` has 4 unsafe modules (`space`, `vm`, `t1`, `far`), and `ep9_cli` also has `snapshot` beside `reprl`. `ep9_opt` and `ep9_regexp` have `#![forbid(unsafe_code)]`, `ep9_unit` and `ep9_baseline` have `#![deny(unsafe_code)]` with no `unsafe` today, and `ep9_snapshot` does not exist as its own crate (snapshot code lives in `ep9_unit`, `ep9_vm` and `ep9_cli`).]
- `ep9_builtins_*`, `ep9_intl` and `ep9_temporal` use `#![forbid(unsafe_code)]` and reach the heap only through ObjectOps. [2026-12-14: the spec layer is one crate today, `ep9_builtins` (plan/08 section 2, row W4-BUILTINS-CRATE).]
- Checks: Miri, ASan, TSan, loom, GC-stress, barrier verifiers V1-V3 and a barrier model test, loader fuzzing, CODEOWNERS and adversarial review of every `unsafe` change. [2026-12-27: loom runs in the Miri job of CI, on the parallel marking and the sweep of `ep9_heap`. ASan runs only in the cargo-fuzz builds. No CI job runs TSan. Of the verifiers V1 is built; V2 and V3 come with S2b.]

**Q7. Out of scope?** A stable embedding API (N1), a WASM build target of ep9, and no_std (N2). The facade and the unit-loading API stay unstable.

**Q8. Dependencies in `third_party/`?** ([plan/08-repo.md](plan/08-repo.md))
- Each dependency has `third_party/<name>.commit`, `scripts/sync-<name>.sh` and optional patches. The root workspace excludes `third_party`.
- tsrs never enters the engine graph. Its CLI builds in tsrs's workspace; `ep9-typecheck` builds in `tools/ep9-typecheck`.
- oxc comes from crates.io with an exact `=0.160.0` pin and ≤ 3 local patches. CI guards check `cargo tree`. [2026-12-30: the pin is `=0.164.0` since 2026-12-27 (#315, row DEPS-OXC-164), with 2 of the 3 source patches in use (`0002-parser-recursion-check.patch` and `0003-identifier-byte-scan.patch`).] [2026-12-30, OXC-165: `=0.165.1`, the same 2 source patches.]

## 3. Key diagram

```
 .js .mjs .cjs .ts .mts .cts                                   eval / new Function text (every mode, H5)
   |                                                              |
   v                                                              v
 ep9_frontend: oxc =0.164.0 parse + semantic | 3-layer depth guard | scope pass [2026-12-30: =0.165.1 since OXC-165]
               TS lowering in BytecodeGen (H3) | hint join on the pre-lowering AST <-- .ep9h (optional)
   |
   v
 CompiledUnit: bytecode ABI (H2) = code cache = unit bytecode; deterministic, hashed, stable function ids
   |
   +-- (a) RUNTIME, every mode ---------------------+-- (b) BUILD, ep9c -> ep9_aot (`aot`) -------------+
   |   finalize() -> T0 -> T1 -> T2 -> [T3]         |   module graph, hot set (D19)                     |
   |   FeedbackVector = FactSnapshot schema (H16)   |   PROVEN + PROFILED (.ep9prof)                    |
   |   -> RUNTIME FactSnapshot                      |   + HINTED (.ep9h <- ep9-typecheck <- tsrs)       |
   +-----------------------+------------------------+-----------------------+---------------------------+
                           v                                                v
     ONE optimizer: ep9_baseline (T1 | baseline-AOT)   ep9_opt (T2, [T3] | optimized-AOT)
     facts: proven ⊑ predicted{source}; RUNTIME > PROFILED > HINTED; guard policy per mode (H30, H32)
     no raw heap constants: RootRef IntrinsicRef ShapeRef CellRef UnitConst | FP: no FMA (H36)
                           |
                           v
     ep9_masm: one instruction stream, abstract relocation kinds (H34)
       +-- JIT finalize (`jit`): W^X code range       +-- AOT finalize (`aot`): zero text relocations
       v                                              v
     JIT code; tier-up = dispatch-slot swap         unit .o / .ep9u (H35): header | text RX | rodata |
                                                    RW link + IC cells | bytecode | source | hints

 ALWAYS LINKED (every build and mode): T0 + bytecode compiler + source | dispatch slots
   {interp, baseline, opt, aot-baseline, aot-opt} | pc->code registry | deoptimizer | fuses | unit loader
 HEAP/GC: cage below 2^47 + code range | non-moving first | CSS of Rust + JIT + AOT frames | precise heap
   and unit RW data | one store barrier (JSC Riptide form) in every tier and code kind | S0 -> S1 -> S2 -> S3
 RUNTIME LAYER: event loop | ESM/CJS/.ts | node:* | Node-API | `ep9 check` --spawn--> tsrs CLI
```

Full diagram and crate layers: [plan/02-architecture.md](plan/02-architecture.md).

## 4. Three deployment modes (A1 artifacts serve all three)

| | JIT mode (default) | AOT-jitless mode | Hybrid mode |
|---|---|---|---|
| Tiers | T0 -> T1 -> T2 (-> optional T3) | T0 + baseline-AOT (A3) + optimized-AOT (A4), built by `ep9c` | Units start; hot code re-tiers through instrumented T1 to T2 |
| Facts | PROVEN, RUNTIME (+ HINTED only if K-A4H keeps it) | PROVEN, PROFILED, HINTED (build time) | PROVEN, PROFILED, HINTED at build; RUNTIME after re-tier |
| Guard failure | DEOPT + exit counter | SLOWPATH or DEOPT within budget, then PIN | DEOPT, then instrumented re-tier |
| Peak owner | JIT (T2, later T3) | optimized-AOT (baseline-AOT if K-A4J fails) | JIT (T2) after re-tier |
| Ships | `ep9` JIT build + A1 artifacts | `ep9` jitless build + units (.o or .ep9u) | `ep9` JIT build + units |
| v1 status | Ships | Ships; baseline-AOT only if K-A3 passes (else M5c or T0); optimized-AOT only if K-A4J passes | Only if K-A4P passes |

## 5. Goals at a glance

| ID | Goal (measures in [plan/02-architecture.md](plan/02-architecture.md) §1) |
|---|---|
| G1 | Full ECMAScript in every tier and shipped mode: test262 ≥ 97.5% (M3), ≥ 98.5% (v1) |
| G2-G4 | T0 ≥ 1.33x QuickJS (V8 jitless); T1 ≥ 3.5x, TS ≤ 1.1 s; T2 ≥ 10x (aim 14x), TS ≤ 0.6 s |
| G5-G6 | Engine + Node/Deno-like runtime; hostile input gives SyntaxError or RangeError, never an abort |
| G7 | NaN-box memory: RSS ≤ 1.2x node --jitless (est.) and ≤ 1.8x compressed d8 --jitless |
| G8 | No contract rewrite after M1 |
| G9-G10 | First-class jitless build and AOT-jitless mode; 4 tier-1 targets, iOS only if D16 = yes |
| G11 | Dual-mode contracts from M0: SP-Unit at M0, SP-Facts at M1, 0 H-row rewrites after M1 |
| G12 | Three modes in v1: test262 equal per mode x code kind; hybrid only if K-A4P passes |
| G13 | typescript.js + 1 call loads from a unit ≥ 2x faster than ep9's cold source path (est.) |
| G14 | FV1-FV3 each meet a numeric gate with a named comparator, or ep9 does not claim them |
| G15 | Size, startup and RSS reported per mode from A1; payload and total shipped size kept apart. The M8 report adds latency and AOT vs own JIT |
| N10-N13 | No general "AOT beats V8" claim; no unguarded TS types; no AOT of every function by default; no lean runtime without compiler and T0 |

## 6. Top hard decisions

| ID | Decision | Choice | Fix by |
|---|---|---|---|
| H1 | Front-end boundary | AST stays in `ep9_frontend`; GC-free CompiledUnit with ABI header | M0 wk3 |
| H2 | Bytecode is a serialized ABI | Deterministic, hashed, versioned; stable function ids; offset = deopt id | M0 wk3; CI at M0 |
| H3 | TS runtime semantics | Lowered in BytecodeGen; TS flags in header, `.ep9h` and cache key | Fields M0 wk3; built M4 [2026-12-27: built (#256, #262, row TS-RUN), without decorators, which are refused with a clear error] |
| H5 | Compiler, T0, source | Always linked in every build and mode | M0 wk3 |
| H6 | Value encoding | JSC NaN-box in `Value(NonZeroU64)`; empty/hole = 0x22; no 0 in a heap slot | M0 wk2 |
| H8 | Header and ShapeId | Stable ShapeIds only for snapshot root shapes; AOT guards compare RW cells | M0 wk2 |
| H10/H11 | Rooting and barrier | CSS of native frames; one store barrier (JSC Riptide form) in every code kind | M0 wk2; barrier API M0 |
| H14 | Frames and dispatch | One frame for T0-T3 and both AOT kinds; dispatch-slot kinds; pc->code registry | M0 wk3; Spikes B, C |
| H16 | ICs and feedback | IC state only in RW data; feedback schema = FactSnapshot schema | Frozen M1 exit |
| H29 | Deopt contract | Position-independent metadata; lazy deopt by return-address swap only | Frozen M1 exit |
| H30 | IR fact model | proven ⊑ predicted{source}; no raw heap constants | Frozen M1 exit |
| H32 | Guard failure per mode | JIT DEOPT; hybrid re-tier; jitless SLOWPATH, then PIN; never THROW on hints | Frozen M1 exit |
| H35 | AOT unit format | Zero text relocations; RW link/IC cells; versioned header; on a mismatch, the field picks bytecode, source or a clean load error | Spec v0 M0 exit; frozen at A3 gate |
| H36 | FP semantics | No FMA; exact IEEE-754 and ToInt32; one Rust Math (`ep9_math`, correctly rounded) | M0 wk2 |
| H37 | Hint side table | `ep9_hints` binary schema; key (start, end, kind) + text hash | v0 by M4 exit; frozen at A4 start |

All 37 rows, with evidence: [plan/02-architecture.md](plan/02-architecture.md) §6. [2026-12-14: the note in plan/02 section 6 adds the rows H38 (its ADR is Accepted) and H40 (Draft); H39 is a record ADR with no row. The ADR files are H01-H40.] [2026-12-30: H40 is Accepted since 2026-12-17, H41 (`ep9_mem`) is Accepted since 2026-12-28 (#342), H42 (Node-API) is a Draft, and H39 is still a Draft (docs/adr/README.md section 5 table: 3 Draft, 0 Not started, 4 Accepted, 35 Frozen).]

## 7. Milestone map

```
        M0         M1            M2           M4           M5          M7            M8          optional
CORE   [M0]------>[M1]-------->[M2]==gate==>(M4 items)-->[M5]------->[M7]--------->[M8 v1]----> [M9]
3.5    contracts  perf slice   T0 parity    snapshot,    T1 + S2b    T2 + facts    hardening,
FTE    +A0 (1)    +Spike C     (hard gate)  L1, debug    + RX2       +SP-TypedBound mode gates
                  +A0 (2)
SPEC             [M1a]---------------------->[M3 compliance] (closes after M2)
RT               [M1]-->[M4 runtime alpha + A1]------------>[M6 runtime beta]---------> [M8 share]
AOT    A0(1) --> A0(2) --> A1h + A2 ------> A1 ---------> A3 --------> A4 ---------> gates -----> [A5=M10]
1.0                       (after M1 exit)  (in M4)       (with M5)    (with M7)      at M8 exit
Rules: no JIT tier code runs JS before M2. Unit machinery (A2) may start after M1 exit behind `aot`. [2026-11-10: the unit loader builds in every build (H27); `aot` gates unit emission only; the MC-w22-O5 check keeps M2 gate numbers (MC-w29-7)]
       The AOT lane never gates M2, M5 or M7. It gates M0/M1 exits only via time-boxed A0 spikes.
       K-A3 pre-check at M5 exit in every case; if it trips, M5c (3-6 PM est.) runs in the M7 window.
```

| M | Name | AOT stage inside | Key exit gate | PM (est.) | Lane |
|---|---|---|---|---|---|
| M0 | Contracts, spikes, skeleton [2026-12-14: closed 2026-10-26, tag `m0-exit`] | A0 part 1 | Spikes green incl. SP-Unit on 4 targets; identical bytecode hashes | 12.5-19 | all |
| M1 | Perf vertical slice (M1a checkpoint) [2026-12-14: closed 2026-11-06, tag `m1-exit`] | A0 part 2 | Octane-7 ≥ 1.0x QuickJS; Spike C + SP-Facts green; H29-H34 frozen | 12.5-22 | CORE |
| M2 | Interpreter parity (hard gate) [2026-12-13: closed 2026-12-03, tag `m2-exit`; status in plan/09 section 9] | - | Octane-7 ≥ 1.33x QuickJS; v8-v7 ≥ 1.0x node --jitless; TS ≤ 2.8 s | 14-28 | CORE |
| M3 | Compliance complete [2026-12-14: open; built in parallel lanes (rows FWD-MAIN, R37-LANES); status in plan/09 section 9] [2026-12-30: still open, no exit read of any item on a tagged head. The test262 rate holds in CI (section 2, Q2), and the nightly GC-stress series has 6 consecutive clean nights (2026-12-25 to 2026-12-30, 0 new failures, 55/55 shards each night; meets the at-least-4-night rule of row M3X-M18). Work is still missing for two items: the M2 gates on this line (item 3) and the 2,000 counted Fuzzilli hours (item 5: 0 so far). Details: plan/09 section 2.2] | - | test262 ≥ 97.5% per file | 22-42 | SPEC |
| M4 | Runtime alpha [2026-12-14: open; built in parallel lanes (rows FWD-MAIN, R37-LANES); status in plan/09 section 9] [2026-12-30: still open. The unit load is 5.1–6.2x faster than source (5.19–6.18x plain, 5.27–6.20x with snapshot) (provisional), `ep9 -e 0` is met on all 4 systems (0.103–0.283x node cold plain, 0.108–0.285x with snapshot) (provisional), the join is 100%, and the startup snapshot is built (#327, row SNAPSHOT). Exit 2 (snapshot start warm 1.00–1.17x over `EP9_SNAPSHOT=off` on whole-process `ep9 -e 0` because spawn/dyld dominates, warm tsc 1.05–1.14x on full `tsc/small-project` vs 1.5x line, 5.1–6.1x on `tsc -v`) and exit 4 (node/test, WPT: node/test 513/788 = 65.1% on linux-x64, WPT 34/52 = 65.4% files / 8,650/8,911 = 97.1% subtests on all 4 systems — both below the 80%/90% lines). Numbers and rows: plan/09 section 2.2] | A1; A1h due | Unit load ≥ 2x (G13); `ep9 -e 0` ≤ 1.0x node; join ≥ 99.5% (all est.) | 18-36 (+AOT 2-4) | RT |
| M5 | Baseline JIT + GC S2b [2026-12-14: open; built in parallel lanes (rows FWD-MAIN, R37-LANES); status in plan/09 section 9] [2026-12-30: still open, no exit read. T1 is built and runs by flag (section 2, Q3); GC S2b is not built (section 2, Q5). A2 was due at the start of M5 and still misses one of its 6 gate items, which waits for A3 code (row M9-PRE-A2GATE, 2026-11-16). `ep9c` writes bytecode units only, the native code of units is held (row LINE-M3M18), so there is no K-A3 pre-check yet] [2027-01-01, row AOT-ROADMAP: NOW, by the owner: connect `ep9_opt` to `ep9 run` and to `ep9c` (OA-1), a whole-program link step (OA-2), optimized code first (OA-3); three small tests on the way (OA-0). Plan/09 section 9.8] | A2 due at start; A3 built | Octane-7 ≥ 3.5x QuickJS; TS ≤ 1.1 s; A3 gate if D16 = yes; K-A3 pre-check recorded | 26-52 | CORE |
| M6 | Runtime beta | - | node/test ≥ 90%; napi-rs suites pass | 14-28 | RT |
| M7 | Speculative mid tier + fact inputs [2027-01-01, row AOT-ROADMAP: OA-1, OA-2 and OA-3 are built before M7, from 2027-01-01 on. Here: `BigInt` as 64 bits, inlining through closures and `new`, short-lived objects, and the gates. Plan/09 section 9.8] | A4 built; SP-TypedBound, SP-RegionBound | Octane-7 ≥ 10x QuickJS; TS ≤ 0.6 s; test262 equal from PROFILED | 120-200 (+A4 16-32) | CORE |
| M8 | v1 hardening and release | A3, A4 gates; AOT ship review [2027-01-01, row AOT-ROADMAP: A4-T is read too: optimized-AOT against node 24, proposal 1.0x (plan/09 section 9.8)] | test262 ≥ 98.5% and equal per shipped mode x code kind; G15 report | 18-40 | all |
| M9 | Top tier (optional) [2027-01-01, row AOT-ROADMAP: bare double fields and LLVM in `ep9c` wait here for a decision at the M7 exit (OA-6); goal 2x of node 24 on typed programs, a proposal] | serves optimized-AOT | Octane-7 ≥ 20x QuickJS | 120-360+ | CORE |
| M10 | Sound typed code (optional) | = A5, by the D17 rule | FV3; K-A5v or K-A5 | (c) 12-24; (d) 16-33 | AOT |

v1 (M8) ships JIT mode, A1 artifacts and AOT-jitless mode. Its jitless top tier is baseline-AOT if K-A3 passes, else M5c if ready, else T0. Optimized-AOT, hybrid mode and HINTED facts ship only if K-A4J, K-A4P and K-A4H pass. The orchestrator applies each kill rule at the M8 AOT ship review and logs it. You can override any result. Detail: [plan/09-milestones.md](plan/09-milestones.md).

## 8. Gates and kill criteria (all thresholds est.)

| ID | When | Trips if | Then |
|---|---|---|---|
| K-A3 | Pre-check at M5 exit (every case); final at the A3 gate | baseline-AOT < 1.3x T0 on JITLESS-SET | Stop baseline-AOT emit; M5c generated interpreter (3-6 PM est., AOT lane) becomes the jitless top tier |
| K-A4J | M8 exit | optimized-AOT < 1.5x baseline-AOT on JITLESS-SET | Jitless ships baseline-AOT only |
| K-A4P | M8 exit | Hybrid misses FV2 time-to-peak or steady state, or test262 differs | No hybrid mode in v1 |
| K-A4H | M8 exit (early off-ramp at A1h: class receivers and slot found < 5% on ≥ 2 of 3 real-app groups) [2026-12-27: the off-ramp was read on 2026-12-03 and did not trip, 1 of 3 groups (row A1H-HINTSET-READ-2)] | < 3% HINT-SET gain in every mode and < 10% better time-to-peak; or any HINT-SET workload > 1% slower; or upkeep > 1 PM/yr | Remove HINTED consumers; keep `ep9 check` |
| K-A5v-cov | A1h (SP-RegionCoverage) | hot share in finder-v1 regions < 15% on ≥ 2 of 3 real-app groups | No real-app A5v; kernels only by the D17 rule [2026-12-27: applied on 2026-12-25, and it trips: the TypeScript compiler and hono are below 15% on both Linux systems (row M4-REGION-COV-READ; numbers: plan/05 section 13)] |
| K-A5pre | M7 (SP-TypedBound) | T2 without guards < 1.15x normal T2 on TYPED-KERNELS | No (c) (D17 rule) |
| K-A5v-bound | M7 (SP-RegionBound) | region code < 1.1x A4 code inside regions on TYPED-KERNELS | No A5v |
| K-A5v | After the A5v prototype | Real-app gain < 3% AND FV3 missed | Stop A5v; one failed part drops only its claim |
| K-A5 | After the A5 (c) prototype | FV3 missed | Stop A5 (c) |

- **K-A3 risk is real.** Naive untyped AOT gives 1.3-2.0x its interpreter, so the low end sits on the K-A3 line [R15][R17].
- **M2 hard gate.** No JIT tier code before T0 parity; one slow kernel becomes parity debt, cleared by M5 exit.
- **P-gates P1-P5.** An own parser starts only if oxc fails one: patch cap, bump cost, compile speed, lone surrogates, parse share of cold start. [2026-12-30: P1, P2 and P4 did not trip at M2 exit; on 2026-12-30 P3 passes with L1 (`--lazy-files=on` via `require('typescript.js')`: 0.77x time / 0.76x kept memory on linux-x64, 0.72x / 0.76x on linux-arm64; eager `vm.Script` still over caps) and P5 does not trip (25.0% total / 4.2% median on linux-x64, 22.4% / 3.9% on linux-arm64 over 361 packages; row DOCS-SYNC); numbers: plan/01 section 7.]

## 9. Effort (PM as a size of work; D3)

| Lane | Work | PM (est.) | FTE | Months |
|---|---|---|---|---|
| CORE | M1 -> M2 -> M4 items -> M5 -> M7 -> M8 share | 188-339 | 3.5 | 54-97 (critical path) |
| SPEC | M3 | 22-42 | 0.5 | in parallel |
| RT | M4 runtime -> M6 | 28-56 | 1 | in parallel |
| AOT | A1h, A2, A1, A3, A4 (A0 sits in M0/M1); + M5c 3-6 only if K-A3 trips, partly offset by stopped A3 work (est.) | 28-57 | 1 | inside CORE's window |

- Total M0-M8: about 285-524 PM (est.), a size of work. The FTE and Months columns are human-team figures. Under D3 they do not apply.
- If A4 trails M7, v1 waits for the A4 gates (D15 timing t1). A4 parts that fail K-A4J, K-A4P or K-A4H leave v1 by their kill rule.

## 10. Decisions (all decided 2026-10-20)

You said: "Don't ask me questions. Deepresearch and descide yourself". So the agent team decided all 21 items. Each is final until its re-check point. There, gate data applies a written rule. You can override any entry. Full table: [plan/11-decisions.md](plan/11-decisions.md). Log: [decisions-log.md](decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction).

| ID | Question | Decision | Re-check |
|---|---|---|---|
| D1 | Parser path | E: oxc pinned, ≤ 3 patches, own parser only on a P-gate | P-gates |
| D2 | v1 platforms | macOS arm64, Linux x64/arm64, Windows x64; iOS only if D16 = yes. A Windows gate counts only after a Windows run | first Windows run |
| D3 | Team | AI agents led by an orchestrator; you review at will. Required reviews follow ADR-P1 (reviewer agent + Codex adversarial review). PM = size; no calendar | M0 exit |
| D4 | Node depth | ESM, CJS, V8 stack API (M4); Node-API (M6); legacy decorators (no hints); rule-based node/test exclusions | M4 start [2026-12-27: M4 started on 2026-12-24 (row M4-START); the exclusion list is not made yet, so this re-check is open] |
| D5 | WebAssembly | wasmtime JS API after v1 | before M4 [2026-12-27: M4 started on 2026-12-24, and the count of this rule has no row in the decisions log: the re-check is overdue] |
| D6 | Sandbox | None in v1; units are trusted code | M1a (your request only) |
| D7 | Tail calls | Accept the gap | - |
| D8 | Toolchain | Stable 1.99.1 [2026-12-27: 1.100.1 since 2026-12-23 (row RUST-1100)] [2026-12-30: 1.101.0 (row RUST-1101)] | - |
| D9 | C++ | Pure Rust | M5 exit (RX1 debt rule) |
| D10 | Intl data | Full baked data | - |
| D11 | JIT-free mode | Yes; gate data picks only its top tier | K-A3, A3 gate, M8 exit |
| D12 | Upstream | No contact; no public posts; local patches + drafts | P1 |
| D13 | Baseline tier | Build T1 | M2 exit |
| D14 | Worker heap | Isolate per thread | - |
| D15 | AOT claim; v1 timing | (a); (b) only as gated A5; (c) rejected. Timing (t1): v1 waits for the A4 gates; A4 parts that fail K-A4J, K-A4P or K-A4H leave v1 by their rule; (t2) only on your request | M8 exit |
| D16 | iOS near-term | No; v1.x only by rule | M5 exit, A3 gate |
| D17 | Sound typed code | M7-exit rule: (d) automatic VERIFIED regions > (c) opt-in subset > (a) none; (b) rejected | A1h, M7 exit, M8 exit [2026-12-27: the A1h point is done: (d) is out for real applications and stays possible for kernels only (K-A5v-cov, section 8)] |
| D18 | Hint investment | (b), with the A1h off-ramp | A1h, M8 exit [2026-12-27: the off-ramp was read on 2026-12-03 and did not trip (1 of 3 groups, 2 needed), so (b) stays (row A1H-HINTSET-READ-2)] |
| D19 | Compile scope | Hybrid: hot set. Jitless: baseline-AOT all + optimized hot set; A3 size switch | A3 SIZE-REPORT |
| D20 | Class fields | Follow tsconfig, else [[Define]] | - |
| D21 | Frame home | (a) Hermes model; Spike B places JIT frames | Spike B |

Gate data does not come back to you as a question. At each re-check point the orchestrator applies the written rule and logs the result.

## 11. What changed from plan v1

- Dual mode is the top goal: one engine, three modes, one optimizer. A0 contracts sit in M0/M1.
- tsrs gains a third role: the offline type oracle `ep9-typecheck` (option H).
- TS runtime lowering moves from oxc_transformer into BytecodeGen (H3).
- v1's 27 contract rows become H1-H37: 10 new, 14 extended, 13 unchanged (H23 became extended on 2026-10-20).
- New crates: `ep9_facts`, `ep9_hints`, `ep9_unit`, `ep9_aot`, `ep9c`. Renamed: `ep9_baseline`, `ep9_opt`. The deoptimizer runtime moves to `ep9_vm`.
- New AOT lane and optional M10. SP-Unit joins Spike B; SP-Facts joins Spike C.
- New gates FV1-FV3 and kill criteria K-A3 to K-A5. Default team grows from 5 to 6 seniors.
- New decisions D15-D21. On 2026-10-20 the agent team decided D1-D21 under your instruction; re-check points apply written rules ([decisions-log §5](decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction)). Renamed IDs: lanes CORE/SPEC/RT (v1 A/B/C), RegExp RX0-RX2, risks RK1-RK44.
- New fallback: a K-A3 pre-check at M5 exit and M5c as the jitless top tier if baseline-AOT fails.

## 12. Document map

| File | Purpose |
|---|---|
| [plan/01-front-end.md](plan/01-front-end.md) | tsrs verdict, oxc boundary, depth guard, P-gates, TS lowering, hint join |
| [plan/02-architecture.md](plan/02-architecture.md) | Goals, big diagram, fact sources, modes, H1-H37, A0 cost |
| [plan/03-gc.md](plan/03-gc.md) | GC answer, roots, barrier, stages S0-S4, snapshot interaction |
| [plan/04-execution.md](plan/04-execution.md) | Tiers, RegExp, relocation kinds, fact model, guards, fuses, deopt, FP |
| [plan/05-aot.md](plan/05-aot.md) | The core idea: FV cases, trust levels, oracle, unit format, A0-A5, kills |
| [plan/06-object-model-and-spec.md](plan/06-object-model-and-spec.md) | Values, ShapeId rule, strings, numbers, build vs reuse |
| [plan/07-runtime.md](plan/07-runtime.md) | Runtime components, A1, commands per mode, acceptance, iOS |
| [plan/08-repo.md](plan/08-repo.md) | Workspace tree, crates, binaries, tsrs and oxc consumption, guards |
| [plan/09-milestones.md](plan/09-milestones.md) | Lanes, M0-M10, A-stages, spikes, staffing, M0 week by week |
| [plan/10-quality.md](plan/10-quality.md) | test262 per mode, suites, benchmark sets, fuzzing, risks RK1-RK44 |
| [plan/11-decisions.md](plan/11-decisions.md) | D1-D21 with options, decisions, re-check rules and evidence |
| [plan/12-governance.md](plan/12-governance.md) | Licence, repository, CI cost, review and ownership, upstream contact, line endings |
| [plan/13-execution-modes.md](plan/13-execution-modes.md) | Execution modes: build features, process permit, ExecPolicy presets, code sets and `select()`, facts across runs, append-only contract parts, future room F1-F24 [2026-12-14, a note for this map: the lane design notes (A1, S2b, T1 S4, TypedArray, the splay root cause) are in [plan/notes/](plan/notes/)] |

| Tag | Report | Tag | Report |
|---|---|---|---|
| [R01] | [research/01-tsrs-architecture.md](research/01-tsrs-architecture.md) | [R10] | [research/10-js-aot-precedents.md](research/10-js-aot-precedents.md) |
| [R02] | [research/02-tsrs-conformance.md](research/02-tsrs-conformance.md) | [R11] | [research/11-dual-mode-vms.md](research/11-dual-mode-vms.md) |
| [R03] | [research/03-parser-perf-and-features.md](research/03-parser-perf-and-features.md) | [R12] | [research/12-ts-type-soundness.md](research/12-ts-type-soundness.md) |
| [R04] | [research/04-parser-alternatives.md](research/04-parser-alternatives.md) | [R13] | [research/13-tsrs-type-oracle.md](research/13-tsrs-type-oracle.md) |
| [R05] | [research/05-gc-design.md](research/05-gc-design.md) | [R14] | [research/14-dual-mode-architecture.md](research/14-dual-mode-architecture.md) |
| [R06] | [research/06-execution-tiers.md](research/06-execution-tiers.md) | [R15] | [research/15-aot-perf-reality.md](research/15-aot-perf-reality.md) |
| [R07] | [research/07-rust-engine-landscape.md](research/07-rust-engine-landscape.md) | [R16] | [research/16-aot-synthesis.md](research/16-aot-synthesis.md) |
| [R08] | [research/08-spec-subsystems.md](research/08-spec-subsystems.md) | [R17] | [research/17-aot-refutation.md](research/17-aot-refutation.md) |
| [R09] | [research/09-critic.md](research/09-critic.md) | [R18] | [research/18-sound-regions.md](research/18-sound-regions.md) |
| | | | [research/README.md](research/README.md) (index) |

[R17] corrects [R16]. [R09] arbitrates among [R01]-[R08]. [P1] = plan v1 local probe (session-local), re-checked by the named M0 spike. [R44] = [research/44-ts-aot-2026.md](research/44-ts-aot-2026.md); it corrects parts of [R15], [R16] and [R17].
