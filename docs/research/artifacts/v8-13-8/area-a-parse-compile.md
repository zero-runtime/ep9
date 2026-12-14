# R35 area A: parse, compile and code caches (key a-parse-compile)

- Date: 2026-12-13.
- V8: `v8/v8@13.8.258.54`. Deltas are against `13.6.233.17` (the V8 of node 24.22). All V8 reads went through git objects of the local clone.
- ep9: `ep9@origin/m2/m16` (ba6461f5).
- Data: `data/pack1/PROGRESS.md` 7 / 7.1 / 7.2; `data/pack1/jetstream-why/{profiles.md,profiles-rest.md,report.md,harness.md}` (R34). The R34 profiles are Mac, ep9 ad5fc8af. The ratios are from the 12-09 x64 VM run m17-p7.
- Marks: **M** = read in the named code line or file. **D** = derived; the text says how. **G** = guess.

## 0. The picture: one `indirectEval` of the 2.1 MB inspector text

```
 V8 13.8 --jitless                                   ep9 T0 today
 ---------------------------------------------       ----------------------------------------------------
 HostEnsureCanCompileStrings                         HostEnsureCanCompileStrings (also on a hit)
 flatten once; EvalHash: len > 16383 -> hash = len   source_text: flatten + build a Rust String (copy 1)
 LookupEval: 1 probe + full compare                  EVC fingerprint: SipHash-1-3 over the whole text
   hit (13.8): reuse the cached JSFunction,          linear scan of <= 64 entries, then full compare
               set its context  ~0.2 ms (node 24)      hit: deep clone of the VerifiedUnit
                                                            + LoadedUnit::load of every function  ~8 ms (D)
   miss:                                               miss:
 scan + parse the top level                          prescan (layer 0) over the whole text
 inner bodies: preparser (no AST, no bytecode)       copy for the worker thread (copy 2), thread hop
 scope analysis: top level + partial for skipped     AST parse: full AST of every function
 bytecode: top level only, one streaming pass        shim walks, check_depth x2, Allowed and post walks
 no verifier, no content hash of the source          the semantic crate + scope pass over every function
 inner functions: lazy SFI, compiled at 1st call     BytecodeGen of EVERY function; regopt record + replay
                                                     UnitBuilder: SHA-256 of the source + copy 3
                                                     verify: SHA-256 of the source again, full check
                                                     LoadedUnit::load of every function; unit kept forever
 ~10.3 ms per new text (node 24, Mac, lazy)          ~113 ms per new text (Mac)
 ~33 ms with --no-lazy --no-lazy-eval (node 24)
```

Marks for the picture: each line has its cite in sections 1 and 2. Times: M from `jetstream-why/profiles.md` (F1, node-flags). "~8 ms per hit": D, see section 2.3.

---

## 1. The V8 13.8 techniques in this area

### 1.0 The common `--jitless` fact

- M: `v8/v8@13.8.258.54 src/flags/flag-definitions.h:833-857` lists every jitless implication:
  - off: `track_field_types`, `script_context_cells`, `function_context_cells`, turbofan, sparkplug, maglev, `interpreted_frames_native_stack`;
  - on: `regexp_interpret_all`.
- M: none of the flags of this area is in that list. They are `lazy` and `lazy_eval` (`:2612-2613`), `compilation_cache` (`:2643`), `flush_bytecode` and `bytecode_old_age` (`:2340-2342`), `lazy_feedback_allocation` (`:1055`), `ignition_reo` and the other Ignition flags (`:1059-1067`), `enable_lazy_source_positions` (`:1071`), `reuse_scope_infos` (`:1106`), `script_streaming` (`:2528`) and `concurrent_cache_deserialization` (`:2531`).
- M: `git grep -n jitless` gives 0 hits in these paths: `src/codegen/compiler.cc`, `src/codegen/compilation-cache.cc`, `src/parsing`, `src/interpreter/bytecode-generator.cc`, `src/interpreter/bytecode-array-builder.cc`, `src/snapshot/code-serializer.cc` and `src/heap/mark-compact.cc`.
- D: so every technique below runs under `--jitless`. The parser, the compiler, the caches and the GC are C++ in the V8 binary; they make no machine code at run time.

The table gives the techniques at a glance. The details follow.

| # | technique | jitless | 13.6 -> 13.8 |
|---|---|---|---|
| T1 | lazy parse + lazy compile (also for eval) | yes | eval scope fixes |
| T2 | preparse data: skip inner functions again | yes | eval escape fix |
| T3 | eager heuristics (PIFE, eager literals) | yes | none found |
| T4 | eval compilation cache | yes | **big: cache on 1st put; reuse JSFunction** |
| T5 | O(1) hash of long strings, one flatten | yes | none |
| T6 | in-isolate script cache | yes | none in the key |
| T7 | code cache (bytecode only) | yes | FPU flag in the flag hash |
| T8 | bytecode flushing + cache ageing | yes | keep old scopes on recompile |
| T9 | lazy source positions | yes | none found |
| T10 | lazy feedback allocation | yes | none read |
| T11 | streaming register optimizer + elision | yes | new concat-key bytecode |
| T12 | pointer-keyed constant pool, shared slots | yes | none |
| T13 | AST string interning at scan time | yes | none |
| T14 | scanner tables, no-copy char stream | yes | debugId comment |
| T15 | one stack check in the parser | yes | none found |
| T16 | one parse for `Function()` | yes | not in the parse |
| T17 | constant folding in the parser | yes | **RHS string fold** |
| T18 | no bytecode verifier | n/a | none |
| T19 | off-thread / streaming compile | yes | none read |
| T20 | zone (bump) allocation | yes | bigger pages; pool behind a flag |

### T1. Lazy parse and lazy compile, also for eval code

- **What.** A top-level compile parses the whole text. Inner function bodies go to the preparser, which makes no AST and no bytecode. Each inner function gets an SFI with UncompiledData. Its bytecode is made at its first call.
- **Where (M):**
  - `src/parsing/parser.cc:595-638`: the constructor sets `can_compile_lazily = allow_lazy_compile && !is_eager`.
  - `:740-800`: `DoParseProgram` uses `PARSE_LAZILY` when lazy is allowed, and `NewEvalScope` for eval.
  - `:2764-2799`: `is_lazy` and `should_preparse`.
  - `:2834-2848`: `SkipFunction`, else `ParseFunction`.
  - `src/codegen/compiler.cc:4334-4381`: `GetSharedFunctionInfo` makes a lazy SFI with `NewSharedFunctionInfoForLiteral`.
  - `src/interpreter/bytecode-generator.cc:3266-3277`: `VisitFunctionLiteral` emits `CreateClosure` with a deferred constant. `:1553-1572` (`AllocateDeferredConstants`) calls `GetSharedFunctionInfo`.
  - `compiler.cc:2924-3016` and `:3019-3097`: `Compiler::Compile` of an SFI or a JSFunction at the first call.
  - Eval: `compiler.cc:3328-3373` builds `UnoptimizedCompileFlags::ForToplevelCompile(..., v8_flags.lazy_eval)`. The flags `lazy` and `lazy_eval` are true (`flag-definitions.h:2612-2613`).
  - `src/ast/scopes.cc:1425-1447`: `Scope::AllowsLazyParsingWithoutUnresolvedVariables`. A preparse can skip the tracking of unresolved variables when no outer scope up to the original one must still decide context allocation. A sloppy eval scope on the way gives true; a strict one gives false (`:1437`).
