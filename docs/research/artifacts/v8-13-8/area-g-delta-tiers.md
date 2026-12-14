# R35 area G: what V8 13.6 -> 13.8 changes for --jitless, the 13.8 comparator, and the JIT tiers

Key: g-delta-tiers. Request: "We will target to v8 13.8 soon, so we need to learn how they optimize
everything as well".

## 0. Read me first

### 0.1 Marks and cite form

- M = read in the named code line or file. It also covers a number printed by a named local run (0.3).
- D = derived; the text says how.
- G = guess.
- `v8/v8@13.8.258.54 <path>:<line>` is the V8 tag 13.8.258.54. `v8/v8@13.6.233.17 ...` is the old tag.
  `ep9@origin/m2/m16 <path>:<line>` is ep9 at head ba6461f5.
- Short cites, to keep the tables readable:
  - A bare `:<line>` is the file of the last full cite.
  - A bare path that starts with `src/`, `BUILD.gn` or `DEPS` is `v8/v8@13.8.258.54`, unless the text names 13.6.233.17.
  - A bare path that starts with `crates/`, `docs/`, `tools/`, `scripts/` or `third_party/` is `ep9@origin/m2/m16`.
  - The node files (`tools/v8_gypfiles/...`, `src/node.h`) are said to be node files where they are cited. They come from the local node clone at v26.14.0.
- PROGRESS = data pack 1 `PROGRESS.md` (local, not in the repo). R34 =
  `ep9@origin/m2/m16 docs/research/34-jetstream-why.md`.
- Commit ids are short ids from `git log --oneline 13.6.233.17..13.8.258.54` in the local V8 clone (M).

### 0.2 Short answer

```
 V8 13.6.233.17 (node 24.22 --jitless)  --->  V8 13.8.258.54 --jitless
   1019 commits in the range (whole tree; 635 touch the areas read); the 13 techniques of section 1 can move --jitless times

   biggest for ep9's JetStream ratio (D/G):
     json-stringify-inspector   the JSON.stringify fast path is ON by default in 13.8
                                (it was OFF in 13.6). Local loop: 1.55x-2.8x faster (M, 0.3)
     code load                  eval cache: kept on the 1st compile, and the JSFunction is reused
     JSON / number text         Dragonbox digits, split number->string caches
   no effect under --jitless:   context cells, additive-safe-int feedback (both turned off by jitless)

 Comparator: no node release ships V8 13.8 (M/D).
   -> pin d8 13.8.258.54 --jitless, built from the tag on all 4 hosts (D, 1.14)
   -> d8 and node do NOT measure the same (other build flags, other heap, other script form).
      Before the switch, run a 2x2 check: version effect vs shell/build effect (1.14)
```

### 0.3 Local runs used here (Mac, light)

Two small loops ran on the Mac with the pinned shells. They used no cargo and no VM. The 1-minute load
average was 71-75, so the numbers are noisy.

- Shells:
  - node 24.22.0 (local file `third_party/shells/versions.txt:2` in the ep9 working tree, made by `scripts/sync-shells.sh`, not in git; V8 13.6.233.17-node.57);
  - d8 15.8.24 (`versions.txt:3`, from the canary zip).
- Loop 1 (JSON.stringify):
  - Script: the JetStream file `SeaMonster/inspector-json-payload.js`, then 60 timed calls of `JSON.stringify(obj)` with `performance.now()`.
  - Output: a string of 7,333,850 chars.
- Loop 2 (JSON.parse): 40 timed calls of `JSON.parse(text)` on that string.
- Times are in ms per call, from 3 runs. "median" is the median of the calls in one run.

| Run | min | median | max | Mark |
|---|---|---|---|---|
| node 24 --jitless, stringify | 7.20-7.32 | 16.50-16.88 | 54.6-65.9 | M |
| node 24 --jitless --json-stringify-fast-path, stringify | 4.62-4.70 | 5.89-5.97 | 48.2-64.0 | M |
| d8 15.8.24 --jitless, stringify | 3.21-3.26 | 3.35-3.36 | 4.04-10.24 | M |
| node 24 --jitless, parse | 9.88-10.15 | 21.62-27.84 | 66.5-70.2 | M |
| d8 15.8.24 --jitless, parse | 7.43-7.54 | 7.67-7.75 | 9.6-10.8 | M |
| `--trace-gc`, parse loop: scavenge pause | node 11.0-11.4 ms each | d8 0.64-0.69 ms each | both 16 scavenges | M |

What the numbers say:
- D: on the same V8 13.6 code, the flag flip alone makes JSON.stringify 1.55x faster on the min (7.26 / 4.67) and 2.8x faster on the median (16.7 / 5.95).
- D: d8 15.8 is a later version and another build, so the d8 rows mix the version effect and the build effect. Section 1.14 explains how to separate them.

### 0.4 Commit counts, 13.6.233.17..13.8.258.54 (M: `git log --oneline ... -- <path> | wc -l`)

Notes on the range:
- The merge base f6be4827 (2025-03-31) is the 13.6 branch point. 13.6.233.17 adds 34 commits that exist only on its branch.
- 13.8.258 (61ddd471, 2025-05-25) is the 13.8 branch point.
- From 13.8.258 to 13.8.258.54 there are 109 commits: 54 version bumps, 2 infra changes, and 53 security or correctness merges and fixes, by their titles (M; counts fixed in the R35 check round). I found none that is a speed change (D: titles read).

