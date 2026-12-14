# R35: how V8 13.8 makes JavaScript fast, and what ep9 can learn

Date: 2026-12-13.

**Owner question.** "We will target to v8 13.8 soon, so we need to learn how they optimize everything as well".

**Marks.** M = read in the named code line or file. D = derived; the text says how. G = guess.
- A mark covers the claim that it follows.
- An M on a V8 or ep9 line that comes from an area note means: the area writer read that line in the code.
- "M, re-read" means: the line was read again for this report.

**Sources.**
- V8: `v8/v8@13.8.258.54`. For what changed, also `13.6.233.17`, the V8 of node 24.22. All reads used git objects of the V8 clone. Nothing was checked out.
- ep9: `ep9@origin/m2/m16` (ba6461f5).
- Scores: data pack 1 `PROGRESS.md` 7.1 and 7.2. They come from run m17-p7 on the x64 VM (2026-12-09).
- Profiles: the R34 Mac profiles. They predate PR #66.
- The 7 area notes behind this report are in [artifacts/v8-13-8/](artifacts/v8-13-8/README.md). Each section names its note.
- Blog posts: none was read for this report. Where an area note uses one, it says "secondary".
- Cite forms: `v8/v8@13.8.258.54 <path>:<line>` and `ep9@origin/m2/m16 <path>:<line>`.
  - In tables, a bare V8 path is at 13.8.258.54.
  - A bare `crates/...` or `docs/...` path is at `ep9@origin/m2/m16`.

**Labels (once).**
- ratio = ep9 score / node 24.22 `--jitless` score. The numbers are from m17-p7, with the ep9 JIT build (M: PROGRESS 7.2).
- list = the 34 JetStream 3.0 workloads of the M2 list. The list geomean is 0.614 (M: PROGRESS 7.2). The ep9 jitless build gives 0.620 (M: PROGRESS 7.2).
- T0 = ep9's interpreter.
- T1 = ep9's baseline tier (H38). No binary links it yet (M: `crates/ep9_baseline/src/lib.rs:12-15`, re-read).
- RX0 = ep9's fork of a backtracking regexp crate. It is the engine in use (M: `crates/ep9_vm/src/regexp.rs:97`, re-read).
- RX1 = ep9's port of V8's Irregexp. Nothing calls it yet (M: `crates/ep9_rx1/src/lib.rs:21`, re-read).
- EVC = ep9's eval cache (PR #66).
- fuse = ep9's guard cell (H31). It is the same idea as a V8 protector cell.
- PSF, AAF, JSF and JPF are fast paths already in ep9:
  - PSF = PROMISE-SPECIES-FAST;
  - AAF = ASYNC-AWAIT-FAST;
  - JSF = JSON-STRINGIFY-FAST;
  - JPF = JSON-PARSE-FAST.
- A lever ID is the area letter plus the lever number in that area note. A1 = area A, lever 1.
- gain = the change of the list geomean, in %, if the lever lands with its middle factor.
- A move by f on one workload moves the list geomean by f^(1/34) (D: 34 workloads).

---

## 1. The answer

```
 What V8 13.8 --jitless runs
   the bytecode interpreter (Ignition)
   + built-ins made when V8 is built (CSA, Torque, C++)
   + the C++ runtime, the parser, the caches and the GC
   + the regexp bytecode interpreter
   It makes no machine code at run time.                 (M: flag-definitions.h:833-857, re-read)

 So every V8 fast path in this report is code that ep9 can write in Rust, in T0, with no JIT.

 Where ep9 loses now (list geomean 0.614; 25 of 34 workloads are below 1.0)
   group set to 1.0              list geomean
   code load (3 workloads)       0.735   ####################  +19.7%
   11 with no cause found        0.697   ##############        +13.5%
   promise (2)                   0.664   ########              +8.3%
   regexp (3)                    0.659   #######               +7.4%
   JSON (2)                      0.622   #                     +1.3%

 Top levers (gain = change of the list geomean; D from G factors)
   A1  EVAL-LAZY                    +8.9%  ##################
   A2  PREPARSE (after A1)          +3.6%  #######
   C11 RX1-STEP5                    +2.4%  #####
   A8  DEPTH-ONE-CHECK (after A1)   +2.0%  ####
   E8  PRIVATE-NAME-IC              +1.2%  ##    (the D bound is +1.7%)
   F14 COPYING-NURSERY              +0.7%  #
   the next 28 levers (ranks 7-34)  +0.20% to +0.48% each
   all 74 sized levers together     list 0.614 -> about 0.84 (G: overlaps not removed)

 V8 13.6 -> 13.8: 1019 commits in the range (whole tree). Section 10 lists the 15 that
   change --jitless speed code; 2 of them are a build form or already in ep9 (M, D).
   The big one for ep9: the JSON.stringify fast path is ON in 13.8; it was OFF in 13.6.
   G range: json-stringify-inspector 0.644 -> 0.23..0.42, list 0.614 -> 0.606..0.595.
   It comes from a node 24 loop (13.6 code + the flag) on a loaded Mac (1.55x..2.8x).
   The 13.8 size comes from the 2x2 run (G10, which is first).
```

How the group bounds were found (D): each group's ratios are set to 1.0, and the 34-row geomean is computed again. The rows are in PROGRESS 7.2 (M). The 34 rows give 0.6136 (D), which PROGRESS rounds to 0.614.
- The regexp group is regexp-octane, OfflineAssembler and js-tokens. With validatorjs and UniPoker added, the bound is 0.683 (+11.4%).
- The 11 workloads with no profile and no known cause are: hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner, ML, Sunspider, Basic, mobx-startup, cdjs and Babylon. R34 tags 12 workloads below 1.0 with "?" (no profile, no cause found); these are 11 of them (M: [R34] section 3 chart). The 12th, raytrace-public-class-fields, is at 1.090 at m17-p7 (M: PROGRESS 7.2). raytrace-private-class-fields has no profile either, but its cause is known from its public twin.

Four points:
1. **Fast paths behind cheap guards.** V8's jitless speed comes from built-ins with fast paths. Each fast path is guarded by a cheap check: a protector cell, a map compare or a descriptor bit (D: sections 3-8).
   - ep9 already has the guard idea: fuses and shapes.
   - The gap is the number of fast paths, and the work that each slow path does.
2. **The largest gap is the compile of eval code.** V8 compiles only the functions that run. ep9 compiles every function and verifies every unit (M: section 3).
3. **13.8 adds only a few speed items.** Most of what ep9 must match was already in 13.6 (M: areas B, C and D found no 13.8 commit in most of their files). 13.8 adds these:
   - the JSON fast bit;
   - the eval cache that keeps an entry on the first compile and reuses the JSFunction;
   - Dragonbox digits and new number-string caches;
   - a per-site cache for keys made by `"lit" + x`;
   - a Smi and double path in `join`;
   - a SIMD count for a one-char global regexp.
   Section 10 has the list.
4. **Compare with d8 13.8.258.54 `--jitless`.** Build it from the tag on all 4 hosts. First run a 2x2 check, so that the build effect and the version effect are reported apart (section 11).

---

## 2. The one rule: what `--jitless` keeps

```
 --jitless                                    v8/v8@13.8.258.54 src/flags/flag-definitions.h (M, re-read)
   off : turbofan :848, sparkplug :850, maglev :854
         track_field_types :843, script_context_cells :844, function_context_cells :845
         interpreted_frames_native_stack :857
   on  : regexp_interpret_all :847  -> every RegExp runs as Irregexp bytecode
   kept: ICs and feedback (use_ic :1054, lazy_feedback_allocation :1055; M via area E),
         bytecode handlers, all built-ins, the runtime C++, the parser,
         the compilation caches, the GC (no heap flag is in the list; M via area F)
```

- D: a technique works under `--jitless` when two things hold:
  - it lives in a built-in, a bytecode handler, the runtime, the parser or the GC;
  - no `DEFINE_NEG_IMPLICATION(jitless, ...)` in the flags file turns its flag off. Most are at `:843-857`; the rest are `:723`, `:1135`, `:1800` and `:1805-1806` (M, re-read: `git grep jitless` on the file). With this full list, no technique in this report gets a new answer.
- Every area checked this per technique, and the answer is "yes" for almost all of them. These are the exceptions:
  - context cells (off, `:844-845`);
  - `additive_safe_int_feedback` (off by default; jitless turns it off too, M via area G);
  - the native regexp tier-up. The bytecode path is forced: `ShouldProduceBytecode` is true (`src/objects/js-regexp.cc:417-420`, M via area C), and `src/regexp/regexp.cc:1010` has `DCHECK(!v8_flags.jitless)` on the native path (M via area G).