- **Fast path.**
  - Conditions (M): lazy is on, the compile is not `is_eager`, and the function is not marked eager (T3).
  - Saving (D): a function that never runs costs one preparse (a scan and a light scope pass) and one small SFI.
- **Slow path avoided.** A full AST, a full scope analysis and bytecode for bodies that never run.
  - D: in first-inspector-code-load and multi-inspector-code-load, the eval text is `function testN() { <inspector text> }`, and `runIteration` only evaluates it (M: `third_party/bench-jetstream/code-load/code-first-load.js:35,43-44`; `code-multi-load.js` has the same form). So `testN` never runs, and V8 compiles only a one-statement top level.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8 (M, from `git log 13.6.233.17..13.8.258.54` over `compiler.cc`, `parser.cc` and `parser-base.h`):**
  - `de8fd54e0b` "[scopes] Remove eval special case from variable resolution". M (the diff): `DoParseProgram` calls `outer->RemoveDynamic()` for a sloppy eval, so the lazy and the eager compile of an inner function resolve the same variables.
  - `b4f67c1a6d`: an eval sloppy-block hoisting fix.
  - `0794979a26` "[scopes] Bulk-check dynamic scopes".
  - `43ddddcacd` "[scopes] Relax top-level scopetype check".
  - D: these are correctness fixes for lazy compile inside eval code. The way lazy compile works did not change.

### T2. Preparse data: skip inner functions again without a second preparse

- **What.** When the preparser skips a function, it also records data for the functions inside it (M: `src/parsing/preparse-data.h:30-69`):
  - for each variable: `is_used`, `maybe_assigned`, `has_forced_context_allocation`;
  - for each scope: `inner_scope_calls_eval_`.
  - Later, the lazy compile of the outer function skips each inner function. It seeks to the end position and skips the infos; it does not preparse again.
- **Where (M):**
  - `src/parsing/preparser.cc:101-200`: `PreParseFunction` with `DataGatheringScope`.
  - `parser.cc:2906-3011` (`SkipFunction`):
    - `:2921-2948`: with consumed data, `SeekForward` and `SkipInfos`;
    - `:2950-2966`: a bookmark, then `PreParseFunction`;
    - `:2971-2987`: on `kPreParseNotIdentifiableError`, rewind and parse fully;
    - `:2993`: copies `allow_eval_cache` from the preparser;
    - `:3007`: `AnalyzePartially`.
  - `compiler.cc:2967-2972`: the lazy compile takes the consumed preparse data.
- **Fast path.** Preparse data exists for the inner function, so the skip is a jump in the scanner.
  - Slow path avoided (D): a new preparse of each nested level at each lazy compile, which costs time quadratic in the nesting depth.
  - Fallback (M): an error that the preparser cannot name makes the parser rewind and parse fully (`:2971-2987`). D: so error messages stay exact.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8 (M):**
  - `4dc4bcc2ee` "Merged: [preparser] Support escapes in eval". M (the diff): `GetIdentifierHelper` now tests for `eval` before the escape test, so the preparser sees `eval` as eval.
  - `aac159d7de` "[scope] Save class variable name" (in `preparse-data.cc`).

### T3. Eager heuristics

- **What.** Some functions compile at once although lazy is on. Their inner literals go into a work list that the same compile empties.
- **Where (M):**
  - `src/parsing/parser-base.h:2233-2238`: `(function` marks the next function "likely called". `:2340-2345` does the same after a comma, and `:3718-3723` after `!function`.
  - `parser.cc:2715-2723`: eager also when the function is wrapped, when `params_need_validation`, or for a compile hint.
  - `bytecode-generator.cc:3279-3310`: `AddToEagerLiteralsIfEager`.
  - `compiler.cc:863-946`: `IterativelyExecuteAndFinalizeUnoptimizedCompilationJobs` empties `functions_to_compile`.
  - Compile hints magic comments: only when the embedder passes `kFollowCompileHintsMagicComment` (M: `compiler.cc:4041-4046`). G: node does not pass it.
- **Fast path.** An IIFE is parsed once, fully. Slow path avoided (D): a preparse that is wasted, then a full parse at the call that comes at once.
- **Relevance (G):** octane-code-load evaluates the text of two large libraries (M: `Octane/code-first-load.js:129` and on, `BASE_JS`). Library wrappers of the `(function(){...})()` form get the eager path. I did not count the IIFEs.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** M, the log of `parser.cc` and `parser-base.h` has no commit about these heuristics. The commits there are `a5f24bffd3` and `044b9b6f58` (explicit resource management), `fabcf5e79d`, `e186919ae3`, `7ee2035023` and `de8fd54e0b`.

### T4. The eval compilation cache (CompilationCacheEval)

- **What.** A per-isolate cache from (source, outer SFI, language mode, position) to the compiled eval code.
- **Where (M):**
  - Key and match: `src/objects/compilation-cache-table.cc:95-147`. `EvalCacheKey::IsMatch` compares the outer SFI, the language mode and the position, then `source->Equals`.
  - Hash: `src/objects/compilation-cache-table-inl.h:111-129`: `hash = source->EnsureHash()`; `hash ^= script source hash` if the outer SFI has source; `hash ^= 0x8000` if strict; `hash += position`.
  - Two tables: `src/codegen/compilation-cache.cc:248-323` uses `eval_global_` when the context is a native context, else `eval_contextual_`. `kInitialCacheSize` is 64 (`:22`).
  - Lookup and store: `compilation-cache-table.cc:418-439` (`LookupEval` flattens, then `FindEntry`), `:518-534` (`UpdateEval`) and `:536-559` (`PutEval` inserts the real entry at once).
  - Function map: `:16-39` (`SearchLiteralsMap` finds the JSFunction whose native context matches, in a weak array) and `:41-92` (`AddToJSFunctionMap`).
  - `Function()`: the key position is `-parameters_end_pos` (`compiler.cc:3284-3290`). The outer SFI is the native context's empty function (`compiler.cc:3497-3516`).
- **The 13.8 hit path (M, `compiler.cc:3269-3411`, `GetFunctionFromEval`):**
  - `:3292`: `LookupEval`.
  - `:3294-3310`: the entry has a JSFunction for this native context. V8 calls `IncrementClosureCount`. If the code was specialized to one context and the cell is now one-to-many, it sets the InterpreterEntryTrampoline. Then `result->set_context(*context)`, and it returns that same JSFunction.
  - `:3316-3326`: the entry has only an SFI: a new JSFunction from the cached SFI.
  - `:3328-3407`: a miss: compile, make the JSFunction, then `UpdateEval` or `PutEval`.
- **Fast-path conditions (M):**
  - `compilation_cache` is on and the cache is enabled (`src/codegen/compilation-cache.h:221-222`).
  - The text did not turn the cache off. A tagged template does `set_allow_eval_cache(false)` (`parser-base.h:5452-5456`), and the preparser passes that on (`parser.cc:2993`).
  - The call site (outer SFI and position), the language mode and the text are the same.
  - The entry still has bytecode: `CompilationCacheEval::Age` drops an entry whose SFI lost it (`compilation-cache.cc:89-107`).