| Area | Commits | Diff (files, +, -) | Commits picked for speed (read) |
|---|---|---|---|
| src/builtins | 98 | 76, +3215, -2460 | 3496d22e9d (Array.join numbers), 52c6287478 (StringCompare two-byte), 652630a1a3 (compare vs undefined), 36ababe3ce (arm64 jump tables) |
| src/json | 22 | 3, +454, -182 | 109a22dfaf (stringify fast path on), 147949a03e, a8004a053f, e7ea770506 (parse key match; reland of 58c8508f30), fixes ec978faad8, 7a68d07949, 1edbb498bd |
| src/regexp | 8 | 31, +417, -372 | 6d1d11242b (fewer pushes on success); df20105ccf, 6bb32bd2c1, 0dd2318b52 are clean-ups |
| src/objects | 135 | 177, +6343, -20773 (most of the deletions: a stub removal) | a8004a053f (DescriptorArray flags), 1f0d96e887 (non-existent load handler cache), 20abf8cf44 (big literals stay dictionary) |
| src/heap | 128 | 107, +3006, -2502 | e586dba8a5, 744a6d6b23 (GC tuning; small) |
| src/interpreter | 17 | 10, +318, -162 | 3505cd6fac + ac994f4438 (key concat cache); context cells 47d530ca25, 38539e04a7, b592a780a0 (off under jitless) |
| src/parsing | 11 | 7, +119, -47 | e186919ae3 (fold `x+"a"+"b"`); 0794979a26, de8fd54e0b (scope and eval resolution) |
| src/codegen/compilation-cache* | 5 | 2, +55, -75 | bada662c1a, c75955ebb3 (revert), 0eb835447d (reland), 005d23fe59, ee5e4b792d |
| also read: runtime 60, ic 23, numbers 2, strings 5, baseline 8, maglev 82, compiler 217, flags 68, execution 69, init 23, snapshot 19, codegen 105, base 23, utils 7, zone 5 | 635 over the paths read; 1019 in the whole tree (M; fixed in the R35 check round) | | afb4ab89ec (Dragonbox), db1cbfa124 + 2a54b9e2bb (number caches), 3ab3c926f6 (0..99 strings), e24d33c2bb, 1cb68a06f8 (regexp atom SIMD; reland of 36f07e9a04), 2c25dcb282 |

## 1. V8 13.8 techniques in area G

How V8 runs these under --jitless (M):
- `--jitless` turns off Turbofan, Sparkplug and Maglev, and forces the regexp interpreter (`v8/v8@13.8.258.54 src/flags/flag-definitions.h:847-857`).
- Built-ins (CPP, TFJ, Torque) and runtime C++ are machine code made when V8 is built, and they stay on.
- So every technique in this section that lives in a built-in, the runtime, the parser or a bytecode handler also works under --jitless, unless a flag line turns it off.

### T1. JSON.stringify fast path, on by default, with the "JSON fast" state kept per DescriptorArray

- **What it does.** A second serializer, FastJsonStringifier, runs first and writes into a malloc buffer while no GC can run:
  - it runs under `DisallowGarbageCollection` (`v8/v8@13.8.258.54 src/json/json-stringifier.cc:3498-3500`, M);
  - the buffer is in segments of 2 KB to 32 KB (`json-stringifier.cc:1804-1873`, M);
  - if it meets something it cannot handle, it returns SLOW_PATH and the old JsonStringifier starts again from the top (`:3555-3561`, M; the comment says "Resume instead of restarting" is a TODO).
- **Where.**
  - `CanUseFastStringifier` (`json-stringifier.cc:3491-3496`, M): the flag is on, the replacer is undefined and the gap is undefined.
  - `CanFastSerializeJSObjectFastPath` (`:2333-2349`, M).
  - `SerializeJSObject` (`:2741`), which switches on `descriptors->fast_iterable()` to choose `ResumeJSObject<kJsonFast>` or `<kJsonSlow>` (`:3211`, `:3219`, M).
  - The state is defined at `v8/v8@13.8.258.54 src/objects/descriptor-array.h:64-75` (M). `kJsonFast` means:
    - no symbol key;
    - all keys enumerable;
    - all keys one-byte with no char that needs an escape;
    - all properties in fields.
- **Fast-path conditions (all M, `json-stringifier.cc:2333-2349`, `:3130-3159`).** The path skips the toJSON Get only if all of these hold:
  - the map is not a custom-elements receiver map;
  - the object has fast properties;
  - the elements are empty (or the empty slow dictionary);
  - `!map->may_have_interesting_properties()`;
  - the proto is the initial Object.prototype or Array.prototype;
  - the initial prototype maps themselves have no interesting properties (`:3146-3150`).
- **The kJsonFast loop (`:2837-2876`, M).** It skips the symbol, DontEnum and in-field checks, and it writes each key with no escape scan.
- **Learning the state (M).**
  - The first walk of a `kUnknown` array sets `kJsonFast` when it got through all descriptors (`:2915`).
  - A non-field or odd property sets `kJsonSlow` (`:2791-2845`).
  - The state lives on the DescriptorArray, so all objects of the shape, in all later calls, share it.
- **Slow path avoided.** For every object: the `Get(obj, "toJSON")` lookup and the `EnumerableOwnProperties` key list. For every key: the escape scan. There is also no handle per value.
- **Numbers.** `SerializeSmi` uses `IntToStringView` (`:2358`). `SerializeDouble` uses `DoubleToStringView` (`:2370-2380`), which is Dragonbox in 13.8 (T3). Both are M.
- **--jitless: yes.** `JsonStringify` is a CPP built-in (`v8/v8@13.8.258.54 src/builtins/builtins-definitions.h:753`, M), and no jitless line touches `json_stringify_fast_path` (`flag-definitions.h:843-857`, M).
- **What changed between the tags.**
  - 109a22dfaf flips `json_stringify_fast_path` from false (`v8/v8@13.6.233.17 src/flags/flag-definitions.h:758`, M) to true (`v8/v8@13.8.258.54 src/flags/flag-definitions.h:755`, M).
  - 147949a03e moves the per-call `map_cache_` hash map of 13.6 into the shared DescriptorArray state. a8004a053f adds the flags field.
  - The SIMD escape check (`json-stringifier.cc:3371-3389`) and the segmented buffer were already in 13.6 (M: the same code at `v8/v8@13.6.233.17 src/json/json-stringifier.cc:3347`). So the 13.8 delta is: on by default, the shared state, and Dragonbox (D).
  - Local node 24.22 confirms the default: `--no-json-stringify-fast-path` (M: `node --v8-options`).
  - The V8 blog (secondary source) says the work is "available in V8 starting with version 13.8" and "more than 2x" on JetStream2 json-stringify-inspector. The local loop gives 1.55x-2.8x for the flag alone (0.3, D).

### T2. JSON.parse: match the expected key against the shape before scanning