- The comparator node is a gyp build:
  - no pointer compression and no sandbox (M via area G: a local run of node 24.22);
  - no builtins PGO profile and no builtin jump tables (M via area F: node v26 files; node 24 is G).
  So node `--jitless` uses 8-byte tagged fields, as ep9 does.
- There are two forms of jitless V8 (M, re-read: `BUILD.gn:445-449`, `:1356-1357`):
  - the runtime flag `--jitless` on a normal build. The handlers still record binary-op and call feedback (`src/interpreter/interpreter-assembler.h:150-164`), and the entry trampoline still counts calls (`src/builtins/x64/builtins-x64.cc:1151-1174`). The `BUILD.gn` comment says that this form misses "compile-time optimizations". node uses this form (M: the node v26 build files set no `v8_jitless`; node 24 is G);
  - the build arg `v8_jitless=true`. It defines `V8_JITLESS`, and that work is left out.
- ep9's jitless build already records ICs only (`Feedback::ICS_ONLY`; M: `crates/ep9_vm/src/exec.rs:135-139`, `:257-262`, re-read).
- The pin keeps the first form, as node does (section 11).

---

## 3. Area A: parse, compile and code caches

Note: [area-a-parse-compile.md](artifacts/v8-13-8/area-a-parse-compile.md).

```
 one indirect eval of the 2.1 MB inspector text
 V8 13.8 --jitless (code read)                   ep9 T0 now
 flatten once; hash = length (> 16383 chars)     SipHash-1-3 over the whole text
 hit: reuse the cached JSFunction                hit: deep copy of the unit + a new load  ~8 ms (D)
 miss: parse the top level only;                 miss: full AST of every function, scope pass,
       inner bodies are preparsed;                     bytecode for every function, regopt
       bytecode for the top level only                 record + replay, SHA-256 twice, verify
 times of node 24.22 (V8 13.6), Mac:             time, Mac:
   hit ~0.2 ms (13.6 makes a new JSFunction)       ~113 ms per new text
   ~10.3 ms per new text
```
(M via area A: the times are from R34. The V8 times are node 24.22 (V8 13.6) on the Mac. No 13.8 time was measured. The ~8 ms hit is D in area A, section 2.3.)

| T | V8 13.8 technique | where (v8/v8@13.8.258.54) | jitless | ep9 now (ep9@origin/m2/m16) |
|---|---|---|---|---|
| T1 | Lazy parse and lazy compile, also for eval code. Inner bodies are preparsed, and each gets bytecode at its first call. | `src/parsing/parser.cc:2764-2799`, `:2834-2848`; `src/codegen/compiler.cc:3328-3373`; flags `lazy`, `lazy_eval` `:2612-2613` (M via A) | yes | None. The doc says "the lazy path is not" built (M: `crates/ep9_frontend/src/lazy.rs:1-2`, re-read). Every function gets bytecode (M via A: `bytecodegen/mod.rs:354-432`). |
| T2 | Preparse data. A second lazy compile skips inner functions with no new preparse. | `src/parsing/preparse-data.h:30-69`; `parser.cc:2906-3011` (M via A) | yes | None: the parser crate builds a full AST of every function (M via A: `eval.rs:188-275`). |
| T3 | Eager marks: `(function`, `!function` and wrapped functions compile at once. | `src/parsing/parser-base.h:2233-2238`, `:3718-3723` (M via A) | yes | Not needed today: everything is eager (M via A). |
| T4 | Eval cache. 13.8 stores the real entry at the first put, and a hit reuses the cached JSFunction. | `src/objects/compilation-cache-table.cc:536-559` (PutEval); `src/codegen/compiler.cc:3292-3310` (hit) (M, re-read) | yes | EVC keeps an entry at the first compile, as 13.8 does (M: `crates/ep9_vm/src/eval_cache.rs:1-17`, re-read). A hit clones the unit (`:536-544`, re-read) and loads it as a new LoadedUnit with cold feedback (`:12-14`, re-read). |
| T5 | O(1) hash for strings longer than 16383 chars; one flatten. | `src/objects/string.h:520`; `src/strings/string-hasher-inl.h:90-98` (M via A) | yes | A keyed SipHash over the whole text (M via A: `eval_cache.rs:330-342`; the R20 HashDoS rule). |
| T8 | Bytecode flushing and cache ageing. | `src/codegen/compilation-cache.cc:89-107` (M via A) | yes | None. `Runtime::units` only grows; peak RSS on multi is 2.04 GB (M via A). |
| T10 | Lazy feedback allocation. | flag `:1055` (M via E) | yes | Yes (H16) (M via A: `crates/ep9_vm/src/feedback.rs:1`). |
| T11 | A streaming register optimizer: one pass, no record. | `src/interpreter/bytecode-register-optimizer.h:20-60`; `bytecode-array-builder.cc:1180-1241` (M via A) | yes | regopt records events, then replays the whole function (M via A: `bytecodegen/regopt.rs:1-140`). |
| T15 | One stack check in the parser. | `parser-base.h:920` (M via A) | yes | 3 layers: prescan, a parser patch and `check_depth` (M via A: `crates/ep9_frontend/src/l1.rs:1-35`). |
| T17 | Parser fold of `x + "a" + "b"` into `x + "ab"` (new in 13.8, e186919ae3). | `parser.cc:243`, `:401` (M via G) | yes | No string constant fold (M via G: grep). |
| T18 | No bytecode verifier. | M via A, by search: no verifier file in `src/` | n/a | Every unit is verified, and `sha256(source)` runs twice (M via A: `crates/ep9_bytecode/src/verify.rs:153-170`; `builder.rs:945-962`). |

What 13.8 changed in this area (M: the commits are in `13.6.233.17..13.8.258.54`, checked with `git merge-base`):
- 0eb835447d: eval code is cached at the first put. In 13.6 the first put stored only a dummy hash entry (M, re-read: 13.6.233.17 `compilation-cache-table.cc:566-608`).
- ee5e4b792d: an eval hit reuses the JSFunction.
- e186919ae3: the fold of string literals on the right side.
- M, re-read: the comment at 13.8 `compilation-cache-table.cc:545` still says "dummy entry", but the code under it stores the real entry. The comment is out of date.

Levers: A1-A13 (section 9). A1 alone is the largest lever in this report.

---

## 4. Area B: Promise, async/await, microtasks, generators

Note: [area-b-promise-async.md](artifacts/v8-13-8/area-b-promise-async.md).

```
 doxbee-promise, one step "a handler returns Promise.resolve(undefined)"   (D via B)
                 ep9 now                                    V8 13.8 (same with --jitless)
 total           16 cells, about 840 B, 3 host-frame calls  3 objects, 15 tagged words, 0 calls
 doxbee-promise ratio 0.159, doxbee-async 0.420 (M: PROGRESS 7.2)
```

| T | V8 13.8 technique | where | jitless | ep9 now |
|---|---|---|---|---|
| T2 | Protector cells: one load and a compare. One 32-bit word holds all hook flags. | `src/codegen/code-stub-assembler.cc:7671-7676`; `src/execution/protectors.h:61-66`; `src/objects/lookup.cc:200-343` (M via B) | yes | Static fuse 5 "Promise.then lookup" is declared, but nothing pops it (M: `crates/ep9_vm/src/fuse.rs:200-212`, re-read; M via B: H31). The PSF guard reads 2 properties per call (M via B). |
| T3 | `then` with an intact species chain makes one new promise. | `src/builtins/promise-then.tq:26-86` (M via B) | yes | Has it: PSF (M via B: `crates/ep9_builtins/src/promise.rs:1094-1098`). |
| T6 | A reaction turns into its own job: no new object. | `src/builtins/promise-abstract-operations.tq:91-153` (M via B) | yes | `settle` makes a new job list per reaction (M via B: `crates/ep9_vm/src/abi/jobs.rs:630-633`). |
| T8 | ResolvePromise skips the `then` Get when the protector holds. | `src/builtins/promise-resolve.tq:89-188` (M via B) | yes | A generic Get of `then` every time (M via B: `abi/jobs.rs:566-567`). |
| T9 | Thenable job shortcut: `PerformPromiseThen(thenable, undefined, undefined, p)`. | `src/builtins/promise-jobs.tq:28-30`, `:58-60` (M via B) | yes | Always makes the resolving functions and calls `then` (M via B: `abi/jobs.rs:452-471`). |
| T10 | PromiseResolve and Promise.reject make no capability for %Promise%. | `src/builtins/promise-resolve.tq:27-77` (M via B) | yes | A generic Get of `constructor`, plus a capability of 4 cells (M via B: `abi/jobs.rs:780-804`). |
| T11 | Promise.all: a fast lane per element (one closure and one reaction). | `src/builtins/promise-all.tq:41-55`, `:80-90` (M via B) | yes | About 9 cells, 3 host-frame calls and 2 Gets per element (D via B). |
| T13 | The microtask queue is an off-heap ring buffer. | `src/builtins/builtins-microtask-queue-gen.cc:533-580` (M via B) | yes | A linked list of job lists in the heap (M via B: `abi/jobs.rs:152-180`). |
| T15 | Await on a settled promise. | `src/builtins/builtins-async-gen.cc:44-159` (M via B) | yes | ep9 is ahead here: AAF makes no closures and no context (M via B: `abi/jobs.rs:1025-1044`). |
| T17, T18 | Interpreter intrinsics. GeneratorGetResumeMode is one field load. Suspend and resume are bytecode handlers. | `src/interpreter/interpreter-intrinsics-generator.cc:173-182`; `interpreter-generator.cc:3299-3387` (M via B) | yes | Cold `CallRuntime` entries (M via B: `crates/ep9_frontend/src/bytecodegen/golden/async-basic.txt:39-70`). |
| T20 | Small fixed-layout internal objects. | `src/objects/promise.tq:32-64` (M via B) | yes | A promise or a record is 2 cells: the object cell plus an ELEMENTS cell (M via B: `crates/ep9_vm/src/object.rs:169-175`). |