- **Slow path avoided.** The whole compile, and the making of a JSFunction (13.8).
  - D: the cached SFI tree is shared, so inner functions that a lazy compile already compiled stay compiled.
  - M: feedback cells are kept per native context through the function map (`:41-92`); commit `005d23fe59` added this.
- **--jitless:** yes (1.0; runtime C++).
- **13.6 -> 13.8: the largest change in this area (M):**
  - In 13.6, the first `PutEval` of a key stores only a dummy hash entry `Smi(kHashGenerations)`. The real entry comes at the second put (M: `13.6.233.17 compilation-cache-table.cc:566-608`).
    - A number key matches on the hash alone (`:160-166`). `LookupEval` returns empty for a key that is not a FixedArray (`:466-487`). The dummies age out (`13.6.233.17 compilation-cache.cc:101-106`).
  - `0eb835447d` (2025-04-11) Reland "[eval] Don't delay caching code created for eval". 13.8 stores the real entry at the first put (`:536-559`), and `Age` has no dummy branch. The first try `bada662c1a` was reverted by `c75955ebb3`.
  - `005d23fe59` "[eval] Explicitly UpdateEval to add per-native context feedback cells".
  - `ee5e4b792d` (2025-05-19) "[runtime] Reuse JSFunctions in eval". The cache stores the JSFunction, and a hit only swaps the context (the hit path above).
  - `fa9a281e1f` "[scopes] Match eval-cache scope info on context->scope_info".
  - M: the comment at `compilation-cache-table.h:127-137` still describes the "second probe" scheme. It is out of date against the code.
- **D (what this means for multi-inspector-code-load):**
  - The text index cycles `% 20` (M: `code-multi-load.js`).
  - In 13.8, iterations 1-20 miss and 21-120 hit.
  - In 13.6, a text is cached only at its second put. But T5 gives all texts of the same length the same hash, and texts 0-9 share one length and 10-19 another (M: the text form). So one text's dummy entry can be taken over by another text.
  - The R35 check reads it from the code: 22 misses and 98 hits in 120 (D, R35 section 13 Q1). R34 measured 100; the 2 left are open question Q1.

### T5. O(1) hash for long strings and one flatten

- **What (M).**
  - A string longer than `String::kMaxHashCalcLength` (16383; `src/objects/string.h:520`) hashes to its length (`GetTrivialHash`; `src/strings/string-hasher-inl.h:90-98`, `:279-283`). Shorter strings use seeded rapidhash (`:289`).
  - `LookupEval` flattens the source once (`compilation-cache-table.cc:418-439`).
  - Texts of the same length collide. The full `source->Equals` in `IsMatch` settles it (M `:95-147`).
- **Fast path (D).** The 2.1 MB text costs O(1) to hash, and a hit costs one compare pass. G: `String::Equals` on two flat one-byte strings is a memcmp-like loop; I did not read it this round.
- **Slow path avoided.** A hash over 2 MB on each lookup.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** M, no commit touches `string-hasher-inl.h`.

### T6. The in-isolate script cache (CompilationCacheScript)

- **What (M).** A per-isolate cache of top-level scripts.
  - The key hash is `hash_combine(source hash, name hash, line, column, origin flags)` (`compilation-cache-table.cc:188-203`, `ScriptHash`).
  - Lookup and store: `compilation-cache.cc:135-156` and `:241` (`CompilationCache::LookupScript`). Callers: `compiler.cc:2299`, `:3963`, `:4170` and `:4279`.
- **Fast path.** The same text and origin are compiled again in the same isolate, so the compile is skipped.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** M, no change to the key in the files read.

### T7. The code cache (CodeSerializer)

- **What (M).** It serializes an SFI tree with its bytecode, which the embedder can store.
  - No machine code goes in: `CHECK(!IsInstructionStream(...))` (`src/snapshot/code-serializer.cc:133`).
  - The header has a flag hash and a checksum (`:745-760`), checked by `SanityCheck` (`:763-815`).
  - `SourceHash` is the length plus the wrapped and module bits. It is **not** a hash of the content (`:817-831`).
  - `Deserialize` can merge on a background thread with `BackgroundMergeTask` (`:481-557`), under `concurrent_cache_deserialization` (`flag-definitions.h:2531`).
- **Fast path.** The source length and the flags match, so V8 deserializes instead of compiling. Slow path avoided: the start-up compile.
- **Not for eval (D).** The cache is consumed through ScriptCompiler options (`compiler.cc:3742`, `:3910`). `GetFunctionFromEval` (`:3269-3411`) consumes none (M).
- **--jitless:** yes. The data holds no machine code (M `:133`).
- **13.6 -> 13.8:** `d9453204c3` "[M138-LTS][fpu] Ensure FPU state is consistent for code cache". M (the stat): it changes only `compiler.cc` and `flags.cc`. D: it adds the FPU flush-denormals state to the flag hash.

### T8. Bytecode flushing and cache ageing

- **What (M).**
  - The GC drops the bytecode of a function that did not run for `bytecode_old_age` (6) GCs. `flush_bytecode` is true (`flag-definitions.h:2340-2342`).
  - `GetCodeFlushMode` (`src/heap/mark-compact.cc:372-399`) has no jitless gate.
  - `MarkCompactPrologue` ages the script, eval and RegExp caches (`compilation-cache.cc:345-353`). Eval `Age` drops entries whose code was flushed (`:89-107`).
  - `reuse_scope_infos` is true (`flag-definitions.h:1106`).
- **Fast path (D).** Memory stays bounded. A flushed function is compiled again, lazily, at its next call.
- **--jitless:** yes (M: no jitless gate in `GetCodeFlushMode`).
- **13.6 -> 13.8:** `82f746c601` "[scopes] keep old scopes alive on recompile" (M: `compiler.cc`, +4/-1).

### T9. Lazy source positions

- **What (M).** The first compile skips the source position table. It is made again on demand, for example for a stack trace.
  - Flag `enable_lazy_source_positions` (`flag-definitions.h:1071`). The default comes from `V8_LAZY_SOURCE_POSITIONS_BOOL` (`:388`, `:390`), and `BUILD.gn:282` sets `v8_enable_lazy_source_positions = true`.
- **Fast path (D).** No position writes in the common case. The cost moves to the first `Error.stack` or debugger use, which compiles the function again.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** none found in the files read.

### T10. Lazy feedback allocation

- **What (M).** `src/objects/js-function.cc:769-790`: a function first gets only a closure feedback cell array. The feedback vector comes later, after a budget (`lazy_feedback_allocation`, `flag-definitions.h:1055`).
- **ep9 already has this (M):** `ep9@origin/m2/m16 crates/ep9_vm/src/feedback.rs:1` ("the lazy FeedbackVector"), `crates/ep9_vm/src/unit.rs:8` and `crates/ep9_vm/src/function_info.rs:74`. No lever.
- **--jitless:** yes (1.0). **13.6 -> 13.8:** none read.

### T11. The streaming register optimizer and bytecode elision