- **What it does.** When the parser already has a target map (from the object before it), it reads the next key of that map's DescriptorArray. If the state is `kJsonFast`, it compares the raw bytes at the cursor with that key using memcmp and checks for the closing quote. A hit skips the key scan, the escape check and the string-table lookup.
- **Where.** `FastKeyMatch` (`v8/v8@13.8.258.54 src/json/json-parser.cc:1489-1493`, M); the kJsonFast branch (`:1559-1575`, M); the parser learns the state at `:1664` and switches on it at `:1705-1707` (M).
- **Conditions.** A feedback map exists, its descriptors are `kJsonFast`, and the key length is below the remaining input (M, `:1489-1493`). A miss falls back to the normal key scan and a map transition.
- **--jitless: yes.** `JsonParse` is a CPP built-in (`builtins-definitions.h:752`, M).
- **Changed.** e7ea770506 (a reland of 58c8508f30) adds it. `json-parser.cc` is +277 -42 between the tags (M: diff --numstat).

### T3. Dragonbox for double -> shortest text

- **What it does.** Dragonbox replaces the old shortest-digits code in `DoubleToStringView` (`v8/v8@13.8.258.54 src/numbers/conversions.cc:26`, `:1131`, `:1146`; the call is `dragonbox::to_decimal`, M).
  - In 13.6 the shortest mode was `FastDtoa` (Grisu). When that failed, it fell back to `BignumDtoa` (`v8/v8@13.6.233.17 src/base/numbers/dtoa.cc:58-77`, M).
- **Conditions.** Any finite non-integer double, used by Number.prototype.toString, string concat and JSON. Fixed-digit forms (toFixed) keep the old code; the commit says "dragonbox doesn't support Fixed conversion" (M: afb4ab89ec message).
- **Slow path avoided.** The bignum fallback (M, above). `conversions.cc` is +218 -28 between the tags (M: diff --numstat).
- **--jitless: yes** (runtime C++).
- **Changed.** afb4ab89ec.

### T4. Number -> string caches: split, larger, raw keys; fixed strings for 0..99

- **What it does.**
  - db1cbfa124 splits the one NumberToString cache into a Smi cache and a double cache: `smi_string_cache_size` 8192 and `double_string_cache_size` 4096 (`v8/v8@13.8.258.54 src/flags/flag-definitions.h:761-762`, M). The class is at `src/heap/number-string-cache.h:20`, `:31`, `:74`, `:86` (M).
  - 2a54b9e2bb keys the double cache on the raw bits.
  - 3ab3c926f6 adds a read-only table of the strings "0".."99" (`src/roots/roots.h:250` `preallocated_number_string_table`, M).
  - e24d33c2bb loads one-char strings from read-only roots.
- **13.6 for compare.** One cache that grows to at most `0x4000` entries, from `max_semi_space_size_ / 512` (`v8/v8@13.6.233.17 src/heap/heap-inl.h:397-407`, M).
- **--jitless: yes.**

### T5. Eval cache: keep on the first compile, and reuse the JSFunction

- **13.6 (M, `v8/v8@13.6.233.17 src/objects/compilation-cache-table.cc:566-608` and `:160-178`).**
  - The 1st eval of a text puts only a dummy entry: the hash as a Number key.
  - The 2nd eval finds the dummy (`IsMatch` compares the hash, `:162-165`). `LookupEval` returns empty because the key is not a FixedArray (`:479`), so it compiles again, and `PutEval` now writes the real entry.
  - Hits start at the 3rd eval of the same text. A text that finds the dummy of another text with the same hash is stored at its 1st put (R35 check round).
- **13.8 (M).**
  - 0eb835447d drops the delay: `PutEval` stores on the 1st compile (`v8/v8@13.8.258.54 src/objects/compilation-cache-table.cc:536`).
  - ee5e4b792d stores the JSFunction. A hit with `has_js_function()` (`src/codegen/compiler.cc:3294`) reuses it with the new context instead of making a new closure (`compiler.cc:3269` GetFunctionFromEval, `:3292` LookupEval, `:3392` UpdateEval, `:3404` PutEval).
  - 005d23fe59 adds the explicit per-native-context feedback cell update.
- **D for multi-inspector-code-load.** The workload runs 120 iterations over 20 texts (index `(i+1) % 20`):
  - 13.6 code: texts 0-9 share one length, so one hash, and texts 10-19 another. A later text takes the dummy of an earlier one, so 22 misses and 98 hits (D; fixed in the R35 check round);
  - 13.8 code: 20 misses and 100 hits.
  - R34 measured 100 hits in 119 later iterations on node 24: 2 more than the 13.6 code read gives (open question Q1).
- **--jitless: yes.** `compilation_cache` is on (`flag-definitions.h:2643`, M) and no jitless line touches it (`:843-857`, M).

### T6. Property keys made by `"literal" + x`: a per-site cache of the internalized key

- **What it does.** For `o["foo" + x]`, the bytecode generator emits the new bytecode `Add_LhsIsStringConstant_Internalize` (`v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:7563`, M).
  - The handler (`src/ic/binary-op-assembler.cc:357` `Generate_AddLhsIsStringConstantInternalizeWithFeedback`, M) checks that the right side is an internalized string.
  - It then looks up the result in a small per-site dictionary held in a feedback slot.
  - On a hit there is no concat and no string-table lookup. The miss path is `Runtime_StringAdd_LhsIsStringConstant_Internalize` (`src/runtime/runtime-strings.cc:167-189`, M).
- **--jitless: yes.** It is a bytecode handler. `cache_property_key_string_adds` is true (`flag-definitions.h:758`, M), and no jitless line touches it.
- **Changed.** 3505cd6fac + ac994f4438. The flag does not exist in 13.6 (M: not in node 24.22 `--v8-options`). It is on in node 26 (14.6) (M).

### T7. Array.prototype.join for Smi and double arrays

- **What it does.** `FastArrayJoin` (`v8/v8@13.8.258.54 src/builtins/array-join.tq:321`, M) handles packed and holey Smi and double arrays (`:756-778`, M). It writes the digits straight into the result with `Float64ToString` and makes no HeapNumber.
- **Conditions.** `CastFastJSArrayForRead` succeeds and the elements kind is Smi or double (M, `:757-778`). Other kinds fall through to the 13.6 join buffer, which already loads by elements kind (M: `v8/v8@13.6.233.17 src/builtins/array-join.tq:18-45`).
- **--jitless: yes** (Torque built-in). **Changed:** 3496d22e9d.

### T8. RegExp: SIMD count for a global one-char atom