13.6 to 13.8 in this area: no logic change (M via B: 11 files changed, +45 / -36, and no promise protector changed). So the 13.8 target does not move these two workloads by itself (D via B). The comparator's microtask policy can move them (Q5, section 13).

Levers: B1-B13. B1 THENABLE-JOB-SHORTCUT and B2 PROMISE-RESOLVE-FAST are small (S) and come first.

---

## 5. Area C: RegExp

Note: [area-c-regexp.md](artifacts/v8-13-8/area-c-regexp.md).

```
 one RegExp operation   V8 13.8 --jitless                           ep9 now
 /re/ literal           copy a boilerplate (T9)                     a new object, flags and table entry
 str.match(re)          map + const check, then the kernel (T10,12) GetMethod(@@match), then a Call
 plain literal pattern  string search / SIMD count (T7, T18)        RX0
 other patterns         bytecode interpreter (T1-T6)                RX0 backtracker
 global match/replace   one built-in loop (T17, T19)                RegExpExec + Get/Set lastIndex per match
 caches                 cleared at a full GC (T21)                  glue caches cleared at every GC
 (M via C, section 0)
```

| T | V8 13.8 technique | where | jitless | ep9 now |
|---|---|---|---|---|
| T1 | `--jitless` forces Irregexp bytecode for every RegExp, with no tier-up. | `flag-definitions.h:847` (M, re-read); `src/objects/js-regexp.cc:417-420` (M via C) | it is the jitless path | RX0 in every mode (M: `crates/ep9_vm/src/regexp.rs:97`, re-read). |
| T2, T3 | Threaded dispatch. A peephole pass turns 6 scan loops into one `SKIP_UNTIL_*` bytecode. | `src/regexp/regexp-interpreter.cc:28-33`; `src/regexp/regexp-bytecode-peephole.cc:503-607` (M via C) | yes | RX0 steps, with a poll every 1024 steps (M via C). |
| T7 | Atom RegExps: plain literals skip the regexp engine. | `src/regexp/regexp.cc:258-277` (M via C) | yes | None: every pattern goes through RX0 (M via C). |
| T9 | The RegExp literal boilerplate sits in the literal feedback slot. | `src/interpreter/interpreter-generator.cc:2499-2514` (M via C) | yes | A new object every time; `CreateRegExpLiteral` is 18.5% of OfflineAssembler (M via C: R34 profile). |
| T10, T12 | The fast-RegExp check uses maps and descriptor constness. String methods call the kernel directly. | `src/builtins/string-match-search.tq:7-47` (M via C) | yes | GetMethod plus a generic Call (M via C). |
| T13, T16 | Exec result: a fixed map with in-object fields. Slices, and a one-char table for substrings. | `src/builtins/builtins-regexp-gen.cc:55-148`; `builtins-string-gen.cc:2057-2060` (M via C) | yes | A cached shape, but the fields are out of line and the built-ins copy (M via C). |
| T17, T18 | Global match in one built-in call. New in 13.8: a SIMD count for a one-char global atom (1cb68a06f8). | `src/builtins/regexp-match.tq:28-160`; `src/runtime/runtime-regexp.cc:2165-2256` (M via C) | yes (runtime C++) | A loop of RegExpExec plus lastIndex Get and Set (M via C). |
| T19, T22 | Global replace: the template is parsed once. Split makes no splitter object. | `src/builtins/regexp-split.tq:21-71` (M via C) | yes | The template is read at each match. Split makes a splitter and a second searcher per call (M via C). |
| T21 | Results caches: 256 entries, 2-way. | `src/regexp/regexp.h:221-248` (M via C) | yes | Glue caches, cleared at every GC (M via C). |