- **What (M).** `BytecodeRegisterOptimizer` sits between the builder and the writer and works while the bytecodes stream through it (`src/interpreter/bytecode-register-optimizer.h:20-60`). It tracks register equivalence and emits `Ldar`/`Star`/`Mov` only when needed.
  - It flushes its state only at these points (`bytecode-array-builder.cc`):
    - `Bind` of a label that has a jump to it (`:1180-1193`); a label with no jump binds without a flush;
    - loop headers and jump tables, always (`:1195-1217`);
    - `MarkTryBegin` (`:1232-1241`).
  - Other elision flags: `ignition_elide_noneffectful_bytecodes`, `ignition_filter_expression_positions` and `ignition_elide_redundant_tdz_checks` (`flag-definitions.h:1059-1067`).
- **Fast path (D).** One pass; nothing is recorded or replayed; the memory is per register, not per instruction.
  - Slow path avoided (D): a second pass over the whole function. ep9's regopt does that pass (section 2).
- **--jitless:** yes (1.0).
- **13.6 -> 13.8 (M, the log of `bytecode-array-builder.cc`):**
  - `3505cd6fac` "[string] Cache concatenated strings used as property keys" (a new bytecode).
  - The ContextCells series `47d530ca25` / `38539e04a7` / `b592a780a0` / `cd4911e5a4`. M: ContextCells are off under jitless (`flag-definitions.h:844-845`).
  - No commit touches `bytecode-register-optimizer.cc`.

### T12. A pointer-keyed constant pool and shared feedback slots

- **What (M).**
  - `ConstantArrayBuilder::Insert(const AstRawString*)` keys on the pointer of the interned string, with its stored hash (`src/interpreter/constant-array-builder.cc:250-256`). Small integers and doubles have their own maps (`:232-248`).
  - `FeedbackSlotCache` lets loads share feedback slots (`bytecode-generator.cc:1040`, `:8664-8764`), and so does `ignition_share_named_property_feedback`.
- **Fast path (D).** A constant dedup costs one pointer hash. No string bytes are hashed or copied.
- **--jitless:** yes (1.0). **13.6 -> 13.8:** M, no commit touches `constant-array-builder.cc`.

### T13. AST string interning at scan time

- **What (M).** `AstValueFactory::GetString` (`src/ast/ast-value-factory.cc:343`, `:390-398`) interns each identifier and literal once, with a seeded hash, into `string_table_`. `AstRawString` keeps the hash (`ast-value-factory.h:135`). Heap strings are made once, at the end (`Internalize`, `:374-388`).
- **Fast path (D).** Later passes (scopes, constant pool) compare pointers.
- **--jitless:** yes (1.0). **13.6 -> 13.8:** M, no commit touches `ast-value-factory.cc`.

### T14. Scanner tables and a character stream with no copy

- **What (M).**
  - Lookup tables: `one_char_tokens` and `character_scan_flags` (`src/parsing/scanner-inl.h:180`, `:198-262`).
  - Keywords: `ScanIdentifierOrKeywordInner` (`:265`) and `PerfectKeywordHash` (`:104`; `keywords-gen.h:61-235`).
  - The stream: a flat one-byte heap string is read through a 512-unit buffer (`BufferedCharacterStream<OnHeapStream>`, `src/parsing/scanner-character-streams.cc:236-282`, chosen at `:871-905`). The text is not copied as a whole.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** `fabcf5e79d` "[parser] Handle 'debugId' magic comment" (`scanner.cc`).

### T15. One stack check in the parser

- **What (M).** `CheckStackOverflow` (`parser-base.h:920`) compares the stack position with `stack_limit_` at each recursion. There is no separate depth pass.
- **--jitless:** yes (1.0). **13.6 -> 13.8:** none found.

### T16. One parse for `Function()`

- **What (M).** `CreateDynamicFunction` builds `(function anonymous(<params>\n) {\n<body>\n})` and records `parameters_end_pos = builder.Length()` (`src/builtins/builtins-function.cc:22-90`). The parser checks that the parameter list ends exactly there (`parser.cc:3070-3115`).
- **Fast path (D).** One parse checks both that the parameters stand alone and that the body stands alone.
- **--jitless:** yes (1.0).
- **13.6 -> 13.8:** M, `builtins-function.cc` has `6ce9796895`, `a5ce8d1de2` and `81c40c014c`. D from the subjects: none is about the parse.

### T17. Constant folding in the parser

- **What (M).** `ShortcutLiteralBinaryExpression` (`parser.cc:243`), `ShortcutStringLiteralAppendExpression` (`:322`), `CollapseConditionalChain` (`:346`) and `CollapseNaryExpression` (`:373`).
- **13.6 -> 13.8 (M):** `e186919ae3` "[parser] Fold string addition on RHS of expression": the n-ary `a + "b" + "c"` becomes `a + "bc"`. The fix is `7ee2035023`.
  - M: the V8 comment says the fold works only into the left side, because "non-string literal concatenation is not commutative".
- **--jitless:** yes (1.0).

### T18. No bytecode verifier

- **What (M by search).** No file under `src/` has both "bytecode" and "verif" in its name. There is no verify call in the builder or the writer of `src/interpreter`. V8 trusts the bytecode it makes.
- **--jitless:** not applicable (nothing runs).

### T19. Off-thread and streaming compile

- **What (M).** `BackgroundCompileTask` (`compiler.cc:1693` and on, `:1934-2050`) and `script_streaming` (`flag-definitions.h:2528`). `lazy_compile_dispatcher` and the parallel compile tasks are experimental (`:2648-2662`).
- **Not for eval (D).** `GetFunctionFromEval` compiles on the calling thread (`compiler.cc:3328-3373`).
- **--jitless:** yes (1.0). Not a lever for the code-load workloads.

### T20. Zone (bump) allocation

- **13.6 -> 13.8 (M):** `36c2af82fa` makes zone pages larger. `277d16f12e` adds pool-based zone allocation behind `--managed_zone_memory`, which is off.
- **ep9 (M):** the parser crate's `Allocator` (a bump arena) is made per compile job (`ep9@origin/m2/m16 crates/ep9_frontend/src/lib.rs:391-392`). This is the same idea. G: reusing the arena between jobs is a small lever.
- **--jitless:** yes (1.0).

---

## 2. ep9 now

### 2.1 What ep9 does, next to V8