- **What it does.** `str.match(/c/g)` with an ATOM regexp calls `Runtime_RegExpMatchGlobalAtom` (`v8/v8@13.8.258.54 src/builtins/regexp-match.tq:67`; `src/runtime/runtime-regexp.cc:2358`, M). For a one-char pattern, `RegExpMatchGlobalAtom_OneCharPattern` (`runtime-regexp.cc:2165-2316`, M) compares 16 or more chars at a time with a portable SIMD library and counts the matches per lane.
- **--jitless: yes.** It is runtime C++ and does not run the regexp engine.
- **Changed:** 1cb68a06f8 (a reland of 36f07e9a04).

### T9. RegExp compiler: no pushes on the success path

- **What it does.** 6d1d11242b changes `Trace::Flush` so that a flush to success skips the deferred pushes and position updates.
- It lives in `src/regexp/regexp-compiler.cc` (+164 -162 between the tags, M: diff --numstat), which feeds both back ends. So the bytecode back end gets it too (D).
- **--jitless: yes.** Under jitless the regexp code is bytecode:
  - `IrRegExpData::ShouldProduceBytecode` returns true when `regexp_interpret_all` is on (`v8/v8@13.8.258.54 src/objects/js-regexp.cc:417-419`, M);
  - jitless implies that flag (`flag-definitions.h:847`, M);
  - the native path has `DCHECK(!v8_flags.jitless)` (`src/regexp/regexp.cc:1010`), and the bytecode path uses `RegExpBytecodeGenerator` (`:1054`, M).
- Size: G small.

### T10. IC: handlers for "property does not exist" cached on the prototype

- **What it does.** 1f0d96e887 caches load-non-existent handlers in PrototypeInfo (`v8/v8@13.8.258.54 src/objects/prototype-info.tq:38` `cached_handler`; the kinds at `src/objects/prototype-info.h:28-29`, M).
- **Gain.** A miss on a new map with the same prototype reuses the handler instead of building one (D from the title and files).
- **--jitless: yes** (IC runtime and the IC built-ins). Size: G small.

### T11. Jump tables in built-ins and bytecode handlers on arm64

- **What it does.** 36ababe3ce turns `v8_enable_builtin_jump_table_switch` on for arm64, as well as x64 (`v8/v8@13.8.258.54 BUILD.gn:462-464`; the define is at `:1441-1442`, M). Bytecode handlers also get switch jump tables.
- **--jitless: yes.** It is a build-time code form of the embedded handlers.
- **Size:** G small. It matters only on the Mac and the arm64 VM.
- **Node:** no such define in node's own V8 build files (M: grep of `tools/v8_gypfiles` at node v26.14.0 finds no `jump_table`; node 24 G the same).

### T12. Parser: fold `expr + "a" + "b"` into `expr + "ab"`

- **What it does.** e186919ae3 adds the right-hand string fold next to `ShortcutLiteralBinaryExpression` (`v8/v8@13.8.258.54 src/parsing/parser.cc:243`, `:401`, M).
- **--jitless: yes** (it happens at parse time). Size: G tiny (less bytecode and fewer concats).

### T13. Small built-in and IC items (yes under --jitless; size G small)

| Commit | What it does |
|---|---|
| 52c6287478 | StringCompare: a fast path for two SeqTwoByte strings |
| 652630a1a3 | Relational compare: an early exit against undefined |
| 2c25dcb282 | LoadIC: handles elements-kind transitions |
| 20abf8cf44 | Very large object literals stay dictionary mode (`src/runtime/runtime-literals.cc`) |

### No effect under --jitless (M)

These were also read and were left out, for the reasons below:

- **Context cells** (47d530ca25, 38539e04a7, b592a780a0; flags `script_context_cells` :738 and `function_context_cells` :742).
  - Jitless turns both off (`flag-definitions.h:844-845`).
  - When they are off, scopes have no cells (`src/ast/scopes.cc:391-392`).
  - The renamed `*NoCell` bytecodes are the old forms (M: the bytecodes.h diff).
- **`additive_safe_int_feedback`** is off by default, and jitless turns it off as well (`:723`, 8705b85769).
- **`managed_zone_memory`** (277d16f12e) is off.
- **`gc_speed_uses_counters`** was turned on and then reverted.
- **Heap tuning.**
  - e586dba8a5 turns `--zero-unused-memory` on, but only for memory-reducing GCs.
  - 744a6d6b23 grows new space lazily.
  - Both are G small for these timed loops.

### 1.14 The comparator pin for "target V8 13.8"

**(a) No node release ships V8 13.8 (D from M).**
- Local binaries, from `process.versions.v8`:
  - node 24.11.1: 13.6.233.10-node.28;
  - node 24.22.0: 13.6.233.17-node.57 (the local `third_party/shells/versions.txt:2`, not in git);
  - node 24.22.2: 13.6.233.17-node.63;
  - node 26.9.0 and 26.13.0: 14.6.202.34.
- The local node clone (v26.14.0 only) has `deps/v8` 14.6.202.34 (M).
- Node 25 is not installed. It ships 14.1 (M, R35 check round: node v26.14.0 `doc/changelogs/CHANGELOG_V25.md:1366`).
- So 13.8 falls between node 24 and node 25. It ships in the browser release 138 (per the V8 blog, secondary source).

**(b) How to get a 13.8 --jitless shell.**

| Host | Prebuilt canary zip | Build d8 from the tag 13.8.258.54 |
|---|---|---|
| macOS arm64 | `v8-mac-arm64-rel-<ver>.zip`. The installer in `third_party/shells.toml [d8]` already fetches this form (G: a 13.8.258 zip exists) | yes (G: one-time toolchain setup) |
| Linux x64 | `v8-linux64-rel-<ver>.zip` (G: exists) | yes, on the x64 VM |
| Linux arm64 | The installer has no linux-arm64 entry (M: `ep9@origin/m2/m16 docs/measurements/2026-10-20-reference-shells.md:22`). But the bucket's `rel-latest.json` lists linux-arm64 (M: same file `:21`), so a direct URL can work (G: 13.8.258 exists) | yes, native on the arm64 VM |
| Windows x64 | `v8-win64-rel-<ver>.zip` (G: exists) | yes (G: the hardest host) |

- The URL form is `<canary bucket>/official/canary/v8-<os>-rel-<version>.zip`. M: the local, not-in-git file `predict-url.js:19-22` of the shell installer, in the local install made by `scripts/sync-shells.sh`.
- G: the canary bucket holds main-branch versions only. So 13.8.258, the branch point, may be there, and 13.8.258.54 (a branch patch) likely is not.
- D: 13.8.258 has the same speed code as .54. The 109 commits after it are version bumps, infra changes, and security and correctness merges (0.4).