Measured (M via C, R34 profiles, before PR #66):
- regexp-octane: `exec` is 44.6% of CPU, and the backtracker is 35.0%.
- OfflineAssembler: the glue is 44.0% of CPU, and the engine is 16.8%.
- js-tokens: the glue is 27.6%, and the engine is 26.3%.

13.6 to 13.8 in this area: two speed items. One is the SIMD one-char count. The other is 6d1d11242b, which removes pushes on the success path in the regexp compiler; the bytecode back end gets it too (M via G).
- RX1's base is after 13.8 (M via C, section 1.2). RX1 has 6d1d11242b: `FlushMode::Success` (M: `crates/ep9_rx1/src/compiler/codegen/mod.rs:586-608`, re-read).
- RX1 does not have the one-char count. RX1 ports `src/regexp/*` only (M: `crates/ep9_rx1/src/lib.rs:25-39`, re-read), and the count is glue in `src/runtime/runtime-regexp.cc:2165` (M, re-read). It stays lever C8/C5 (section 10, row 11).

Levers: C1-C12. C11 RX1-STEP5 is the large one. C1 RX-LIT-SITE and C10 RX-RESULT-INLINE are the largest glue levers.

---

## 6. Area D: JSON, strings and numbers

Note: [area-d-json-strings.md](artifacts/v8-13-8/area-d-json-strings.md).

```
                   node 24.22 (V8 13.6.233.17)          V8 13.8.258.54 adds
 JSON.stringify    fast path behind a flag (OFF),       ON by default; one "JSON fast" state per
                   SIMD/SWAR escape scan                DescriptorArray (keys: memcpy, no scan)
 JSON.parse        feedback maps, object built at "}"   the same state: memcmp the expected key
 Number -> String  Grisu3 + bignum fallback             Dragonbox; "0".."99" made in advance;
                   one number-string cache              split Smi and double caches
 (M via D and G)
```

| T | V8 13.8 technique | where | jitless | ep9 now |
|---|---|---|---|---|
| T1 | JSON.stringify fast path: no side effects, an explicit stack; at the first doubt it restarts on the slow path. | `src/json/json-stringifier.cc:2158-2316`, `:3491-3566`; on by default at `flag-definitions.h:755` (M, re-read) | yes | JSF walks the own data properties of a fast shape, with 2 polls per key (M via G: `crates/ep9_vm/src/abi/json.rs:116-170`). |
| T2 | The 2-bit JSON state (fast / slow / unknown) in each DescriptorArray. A fast key is written with a memcpy. New in 13.8: a8004a053f adds the flags field, and 147949a03e moves the per-call map cache into the DescriptorArray, so the state lasts across calls (M, re-read: commit titles and stats). | `src/objects/descriptor-array.h:64-75`; `json-stringifier.cc:2456-2509` (M via D) | yes | Key quoting is 28.1% of stringify (M via D: JSF scratch profile). |
| T3 | JSON.parse: memcmp of the expected key from the sibling's map (new in 13.8, e7ea770506). | `src/json/json-parser.cc:1489-1493` (M, re-read), `:1539-1676` (M via D) | yes | A key cache of 64 keys; each key goes through a probe (M via G: `crates/ep9_builtins/src/json/parse/fast.rs:8-12`). |
| T6, T7 | Digits go straight into the buffer. Dragonbox gives the shortest digits (new in 13.8, afb4ab89ec). | `src/numbers/conversions.cc:1131-1195`, `:1146` (M via D) | yes | `core::fmt` `{:e}`, then a re-parse and an even-tie step (M via G: `crates/ep9_vm/src/numconv.rs:134`). Numbers to text are 13.5% of stringify (M via D). |
| T8 | "0".."99" made in advance; a Smi cache of 8192 and a double cache of 4096 (new in 13.8). | `flag-definitions.h:761-762` (M, re-read) | yes | One cache of 1024 entries, emptied at every GC (M via G: `crates/ep9_vm/src/atoms.rs:127`, `:305-306`). |
| T11 | JSDataObjectBuilder: keys are collected, and the object is made once at `}` with its final map. | `json-parser.cc:744-1217` (M via D) | yes; `track_field_types` is off (`:843`) | A shape transition and a field store per key (M via G). |
| T16 | Seeded rapidhash over bytes. | `src/strings/string-hasher-inl.h:27`, `:54-68` (M via D) | yes | SipHash (the H12 rule) (M via D). |
| T17 | Case mapping returns the same string when nothing changes. | M via D, section T17 | yes | A copy every time (M via D). |

D via D: most JSON speed was already in 13.6. Seven key commits are ancestors of 13.6.233.17 (M via D, `git merge-base --is-ancestor`). The 13.8 changes turn work done once per call into work done once per shape.

Levers: D1-D14. Under a 13.8 comparator, json-stringify-inspector can fall to 0.23-0.42 (0.644 / 2.8 and 0.644 / 1.55). This is a G range:
- the 1.55x and 2.8x come from a node 24 loop (13.6 code with the flag on) on a Mac with a 1-minute load average of 71-75, and the calls of one run range from 4.6 to 64 ms with the flag and from 7.2 to 66 ms without it (M via G, section 0.3);
- the loop does not have 147949a03e (the state kept across calls) or Dragonbox, which are in 13.8.

The 13.8 size comes from the 2x2 run (G10, which is first). D1 JSON-KEY-FAST, D4 JSON-TOJSON-SKIP, D2 and D5 mostly win back what the comparator change takes away.

---

## 7. Area E: objects, inline caches, arrays and other built-ins

Note: [area-e-objects-arrays.md](artifacts/v8-13-8/area-e-objects-arrays.md).

```
                     V8 13.8 --jitless                           ep9 now
 named load/store    Smi handlers, mono/poly(4), stub cache  ~=  shapes, mono/poly(4)/mega, stub cache
 keyed load          holes and out-of-bounds reads are hits  <   only a present Array element hits
 no-elements guard   protector on 3 intrinsic prototypes     <<  one global fuse; any proxy that becomes
                     + a receiver check                          a prototype pops it (the harness does)
 Array built-ins     per-kind loops, TimSort, species guard  <<  push/join native; the rest generic
 private #x          keyed IC on the private symbol          <<  no IC
 identity hash       hash in the properties slot             <   own property under a private name
 (D via E, section 0)
```

| T | V8 13.8 technique | where | jitless | ep9 now |
|---|---|---|---|---|
| T7 | Keyed load modes: holes and out-of-bounds reads become handler hits. | `src/ic/ic.cc:1290-1330`; `src/ic/accessor-assembler.cc:692` (M via E) | yes | A hole or OOB read is never a hit (M via E: `crates/ep9_vm/src/keyed_ic.rs:36-49`). |
| T10 | The NoElements protector covers 3 intrinsic prototypes; fast paths add a receiver check. | `src/execution/isolate.cc:6336-6350`; `src/builtins/cast.tq:533-551` (M via E) | yes | One global fuse (M via E: `crates/ep9_vm/src/fuse.rs:1042-1050`). The harness Proxy pops it in every realm, about 10% on ai-astar (M via E: R34). |
| T14, T17 | Callback built-ins use a witness loop per elements kind. `sort` is TimSort in Torque. | `src/objects/js-array.tq:223-326` (M via E) | yes | Generic per element; merge sort (M via E). |
| T18 | Proxy traps: the LoadIC proxy handler, then ProxyGetProperty. | `src/builtins/proxy-get-property.tq:14-29` (M via E) | yes | A generic trap lookup and a full descriptor check (M via E). |
| T19 | Private fields and brands go through keyed ICs. | `src/interpreter/bytecode-generator.cc:6180-6239` (M via E) | yes | No IC; an own lookup on each access (M via E: `private.rs:1-30` in `crates/ep9_vm/src/interp/slow`). raytrace-private-class-fields is 0.609; its public twin is 1.090 (M: PROGRESS 7.2). |
| T20 | for-in: the enum cache on the map. | `src/interpreter/interpreter-generator.cc:3151-3240` (M via E) | yes | A key array per loop (M via E). |
| T21 | A per-site cache for keys made by `"lit" + x` (new in 13.8, 3505cd6fac). | `bytecode-generator.cc:7555-7566` (M via E); flag `:758` (M, re-read) | yes | An atomize per access (M via G: `crates/ep9_vm/src/key.rs:58-62`). |
| T22 | Identity hash in the properties slot. | M via E, section T22 | yes | An own property under a private name (M via E). |

13.6 to 13.8 here: the key-concat cache, and 1f0d96e887, which shares "not found" handlers per prototype (M via G). Both are small (G).

Levers: E1-E13. E8 PRIVATE-NAME-IC has a D upper bound of +1.7%. E1 NOELEM-SCOPED is the only one with a D part: +0.28% from ai-astar.

---

## 8. Area F: interpreter core and heap

Note: [area-f-interp-gc.md](artifacts/v8-13-8/area-f-interp-gc.md).

| T | V8 13.8 technique | where | jitless | ep9 now |
|---|---|---|---|---|
| T1 | Handlers are build-time built-ins. The dispatch table holds 3 x 256 entries. | `src/interpreter/interpreter.h:107`; `interpreter-assembler.cc:1285-1318` (M via F) | yes | Threaded T0 handlers (M via F: `crates/ep9_vm/src/interp/dsl.rs`). |
| T3 | Star lookahead: 36 handlers (plus DebugBreak0) test whether the next op is `Star` and run it inline. | `src/interpreter/bytecodes.cc:268-303` (M, re-read) | yes | Partial: 3 fused producer+Star opcodes (rule O13 STAR-DST: GetNamedProperty, LdaCurrentContextSlot, LdaContextSlot; M: `crates/ep9_frontend/src/bytecodegen/regopt.rs:31`, re-read); no general lookahead. Star is 15.9% self on crypto (M via F: Mac profile). |
| T4 | Wide and ExtraWide get their own handler per scale. | `interpreter-assembler.cc:1320-1352` (M via F) | yes | A prefix path; Wide plus ExtraWide is 8.7% self on crypto (M via F). |
| T7, T8 | Inline allocation in handlers (closures, contexts, literals). Allocation folding. | `interpreter-generator.cc:2738-2783` (M via F) | yes | Generic allocation paths (M via F). |
| T13 | LAB bump allocation with no prefill. | `src/codegen/code-stub-assembler.cc:1469-1587` (M via F) | yes | `fill_tlab` writes undefined over every hole (M: `crates/ep9_heap/src/heap.rs:1524-1530`, re-read). memset is 7.2% self on doxbee-async (M via F). |
| T14, T15 | A parallel scavenger. An object survives one extra young GC before promotion. | `src/heap/scavenger.cc:812-1066`; `src/heap/new-spaces-inl.h:105-123` (M via F) | yes | A minor GC is a sticky mark plus a sweep of every page (M: `crates/ep9_heap/src/heap.rs:1474`, re-read). Every survivor is old at once (M via F). |
| T20 | Page pool: freed young pages stay committed until a memory-reducing GC. | `src/heap/memory-allocator.cc:345-368` (M via F) | yes | 16 pages (4 MiB) stay; the rest are decommitted (M: `crates/ep9_heap/src/memory.rs:36`, re-read). |
| T21, T22 | Incremental, concurrent and parallel marking; concurrent sweeping. | `flag-definitions.h:2188-2240`; `src/heap/sweeper.cc:769` (M via F) | yes | Parallel stop-the-world mark and one concurrent sweeper (M via F). |

- Not on in default V8 builds: MinorMS (`minor_ms` false), sticky mark bits (a build flag) and conservative stack scan (M via F).
- Not levers for a node comparator: pretenuring, short builtin calls, pointer compression and builtins PGO (D via F).
- GC share (M via F, R34): 10.0% of wall on doxbee-promise, 8.4% on doxbee-async and 8.2% on splay.

Levers: F1-F15 (F12 is merged into B8). F1, F2, F3 and F6 are the cheap heap levers. F14 is large and risky.

---

## 9. The lever table

### 9.1 How the gain is found (D)

```
 gain = exp( sum over touched workloads w of ln(f_w) / 34 ) - 1
   f_w : the middle factor on workload w (G, unless the area note has a D size)
   a cut of a share g of a workload's CPU gives f_w = 1 / (1 - g)
```
- Code-load levers are sized on what is left after A1. The rank uses that number; the "today" number is in the notes column.
- C11 starts from the RX0 engine share per workload: regexp-octane 53%, js-tokens 38%, OfflineAssembler 30%, UniPoker 15% and validatorjs 10% (D: the R34 shares scaled to m17-p7; G: PR #66 did not change the RX0 time). The guess is that RX1 halves that time (G).
- Gains on one workload do not add. The "together" numbers multiply the factors per workload.
- What the area notes give together (D, product per workload, then the geomean):

| area | levers | together | largest per-workload factors |
|---|---|---|---|
| A (with A1) | A1-A9 | +16.6% | multi x10.1, first x9.0, octane-code-load x2.0 |
| C | C1-C12 | +4.9% | regexp-octane x1.83, OfflineAssembler x1.53, js-tokens x1.42 |
| E | E1-E13 | +3.2% | raytrace-private x1.50, proxy-vue x1.14, ai-astar x1.13 |
| F | F1-F15 | +3.1% | doxbee-promise x1.32, doxbee-async x1.28, splay x1.17 |
| B | B1-B13 | +2.4% | doxbee-promise x1.63, doxbee-async x1.33 |
| D | D1-D14 | +2.3% | json-stringify x1.58, json-parse x1.27, Basic x1.06 |

### 9.2 The ranked table

- Lanes: T1 = L3, RegExp = L9, GC = L8, AOT = L6, plus "front end" and "builtins". Where the lane is not clear, the row says "orchestrator to route". No lever in this report is for L6 AOT.
- Size is from the area note. Each note defines its own scale: in area F, S is under a day; in areas C and D, S is a few days or under 150 lines.
- Every gain is D from G factors unless the row says more.

| # | ID | Lever | V8 technique copied | main workloads (middle factor) | gain | size | lane |
|---|---|---|---|---|---|---|---|
| 1 | A1 | EVAL-LAZY | A-T1 lazy compile, A-T3 eager marks | first x3.41, multi x3.85, octane-code-load x1.4 (D/G in area A) | +8.94% | L | front end |
| 2 | A2 | PREPARSE | A-T2 preparse data | first x1.74, multi x1.68, octane x1.15 (after A1) | +3.63% | XL | front end |
| 3 | C11 | RX1-STEP5 | C-T1..T6 bytecode engine | regexp-octane x1.36, js-tokens x1.24, OfflineAssembler x1.18, UniPoker x1.08, validatorjs x1.05 | +2.41% | L | L9 RegExp |
| 4 | A8 | DEPTH-ONE-CHECK | A-T15 one stack check | first x1.38, multi x1.35, octane x1.05 (after A1); owner call (H01, H23) | +1.99% | M | front end |
| 5 | E8 | PRIVATE-NAME-IC | E-T19 private keyed IC | raytrace-private x1.5 (D bound x1.79 = 1.090 / 0.609, which gives +1.73%) | +1.20% | M | orchestrator to route |
| 6 | F14 | COPYING-NURSERY | F-T14, T15, T17 scavenger | doxbee-promise x1.08, doxbee-async x1.06, splay x1.05, OfflineAssembler and js-tokens x1.03 | +0.72% | L | L8 GC |
| 7 | A7 | FULL-TEXT-DIET | A-T5, A-T14 fewer whole-text passes | first x1.08, multi x1.07, octane x1.02 (after A1) | +0.48% | S-M | front end |
| 8 | B1 | THENABLE-JOB-SHORTCUT | B-T9 | doxbee-promise x1.18 (15% of CPU) | +0.48% | S | builtins |
| 9 | E1 | NOELEM-SCOPED | E-T10 NoElements protector | ai-astar x1.10 (D, harness-renamed run), hash-map x1.025, 4 more x1.01 | +0.47% (D part +0.28%) | S-M | orchestrator to route |
| 10 | C1 | RX-LIT-SITE | C-T9 literal boilerplate | OfflineAssembler x1.15, validatorjs x1.02 | +0.47% | M | L9 RegExp |
| 11 | C10 | RX-RESULT-INLINE | C-T13 in-object result fields | js-tokens x1.10, regexp-octane x1.03, OfflineAssembler x1.02 | +0.43% | M | L9 RegExp |
| 12 | D1 | JSON-KEY-FAST | D-T2 JSON fast bit (+ G-T1) | json-stringify x1.15 | +0.41% | S then M | builtins |
| 13 | F7 | STAR-LOOKAHEAD | F-T3 | crypto x1.04, 10 more x1.01 | +0.41% | M | orchestrator to route |
| 14 | E10 | PROXY-TRAP-FAST | E-T18 proxy traps | proxy-vue x1.065, proxy-mobx x1.065, Air x1.01 | +0.40% | M | orchestrator to route |
| 15 | C5 | RX-GLOBAL-BATCH | C-T17 one-call global match (+ G-T8 one-char count) | regexp-octane x1.10, validatorjs x1.02, UniPoker x1.01 | +0.37% | M | L9 RegExp |
| 16 | B6 | PROMISE-ONE-CELL | B-T20 fixed-layout objects | doxbee-promise x1.064, doxbee-async x1.064 | +0.36% | L | builtins |
| 17 | B3 | PROMISE-ALL-FAST | B-T11 | doxbee-async x1.087, doxbee-promise x1.026 | +0.32% | M | builtins |
| 18 | B2 | PROMISE-RESOLVE-FAST | B-T10, B-T8 | doxbee-promise x1.087, doxbee-async x1.015 | +0.29% | S | builtins |
| 19 | A4 | REGOPT-STREAM | A-T11 streaming register optimizer | octane x1.10 after A1 (today +1.44%: first x1.2, multi x1.15, octane x1.18) | +0.28% | L | front end |
| 20 | D4 | JSON-TOJSON-SKIP | D-T1 "interesting properties" check (+ G-T1) | json-stringify x1.10 | +0.28% | M | builtins |
| 21 | D6 | JSON-PARSE-FEEDBACK | D-T3, D-T11 (+ G-T2) | json-parse x1.10 | +0.28% | M | builtins |
| 22 | F2 | SWEEP-YOUNG-PAGES-ONLY | F-T18, T14 | doxbee pair x1.03, splay x1.02, OfflineAssembler x1.01 | +0.26% | S-M | L8 GC |
| 23 | C2 | RX-PROTO-FUSE | C-T10 fast-RegExp check | OfflineAssembler x1.04, js-tokens and regexp-octane x1.02, validatorjs x1.01 | +0.26% | M | L9 RegExp |
| 24 | F10 | INLINE-CLOSURE-CONTEXT | F-T7 inline allocation | doxbee-promise x1.048, doxbee-async x1.03, Air and ML x1.005 | +0.25% | M | orchestrator to route |
| 25 | B4 | RECORDS-ONE-CELL | B-T5, B-T20 | doxbee-promise x1.064, doxbee-async x1.02 | +0.24% | M | builtins |
| 26 | F1 | PAGE-POOL-GROW | F-T20 page pool | doxbee pair x1.03, OfflineAssembler and js-tokens x1.01 | +0.23% | S | L8 GC |
| 27 | F6 | ALLOC-NO-PREFILL | F-T13 no prefill | doxbee-async x1.037, doxbee-promise x1.03, splay x1.012 | +0.23% | M | L8 GC |
| 28 | D2 | JSON-NUM-DIRECT | D-T6 digits into the buffer | json-stringify x1.08 | +0.23% | S | builtins |
| 29 | D5 | JSON-WALK | D-T1, D-T5 | json-stringify x1.08 | +0.23% | M | builtins |
| 30 | F3 | SWEEP-NO-DEAD-READ | F-T18 | doxbee pair and splay x1.02, OfflineAssembler x1.015 | +0.22% | S | L8 GC |
| 31 | E11 | HASH-IN-CELL | E-T22 identity hash | proxy-vue x1.04, proxy-mobx and Air x1.015 | +0.20% | M-L | orchestrator to route |
| 32 | F8 | SCALED-HANDLERS | F-T4 a handler per scale | crypto x1.045, js-tokens x1.015, 2 more x1.005 | +0.20% | M | orchestrator to route |
| 33 | E3 | KEYED-HOLE-OOB | E-T7 load modes | hash-map x1.05, Sunspider x1.01, ML and Air x1.005 | +0.20% | S-M | orchestrator to route |
| 34 | D7 | JSON-PARSE-BUILD-AT-CLOSE | D-T11 object made at `}` | json-parse x1.07 | +0.20% | L | builtins |
| 35 | B8 | GENERATOR-OPS-HOT (+ F12 INTRINSIC-FAST-ARMS) | B-T17, T18; F-T6 | doxbee-async x1.047, js-tokens x1.02 | +0.19% | M | orchestrator to route |
| 36 | E4 | ARRAY-ITER-FAST | E-T14 witness loops | ML, Air, UniPoker and FlightPlanner x1.015 | +0.18% | not given | builtins |
| 37 | F9 | YOUNG-AGE-ONE | F-T15 one extra survival | doxbee pair and splay x1.02 | +0.17% | M-L | L8 GC |
| 38 | F15 | CONCURRENT-MAJOR-MARK | F-T21 | splay, Air and ML x1.02 | +0.17% | L | L8 GC |
| 39 | C3 | RX-STRING-DIRECT | C-T12 string methods call the kernel | OfflineAssembler x1.04, regexp-octane and validatorjs x1.01 | +0.17% | S | L9 RegExp |
| 40 | A3 | EVC-HIT-SHARE (+ G-L3) | A-T4 JSFunction reuse (ee5e4b792d) | multi x1.05, mobx-startup x1.01; a 0 ms hit gives at most multi x1.06 (D) | +0.17% | M | front end |
| 41 | C6 | RX-REPLACE-TEMPLATE | C-T19 template parsed once | regexp-octane x1.05, validatorjs x1.01 | +0.17% | S-M | L9 RegExp |
| 42 | E9 | KEYED-NAME-IC | E-T7 name feedback | proxy pair x1.02, 3 more x1.005 | +0.16% | not given | orchestrator to route |
| 43 | B7 | INTERNAL-SHAPE-CACHE | B-T20 | doxbee pair x1.026 | +0.15% | S | builtins |
| 44 | A5 | VERIFY-TRUST-OWN | A-T18 no verifier | octane x1.03, first and multi x1.01 (after A1; today +0.46%); owner call (H02) | +0.15% | S | front end |
| 45 | A6 | COMPILE-HASH-FAST | A-T12, T13 interning | octane x1.03, first and multi x1.01 (after A1; today +0.46%) | +0.15% | S-M | front end |
| 46 | C4 | RX-SLICE | C-T16 slices, one-char table | regexp-octane x1.03, js-tokens and OfflineAssembler x1.01 | +0.15% | S | L9 RegExp |
| 47 | C8 | RX-ATOM (+ G-L8) | C-T7 atoms, C-T18 SIMD count | regexp-octane x1.03, validatorjs and UniPoker x1.01 | +0.15% | S | L9 RegExp |
| 48 | D3 | DRAGONBOX-ECMA (+ G-L4) | D-T7 Dragonbox (afb4ab89ec) | json-stringify x1.04, Basic x1.005 | +0.13% | M | builtins |
| 49 | C9 | RX-GLUE-EPOCH | C-T21, C-T8 caches across GCs | regexp-octane x1.02, OfflineAssembler and js-tokens x1.01 | +0.12% | S-M | L9 RegExp |
| 50 | D9 | JSON-PARSE-SHORT-STRINGS | D-T13 | json-parse x1.04 | +0.12% | S | builtins |
| 51 | B5 | MORPH-REACTION-JOB | B-T6 | doxbee-promise x1.031, doxbee-async x1.005 | +0.10% | M | builtins |
| 52 | D12 | STRING-CASE-SAME | D-T17 | Basic x1.03, validatorjs x1.005 | +0.10% | S | builtins |
| 53 | E12 | NEW-ARRAY-PRESIZE | E-T9 `new Array(n)` | ML, hash-map and Sunspider x1.01 | +0.09% | not given | builtins |
| 54 | F4 | PAGE-LIVE-BYTES | F-T18 live bytes per page | doxbee pair and splay x1.01 | +0.09% | M | L8 GC |
| 55 | D11 | STRING-HASH-BYTES | D-T16 hash bytes 8 per step | json-parse x1.015, Basic x1.01, Babylon x1.005 | +0.09% | M | orchestrator to route (H12 hash rule) |
| 56 | E7 | SLICE-SPLICE-POP-DENSE | E-T15 | ai-astar x1.02, ML and Air x1.005 | +0.09% | not given | builtins |
| 57 | B12 | THEN-LOOKUP-FUSE | B-T2 protector (fuse 5) | doxbee pair x1.015 | +0.09% | M-L | builtins |
| 58 | F11 | FOLD-PAIR-ALLOC | F-T8 allocation folding | doxbee pair x1.015 | +0.09% | S-M | L8 GC |
| 59 | D14 | JSON-TEXT-SEGMENTS | D-T5 segment buffer | json-stringify x1.03 | +0.09% | M | builtins |
| 60 | C12 | RX-STATICS-CHEAP | C-T14 | 5 regexp workloads x1.005 | +0.07% | S | L9 RegExp |
| 61 | E6 | SORT-TIMSORT | E-T17 | UniPoker x1.02 (D bound x1.03), ML x1.005 | +0.07% | not given | builtins |
| 62 | E5 | SPECIES-FUSE | E-T14 species guard | ML, proxy pair and UniPoker x1.005 | +0.06% | not given | builtins |
| 63 | D13 | NUM-STRING-CACHE (+ G-L5) | D-T8 caches, "0".."99" | Basic x1.01, Babylon and ML x1.005 | +0.06% | S | builtins |
| 64 | B13 | RING-BUFFER-QUEUE | B-T13 | doxbee pair x1.01 | +0.06% | M | builtins |
| 65 | D8 | JSON-PARSE-ARRAYS | D-T12 | json-parse x1.02 | +0.06% | S-M | builtins |
| 66 | E13 | FORIN-ENUM-CACHE | E-T20 | proxy-vue x1.005, 2 more smaller | +0.03% | not given | orchestrator to route |
| 67 | F13 | RANGE-MOVE-ONE-BARRIER | F-T23 | Air and ML x1.005 | +0.03% | S | L8 GC |
| 68 | B9 | ITER-RESULT-SHAPE | B-T19 | js-tokens x1.01 | +0.03% | S | builtins |
| 69 | B10 | CATCH-FINALLY-FAST | B-T12 | doxbee-promise x1.01 | +0.03% | S | builtins |
| 70 | C7 | RX-SPLIT-DIRECT | C-T22 | regexp-octane x1.01 | +0.03% | S | L9 RegExp |
| 71 | E2 | PUSH-INDEX-KEY | E-T11 | ai-astar x1.01 (mostly covered by E1) | +0.03% | not given | builtins |
| 72 | A9 | UNIT-FREE | A-T8 flushing | multi x1.005 (memory, not time) | +0.01% | M | orchestrator to route (route RT-UNIT-FREE) |
| 73 | G7 | DENSE-JOIN | G-T7 Smi/double join (3496d22e9d) | UniPoker x1.005 (needs a census) | +0.01% | not given | builtins |
| 74 | G6 | KEY-CONCAT-CACHE | G-T6 key concat cache (3505cd6fac) | ML and Sunspider x1.002 (needs a census) | +0.01% | not given | orchestrator to route |
| 75 | A10 | SCRIPT-CACHE | A-T6, T7 | start-up and realm compile, which are outside the score (M via A) | about 0 | M | orchestrator to route |
| 76 | A11 | FN-CTOR-ONE-PARSE | A-T16 | no target (G) | about 0 | S-M | front end |
| 77 | A12 | STRING-ADD-FOLD (+ G-L9) | A-T17 (e186919ae3) | less bytecode (G tiny) | about 0 | S | front end |
| 78 | A13 | EVAL-INLINE-SMALL | the reverse of A-T19 | no target: the texts are big (G) | about 0 | S | front end |
| 79 | B11 | ASYNC-GEN-RESOLVE-FAST | B-T19 | no target; doxbee has no async generator (D via B) | about 0 | S | builtins |
| 80 | D10 | JSON-PARSE-SLICE-IN-PLACE | D-T14 | only code that parses a substring (G) | about 0 | S-M | builtins |
| 81 | F5 | GC-PHASE-STATS | GC tracer scopes | none: it is a measurement that decides F6 and F9 | 0 | S | L8 GC |
| 82 | G10 | COMPARATOR-PIN | section 11 | all: it sets what the other levers are measured against. Do it first. | not a speed lever | not given | orchestrator to route |
| 83 | G11 | T1 BATCH-PUBLISH | G 1.15 Sparkplug batch compile | JIT build only (G small on JetStream) | 0 on the jitless list | not given | L3 T1 |

### 9.3 Merges (91 area levers become 83)

| merged lever | into | why |
|---|---|---|
| G-L1 JSON shape state + toJSON skip | D1 + D4 | the same two techniques |
| G-L2 JSON.parse expected key | D6 | the same technique |
| G-L3 eval hit shares the unit | A3 | the same lever. Area G guessed 1.2-2x on multi. A3's D bound wins: one hit is about 8 ms, and a 0 ms hit gives at most x1.06 |
| G-L4 Dragonbox | D3 | the same |
| G-L5 number text caches | D13 | the same |
| G-L8 one-char global count | C8 (and C5 for the global loop) | the same 13.8 commit, 1cb68a06f8 |
| G-L9 right-side string fold | A12 | the same commit, e186919ae3 |
| F12 INTRINSIC-FAST-ARMS | B8 | the same generator and intrinsic ops |

### 9.4 What the table does not cover

- 12 of the 25 workloads below 1.0 have no profile: the 11 of section 1 and raytrace-private-class-fields. Every size for them is G.
- The profiles are from the Mac and predate PR #66 (EVC, RX-GLUE-FAST). The ratios are from the x64 VM at m17-p7.
- The sizes are against node 24.22 (V8 13.6). Under a 13.8 pin, only json-stringify-inspector is expected to move much (section 10; G size). Areas A, B and C say the same for the eval cache, promises and RegExp (D, G for the size).
- No area note has a technique for these V8 areas (M: grep of the 7 notes):
  - the JS call path: the entry frame, the argument push, `Function.prototype.apply`, `call` and `bind`, `CreateRestParameter` and arguments objects, construct;
  - global loads: LoadGlobalIC and property cells;
  - the Smi and number fast paths with feedback in the arithmetic and compare handlers;
  - the string built-ins: `charCodeAt`, `indexOf`, `substring`, StringAdd with cons strings.
  The "11 with no cause found" group is the second largest (+13.5%), and these areas are its likely cost centers (G). They go to the profile round (Q5). This report does not research them.

---

## 10. V8 13.6 to 13.8: what changes for `--jitless`

Range `13.6.233.17..13.8.258.54` (M, re-counted with `git rev-list --count`):
- 1019 commits in the whole tree; 751 of them touch `src/`, and 635 touch the paths that area G read.
- From 13.8.258 to .54 there are 109 commits: 54 version bumps, 2 infra changes, and 53 security or correctness merges and fixes, by their titles. None is a speed change (M, titles re-read).
- The 15 rows below change --jitless speed code. 2 of them are a build form (row 15) or already in ep9 (row 7). Area G also names a few small items (its T13, and the two heap items below the table).

| # | change | commit (M: in range, re-checked) | where in 13.8 | jitless | effect for ep9 |
|---|---|---|---|---|---|
| 1 | JSON.stringify fast path on by default | 109a22dfaf | `flag-definitions.h:755` true; it was false at 13.6 `:758` (M, re-read) | yes | json-stringify-inspector 0.644 -> 0.23..0.42 (G range: a 13.6 + flag loop on a loaded Mac, section 6; the 2x2 run, G10, gives the 13.8 size) |
| 2 | JSON fast state per DescriptorArray, kept across calls | a8004a053f, 147949a03e | `src/objects/descriptor-array.h:64-75` (M via D) | yes | D1, D4 |
| 3 | JSON.parse expected-key memcmp | e7ea770506 | `src/json/json-parser.cc:1489-1493` (M, re-read) | yes | D6 |
| 4 | Dragonbox shortest digits | afb4ab89ec | `src/numbers/conversions.cc:1146` (M via D) | yes | D3 |
| 5 | split Smi and double number-string caches | db1cbfa124 | `flag-definitions.h:761-762` (M, re-read) | yes | D13 |
| 6 | "0".."99" strings made in advance | 3ab3c926f6 | `src/roots/roots.h:250` (M via G) | yes | D13 |
| 7 | eval cache stores on the first put | 0eb835447d | `src/objects/compilation-cache-table.cc:536-559` (M, re-read) | yes | EVC already does this (M: `eval_cache.rs:1-17`, re-read) |
| 8 | an eval hit reuses the JSFunction | ee5e4b792d | `src/codegen/compiler.cc:3292-3310` (M, re-read) | yes | A3 |
| 9 | per-site cache for `"lit" + x` keys | 3505cd6fac | flag `cache_property_key_string_adds` true at `flag-definitions.h:758` (M, re-read) | yes | G6 |
| 10 | Array.prototype.join for Smi and double arrays | 3496d22e9d | `src/builtins/array-join.tq:757-778` (M via G) | yes | G7 |
| 11 | SIMD count for a one-char global atom | 1cb68a06f8 | `src/runtime/runtime-regexp.cc:2165-2256` (M via C) | yes (runtime C++) | C8, C5 |
| 12 | regexp compiler: no pushes on the success path | 6d1d11242b | `src/regexp/regexp-compiler.cc` (M via G) | yes: the bytecode back end gets it | RX1 is based after 13.8 and already has it |
| 13 | "not found" load handlers cached per prototype | 1f0d96e887 | M via G | yes | E, open question |
| 14 | right-side string fold in the parser | e186919ae3 | `src/parsing/parser.cc:243`, `:401` (M via G) | yes | A12 |
| 15 | jump tables in arm64 built-ins and handlers | 36ababe3ce | `BUILD.gn:462-464` (M via G) | yes, as a build form; node does not set it | comparator only (section 11) |

No effect under `--jitless` (M via G):
- context cells (47d530ca25, 38539e04a7, b592a780a0): jitless turns them off (`:844-845`);
- `additive_safe_int_feedback`;
- `managed_zone_memory` (off).

The two heap items (e586dba8a5, 744a6d6b23) are small for timed loops (G).

```
 What a 13.8 comparator does to ep9's list (D/G)
   json-stringify-inspector   0.644 -> 0.23..0.42     list 0.614 -> 0.606..0.595
                              (G range: a 13.6 + flag loop on a loaded Mac; G10 gives the size)
   multi-inspector-code-load  small (D: the 13.6 code gives 98 hits in 120, 13.8 gives 100;
                              R34 measured 100 of 119 on node 24; Q1)
   promise, RegExp            no change in V8's code (areas B, C)
   GC-heavy workloads         a d8 build with pointer compression may be faster
                              for build reasons, not 13.8 (section 11, G)
```

---

## 11. The comparator pin

From area G section 1.14 (D from M):

- No node release ships V8 13.8:
  - node 24.22.0 has 13.6.233.17-node.57;
  - node 26.x has 14.6.202.34;
  - node 25 is not installed. It ships V8 14.1 (M: node v26.14.0 `doc/changelogs/CHANGELOG_V25.md:1366`, in the 25.0.0 notes).

| option | for | against |
|---|---|---|
| keep node 24.22 `--jitless` (13.6) | all past data stays comparable | it is not 13.8 |
| node 26 `--jitless` (14.6) | a node release; the same CommonJS form | it is past 13.8, a newer V8 |
| prebuilt canary zip of 13.8.258 | fast; 3 hosts | G: it may not exist; .54 likely does not; the installer has no linux-arm64 entry |
| **d8 13.8.258.54 `--jitless`, built from the tag (the pick)** | the exact version; one source for 4 hosts; the build args are under control | d8 is not node: another heap set-up, script form and microtask policy |

The pick (D via G):
- Build d8 13.8.258.54 with the official-like args (G: that the official canary builds use these args, PGO included). The lines are M, re-read:
  - pointer compression on;
  - the sandbox on. It follows the shared pointer-compression cage and the external code space (`BUILD.gn:595-596`, `:676-683`);
  - `v8_enable_builtins_optimization=true`. It is false outside a browser build (`gni/v8.gni:234-235`), and `BUILD.gn:721` needs it;
  - the builtins PGO profiles fetched (`checkout_v8_builtins_pgo_profiles`, `DEPS:44-45`). Then `BUILD.gn:734-740` picks the x64 profile on x64 and arm64. That needs pointer compression, the external code space and the sandbox (`:734-736`);
  - `v8_jitless=false`, the default (`BUILD.gn:449`). So d8 runs the runtime `--jitless` form, as node does (section 2). A `v8_jitless=true` d8 is a different comparator, and it is faster (G size).
- Use a checkout on a VM. The V8 clone stays read-only.
- The runners already take a d8 (M via G: `tools/bench/jetstream/run.mjs:8`, `tools/bench/cross/run.mjs:122`).

How node and d8 differ (M via G unless marked):

| item | node 24.22 `--jitless` | d8 13.8 official-like `--jitless` |
|---|---|---|
| pointer compression, sandbox | off | on |
| builtins PGO, jump tables | none (node v26 files; node 24 is G) | on (PGO with the args above) |
| jitless form | runtime flag (node v26 files; node 24 is G) | runtime flag (`v8_jitless=false`) |
| script form (Path B) | CommonJS wrapper | classic script |
| microtask policy | kExplicit | kAuto (`src/execution/microtask-queue.h:148`) |
| scavenge pause, local JSON.parse loop, Mac | 11.0-11.4 ms | not measured on 13.8. d8 15.8.24 gave 0.64-0.69 ms for the same 16 scavenges |

Run the 2x2 check before the gates switch (D via G):
```
                       node-like build                 official-like build
                       (no pointer compression)        (pointer compression, sandbox, PGO)
  V8 13.6.233.17       node 24.22 --jitless   (now)    d8 13.6.233.17 --jitless
  V8 13.8.258.54       d8 13.8 ptr-compr=false         d8 13.8.258.54 --jitless  (the pin)

  across a row   = shell and build effect
  down a column  = version effect (section 10)
```
- Run it on the VMs, on one host pair, over JetStream and Path B, with 3 repetitions.
- Report the two effects apart. G: if the row effect is large, ep9's ratios against the pin will drop on GC-heavy workloads for build reasons, not because of engine work.
- For T1 work, compare with `d8 13.8 --max-opt=1 --regexp-interpret-all` (M via G: `max_opt` at `flag-definitions.h:784-797`).

---

## 12. V8's JIT tiers in 13.8 (short)

None of the three JIT tiers runs under `--jitless` (M: `flag-definitions.h:848-854`, re-read). They matter only for ep9's T1 (H38).

| tier | how it compiles | starts at (M via G) |
|---|---|---|
| Sparkplug | one linear pass over the bytecode, no IR; most ops call a `_Baseline` built-in | at feedback-vector creation (8 x bytecode length of budget) |
| Maglev | an SSA graph from bytecode plus feedback; it speculates and can deopt | 400 x bytecode length |
| Turbofan / Turboshaft | the top tier | 3000 x bytecode length; OSR at 500 |

What T1 can take from Sparkplug (D via G):
1. Call, do not inline. Inline only register moves, jumps and Smi fast cases.
2. Keep the interpreter frame. H38 D1, D3 and D4 already do this.
3. Batch the publish. Sparkplug compiles in batches of 4 KB, so one write window covers many functions (this is G11).
4. Start early.
5. Use the same budget units as T0.
6. Measure against the right shell (section 11).

---

## 13. Open questions

Merged from the 7 notes. The tag says which note holds the detail.

**Measure first**
1. (G-Q1, A-Q1) Node 24's eval cache: 98 hits by the code, 100 measured, so 2 iterations are open.
   - R34 counted 100 hits in 119 later iterations of multi, at JetStream's 1 ms floor.
   - D: the 13.6 code gives at most 98 hits in 120. Texts 0-9 have one length and texts 10-19 another (M: `prepareForNextIteration` in the multi workload). A text over 16383 chars hashes to its length (M: `src/objects/string.h:520`, `src/strings/string-hasher-inl.h:90-98`). In 13.6 a dummy Number key matches any key with the same hash (M: 13.6.233.17 `compilation-cache-table.cc:160-166`), `FindEntry` returns the first match (M: 13.6.233.17 `src/objects/hash-table-inl.h:147-155`), and `PutEval` turns a found dummy into the real entry, then adds a new dummy (M: 13.6.233.17 `compilation-cache-table.cc:578-605`). So a later text of one length takes the dummy of an earlier one: 20 misses in cycle 1, 2 in cycle 2, then all hit. Table growth and dummy ageing can only add misses. All lines re-read.
   - 13.8 gives 100 hits. So 13.8 by itself moves multi only a little (section 10, D).
2. (G-Q4, F-Q7) The 2x2 split: how large is the build effect against the version effect, per workload?
3. (G-Q5, B-Q2) Does kAuto (d8) against kExplicit (node) move the doxbee pair? ep9's microtask checkpoint is 81.2% of doxbee-promise (M via G: PROGRESS 7.1).
4. (G-Q2) Do canary zips exist for 13.8.258.x on the 4 hosts? It was not checked: no network was allowed.
5. (E-Q1, D-Q1, F-Q4) Profiles for the 12 workloads below 1.0 that have none. Every size for them is G. The same round should read the V8 areas that no note covers: the JS call path, global loads, the arithmetic and compare fast paths, and the string built-ins (section 9.4).
6. (B-Q1, C-Q8, A-Q2, G-Q3) New profiles at m17-p7 or later of the doxbee pair, OfflineAssembler and multi. The R34 profiles predate PR #66.
7. (A-Q9) The A1-A3 sizes are D from Mac profiles with G inputs. A prototype run on the VM must confirm them before any gate claim.
8. (F-Q1, F-Q2) The minor/major GC split, promoted bytes, and page-fault zero fill against `fill_tlab`. F5 gives the first two.

**Owner calls**
9. (A-Q3) For A2: a patch to the parser crate for a preparse mode, or ep9's own preparser on top of `prescan`? This weighs upkeep against speed.
10. (A-Q6) Verifier trust for ep9's own units (A5, H02). Dropping depth layers (A8, H01 and H23). Feedback sharing on EVC hits (A3).
11. (D-Q4) Hash rule: may ep9 use a non-PRF keyed hash, or a length-only hash for very long strings, as V8 does (D11, H12)?
12. (C-Q10) Keep RX1 on its base after 13.8? D: the target is a speed bar, not a bytecode format, so the newer base is fine. This needs a product sign-off.
13. (G-Q8) Path B script form: should d8 run the files inside a function wrapper, or should node run them as classic scripts? Decide this before the pin goes live.

**Code questions**
14. (A-Q4) Does lazy compile lower the score of realm-script workloads (Babylon, cdjs, mobx-startup) by moving compile time into First?
15. (A-Q7) In 13.8 an eval hit reuses one JSFunction. What happens when the same eval runs again while its first call is still on the stack?
16. (B-Q5) Can value stores pop fuse 5 cheaply enough for B12?
17. (C-Q1, C-Q7) How many of regexp-octane's 241 programs are atoms by V8's rule? How many `replace` calls use a `$` template?
18. (C-Q9, D-Q9) Does ep9's minor GC move cells (C9)? Is the expected shape still valid after a GC between siblings (D6)?
19. (E-Q6) Does ep9's front end give private-name accesses a feedback slot (E8)?
20. (G-Q7) Which JetStream workloads use `o["lit"+x]` keys, `join` on numbers, and `match(/c/g)`? A census sizes G6, G7 and C8.
21. (F-Q6) Does `available_parallelism` see the 2-CPU pin on the VM?
22. (D-Q8) With `track_field_types` off under jitless, does V8's JSON.parse builder generalize fields more often?

---

## 14. Checks

- The V8 lines marked "M, re-read" were read again for this report. The commits in section 10 were checked to be in `13.6.233.17..13.8.258.54` with `git merge-base --is-ancestor` (M). Each subject line matched its row.
- The ep9 lines marked "M, re-read" were read again at `origin/m2/m16` (ba6461f5).
- The list geomean was computed again from the 34 PROGRESS 7.2 rows: 0.6136 (D), against 0.614 (M).
- The group bounds and every gain in section 9 were computed with a small script, from the factors in each row (D).
- One small fix to area F: its note cites `memory.rs:35` for `MAX_CACHED_FREE_PAGES`. Line 35 is the doc comment; the constant is at `:36` (M, re-read). The artifact copy keeps the note's text; this report cites `:36`.
- An adversarial check of this report gave 12 findings (R35-1 to R35-12), all text fixes; no lever rank or gain changed. The fixes are applied in place. Where a note copy has the same text, the copy has the fix too, inside single lines (see [artifacts/v8-13-8/README.md](artifacts/v8-13-8/README.md)).
- The area notes were copied with every local absolute path removed. The edits stay inside single lines, so the line numbers in each copy match its source note. See [artifacts/v8-13-8/README.md](artifacts/v8-13-8/README.md).
- Scan of the new files: no local absolute path and no email address. The dotted numbers are V8 version tags and spec section numbers, not addresses.
