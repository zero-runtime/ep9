# ep9 plan: front end and the tsrs answer

**Evidence tags:** [Rnn] = `../research/nn-*.md`. [P1] = plan v1 local probe. [T262], [TSRS] = pinned checkouts. Full table at the end.

- tsrs is **not** the engine parser. oxc parses every line of code that runs (D1 default E).
- tsrs keeps its v1 role: `ep9 check` spawns the tsrs CLI out of process (unix; Windows after SP-tsrs-win). [2026-12-27: SP-tsrs-win passed on 2026-10-20, and `ep9 check` is built on the 4 systems, Windows too (#279, row EP9-CHECK). This holds for each "unix until SP-tsrs-win" of `ep9 check` in the plan. Open: whether a release of ep9 carries tsrs]
- tsrs gets a **new** role: the offline AOT type oracle `ep9-typecheck`. It writes a `.ep9h` hint table. It is never linked into the engine.
- TypeScript runtime constructs now lower in BytecodeGen, not in oxc_transformer. This keeps hint keys valid on lowered code (H3).
- `CompiledUnit` becomes a deterministic, versioned ABI with stable function ids and a hint section that stays empty (H1, H2; facts go to the unit container: doc 13 F-R1).

IDs used here: D1, D4, D12, D18, D20; H1-H4, H23, H36, H37; P1-P5; L0-L2; A1h, A4; K-A4H; SP-tsrs-win, SP-tsrs, SP-HintPrecision; HINT-SET; M0-M4; RK5-RK8, RK19, RK27, RK38, RK39.

---

## 1. Short answer

```
                             third_party/tsrs  (pinned by tsrs.commit, git-ignored)
                                      |
      +-------------------+-----------+--------------+---------------------------+
      |                   |                          |                           |
 (a) engine parser   (b) `ep9 check`           (c) ep9-typecheck (NEW)      (d) tsrs_scanner
     NO: oxc does it     tsrs CLI, own process     offline AOT type oracle      (~6.5-6.8k lines)
     (D1 = E)            own workspace + lock      separate workspace,          seeds option D,
                         unix; Windows after       links tsrs by path,          only if a P-gate
                         SP-tsrs-win               writes .ep9h (H37)           trips
```

**The gap is by design, not a bug.** TypeScript reports most early errors in the checker, not the parser [R02]. tsrs is a faithful port where "improvements are bugs", and PRs are closed [R01]. A friendly maintainer cannot change this without breaking the port rule [R09]. The same port makes tsrs a good **checker**: its public API is enough to export types [R13].

## 2. Measured facts

### 2.1 tsrs vs oxc as the engine parser

| Measure | tsrs @ f527e984 | oxc 0.155.0 (parser + semantic + regex) | Evidence |
|---|---|---|---|
| test262 parse-negative tests caught (4,653) | 26.8%. With its regex validator 34.5%, but it then rejects 74 valid tests (99.83% of positives) | 100% (4,653/4,653) | [R02], [R09] |
| Valid tests accepted | 99.90% (42 valid programs rejected) | 99.98% (7 Annex B `f() = 1` cases) | [R02] |
| Sloppy mode | Binder is always strict: 868-889 false errors | Full sloppy mode and Annex B | [R04], [R01], [R09] |
| Strict, goal and target state in the parser | None (`const a;` gives no error) | Yes | [R09] |
| `x = y <!-- z` | Silently misparsed | Correct | [R09] |
| JSX and JSDoc in .js | JSX always on; JSDoc rewrites the AST | ep9 sets the source type: no JSX in .js | [R09] |
| Parse speed, 8 real files | 212 MB/s summed, 1.2-3.3x slower | 327 MB/s summed | [R03] |
| Parse + scope analysis | 135 MB/s (parse + bind) | 181 MB/s (parse + semantic) | [R03] |
| Depth before abort, 8 MB stack | About 18.6k nested arrays | About 4.1k nested arrays. A 50k-term `a?b:…` chain aborts in the parser; 200k-term `1+…` and `a.b.…` chains abort in semantic | [R03], [R09], [P1] |
| Process-wide hazards | Fixed 32 GiB reservation at 0x4001_0000_0000 that aborts; 1M source slots never reused; panic on relative file names | none | [R09] |
| Cargo graph leak | `unicode-id-start =1.1.2` downgrades oxc (16 test262 failures) | none | [R02], [R04] |
| Re-parse of one function; eval-context parse options | No public API; none | No public API; none (#11793 open) | [R03], [R04] |
| Windows | Not built, tested or shipped upstream at f527e984; 745eb10 adds a Windows x64 release build (releases only) that runs the full conformance suite and a smoke check. Plain pointers on Windows | Builds on Windows | [TSRS] release.yml (f527e984 :132-133; 745eb10 :292-408), build.rs |
| Upstream | PRs closed; about 200 commits a week | MIT, takes PRs; 60 breaking releases a year | [R01], [R04] |

### 2.2 tsrs as an offline type oracle (prototype)

| Measure | Result | Evidence |
|---|---|---|
| Join, TypeScript `src/compiler` (10 MB) | 99.94% of 556,724 oxc nodes; 0 kind mismatches | [R13] |
| Join, all TypeScript `src/` (18 MB) | 99.64% of 1.07M nodes; 0 kind mismatches | [R13] |
| Leftover misses | Non-expressions on the tsrs side: import specifiers, quoted keys, `constructor`, object spread | [R13] |
| Check + export cost | 0.87 s wall for 18 MB with 16 checkers. Output is byte-identical to 1 checker | [R13] |
| Precision, typed class code (AWFY TS port) | 0.2% `any`; field slot found for 64% of member accesses; 97% of calls have a resolved target | [R13] |
| Precision, idiomatic large TS (`src/compiler`) | Slot found for 0.2%; 47% of receivers are interfaces; 32% of member accesses are enum members | [R13] |
| Precision, plain JS via checkJs | 30-39% `any` (Preact JSDoc 30%, AWFY JS 39%) | [R13] |
| Internal API drift | 2-line fix against an 8-day-old tsrs; 6 compile errors against a 15-day-old tsrs | [R13] |
| Offset hazard | tsrs strips a BOM, transcodes UTF-16 and repairs bad UTF-8. Offsets shift. A BOM file joined at 0% until fixed | [R13] |
| When the join was measured | On the oxc_parser AST, **before** oxc's TS transform. That transform builds nodes with dummy spans | [R17] |
| Unsoundness | 13 crafted hole cases pass the checker, and the hint is wrong at runtime in each. Crafted, so not a rate | [R13], [R17] |
| Build | 21 tsrs crates, 363k lines; 38 s clean build; 13.6 MB stripped binary | [R13] |

## 3. Options

| Option | What ep9 must add | Early errors | Speed | Upkeep | Verdict |
|---|---|---|---|---|---|
| A. tsrs as shipped | Everything in row B | 26.8% | 1.2-3.3x slower than oxc | n/a | Reject |
| B. tsrs fork + ep9 early-error and scope pass | About 3,400 checks (52% local AST, 35% scope or strict context) [R02]. About 8 parser/scanner patches. JSX/JSDoc off. Depth guard. Unicode 17. `plain-ptrs` | 100% is possible | Still slower: TS mode needs 1.4-1.65x oxc's instructions [R03] | Permanent fork against about 200 commits a week | Reject (+6-12 PM and a permanent rebase cost) |
| C. oxc `=0.155.0` behind an ep9 boundary | Depth guard (3 layers, §6), eval context, Function() API. Offset re-entry later | 100% today | Fastest measured | Exact pin, planned bumps, upstream PRs | **Adopt now** |
| D. Own V8-style parser (preparse, re-parse, eval context, UTF-16 input) | About 20k lines, the size of Brimstone's [R04] | Brimstone 99.87%; 100% with oxc as oracle | Best possible startup | Full ownership | Only if a P-gate trips (§7) |
| E. boa_parser | Box AST, no TS | 99.79% | 10-25x slower than oxc | n/a | Reject [R04] |
| F. swc | Own regex validator | 66.7% | About 0.5x oxc | 21 major versions in 12 months | Reject [R04] |
| G. tsrs out of process for `ep9 check` | Nothing in the engine | n/a | n/a | Built in its own workspace | **Adopt** (unix; Windows after SP-tsrs-win) |
| H. tsrs as offline type oracle (`ep9-typecheck`) | A separate workspace binary, the `.ep9h` schema (H37), the join in `ep9_frontend` | n/a | 0.87 s for 18 MB (16 checkers) [R13] | Public API; drift budget ≤ 1 PM/year and ≤ 2 local tsrs patches (est.) | **Adopt** (unix first; A1h) |

## 4. Recommendation (default for D1 = E)

```
oxc now (=pin) ----> local oxc patch set (<= 3 patches) ----> own parser ep9_parser
  upstream PRs first    third_party/oxc.commit                   only if a P-gate trips;
                        + [patch.crates-io]                      seeded by a tsrs_scanner port;
                                                                 oxc stays the differential oracle
tsrs CLI      : `ep9 check` spawns the tsrs binary (own workspace, lock, process; unix until SP-tsrs-win)
ep9-typecheck : `ep9c build --hints` spawns it (separate workspace, links tsrs by path) -> .ep9h (optional)
```

Why:
1. **Correctness now.** Only oxc catches 100% of test262 early errors today [R02], [R04].
2. **Startup speed.** oxc parse + semantic runs at 181 MB/s; tsrs parse + bind at 135 MB/s [R03].
3. **Scope data.** oxc_semantic gives DirectEval, With and Strict scope flags and resolved references (67/67 on the probe) [R03]. The tsrs binder is always strict [R09].
4. **Process safety.** In-process tsrs brings a fixed 32 GiB reservation that aborts. It would compete with ep9's cage [R09], [R13].
5. **Clean dependency graph.** tsrs's exact Unicode pin downgraded oxc in a shared build [R02], [R13].
6. **Upstream access.** oxc takes PRs; tsrs does not. No upstream contact (D12, decided 2026-10-20). Agents make no public posts. oxc gaps become local patches and upstream-ready drafts.
7. **Replaceable.** The boundary keeps oxc swappable. Nova kept raw pointers into the oxc AST and is stuck on oxc 0.124 [R04].

**What would change this answer.** tsrs would need four things: strict, goal and target state in the parser; ECMAScript early errors outside the checker; a plain-JS mode without JSX and JSDoc; no fixed reservation. All four conflict with its faithful-port rule, so a change is unlikely [R01], [R09].

## 5. Front-end boundary and `CompiledUnit` (H1, H2)

```
ep9_frontend   (the ONLY crate that imports oxc_*; it may run on any thread)
  compile_script(src, ScriptOpts)              -> Result<CompiledUnit, SyntaxError>
  compile_module(src, ModuleOpts)              -> Result<CompiledUnit, SyntaxError>
  compile_eval(src, EvalContext)               -> Result<CompiledUnit, SyntaxError>
      EvalContext = { strict, in_function, in_method, in_derived_ctor,
                      in_class_field_init, private_names, new_target_ok }
  compile_function_ctor(params, body, kind)    -> Result<CompiledUnit, SyntaxError>
  compile_lazy(script_id, fn_range, ScopeInfo) -> Result<CompiledFunction, SyntaxError>   (L1, M4) [2026-12-27: as built: `compile_eval_lazy` and `compile_one(FunctionRequest) -> Option<FragmentUnit>`; for files behind `--lazy-files`, off by default (§8, row L1)]
  Script/ModuleOpts also carry: TS flags (H3) and an optional .ep9h file record (H37)

CompiledUnit  (no GC objects; Rust-owned; serializable; = code-cache format = unit bytecode section)
  header : bytecode ABI version | decoded-source hash | goal | strict | TS flags | engine build id
  functions (stable id = preorder index): bytecode, side tables (handlers, liveness, positions),
           ScopeInfo, flags, source range
  constant pools: indices plus owned literals (WTF-16 strings, f64, BigInt digits, regex source)
  position tables: UTF-8 offsets; the UTF-16 column map is built lazily
  hint section (ABI 5): reserved and empty; HINTED entries go only to the container facts section, kind 6 (doc 13 F-R1; H02:43)

isolate thread:  finalize(CompiledUnit) -> atoms, SharedFunctionInfos, BytecodeArrays on the heap
```

- **Parse path.** Parse, semantic and bytecode generation run on a pooled worker thread. Its stack is sized for the depth cap. [2026-12-30: since 2026-12-22 two jobs run on the thread of the caller when its stack has the room: the recognizer of eval texts with its skeleton unit, and the compile of one function; since #340 (row EVAL-CALLER) short eval and `new Function` texts compile on the caller thread too when its stack has the room. The rest runs on a persistent worker per thread (H01 B2, row CODE-LOAD-S2-REWRITES)]
- **Parse options.** ep9 uses `SemanticBuilder::new_compiler()`, `with_check_syntax_error(true)` and `parse_regular_expression = true`. Without regex parsing, oxc catches only 92.3% [R04]. ep9 always sets the source type: script or module, no JSX, TS only for .ts/.mts/.cts. [2026-11-02, M6-P0 FUZZFIX-0: ep9 now sets parse_regular_expression = false and checks each regex literal once after the parse, in crates/ep9_frontend/src/regex_check.rs; every input that gave a SyntaxError still gives one; only which messages are reported, and their order, can differ (see the regex_check.rs module doc).]
- **Scope pass.** It reads oxc `Scoping`. It adds closure capture (about 15 lines [R03]), TDZ-check removal, `with`/eval dynamic lookup and register or context slot allocation.
- **Stable function id.** The preorder index of the function in the source tree. Units, profiles and hints use it (H2, H37).
- **Determinism rule (H2).** The same decoded source, flags and ABI version give the same bytes. No hash-map iteration order, pointer values or thread timing may reach the output.
  - The content hash covers functions, pools and tables. It excludes the engine build id.
  - CI compiles the test262 + bench corpus twice per target and compares hashes (M0 exit gate).

## 6. Depth guard, 3 layers (unchanged)

A bracket pre-scan alone is not enough: chains with no brackets build deep trees [R03], [P1].

| Layer | What | When |
|---|---|---|
| 1. Parser | Depth counter in oxc_parser for every recursive production: brackets, conditional, assignment, unary, arrow, `**`, templates, classes. Upstream (#21953, #24375) or a local patch | M1 exit. Until then a bracket pre-scan sizes the stack [2026-11-25, M12-P1 L1-STACK-CHECK (DL M12-L1-START, M12-L1-KIND; H01 and H23-Q10, the 2026-11-25 rewrite rows): layer 1 is built in month 12 as a stack check, not a depth counter: the local patch `third_party/patches/oxc/0002-parser-recursion-check.patch` checks the stack at each recursion entry of oxc_parser (22 sites at 0.158.0; T-SITES `cargo xtask oxc-sites`), and a stop is a RangeError of kind `StackLimit`. The pre-scan still sizes the worker stack; the caps (§6 Cap) do not change] |
| 2. AST | Iterative pass measures AST depth after parse, before semantic. Above the cap: RangeError. Covers left-deep chains (`1+1+…`, `a.b.b…`, call chains) | M0 |
| 3. ep9 code | Scope pass and BytecodeGen check depth explicitly, or grow the stack (stacker style) | M0 |

**Cap.** Depth above the cap gives a RangeError, as V8 does. The default is 20k levels (est.), above tsrs's 18.6k, and needs about 40 MB of stack. H23 owns the full failure policy ([02-architecture.md](./02-architecture.md)).

## 7. oxc upstream track, local patches, P-gates (unchanged)

Owner: the front-end lead agent (D12). Agents draft; only the user posts upstream ([12-governance §5](./12-governance.md#5-upstream-contact-oxc-and-other-public-projects)).

| Item | oxc reference | Needed by | Interim workaround |
|---|---|---|---|
| Eval-context parse options | #11793 (open since 2025-06) | M1 exit | Script parse (no wrapper) that drops only the allowed nodes' errors, plus post-checks (`eval.rs` E1), then a local patch |
| Depth limit that returns an error, every recursive production | #21953, #24375 | M1 exit | Pre-scan, sized stack, AST-depth pass (M0) |
| Parse Function() parameters and body apart | none | M1 exit | Three parses (`function_ctor.rs` F1): the parameter text and the body text each in a wrapper whose shape is checked, then the joined text through `compile_eval` |
| Strict script without a double parse | none | M2 | Nova's double parse |
| 7 Annex B `f() = 1` positives (runtime error, not early error) | file an issue | M2 | Local patch |
| WTF-8 or UTF-16 source input | none | M3 | Lone-surrogate shim ([07-runtime.md](./07-runtime.md)) |
| Parse a function at an offset with context (hook: `parse_function_body`) | none | M4 | L1 retained arena (§8) [2026-12-27: not needed so far: a function compiles alone from its own text in a small wrapper, with no new oxc API (`crates/ep9_frontend/src/one.rs`)] |

**Local patches.** They use `third_party/oxc.commit`, `scripts/sync-oxc.sh` and `third_party/patches/oxc/*.patch`, consumed through `[patch.crates-io]`. The pin points at the oxc commit that published the pinned release (0.157.0 since 2026-11-09, M7-P4 OXCBUMP; 0.155.0 before; the bump hours are in `docs/measurements/2026-11-09-p-gates.md`). Every patch links its upstream PR. The cap is 3 patches (gate P1). [2026-11-25, M12-P1 L1-STACK-CHECK (DL M12-L1-KIND): the oxc patch set exists since this month: `third_party/patches/oxc/0001-parser-published-manifest.patch` and `0002-parser-recursion-check.patch`, on the 0.158.0 pin (`third_party/oxc.commit`), consumed through `[patch.crates-io]` in the 4 workspaces that build `ep9_frontend`. The patch count: 2 files, 1 of 3 against the cap. The cap counts source changes of oxc: 0002 is one (layer 1). 0001 changes no line of `src/`: it puts the manifest of the crates.io package in place of the workspace manifest, so that the path package uses the crates.io oxc crates of the graph (packaging, "Not for upstream", the form of the icu4x 0001 patch). If 0001 counted, the count would be 2 of 3, and nothing in the build would change. "Every patch links its upstream PR" reads, until the owner sends the request: 0002 names issue #21953 and the repo draft of the PR text, `docs/upstream/oxc-parser-recursion-check.md` (status draft, not sent); 0001 has no upstream PR (not for upstream).] [2026-12-08, DEPS-BUMP-3 (DL DEPS-BUMP-3): the pin is 0.160.0 (`third_party/oxc.commit` 87e38f32). Its patch set is the folder `third_party/patches/oxc/87e38f3270b00341695e02e8aaf681e9e985e4a3/` (0001 manifest, 0002 layer 1 with 25 sites, README.md); `scripts/sync-lib.sh` takes the folder of the pin when it exists, else the files above, which stay as the 0.158.0 set. The count stays 1 of 3, and 0002 still names issue #21953.] [2026-12-24, DEPS-BUMP-4 (2026-12-17): the pin is 0.163.0 (`third_party/oxc.commit` fb1f146b) with its own patch folder, `third_party/patches/oxc/fb1f146b8c52beeda053eca28fc0cf0fb48b7c9d/`. The count stays 1 of 3.] [2026-12-27, DEPS-OXC-164: the pin is 0.164.0 (`third_party/oxc.commit` 949033f3) with its own patch folder, `third_party/patches/oxc/949033f39bff1314a434fd988df05c039f16fd1a/`. The count is 2 of 3: 0003 puts back the identifier scan of 0.163.0, because the new one makes the parse slower. It has no upstream request; its head has the reason and the numbers for one.] [2026-12-30, OXC-165: the pin is 0.165.1 (`third_party/oxc.commit` 244b7e9c) with its own patch folder, `third_party/patches/oxc/244b7e9c5284e92882db919706cb9ab7bbe4c2ba/`. The count stays 2 of 3.]

**P-gates for an own parser (option D).** P1, P2 and P4 are checked at M2 exit; P3 and P5 at M4 exit. [2026-12-14: read at the M2 exit on the tree of tag `m17-p0`: P1, P2 and P4 not tripped ([2026-12-01 P-gates exit form](../measurements/2026-12-01-p-gates-exit-form.md); row M2X-READ item 9).] [2026-12-30: P3 and P5 read on 2026-12-30: P3 passes with L1 (`--lazy-files=on` via `require('typescript.js')`: 0.77x/0.72x time, 0.76x/0.76x kept memory vs node; eager `vm.Script` stays over caps) and P5 does not trip (25.0%/22.4% total, 4.2%/3.9% median over 361 packages; row DOCS-SYNC) (the numbers are in the rows P3 and P5 below)]

| Gate | Trigger |
|---|---|
| P1 | Eval context or the depth limit is neither upstream nor in a local set of ≤ 3 patches. Reading (plan v9 V9-D25, docs/decisions-log.md:2771): an item that runs on a tested ep9 workaround counts as covered, so P1 does not trip on it. Eval context stays on its workaround (a Script parse that drops only the allowed nodes' errors, plus post-checks: `crates/ep9_frontend/src/eval.rs:6-22`, decision E1; the `eval_context` fuzz target). The depth limit stays on layers 0, 2 and 3 of §6 (`crates/ep9_frontend/src/depth.rs:3-8`; tests `crates/ep9_frontend/src/depth_tests.rs` and `crates/ep9_cli/tests/nesting_caps.rs`, the `frontend_compile` fuzz target); the layer-1 oxc counter becomes a local patch only if the 24 CPU-h front-end cargo-fuzz run finds a depth miss. Local oxc patches today: 0 of 3 (no `third_party/patches/oxc`, no `[patch.crates-io]` in `Cargo.toml`) [2026-11-25, M12-P1 L1-STACK-CHECK (DL M12-L1-START, M12-L1-KIND): the trigger of this reading did not fire as written (no fuzz run found a miss); a counted hole hunt found 103 input classes that the pre-scan undercounts and that abort, so the depth limit is now layer 1 by a local patch: local oxc patches 1 of 3 (§7 Local patches, the note of this date). Eval context stays on its workaround. P1 does not trip: both items are covered, and the set is within 3] |
| P2 | Measured work for oxc version bumps is > 1 PM per year (est.) |
| P3 | After L1: compiling typescript.js (9.1 MB) takes > 1.5x V8 cold compile, or retained front-end memory is > 2x V8's (est.) [2026-12-30: without L1 ep9 is over both lines (2026-12-25, typescript.js 5.9.3): 485 against 121 ms on linux-x64 (4.0x) and 352 against 102 ms on linux-arm64 (3.5x), line 1.5x; 75.6 against 26.2 MiB kept on linux-x64 (2.9x), line 2x (row M4-E7-READ). L1 for files is built, off by default (§8, row L1); with `--lazy-files=on` (2026-12-30): `require('typescript.js')` passes both caps on both Linux systems (provisional, runs 52685625173 and 52685627278): linux-x64 111.6 ms vs 145.4 ms node (0.77x, cap <= 1.5x) and 38.9 vs 51.1 MiB kept (0.76x, cap <= 2.0x; peak RSS 98.3 MiB; direct CLI `ep9 --lazy-files=on` 114.2 ms / 85.7 MiB); linux-arm64 80.7 vs 112.8 ms (0.72x) and 38.3 vs 50.5 MiB kept (0.76x; peak 96.2 MiB; direct CLI 81.7 ms / 83.5 MiB). Caveat: `new vm.Script(src)` (`kit/p3.cjs`) calls eager `compile_script_with_completion` regardless of `--lazy-files` and remains over both caps (386.6 ms = 3.96x / 61.5 MiB = 2.33x on x64; 239.0 ms = 3.02x / 61.0 MiB = 2.32x on arm64)] |
| P4 | Any test262 lone-surrogate eval case fails through the shim (M0 counts them, incl. S7.4_A5 and S7.4_A6 [T262]) |
| P5 | Parse + compile is > 25% of cold start on the npm corpus (est.) [2026-12-30: 25.0% total share (4.2% median) on linux-x64 and 22.4% total (3.9% median) on linux-arm64 over 361 of 376 pure-JS npm packages that load in node (provisional, runs 52685614433 and 52685618848; <= 25%, not tripped; the rise from 19.4%/19.9% is driven by newly-loading 9.6 MB `@typescript-eslint/typescript-estree` under default eager file compile; row DOCS-SYNC) (earlier 2026-12-25 read: 19.4% on linux-x64 and 19.9% on linux-arm64, over 206 of the first 376 packages; row M4-E7-READ)] |

Option D costs 6-12 PM. The team ports `tsrs_scanner` into `crates/ep9_parser` as a copy that keeps the NOTICE. It never becomes a path dependency. oxc runs beside it as the differential oracle.

## 8. Lazy-compile policy

| Stage | Policy | When | Evidence |
|---|---|---|---|
| L0 | Compile every function eagerly, then free the arena | M0-M3 | [R04] [2026-12-27: still the default for files; eval texts use L1 (next row)] |
| L1 | Compile the top level only. Keep each script's oxc arena in a per-isolate cache (64 MB start, tune). Heap objects never point to it. On eviction, the next miss re-parses once and compiles every remaining function. Each script re-parses at most once | M4 | [R03]: arena 3-17 B per source byte; re-parse about 370 MB/s; [2026-12-17, A1 EVAL-LAZY: a first form for eval code is built: no arena cache, and the first call compiles the whole text again; `docs/research/artifacts/roadmap-r37/a1-eval-lazy-note.md`] [2026-12-17, A2 PREPARSE part 1: the first arena keep, for eval code: 1 text per thread, the newest, at most 64 MiB, dropped at its first call or the next collection; the first call then runs the code generation only; `docs/research/artifacts/roadmap-r37/a2-preparse-note.md`] [2026-12-27: for eval texts L1 is the default since 2026-12-18 (#163; from 1 KiB on since 2026-12-22, before that from 16 KiB), and since 2026-12-22 a function compiles alone at its first call (row CODE-LOAD-S2-REWRITES); `Function()` bodies stay eager. For files from 512 KiB on it is built (#275, `--lazy-files=on`, row LAZY-FILES) and off by default, because H04-Q1 and H01-B2 (Frozen) say that files stay eager; the default is open. Load of typescript.js 5.9.3 on 2026-12-26, off to on, ms: 447 to 113, 289 to 92, 502 to 181, 523 to 144 (linux-x64, linux-arm64, macos-arm64, windows-x64); node --jitless 141, 127, 241, 210] |
| L2 | Re-enter the parser at a function offset (oxc upstream) or use a preparser (option D). Add bytecode flushing | After a P-gate or the upstream API | [R04]: V8, SpiderMonkey and JSC all preparse |

- From M0, a SharedFunctionInfo carries its source range, function flags and outer ScopeInfo (H4). So L1 and L2 need no object-model change [R09].
- **AOT rule (new).** `ep9c` compiles every function eagerly at build time, and units carry eager bytecode (H4). L1 and L2 apply only to source loaded at run time: scripts, eval, new Function, modules without a unit.

## 9. Running TypeScript (changed)

**Rule (H3).** BytecodeGen lowers every TS runtime construct from the TS AST. oxc_transformer is not on this path.
- Why: oxc_transformer gives lowered `[[Set]]` fields, parameter properties and enums a dummy span [R17]. Those are the stores where shape and slot hints matter, so the hint key is lost.
- Cost: 0.5-1.5 PM (est.), built in M4. Header fields are fixed in M0 week 3; the ADR lands at M0 exit.

| TS construct | Lowering location | Hint-safe |
|---|---|---|
| Type annotations, interfaces, type aliases, `declare` statements | BytecodeGen skips the node (as Nova does [R04]) | n/a (no code) |
| `as`, `!`, `satisfies`, `<T>x` | BytecodeGen emits the inner expression | Yes; casts demote hints ([05-aot.md](./05-aot.md)) |
| `enum` (isolatedModules form), `namespace` with values, parameter properties, `declare` fields (no field emitted) | BytecodeGen. Enum member values are folded with `ep9_math`; oxc_semantic ConstantValue numbers are not used (H36-deps) | Yes |
| Class fields, `[[Set]]` or `[[Define]]` per module flag | BytecodeGen | Yes |
| Legacy decorators (`experimentalDecorators`, `emitDecoratorMetadata`) | oxc_transformer legacy decorator pass, only in files that use them (D4) | **No**: these files get no hints in v1 [2026-12-27: not built: a decorator in a TypeScript file is a SyntaxError, oxc_transformer is no dependency, and the pass order is open (rows TS-RUN, TS-FIX)] |

Any other TS-only runtime form found at M4 also goes into BytecodeGen. The M4 ADR lists them and fixes the pass order for decorator files. Positions stay exact, so no source maps are needed. [2026-12-25: built, without decorators; the table is in [H03](../adr/H03-ts-runtime-semantics.md#lowering-table). The lowering is a pass over the AST in front of oxc_semantic]

**Per-module TS flags (H3, D20).**

| Flag | Source | Default without tsconfig | Stored in |
|---|---|---|---|
| `useDefineForClassFields` | tsconfig, incl. its target-based default | `[[Define]]`, as node type stripping does [R12] | CompiledUnit header, `.ep9h` header, cache key |
| `experimentalDecorators` | tsconfig | off | same |
| `emitDecoratorMetadata` | tsconfig | off | same |

- The same class source gives different object shapes under `[[Set]]` and `[[Define]]`. 4 of 6 measured codebases use `[[Set]]`: a target below ES2022, or vscode's explicit `false` [R12].
- D20 is decided (2026-10-20): follow tsconfig, else `[[Define]]`. The H3 ADR fixes it. The header fields exist from M0 week 3; the lowering is built in M4. [2026-12-30: built (#256, #262): `ep9` runs `.ts`, `.mts` and `.cts` files and takes `useDefineForClassFields` from `tsconfig.json` (`crates/ep9_rt/src/module/typescript.rs`): an entry file uses strict project membership (`TsconfigDiscovery::AutoStrict`, falling back to `[[Define]]` when no project lists it), while imported files check strict project membership first and then fall back to the nearest `tsconfig.json` (`TsconfigDiscovery::Auto`) before `[[Define]]`. Not built: decorators, `.tsx`, TypeScript below node_modules, TypeScript in `ep9c build`]

## 10. Hint join (front-end side)

```
 .ts source --> oxc_parser + oxc_semantic --> TS AST (real spans, before lowering)
                                                   |
 .ep9h (ep9-typecheck) --> decoded-text hash ok? --+--> join on (start, end, kind)
                           no: drop the file's hints,       | no record: no hint for that node
                           count it                         v
                                    BytecodeGen (+ TS lowering, H3) writes HINTED entries
                                    keyed by (function id, feedback slot)
                                    -> container facts section, kind 6 (format in ep9_facts)
```

| Rule | Detail | Evidence |
|---|---|---|
| Join point | The oxc AST **before** TS lowering, inside `ep9_frontend` | [R17] |
| Key | oxc span (start, end) + node kind. The tsrs side uses (skip_trivia(pos), end) | [R01], [R13] |
| File check | Hash of the decoded text. ep9 strips a UTF-8 BOM before offsets and hashing, as tsrs does | [R13] |
| JSDoc casts | Key on the ParenthesizedExpression span; a JSDoc cast shares its span with the inner node | [R13] |
| Mismatch | A hash or kind mismatch drops every hint of that file. ep9c counts and reports it | [R13] |
| Output | BytecodeGen writes HINTED entries keyed by (function id, feedback slot). The schema is in [05-aot.md](./05-aot.md) | [R16] |
| Files with type errors | ep9-typecheck marks them; their hints are dropped | [R13] |
| Bundled or minified input | `ep9c` builds the module graph from original sources, so its output keeps hints. Pre-bundled or minified input from other tools gets no hints. A source-map join is post-v1 | [R17] |

**Gate and use.** A1h gate: the join matches ≥ 99.5% of core node kinds (est.), and SP-HintPrecision reports precision on HINT-SET. No codegen reads hints before A4 (D18 default b). K-A4H decides whether HINTED consumers stay ([05-aot.md](./05-aot.md)). [2026-12-27: met on 2026-12-03; the numbers are in [05-aot.md](./05-aot.md) §12, row A1h]

## 11. ep9-typecheck (summary)

`ep9-typecheck` lives in `tools/ep9-typecheck`, a separate Cargo workspace. It links tsrs crates by path from `third_party/tsrs/crates/*`, with tsrs's Cargo.lock and toolchain 1.99.1. Its only ep9 dependency is `ep9_hints`, which has zero dependencies. `ep9c build --hints` spawns it. It is built in A1h (1-2 PM, AOT lane, after M1 exit, due M4 exit), unix first. Hints are optional in every mode: JIT mode needs none, and plain JS uses PROVEN and PROFILED facts only. Pipeline, queries and schema: [05-aot.md](./05-aot.md). Build and sync: [08-repo.md](./08-repo.md). [2026-12-27: `tools/ep9-typecheck` is built, and CI builds it on Windows too; `ep9c build --hints` is not built (`ep9c` has `build --bytecode` and `inspect`)]

## 12. If option B is ever chosen

| Item | Content |
|---|---|
| Mandatory conditions [R09] | A `patches/` step in the sync script. An engine-owned early-error and scope pass that never uses the tsrs binder. A depth guard. `plain-ptrs` instead of the fixed reservation. Patches for Unicode 17, JSX/JSDoc off, sloppy octal, HTML comments and static `import source` |
| Extra cost | +6-12 PM on the front end, plus a permanent rebase cost |
| SP-tsrs (optional, 0.25-0.5 PM) | Apply the minimal patch set. Replay 4 weeks of upstream commits. Count conflicts and hours |
| Oracle | `ep9-typecheck` stays a separate binary, unless the fork uses `plain-ptrs` and Unicode 17. Only then can engine and oracle share one tsrs build |
| Hash check | Stays in either case. Two parse paths can still read different bytes (BOM, UTF-16, edits) |

**Front-end risks** ([10-quality.md](./10-quality.md)): RK5-RK8 (oxc churn and gaps, tsrs in the engine, pin leak), RK19 (lone surrogates), RK27 (tsrs on Windows), RK38 (oracle churn), RK39 (span join).

## Changes vs plan v1

| Area | v1 | v2 |
|---|---|---|
| tsrs roles | Not the parser; `ep9 check` only | Adds role (c): offline AOT type oracle `ep9-typecheck`; new option row H |
| TS execution (v1 §2.9) | oxc_transformer for enums, namespaces, parameter properties | BytecodeGen lowers them; oxc_transformer only for legacy decorators (no hints) |
| TS flags | not recorded | Per module in header, `.ep9h` and cache key (H3, D20) |
| CompiledUnit | GC-free, serializable | + ABI version, decoded-source hash, stable function ids, hint section (stays empty: doc 13 F-R1), determinism rule (H1, H2) |
| Other | n/a | New hint-join and bundling rules (§10); lazy policy gains the AOT eager rule (§8); option B notes oracle consequences (§12) |
| Unchanged | | Measured facts, A-G verdicts, engine parser (oxc, D1 = E), depth guard, oxc track, patch cap, P-gates, L0-L2 |
| Decisions 2026-10-20 | | D12: no upstream contact; agents draft, only the user posts. D20 decided. Enum folds use `ep9_math` (H36). See [decisions-log §5](../decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction) |

## Evidence tags

| Tag | Path |
|---|---|
| [R01] | [../research/01-tsrs-architecture.md](../research/01-tsrs-architecture.md) |
| [R02] | [../research/02-tsrs-conformance.md](../research/02-tsrs-conformance.md) |
| [R03] | [../research/03-parser-perf-and-features.md](../research/03-parser-perf-and-features.md) |
| [R04] | [../research/04-parser-alternatives.md](../research/04-parser-alternatives.md) |
| [R09] | [../research/09-critic.md](../research/09-critic.md) |
| [R12] | [../research/12-ts-type-soundness.md](../research/12-ts-type-soundness.md) |
| [R13] | [../research/13-tsrs-type-oracle.md](../research/13-tsrs-type-oracle.md) |
| [R16] | [../research/16-aot-synthesis.md](../research/16-aot-synthesis.md) |
| [R17] | [../research/17-aot-refutation.md](../research/17-aot-refutation.md) (wins over [R16]) |
| [P1] | Plan v1 local probe (session-local); re-checked by M0 week 3 depth tests |
| [T262] | `third_party/test262` at `test262.commit` |
| [TSRS] | `third_party/tsrs` at `tsrs.commit` |