**(c) Decision (D).**
- Pin = d8 13.8.258.54 `--jitless`, built from the tag on all 4 hosts with the official-like args (G: that official builds use them):
  - pointer compression on;
  - sandbox on (`v8/v8@13.8.258.54 BUILD.gn:595-596`, `:676-683`: it follows the shared pointer-compression cage and the external code space);
  - builtins PGO: `v8_enable_builtins_optimization=true` (false outside a browser build, `gni/v8.gni:234-235`; `BUILD.gn:721` needs it), and the profiles fetched (`DEPS:44-45` `checkout_v8_builtins_pgo_profiles` is False by default, so set it); `BUILD.gn:734-740` then uses the x64 profile on x64 and arm64.
- The build needs its own checkout on a VM. The local clone stays read-only.
- The prebuilt 13.8.258 zip, if it exists, is a fast cross-check on 3 hosts.
- Why a build:
  - one source for 4 hosts, including linux-arm64;
  - the exact version the owner named;
  - control of the build args for the 2x2 check below.
- The existing runners already take a d8:
  - JetStream: `ep9@origin/m2/m16 tools/bench/jetstream/run.mjs:8`, `:85`, `:103` (cli.js on d8);
  - cross: `tools/bench/cross/run.mjs:122` `d8-jitless`;
  - memory: `tools/bench/cross/mem.mjs:80`, `:88` (M).

**(d) d8 --jitless and node --jitless do not measure the same (D).**

| Item | node 24.22 --jitless | d8 13.8 (official-like) --jitless | Mark |
|---|---|---|---|
| V8 code | 13.6.233.17 (+ node patches) | 13.8.258.54 | M |
| Pointer compression and sandbox | off (`process.config.variables` 0 and 0, local run) | on | M |
| Builtins PGO and builtin reordering | node's mksnapshot gets no profile input (`tools/v8_gypfiles/v8.gyp:420-432` at node v26.14.0; node 24 G the same) | on when the profiles are present and `v8_enable_builtins_optimization` is true (`BUILD.gn:216`, `:707-745`; `gni/v8.gni:234-235`) | M / G |
| Builtin jump tables | no define in node's build files (node v26) | on for x64 and arm64 (`BUILD.gn:462-464`) | M |
| Path B script form | CommonJS wrapper: top-level names are function locals (harness.md) | classic script: top-level names are globals | M; time effect G |
| JetStream host | `node-host.mjs` + `vm.createContext(DONT_CONTEXTIFY)` | `cli.js` + Realms | M (`docs/measurements/2026-10-20-jetstream-maxopt.md:21`, `:125`) |
| Microtask policy | kExplicit (node v26 `src/node.h:437`) | kAuto (`v8/v8@13.8.258.54 src/execution/microtask-queue.h:148`; d8 sets none) | M; doxbee effect G |
| Heap set-up | node defaults | `ConfigureDefaults` (`src/d8/d8.cc:6662-6664`) | M; GC effect G |
| Start-up | 15.12 ms (`-e 0`, PROGRESS 7) | lower (G) | netted out (Path B) or not timed (JetStream) |
| Flags that --jitless changes | the V8 list (`flag-definitions.h:843-857`); 14 flags differ in node 24 (local `--print-flag-values` diff, 28 lines) | the same V8 list | M |

Past checks, both M:
- The JetStream list ratio from node-host vs d8 cli.js differed by 0.01 (M7) and 0.03 (M2), with per-workload Pearson r = 0.72 (`docs/measurements/2026-10-20-jetstream-maxopt.md:134-135`).
- The v8-v7 smoke run gave 6088 (node) and 6046 (d8 15.8) (`reference-shells.md:51-52`).

But on allocation-heavy code the GC differs a lot:
- In the 0.3 parse loop, node's scavenge pauses are 11 ms and d8's are 0.7 ms, for the same 16 scavenges (M).
- The median per call differs about 3x (D: 22.9 / 7.7), while the min differs 1.3x (D: 10.0 / 7.5).
- G: most of this is pointer compression (objects half the size, so less to copy), not the V8 version.

**(e) The 2x2 check, run before the gates switch (D):**

```
                       node-like build                 official-like build
                       (no pointer compression)        (pointer compression, sandbox, PGO)
  V8 13.6.233.17       node 24.22 --jitless   (now)    d8 13.6.233.17 --jitless
  V8 13.8.258.54       d8 13.8 ptr-compr=false         d8 13.8.258.54 --jitless  (the pin)

  across a row   = shell and build effect
  down a column  = version effect (the section 1 techniques)
```

- `v8_enable_pointer_compression=false` also turns off the sandbox (`BUILD.gn:595-596`, `:676-683`) and the PGO profile (`:735-745`). So the left column is node-like. The node wrapper and microtask policy remain different.
- Run it on the VMs on one host pair, over JetStream and Path B, with 3 repetitions.
- G: if the row effect is large, ep9's ratios against the pin will drop on GC-heavy workloads for build reasons, not for engine work. Report the two effects apart.

**(f) For T1 work later (D).**
- `d8 13.8 --max-opt=1 --regexp-interpret-all` runs Ignition plus Sparkplug, with the regexp interpreter as under jitless.
- M: `max_opt` 1 turns off Maglev and Turbofan (`flag-definitions.h:784-797`).
- Only jitless forces the regexp interpreter (`:847`), so the extra flag is needed.

### 1.15 V8's JIT tiers in 13.8 (short note)