| V8 | ep9 now | cite (ep9@origin/m2/m16) | mark |
|---|---|---|---|
| T1 lazy compile | **None.** "the lazy path is not" built. Z5: eval and `new Function` units are not targets yet. `LazyScript::compile_eager` compiles everything | `crates/ep9_frontend/src/lazy.rs:1-31`, `:96` | M |
| T1 plan | L1 = top level only + a per-isolate arena cache (64 MB), M4. L2 = re-enter or preparser + flushing, after a P-gate. P3 gate: after L1, the typescript.js compile > 1.5x V8 cold | `docs/plan/01-front-end.md:114`, `:170`, `:176-185` | M |
| T2 preparse | None | `lazy.rs:1-31` | M |
| T3 eager heuristic | Not needed today: everything is eager | `bytecodegen/mod.rs:354-432` (a job queue over all functions) | M |
| T4 eval cache | **EVC** (PR #66, in m17-p7). Key: the form (Direct: EvalContext + calling function + position; Indirect; Function: kind + params) + text + realm + script + hook. At most 64 entries, 64 MiB, 16 MiB per entry. Failures are not kept | `crates/ep9_vm/src/eval_cache.rs:1-83`, `:291-305` | M |
| T4 hit cost | `source_text` flattens, then builds a Rust `String` char by char; SipHash-1-3 over the whole text (about 0.3 ms per MB, Mac); a linear scan; a full compare; `get` returns `u.unit.clone()`, a **deep copy** of the VerifiedUnit; then `LoadedUnit::load` of every function | `abi/script.rs:75-85`; `eval_cache.rs:330-342`, `:446-452`, `:536-544`; `abi/script.rs:262-363` | M |
| T4 per-load work | each load interns every unit string as an atom, makes the constants, adds one root range per function, builds a FunctionInfo per function (the name is copied) and registers a CodeEntry per function | `crates/ep9_vm/src/unit.rs:93-244` | M |
| T4 feedback on a hit | a hit loads a new unit with new feedback ("eval code starts cold at each hit", MC-w69-2) | `docs/decisions-log.md:7088` | M |
| T5 cheap hash | No: a keyed SipHash over all the text (R20 section 7 HashDoS rule) | `eval_cache.rs:330-342` | M |
| T6 script cache | No in-memory script cache. `compile_cached` serves eval and `Function()` only | `abi/script.rs:259-292` | M |
| T7 code cache | A1 cache in `ep9_unit`: files only, SHA-256 key text. Rule KR-2: eval / `Function()` / `node:vm` / `-e` never reach it. A hit does `decode_unit` + `verify`. Off by default; no binary uses it | `crates/ep9_unit/src/cache.rs:1-120` | M |
| T8 flushing | None. `Runtime::units` only grows (`eval_cache.rs` `get` relies on it); peak RSS on multi 2.04 GB | `eval_cache.rs:540-541`; `abi/script.rs:120-141`; report.md:125 | M |
| T9 lazy positions | No. G10: a position entry before every instruction that may throw. The line table is built lazily (ERR-STACK-LINES) | `bytecodegen/mod.rs:1-35`; `unit.rs:251-265` | M |
| T10 lazy feedback | **Yes** (H16) | `feedback.rs:1` | M |
| T11 register optimizer | regopt **records** events (an `Ev` enum), then **replays** them in `finish`, with rules O1-O13 and HashMap/BTreeMap state. The replay needs the whole function for handlers and label use | `bytecodegen/regopt.rs:1-140`, `:368` | M |
| T12 constant pool | `FunctionBuilder.const_index: HashMap<PendingConst, u32>` with std SipHash. A `UnitString` is an owned `Box<[u8]>` / `Box<[u16]>`; `add_const` hashes the bytes and clones the key | `crates/ep9_bytecode/src/builder.rs:302`, `:406-416`; `crates/ep9_bytecode/src/string.rs:9-14` | M |
| T13 interning | `UnitBuilder` `StringTable.index: HashMap<UnitString, StringId>`: SipHash over the bytes and a clone per new string, at `finish` | `builder.rs:1117-1133` | M |
| T14 scanner | the parser crate's lexer (not studied in this area). The text is copied before the parse: `source.to_owned()` | `lib.rs:390` | M |
| T15 stack check | 3 layers: layer 0 prescan, layer 1 a stack check through a parser patch, layer 2 `check_depth`, plus walk backstops | `crates/ep9_frontend/src/l1.rs:1-35`; `lib.rs:386-388`, `:537-550` | M |
| T16 `Function()` | 3 parses: (a), (b), (c) | `crates/ep9_frontend/src/function_ctor.rs:1-35` | M |
| T17 folding | not checked in this round | none | G |
| T18 verifier | **Every** unit is verified: `UnitBuilder::finish` -> `verify`. `verify_ref` also runs `sha256` over the embedded source again | `builder.rs:1020-1113`; `crates/ep9_bytecode/src/verify.rs:153-170` | M |
| T7 / T18 source hash | `UnitBuilder::new` runs `sha256(source)` and keeps a full copy of the source (`embed_source` is on by default) for every compile, eval too. V8's code cache uses only the length (T7) | `builder.rs:945-962`; `bytecodegen/mod.rs:84-100` | M |
| T19 threads | each compile is a job on a sized-stack worker thread (a one-slot mailbox and an mpsc reply). Production passes only `WORKER`; `Stack::Inline` is used only in tests | `crates/ep9_frontend/src/worker.rs:1-80`; `l1.rs:296-319`; `eval.rs:81`, `:653`; `lib.rs:370` | M |

### 2.2 The passes over the full text for one eval in ep9 (M each; D is the count)

```
 1 source_text: flatten + Latin1 -> String        abi/script.rs:75-85              copy
 2 EVC fingerprint (SipHash-1-3)                  eval_cache.rs:340                hash
 3 EVC full compare on a fingerprint match        eval_cache.rs:291-305            compare
 4 surrogate decode + prescan (layer 0)           eval.rs:76-115; lib.rs:386        scan
 5 to_owned for the worker                        eval.rs:76-115; lib.rs:390        copy
 6 AST parse (with layer-1 stack checks)          eval.rs:188-275                  parse
 7 shim patch walk(s), check_depth x2,            surrogate.rs:324-352;            AST walks
   Allowed::collect, post_checks                  eval.rs:352-363, :494-505
 8 the semantic crate + scope::analyze_eval       eval.rs:188-275; scope/mod.rs:815 AST walks
 9 BytecodeGen of every function + regopt replay  bytecodegen/mod.rs:354-432       codegen
10 UnitBuilder::new: sha256 + source copy         builder.rs:949-951               hash + copy
11 verify: sha256 of the source again             verify.rs:168                    hash
12 EVC keep: key copy                             eval_cache.rs (keep)             copy
```

- D: that is 3-4 full copies and 3 full hashes of the text per miss.
- D: V8 makes no copy of a flat one-byte string (T14), hashes it in O(1) (T5), and makes no content hash at all (T7, T18).

### 2.3 Measured cost (from the R34 profiles and PROGRESS 7.1)

Ratios, ep9 / V8 jitless (M: `PROGRESS.md` 7.1; x64 VM, line b4224644 -> m17-p7):

| workload | b4224644 | m17-p7 | note |
|---|---|---|---|
| multi-inspector-code-load | 0.052 | 0.091 | ep9 score 23.94 -> 41.50 (x1.734) from EVC |
| first-inspector-code-load | 0.086 | 0.088 | |
| octane-code-load | 0.260 | 0.276 | |
| Babylon | 0.774 | 0.854 | |
| mobx-startup | 0.572 | 0.583 | |
| cdjs | 0.738 | 0.740 | |

Other numbers:

- Start-up `-e 0` (M, PROGRESS): ep9 3.32 ms, QuickJS 1.37 ms, node --jitless 15.12 ms.
- Realm compile (M, profiles.md): first 17.0 ms vs node 4.5 ms.
- D: if the 3 code-load workloads were at 1.0, the JetStream geomean would go from 0.614 to 0.735. Method: replace their 3 logs in the mean over 34; (ln(1/0.088) + ln(1/0.091) + ln(1/0.276)) / 34 = 0.180, and e^(ln 0.614 + 0.180) = 0.735.

F1, first-inspector-code-load (Mac, 113 ms per eval; inclusive shares) (M: `profiles.md` F1):

```
 bytecodegen::generate_with      65.3%  ######################################  74 ms
   regopt Emitter::finish        32.9%  ###################                     37 ms (FunctionBuilder::finish 9.1)
   FnGen::statements             18.4%  ##########                              21 ms
   UnitBuilder::finish           10.4%  ######                                  12 ms (verify 7.0, string table 2.8)
 scope::analyze_full              6.4%  ####                                     7 ms
 check_depth + post_checks        5.6%  ###                                      6 ms
 the semantic crate               5.5%  ###                                      6 ms
 prescan::Scanner::run            5.5%  ###                                      6 ms
 AST parse                        4.9%  ###                                    5.6 ms
 GC                               1.7%  #                                        2 ms
```

- Self top, multi (M: profiles.md): `Emitter::finish` 10.9%; `FunctionBuilder::finish` 6.6%; prescan 5.4%; `DefaultHasher::write` (SipHash in `add_const` and `StringTable::intern`) 4.0%; memmove 3.8%; verify 2.5%; `Replay::save_value` 2.0%; `Instruction::operand` 1.8%; `add_const` 1.7%; `DepthPass` 1.6%.
  - D: `Sha256::update` is not in this top 10, so it is below 1.6% self here. It is 5.3% of CPU in the json-parse-inspector realm load (M: `profiles-rest.md:251`).
- octane-code-load (M): the eval compile is 84.4% of the isolate thread's wall time. `compile_eval_at` is 69.8% of CPU, `generate_with` 51.7%, regopt 30.1%.
  - Self: `semaphore_wait_trap` 18.5% (the isolate thread waits for the worker), `Emitter::finish` 11.3%, `FunctionBuilder::finish` 6.3%, prescan 2.9%, SipHash 2.4%, verify 2.3%.
- node, mean ms per iteration (Mac) (M: profiles.md):
  - first: 10.1-10.6 lazy, 32.8-33.0 with `--no-lazy --no-lazy-eval`; ep9 112.7.
  - multi: 2.44, or 10.6-10.7 with `--no-compilation-cache`; ep9 109.6.
  - octane-code-load: 1.77-1.79 lazy, 2.90-2.91 eager; ep9 12.6.
  - D: so eager V8 is 3.3x faster than ep9 on first (33 vs 110 ms) and 4.3x on octane-code-load (2.9 vs 12.6 ms). Laziness is one cause; the cost per function is the other.
- mobx-startup (M: report.md:115): node is 44.1 ms with its cache and 38.4 ms without (1 run each), so node does not depend on the cache there. G (R34): ep9's compile is about 4 ms of 73 ms. So area A moves mobx-startup little.
  - M: 8 iterations share one source text (`utils/StartupBenchmark.js:133-147`; `mobx/benchmark.js` `sourceCodeReuseCount: 8`). The direct `eval` is at one site, so the EVC can hit 7 of every 8 times (D).
- Babylon, cdjs (M: harness.md:119, :157): ep9 compiles the realm eagerly **before** the timed loop; V8 compiles inner functions in iteration 0 (First).
  - D: area A does not move these two through the score today. A lazy compile of realm code would move compile time **into** First. See the risk in lever 1.

**The EVC hit cost (D).**

- Inputs (M): ep9 multi went from 23.94 to 41.50 (x1.734). Iterations 1-20 miss and 21-120 hit (the text cycles `% 20`).
- Assume (G) that First and worst-4 stayed misses.
- Then mean(iterations 2..120) fell by 1.734^3 = 5.21x. With 19 misses and 100 hits at a fraction h of a miss: 19 + 100h = 119 / 5.21, so h = 0.038.
- On the VM a miss is about 5000 / 23.94 = 209 ms (G: the 3 parts of the score were equal before EVC). So a hit costs about 8 ms. node's hit costs about 0.2 ms (M: report.md:108), and JetStream counts it as 1 ms.
- D: even a 0 ms hit moves the multi score only (119/19 / 5.21)^(1/3) = 1.06x more. **For multi and first, the main lever is the miss cost.**

---

## 3. Levers for ep9

The order is by the effect on the 3 code-load workloads (D from 2.3). For every lever, "jitless" means it works the same in a jitless-style build. All levers are front end or runtime work and make no machine code.

```
 ep9 eval miss today (Mac, first)         after lever 1 (EVAL-LAZY)            after lever 1 + 2 + 7
 113 ms |######################|          ~31-35 ms |#######|   (D, G)        toward ~10-15 ms |###| (G)
          codegen 65% dominates             full-text passes dominate          V8 lazy: 10.3 ms
```

### Lever 1. EVAL-LAZY: lazy compile of inner functions, eval and `Function()` first

- **V8 technique:** T1 (lazy SFI + `Compiler::Compile` at the first call, `lazy_eval`), with T3 (PIFE / `!function` eager marks) so that IIFEs stay eager.
- **ep9 files:**
  - `crates/ep9_frontend/src/lazy.rs` (lift Z5), `eval.rs`, `function_ctor.rs`, `bytecodegen/mod.rs` (the job queue over all functions, `:354-432`), `scope/mod.rs`;
  - `crates/ep9_bytecode/src/unit.rs` (a "not compiled yet" function form) and `verify.rs`;
  - `crates/ep9_vm/src/unit.rs` (`LoadedUnit::load`: a lazy entry per function) and the call path (compile at the first call).
- **Workloads:**
  - first-inspector-code-load and multi-inspector-code-load: testN is never compiled.
  - octane-code-load: the functions that are not called at load.
  - D/G size of the effect: after L1, the full passes stay, about 31 ms of the 113 ms (M: report.md:142). So first goes to about 0.088 x 113/33 = 0.30 (D; G that the VM scales as the Mac).
  - multi: (11.19/33 x 10.55/33 x 2.44/6.1)^(1/3) = 0.35 (D). This uses node's Mac First / worst-4 / mean, and a guessed ep9 hit of about 1 ms + 19 misses at 33 ms (G).
- **Size:** L (G).
- **Risk:**
  - Spec order: eval must report every early error before any code runs. The whole text must still be checked (the full parse today; a preparser in lever 2).
  - Scope resolution must be the same for the lazy and the eager compile. V8 fixed this class in 13.8 (`de8fd54e0b`, `b4f67c1a6d`).
  - `Function.prototype.toString` and error positions need the source kept with the unit.
  - GC safety: the first call becomes a compile point, so it must be a GC point. The unit and the source must stay alive while a lazy function can still be called.
  - For **realm scripts** (Babylon, cdjs and the other non-eval workloads), lazy compile moves compile time into First (D from harness.md:119). Keep realm scripts eager until a measurement says otherwise.
- **Test:**
  - A differential test: each lazily compiled function must be byte-equal to its eager form (bytecode, constants, handlers, positions).
  - The test262 eval / `Function` / early-error suites, in debug and release.
  - The 3 code-load workloads per iteration.

### Lever 2. PREPARSE: skip the inner bodies in the front end

- **V8 technique:** T2 (PreParser + PreparseData, with the bookmark and full-parse fallback). T1's `AllowsLazyParsingWithoutUnresolvedVariables` decides how much a preparse must track.
- **ep9 files:** a new preparse module in `crates/ep9_frontend/src` (or a parser patch next to `third_party/patches/oxc/0002`); `prescan.rs` (it may become the preparser); `scope/mod.rs` (context allocation from the recorded flags); `lazy.rs`; `eval.rs`.
- **Workloads:** the same 3 code-load workloads. After lever 1 the full passes are 27.9% of today's compile (M: report.md:142). Node's lazy compile is 10.3 ms per text (M).
- **Size:** XL (G).
- **Risk:**
  - Early errors: the preparser must report every error that the full parser reports, with the same message and position. V8 rewinds and parses fully when it cannot name an error (T2).
  - The per-variable flags must be enough for context allocation (V8 needs `is_used`, `maybe_assigned` and `has_forced_context_allocation`).
  - the parser crate has no preparse mode, so this is a new patch or our own scanner (cost of upkeep).
  - Determinism (H23): the stack check must still give the same RangeError.
- **Test:** test262 negative syntax tests through the preparse path; a fuzz differential of the full parse and the preparse (the same error or no error).

### Lever 3. EVC-HIT-SHARE: a cheap EVC hit (no deep copy, no new load)

- **V8 technique:** T4 as in 13.8 (`ee5e4b792d`: reuse the JSFunction / SFI tree on a hit) and T5 (cheap hash, one flatten).
- **ep9 files:** `crates/ep9_vm/src/eval_cache.rs` (`get` `:536-544`, `fingerprint` `:340`); `crates/ep9_vm/src/abi/script.rs` (`source_text` `:75-85`, `compile_cached` `:262-342`, `load_kept` `:348-363`); `crates/ep9_vm/src/unit.rs` (`LoadedUnit::load` `:93-244`: reuse the loaded unit).
- **Steps:**
  - (a) share the unit (no `u.unit.clone()`);
  - (b) on a hit, reuse the loaded unit (atoms, constants, FunctionInfos) and make only the fresh closure objects;
  - (c) hash the flat Latin-1 / UTF-16 units in place instead of building a Rust `String` first;
  - (d) a length-and-samples prefilter before the keyed hash.
- **Workloads:** multi-inspector-code-load. The bound is about 1.06x until lever 1 lands (D, 2.3). After lever 1 the unit is small, and the hit cost is mostly steps (c) and (d). mobx-startup can hit 7 of 8 iterations (D).
- **Size:** M (G).
- **Risk:**
  - Observable effects: every inner closure must still be a new object, and the host check must still run on a hit (it does: MC-w26-7, `abi/script.rs:296-300`).
  - Feedback: V8 keeps feedback per native context (`AddToJSFunctionMap`). ep9 starts cold at each hit (MC-w69-2). Sharing feedback across realms would be wrong; within a realm it is a choice for the owner.
  - The R20 section 7 HashDoS rule still applies to (d): a prefilter may only skip work, never decide a match.
  - GC: the kept units must stay alive while an entry names them (RT-UNIT-FREE note in W8-LEVERS-EVC, `docs/decisions-log.md:7092`).
  - EVC-HOOK-PURE is still open (W8-LEVERS-EVC).
- **Test:** inner closures differ across hits (`f !== g`); feedback stays per realm; per-iteration times of multi; R-C 0.

### Lever 4. REGOPT-STREAM: a streaming register optimizer

- **V8 technique:** T11. Flush only at a bound label that has a jump to it, at loop headers, jump tables and try begins.
- **ep9 files:** `crates/ep9_frontend/src/bytecodegen/regopt.rs` (the record / replay and rules O1-O13); `crates/ep9_bytecode/src/builder.rs` (`FunctionBuilder` `bind`, labels, `finish` `:643`, rule O13 `:1135` and on).
- **Workloads:**
  - octane-code-load: regopt is 30.1% of CPU (M).
  - first and multi until lever 1: `Emitter::finish` is 32.9% inclusive (M).
  - The runtime of all eval code that runs (G).
- **Size:** L (G). The rules need whole-function facts (M: `regopt.rs:13-15`).
- **Risk:**
  - The bytecode changes, so the handler-count and R-C gates and all goldens move. The output must stay deterministic (H23).
  - The rules that use a whole-function fact need a streaming form, or they are lost; the bytecode may get slower.
- **Test:** test262 and the bench outputs byte-equal in behaviour; the instruction count per workload against today; the regopt golden tests rewritten.

### Lever 5. VERIFY-TRUST-OWN: do not fully verify units the front end just made

- **V8 technique:** T18 (V8 has no bytecode verifier).
- **ep9 files:** `crates/ep9_bytecode/src/builder.rs:1020-1113` (`UnitBuilder::finish` -> `verify`); `crates/ep9_bytecode/src/verify.rs:153-170`.
  - Keep the full verify for decoded units (the A1 cache and the AOT container), in debug and in fuzz builds.
- **Workloads:** the 3 code-load workloads. verify is 7.0% inclusive on first and 2.3-2.5% self (M).
- **Size:** S for the code; this is an owner call (ADR H02, trust boundary).
- **Risk:** a front-end bug becomes undefined behaviour in the interpreter instead of a VerifyError. Mitigation: verify in CI debug, in fuzz, and in a sampled release mode.
- **Test:** the corpus in debug with verify on; fuzz with verify on; release timings.

### Lever 6. COMPILE-HASH-FAST: interned ids and a fast seeded hash in the compiler

- **V8 technique:** T12 (the constant pool keyed on a pointer + a stored hash) and T13 (interning once at scan time, seeded hash).
- **ep9 files:**
  - `crates/ep9_bytecode/src/builder.rs:302` (`const_index`), `:406-416` (`add_const`), `:1117-1133` (`StringTable`);
  - `crates/ep9_frontend/src/bytecodegen/regopt.rs` (HashMap / BTreeMap state);
  - `bytecodegen/mod.rs` (UnitCtx: intern once and pass ids).
- **Workloads:** the 3 code-load workloads. `DefaultHasher::write` is 4.0% self, `add_const` 1.7%, and part of the 3.8% memmove (the key clones) (M, D).
- **Size:** S-M (G).
- **Risk:**
  - HashDoS: keys come from JS text (R20 section 7), so use a keyed fast hash, as V8 seeds its hash.
  - Determinism: the bytecode must not depend on map iteration order. Check that no code iterates these maps to emit.
- **Test:** the unit digest of the corpus does not change (same bytes); compile time of the inspector text.

### Lever 7. FULL-TEXT-DIET: fewer copies and hashes of the whole source

- **V8 technique:** T14 (no copy of a flat one-byte string), T5 (O(1) hash) and T7 (the code cache keys on length + flags, not on the content).
- **ep9 files:**
  - `crates/ep9_bytecode/src/builder.rs:945-962` (skip `sha256` for units that are never serialized, or compute it when one is serialized);
  - `verify.rs:168` (the second `sha256`);
  - one shared `Arc<str>` / `Rc<str>` for the EVC key, the worker job and the embedded source: `abi/script.rs:75-85`, `lib.rs:390`, `builder.rs:951`, `eval_cache.rs` keep;
  - `prescan` folded into the first scan (see lever 8).
- **Workloads:** the 3 code-load workloads after lever 1, when the full passes dominate (D, 2.2); start-up and realm compile (17.0 vs 4.5 ms, M).
- **Size:** S-M (G).
- **Risk:**
  - The source hash is in the unit format (H02; `serialize.rs:501`, `:1054`), so only units that never leave the process may skip it.
  - Eval units never reach the A1 cache (KR-2), so skipping the hash there is safe (D).
  - The source must stay intact for `toString`.
- **Test:** the serialize round-trip tests; a test that an eval unit with no hash cannot be serialized by mistake; compile time.

### Lever 8. DEPTH-ONE-CHECK: lean on the layer-1 stack check

- **V8 technique:** T15 (one `CheckStackOverflow` in the parser, no separate depth passes).
- **ep9 files:** `crates/ep9_frontend/src/lib.rs:386-388` (layer 0 prescan), `:537-550` (`check_depth`, layer 2), `eval.rs:188-275` (`check_depth` twice), `l1.rs:1-35`.
- **Workloads:** the 3 code-load workloads: prescan 5.5% and check_depth + post_checks 5.6% on first (M).
- **Size:** M (G); an owner call (H01, H23-Q10).
- **Risk:** layer 2 also sets the stack budget for the later passes ("depth x PASS_PER_LEVEL x M > sp - limit", M: `l1.rs:13`). If it is removed, every later walk needs its own stop that gives the same RangeError on every caller stack (H23 determinism).
- **Test:** the depth test set (`depth_tests.rs`) on both paths; fuzz deep nesting.

### Lever 9. UNIT-FREE: drop units no one can reach

- **V8 technique:** T8 (bytecode flushing + eval cache ageing).
- **ep9 files:** `crates/ep9_vm/src/abi/script.rs:120-141` (`rt.units` push), `crates/ep9_vm/src/unit.rs`, `crates/ep9_vm/src/eval_cache.rs` (entries hold units), the GC roots of units.
- **Workloads:** multi-inspector-code-load memory (2.04 GB peak RSS, M). The speed effect is small: GC is 1.7% of wall (M).
- **Size:** M (G); route RT-UNIT-FREE exists.
- **Risk:** GC safety. Frames, closures, FunctionInfos and EVC entries all name units. A freed unit that is still named is a use-after-free.
- **Test:** a GC-stress run of multi; a test that a closure that outlives its eval unit still runs.

### Lever 10. SCRIPT-CACHE: an in-memory script cache and the A1 cache on

- **V8 technique:** T6 (in-isolate script cache) and T7 (the code cache, bytecode only).
- **ep9 files:** `crates/ep9_vm/src/abi/script.rs` (`load_entry` `:120-141`); `crates/ep9_unit/src/cache.rs` (A1, off by default).
- **Workloads:** start-up and realm compile (outside the JetStream score, M: harness.md:119). It does not move the code-load workloads: eval is not served by a code cache in V8 either (D).
- **Size:** M (G).
- **Risk:** key soundness (the source and every option that changes the bytecode); a stale cache file; the rule that a hit verifies (KR-2 / A1).
- **Test:** the A1 tests; the realm-load time of the JSON workloads (14.6% / 12.8% of CPU is the realm compile, M: `profiles-rest.md:226`, `:372`).

### Lever 11. FN-CTOR-ONE-PARSE

- **V8 technique:** T16 (`parameters_end_pos`).
- **ep9 files:** `crates/ep9_frontend/src/function_ctor.rs` (3 parses -> 1 + an end-position check).
- **Workloads:** none of the targets for sure (G). It helps any workload that calls `new Function` in a loop.
- **Size:** S-M (G).
- **Risk:** spec order: CreateDynamicFunction checks the parameters and the body each alone. A single parse must still reject `"a){", "}"`-style texts that close the list early. V8 checks that the list ends at `parameters_end_pos`.
- **Test:** the test262 `Function` / `CreateDynamicFunction` tests; the injection cases.

### Lever 12. STRING-ADD-FOLD

- **V8 technique:** T17 (`e186919ae3`, new in 13.8).
- **ep9 files:** `crates/ep9_frontend/src/bytecodegen` (the binary `+` emit), or an AST pass.
- **Workloads:** small, G (the bytecode is shorter where code joins string literals).
- **Size:** S (G).
- **Risk:** fold only string literals, and only where the left value is already a string, so the ToPrimitive / ToString calls stay the same (V8 folds only into the left side). `1 + 2 + "c"` must stay `"3c"`.
- **Test:** test262 addition tests; a golden file per fold form.

### Lever 13 (small). EVAL-INLINE-SMALL

- **V8 technique:** T19's reverse. V8 compiles eval on the calling thread.
- **ep9 files:** `crates/ep9_frontend/src/eval.rs:81`, `:653`; `lib.rs:370`; `l1.rs:296-319` (`Stack::Inline` exists; only tests use it).
- **Workloads:** none of the 3 targets: their texts are big and need the worker stack (G). It helps code with many small evals (G).
- **Size:** S (G).
- **Risk:** the same RangeError on every caller stack (H23-Q10), which the inline rule in `l1.rs:6-7` already covers.
- **Test:** the depth tests with inline on; a micro test of 10^5 small evals.

---

## 4. Open questions

1. **The 13.6 hit pattern on multi.** 13.6 caches on the second put, and same-length texts share the trivial hash (T4, T5). Measure node 24.22 (13.6) per iteration on the x64 VM, and a 13.8-based d8 or node, with `--jitless`. This decides how much the V8 13.8 target moves the multi ratio by itself (D: if 13.6 hits later than 13.8, the 13.8 baseline is faster on multi).
2. Does the VM run hit the 1 ms floor on multi (R34 open question 6)? It changes the bound of lever 3.
3. Lever 2: a parser-crate patch for a preparse mode, or our own preparser on top of `prescan`? This is a question of upkeep cost against speed. Owner call.
4. Lever 1 for realm scripts: does lazy compile lower the score of non-eval workloads by moving compile time into First? Measure on Babylon, cdjs and mobx-startup before the change reaches realm scripts.
5. Are the two SHA-256 passes visible on the x64 VM (is the SIMD block body in use there)? Profile one first-inspector iteration on ep9-x64.
6. Owner calls: verifier trust for own units (lever 5, H02); dropping depth layers (lever 8, H01 / H23); EVC-HOOK-PURE; feedback sharing on EVC hits (lever 3).
7. In V8 13.8 a hit reuses one JSFunction per native context. What does V8 do when the same eval runs again while a first call of it is still on the stack (recursion through eval)? This matters if lever 3 reuses ep9's loaded unit. Read `compiler.cc:3294-3310` with `IncrementClosureCount` in more depth.
8. T17 for ep9: does ep9 fold string literals already? Not checked in this round.
9. The effect numbers for levers 1-3 are D from Mac profiles with G inputs. A prototype measurement on the VM must confirm them before any gate claim.