| Tier | How it compiles | Compile cost | Gain (V8 blog, secondary) | When it starts (M) |
|---|---|---|---|---|
| Ignition | bytecode from the AST, lazy per function (`lazy`, `flag-definitions.h:2612`) | parse plus bytecode generation | the base | first call; the feedback vector comes after a budget of bytecode length x 8 (`src/execution/tiering-manager.cc:228-237`; flag `:984`) |
| Sparkplug | one linear pass over the bytecode, no IR (`src/baseline/baseline-compiler.cc:305-332`); nearly every op is a call to a `_Baseline` built-in (`:727-729`, `:946-950`, `:1074-1077`) | lowest. Buffer estimate 7 bytes of code per bytecode byte on x64 and arm64 (`:263-268`, `:357-358`, an upper-bound guess in the code) | JetStream "+45%" over Ignition and "+8%" when Turbofan is also on; Speedometer "41%" and "22%" | when the feedback vector is made (`tiering-manager.cc:565-603`), queued in batches of 4 KB of bytecode (`flag-definitions.h:1151`; `src/baseline/baseline-batch-compiler.cc:259`, `:337-366`) |
| Maglev | SSA graph from bytecode + feedback; speculates, can deopt | "roughly 10x slower than Sparkplug, and 10x faster than TurboFan" | energy: JetStream -3.5%, Speedometer -10% | budget 400 x bytecode length (`flag-definitions.h:992`; `tiering-manager.cc:180-223`) |
| Turbofan / Turboshaft | Turbofan front end, Turboshaft back end on (`flag-definitions.h:1246`, `:1552`; `turbolev` off `:1597`) | the highest | Turbofan "4.35x" on JetStream over Ignition; Speedometer "over 1.5x" | budget 3000 x bytecode length (`:1007`); OSR at 500 (`:1009`) |

None of the three JIT tiers runs under --jitless (M: `flag-definitions.h:848-857`).

What ep9's T1 (H38) can take from Sparkplug:

1. **Call, do not inline.**
   - Sparkplug's gain comes from removing dispatch and operand decode. Its code for an op is a load of the operands into fixed registers and a call to the same IC built-in the interpreter uses, in a `_Baseline` form that reads the feedback from the frame (M: 74 `_Baseline` lines in `builtins-definitions.h`).
   - H38 D2 (RuntimeTable calls) fits this.
   - D: T1 v1 should inline only register moves, jumps and Smi fast cases, and call the T0 IC paths for the rest.
2. **Keep the interpreter frame.**
   - The Sparkplug frame is the interpreter frame. The bytecode-offset slot holds the feedback cell, because baseline code does not keep a live offset. A pc <-> offset table is built in the same pass (`src/execution/frame-constants.h:735-786`; `baseline-compiler.cc:464`, `:342`, M).
   - H38 D1, D3 and D4 already copy this: a shared frame, the FEEDBACK cell, a site table, and no stack maps (M: `ep9@origin/m2/m16 docs/adr/H38-baseline-tier-t1.md:49-52`).
   - D: H38 D3 keeps the vector in a pinned register (x27/r14). That is one load fewer per IC than a reload from the frame, if the register is callee-saved across RuntimeTable calls (G).
3. **Batch the publish.**
   - Sparkplug compiles a batch when 4 KB of bytecode is queued, so one W^X switch and one icache flush cover many functions.
   - On macOS arm64 without per-thread JIT write protect, concurrent Sparkplug is fixed off (`flag-definitions.h:1123-1128`, M).
   - H38 D6 opens one write window per object (M: `ep9@origin/m2/m16 docs/adr/H38-baseline-tier-t1.md:54`). This is the one real lever (L11).
4. **Start early.** Sparkplug starts at feedback-vector creation (8 x bytecode length of budget), because a linear compile is cheap. H38 D8 already samples at `VectorMade` (M: `ep9@origin/m2/m16 docs/adr/H38-baseline-tier-t1.md:56`).
5. **Use distance-weighted budgets.** JumpLoop charges the jump distance, and Return charges the offset plus the size (`baseline-compiler.cc:2036-2110`, `:2299-2306`, `:581-595`, M). G: T1 should charge the same units as T0, so tier-up points do not move.
6. **Compare against the right shell.** Measure T1 against `d8 13.8 --max-opt=1 --regexp-interpret-all` (1.14 f). Do not compare it against full V8 or jitless V8.

## 2. ep9 now (the same work, what it lacks, the measured cost)

| V8 technique | ep9 code that does the same work | What it lacks | Measured cost |
|---|---|---|---|
| T1 stringify | JSON-STRINGIFY-FAST: `json_members` walks a fast shape's own data properties (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/json.rs:116-170`; not for a dictionary shape, `:131`; 2 polls per key, `:139`, `:154`). The caller is `serialize_object` (`crates/ep9_builtins/src/json/stringify.rs:435`, `:456`); the fallback is `enumerable_own_keys` (`:466`) | (1) No per-shape "JSON fast" state: each object re-checks its shape, and each key is quoted with a SIMD scan every time. (2) The toJSON Get runs for every object value: `cx.get_v(value, state.to_json)` (`stringify.rs:268`). No fuse or shape bit says "no toJSON on the chain" (M: no `toJSON` in `fuse.rs` or `shape.rs`; static fuses `fuse.rs:200-212`) | Before JSF: the Get with the toJSON lookup was 29.0% (145.5 ms of 501.0 ms), quote 12.4%, numbers to text 6.1% (PROGRESS:650, :653, :655). After JSF: 228.5 ms per run (PROGRESS:668). JetStream m17-p7: 0.644 of V8 jitless (PROGRESS:743) |
| T2 parse | JSON-PARSE-FAST: a key cache of 64 keys of at most 24 units, from the 33rd key on; `Cx::json_member` does the shape transition, then the field store (`crates/ep9_builtins/src/json/parse/fast.rs:8-12`) | No "next expected key" from the target shape; each key goes through a cache probe | json-parse-inspector 0.988 (PROGRESS:742) |
| T3 digits | `number_to_ascii`: integers below 2^31 go fast (`crates/ep9_vm/src/numconv.rs:123-125`); others use `core::fmt` `{:e}` and then reparse plus the even-tie step (`:134`); the doc row says a Dragonbox crate is planned (`:5`) | the planned shortest-digits crate | numbers to text 6.1% of JSON.stringify before JSF (PROGRESS:655) |
| T4 caches | one number cache of 1024 entries keyed by f64 bits (`crates/ep9_vm/src/atoms.rs:127`), emptied at every GC (`:305-306`); `index_key`: one char below 10, else `intern_latin1` (`crates/ep9_vm/src/key.rs:81-94`) | No permanent atoms for 10..99; the cache is cleared by every GC | none measured |
| T5 eval cache | EVAL-LAZY-CACHE: kept on the 1st compile, like 13.8 (`crates/ep9_vm/src/eval_cache.rs:1-17`); 64 entries, 64 MiB (`:75`, `:79`); in m17-p7 (PROGRESS:592-593) | A hit loads a copy as a new LoadedUnit: new FunctionInfos, new feedback, new template sites (`eval_cache.rs:12-14`, `:36-41`). So every hit runs the eval code with cold ICs, and the load work repeats. A miss still compiles every function eagerly (R34 row C) | Before EVC, the eval compile was 94.5% (multi, first) and 84.4% (octane) of the wall time (PROGRESS:623-624). At m17-p7: multi 0.091, first 0.088, octane-code-load 0.276 (PROGRESS:746, :762, :754). No ep9 profile after EVC (Q3) |
| T6 key concat | `to_property_key` atomizes a non-atom string at each access: flatten, hash, probe; a found atom makes the string a THIN forwarder (`crates/ep9_vm/src/key.rs:58-62`; `crates/ep9_vm/src/atoms.rs:357-376`) | `"a"+x` makes a new string each time, so each access pays flatten + hash + probe; there is no per-site cache | none measured |
| T7 join | `array_join`: for each index, a `get_keyed` with a number key, `to_string`, then a concat (`crates/ep9_vm/src/natives.rs:1551-1591`) | no dense fast path and no join buffer (V8 13.6 already had the buffer, see T7) | none measured |
| T8 / T9 regexp | the `ep9_regexp` backtracker (a fork, patch 0005 literal prefixes) and the RX-GLUE-FAST glue (PROGRESS:591-592) | no one-char global count path (M: grep) | regexp-octane: exec 44.6% of CPU, the backtracker 35.0% of it (PROGRESS:625); OfflineAssembler glue 44.0% |
| T10 IC | a missing-property handler checked by a validity cell (`crates/ep9_vm/src/ic.rs:17`, `:875`) | D: the same idea is there; the V8 change is about sharing handlers across maps | none |
| T11 jump tables | T0 dispatch (not read here) | G: none | none |
| T12 fold | `ep9_frontend` has no string constant fold (M: grep `fold` in `crates/ep9_frontend`) | the fold | none (compile time only) |
| Tiers | T0 interpreter only. `ep9_baseline` holds the code-space infra; no binary links it (`crates/ep9_baseline/src/lib.rs:1-16`); H38 R6: the jitless ep9 links no `ep9_baseline` (`ep9@origin/m2/m16 docs/adr/H38-baseline-tier-t1.md:118`) | T1 | R34: node full is 4.07x node --jitless on the list (R34:143) |

## 3. Levers for ep9

Size marks: the workload ratios are m17-p7 values from PROGRESS 7.2. "Size" is a guess for the ep9 time
change on that workload (G) unless marked D. The list has 34 workloads (M: PROGRESS 7.2 rows). So a
change of f on one workload moves the list geometric mean by f^(1/34) (D).

| # | Lever | V8 technique copied | ep9 files | JetStream workloads, size | Risk | Test idea |
|---|---|---|---|---|---|---|
| L1 | JSON shape state + toJSON skip | T1: 109a22dfaf, 147949a03e; `CanFastSerializeJSObjectFastPath` | `crates/ep9_builtins/src/json/stringify.rs` (:258-270, :435-517), `crates/ep9_vm/src/abi/json.rs` (:116-170), `crates/ep9_vm/src/shape.rs` (a 2-bit JSON state per shape: unknown, fast, slow), `crates/ep9_vm/src/fuse.rs` (a new static fuse, "no toJSON on Object.prototype and Array.prototype"; STATIC is append-only, H31) | json-stringify-inspector 0.644. G: ep9 JSON.stringify 1.3-1.8x faster. The comparator also gets 1.55-2.8x faster (G range: the 13.6 + flag loop of 0.3), so L1 holds the ratio more than it raises it | Spec order: the toJSON Get is observable through getters and proxies on the chain. Skip it only when the shape bit and the fuse prove no `toJSON` can be found. A key that needs an escape, a symbol, or a non-enumerable property sets "slow". GC: the state is plain bits on the shape, but it must reset when a shape changes in place | toJSON added to Object.prototype after a first stringify; a getter that adds toJSON to a later object; a Proxy value; `{"a\"b":1}`; a symbol key; a non-enumerable key; a frozen object; the FASTDIFF row against the base path |
| L2 | JSON.parse expected key | T2: e7ea770506 (`json-parser.cc:1489-1575`) | `crates/ep9_builtins/src/json/parse/fast.rs`, `crates/ep9_vm/src/abi/json_parse.rs`, `crates/ep9_vm/src/shape.rs` (the same JSON-fast bit as L1) | json-parse-inspector 0.988. G: 1.05-1.15x | Low: no user code runs without a reviver. Duplicate keys, `__proto__` as a key (CreateDataProperty), and keys in another order must take the miss path | arrays of objects of one shape where one has keys in another order, an extra key, a duplicate key, `"__proto__"`, or `"a"` for `a` |
| L3 | Eval hit shares the immutable parts of the unit | T5: ee5e4b792d (reuse the function; `compiler.cc:3269-3404`), 005d23fe59 (keep the feedback per context) | `crates/ep9_vm/src/eval_cache.rs`, `crates/ep9_vm/src/abi/script.rs` (`Cx::compile_cached`, `Cx::load_kept`) | multi-inspector-code-load 0.091; octane-code-load 0.276 only if texts repeat (G). G: 1.2-2x on multi; a profile is needed first (Q3) | Spec: each eval makes new closures and new template objects (`eval_cache.rs:36-38` already says so). Share only the bytecode and FunctionInfos; keep warm feedback per realm. GC: the shared unit stays in `Runtime::units`, so no new root | `eval(t) !== eval(t)` for a function text; tagged template identity per eval; error stack line and column in the 2nd eval; strict and sloppy forms of one text; a feedback-warm counter on the 2nd hit |
| L4 | Shortest digits by Dragonbox | T3: afb4ab89ec (`conversions.cc:1131`, `:1146`) | `crates/ep9_vm/src/numconv.rs` (:5, :134) | json-stringify-inspector and number-to-string code. D: at most 6.1% of JSON.stringify before JSF (PROGRESS:655). G: 1.02-1.05x | The Number::toString step 5 even-tie rule must hold; no heap use | a differential run against the current `{:e}` path over random doubles, plus 5e-324, 1.7976931348623157e308, 1e21, 0.1+0.2 |
| L5 | Number text caches: permanent atoms for "0".."99", a split Smi/double cache | T4: 3ab3c926f6, db1cbfa124 (`roots.h:250`; `flag-definitions.h:761-762`) | `crates/ep9_vm/src/atoms.rs` (:127, :305-306, :501-531), `crates/ep9_vm/src/key.rs` (:81-110) | broad and small (G: up to 1.02x on number-key loops) | GC: the permanent atoms must be roots and must not be cleared by the epoch bump (H19-Q6) | `o[i]` for i < 100 across a forced GC: no new string (allocation count) |
| L6 | Per-site cache for `"lit" + x` as a key | T6: 3505cd6fac, ac994f4438 (`bytecode-generator.cc:7563`; `binary-op-assembler.cc:357`) | `crates/ep9_frontend` (bytecode generator for a keyed access with a `+` key), `crates/ep9_bytecode` (one opcode), `crates/ep9_vm` (handler; `key.rs:58-74`) | unknown: needs a census of `o["lit"+x]` sites in JetStream (G small) | Spec: the Add runs first (ToPrimitive and ToString of x), then ToPropertyKey; cache only when x is already a string. GC: the per-site cache holds strings, so it must be traced or weak | x as a string, a number, or an object whose toString has side effects; the order of getter calls; GC between hits |
| L7 | Dense Array.prototype.join | T7: 3496d22e9d (`array-join.tq:321`, `:756-778`) and the 13.6 join buffer | `crates/ep9_vm/src/natives.rs` (:1551-1591) | unknown (G small); a census is needed | Holes must Get through the prototype chain; an element's toString can change the array, so the fast path covers Smi, double and string elements only, and checks the length | a hole with `Array.prototype[1]` set; an element whose toString pushes to the array; 1e6 doubles |
| L8 | One-char global match count | T8: 1cb68a06f8 (`runtime-regexp.cc:2165-2316`) | the RegExp built-in glue in `crates/ep9_builtins`, `crates/ep9_regexp` | G small (OfflineAssembler, js-tokens only if they use `match(/c/g)`) | Needs an unchanged RegExp prototype (the "RegExp exec" fuse exists, `fuse.rs:200-212`); lastIndex is set to 0 at the end | `"aXbX".match(/X/g)` with a patched `exec`; a UTF-16 subject; a one-char pattern with the `i` flag (no fast path) |
| L9 | Fold string constants on the right side | T12: e186919ae3 (`parser.cc:243`, `:401`) | `crates/ep9_frontend` (expression lowering) | G tiny (less bytecode; code-load compile time) | `(x+"a")+"b"` and `x+"ab"` agree because ToPrimitive(x) runs once in both (D). Do not fold across a non-string literal | `x+"a"+"b"` with x an object whose valueOf counts its calls; `1+2+"a"` must stay `"3a"` |
| L10 | Comparator pin: d8 13.8.258.54 --jitless + 2x2 check | 1.14: the build args (`BUILD.gn:595-596`, `:676-683`, `:707-745`; `gni/v8.gni:234-235`; `DEPS:44-45`) | `third_party/shells.toml`, `scripts/sync-shells.sh`, `tools/bench/jetstream/run.mjs`, `tools/bench/cross/run.mjs`, `tools/bench/cross/mem.mjs` | all. G (the 13.6 + flag loop of 0.3): JSON.stringify alone moves the list 0.614 -> 0.606 (f=1.55) to 0.596 (f=2.8); more if the build effect holds on GC-heavy workloads (G) | A wrong pin makes every gate move; the build effect and the version effect must be shown apart | the 2x2 table on one x64 VM and one arm64 VM, 3 repetitions, JetStream + Path B |
| L11 | T1: batch publish + a Sparkplug comparator | 1.15: `baseline_batch_compilation_threshold` 4 KB (`flag-definitions.h:1151`; `baseline-batch-compiler.cc:337-366`); `--max-opt=1` | `crates/ep9_baseline/src/space.rs`, `docs/adr/H38-baseline-tier-t1.md` (D6, D8) | JIT build only: JS-bound workloads (G: compile and publish time; small on JetStream) | H38 D6 publish order per object must hold (write, close, unwind, registry, jitdump, dispatch slot last); batching delays the slot write only | publish 100 small functions one at a time vs in one batch: count W^X switches and icache flushes; the stub runner test |

Order to do them in (D):
1. **L10 first.** It decides what the other levers are measured against.
2. **Then L1 and L3.** They are the largest gaps on workloads that 13.8 changes.
3. **Then L4 and L2.**
4. **The rest.** Each of these needs a census before work starts.

## 4. Open questions

- **Q1. Node 24's eval cache.** R34 measured 100 hits in 119 later iterations of multi-inspector-code-load on node 24. The 13.6.233.17 code read gives at most 98 hits in 120 (T5, D; fixed in the R35 check round). Is there a node patch on V8 (13.6.233.17-node.57), or does R34 count another way, for the 2 left? Check: run node 24 with `--trace-eval-cache` if it exists (G), or count misses with `--log-function-events` on the VM.
- **Q2. Do canary zips exist for 13.8?** Does the bucket hold `v8-<os>-rel-13.8.258.zip`, or any 13.8.258.x, for mac-arm64, linux64, linux-arm64 and win64? I could not check (no network allowed here).
- **Q3. ep9's eval hit cost.** What does an EVC hit cost now (the unit copy, the load, the cold feedback)? An ep9 profile of multi-inspector-code-load after m17-p7 is needed before L3 is sized.
- **Q4. The 2x2 split.** How large is the build effect (pointer compression, sandbox, builtins PGO, jump tables) against the version effect, per workload? The 0.3 parse loop hints the build effect is large on GC-heavy code (G).
- **Q5. Microtasks.** Does kAuto (d8) vs kExplicit (node) move doxbee-promise and doxbee-async? ep9's microtask checkpoint is 81.2% of doxbee-promise (PROGRESS 7.1).
- **Q6. Node 24's build.** Does node 24 (not 26) pass builtins PGO or jump-table defines to V8? Only node v26.14.0 build files were read.
- **Q7. Which JetStream workloads use what.** Which workloads use `o["lit"+x]` keys (L6), `Array.prototype.join` on numbers (L7) and `match(/c/g)` (L8)? A one-time census of the JetStream sources would size these three.
- **Q8. Path B script form.** Should Path B wrap the d8 run in the same function wrapper as node's CommonJS, so top-level names are locals in both? Or should node run the files as classic scripts (`vm.Script`)? Decide this before the pin goes live.
