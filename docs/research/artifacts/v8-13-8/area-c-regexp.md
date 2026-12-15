# R35 / area C: RegExp in V8 13.8 (--jitless) and in ep9

Key: `c-regexp`. Owner ask (2026-12-13): "We will target to v8 13.8 soon, so we need to learn how they optimize everything as well."

- Scope: the RegExp engine (in --jitless this is the Irregexp bytecode interpreter) and all the work around it: literals, exec, `lastIndex`, the result object, `match` / `replace` / `split` / `search` / `test`, and the caches.
- Sources: V8 at tag 13.8.258.54 (and 13.6.233.17 for what changed), read only through git objects of the local clone. ep9 at `origin/m2/m16`. Data: `pack1` = data pack 1, local and not in the repo (PROGRESS.md, jetstream-why/profiles.md, profiles-rest.md, workloads.md).
- Marks: M = read in the named code line or file. D = derived (how is said). G = guess.
- Cite forms: `v8/v8@13.8.258.54 path:line`, `ep9@origin/m2/m16 path:line`, `pack1 file:line`. I used no web page (M).
- Targets (from the task): regexp-octane (exec 44.6% of CPU, of which the backtracking engine is 35.0%), OfflineAssembler (glue 44.0%, engine 16.8%, cache scan 5.0%), js-tokens (glue 27.6%, engine 26.3%).

## 0. The picture

```
one RegExp operation        V8 13.8 --jitless                         ep9 origin/m2/m16
--------------------------  ----------------------------------------  ------------------------------------------
/re/ literal evaluated      copy a boilerplate (data shared)    T9    new object, flags, table entry each time
str.match(re)               map + const check, then the kernel  T10   GetMethod(@@match), then a generic Call
                            (no GetMethod, no Call)             T12
lastIndex, flags            one field load, flag bits           T11   cached field slot, flags fuse (close)
                                                                T23
pattern is a plain literal  StringSearch / SIMD count           T7    (none): RX0
                                                                T18
other patterns              bytecode interpreter: threaded,     T1-6  backtracker (RX0)
                            SKIP_UNTIL_*, BM skip, fixed loops
result array                fixed map, fields in the object,    T13   cached shape, fields out of line;
                            slices, 1-char table                T16   copies in the builtins
global match / replace      one builtin loop, no lastIndex IO   T17   loop: RegExpExec + Get/Set lastIndex
replace with "$"            template parsed once, slice builder T19   template read at each match, Vec<u16>
split                       no splitter object                  T22   a splitter and a 2nd searcher per call
caches                      results caches, cleared at full GC  T21   glue caches, cleared at every GC
```

## 1. V8 13.8 techniques

Each technique: what it does; where; the fast-path conditions and the slow path it avoids; whether it works under --jitless; what changed 13.6.233.17 -> 13.8.258.54.

Rule for "works under --jitless": `--jitless` means "Disable runtime allocation of executable memory" (M: v8/v8@13.8.258.54 src/flags/flag-definitions.h:833-838). Built-ins written in CSA and Torque, the runtime C++ and the bytecode interpreter are machine code made at build time, so they still run (D: from that flag text). The full list of jitless implications touches no RegExp cache, constness or peephole flag; it only turns on `regexp_interpret_all` (M: v8/v8@13.8.258.54 src/flags/flag-definitions.h:723, :843-857).

### T1. Jitless = Irregexp bytecode for every RegExp, no tier-up

- What: `--jitless` implies `regexp_interpret_all` (M: v8/v8@13.8.258.54 src/flags/flag-definitions.h:847). `regexp_interpret_all` turns off `regexp_tier_up` (M: same file :2903, :2909, :2912). `ShouldProduceBytecode()` is then always true (M: v8/v8@13.8.258.54 src/objects/js-regexp.cc:417-420). So the compiler always uses `RegExpBytecodeGenerator` (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:1052-1054), and the native code branch has `DCHECK(!v8_flags.jitless)` (M: same file :1010).
- Where the tier-up would be (not taken in jitless): subjects of 1000 or more units mark tier-up (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:835; src/objects/js-regexp.h:138), and the interpreter returns RETRY when marked (M: v8/v8@13.8.258.54 src/regexp/regexp-interpreter.cc:1180-1205).
- Fast path / slow path: none; this is the base. In jitless V8 never pays native compile time, and never gets native speed (D).
- --jitless: yes (it is the jitless path) (M: flag-definitions.h:847).
- 13.6 -> 13.8: no change; 13.6 has the same implication (M: v8/v8@13.6.233.17 src/flags/flag-definitions.h:832; read before this file was written).

### T2. The interpreter core: threaded dispatch, small backtrack stack, checks only on backtrack

- What: `RawMatch` runs bytecodes with a dispatch table of label addresses (computed goto) when the compiler supports it and the build sets `v8_enable_regexp_interpreter_threaded_dispatch` (M: v8/v8@13.8.258.54 src/regexp/regexp-interpreter.cc:28-33, :341-362, :396-478). That build argument is true by default (M: v8/v8@13.8.258.54 BUILD.gn:298, :1311-1313). The backtrack stack is a small vector held in the frame with a size cap (M: regexp-interpreter.cc:128-165). The backtrack limit and the interrupt check run only on `POP_BT`, not on every bytecode (M: regexp-interpreter.cc:536-550; `HandleInterrupts` :264-322).
- Fast path: each bytecode handler ends in a jump through the table: no central switch, no per-step poll (M: :348-354). Slow path avoided: a switch loop with a branch per step (D).
- --jitless: yes (the interpreter is C++ built into the binary) (D: flag text above).
- 13.6 -> 13.8: only `CHECK_GREEDY` renamed `CHECK_FIXED_LENGTH` (M: commit df20105ccf "[regexp] Rename "greedy loops" to "fixed length""; the interpreter diff is 4 lines, `git diff --stat`).

### T3. Peephole: scan loops become one SKIP_UNTIL_* bytecode

- What: after code generation a peephole pass finds 6 bytecode sequences that scan forward and replaces each with one bytecode that loops inside its handler (M: v8/v8@13.8.258.54 src/regexp/regexp-bytecode-peephole.cc:503-607):

  | sequence (M: peephole.cc) | new bytecode | handler (M: regexp-interpreter.cc) |
  |---|---|---|
  | LOAD_CURRENT_CHAR, CHECK_BIT_IN_TABLE, ADVANCE_CP_AND_GOTO (:503-509) | SKIP_UNTIL_BIT_IN_TABLE | :983 |
  | CHECK_CURRENT_POSITION, LOAD_CURRENT_CHAR_UNCHECKED, CHECK_CHAR, ADVANCE_CP_AND_GOTO (:517-524) | SKIP_UNTIL_CHAR_POS_CHECKED | :966 |
  | same with AND_CHECK_CHAR (:533-540) | SKIP_UNTIL_CHAR_AND | :948 |
  | LOAD_CURRENT_CHAR, CHECK_CHAR, ADVANCE_CP_AND_GOTO (:555-561) | SKIP_UNTIL_CHAR | :933 |
  | LOAD_CURRENT_CHAR, CHECK_CHAR, CHECK_CHAR, ADVANCE_CP_AND_GOTO (:569-579) | SKIP_UNTIL_CHAR_OR_CHAR | :1018 |
  | LOAD_CURRENT_CHAR, CHECK_GT, CHECK_BIT_IN_TABLE, GOTO, ADVANCE_CP_AND_GOTO (:589-607) | SKIP_UNTIL_GT_OR_NOT_BIT_IN_TABLE | :998 |

- The sequences come from the compiler: the Boyer-Moore single-character skip emits exactly LOAD_CURRENT_CHAR + CHECK_CHAR + ADVANCE + GOTO (M: v8/v8@13.8.258.54 src/regexp/regexp-compiler.cc:3046-3058), and the table skip emits SKIP_UNTIL_BIT_IN_TABLE directly in the bytecode generator (M: v8/v8@13.8.258.54 src/regexp/regexp-bytecode-generator.cc:334-344).
- Fast path: one dispatch per scan instead of 3-5 per subject position (D: count of bytecodes in each sequence). Condition: `regexp_peephole_optimization`, on by default on little-endian (M: flag-definitions.h:2916).
- --jitless: yes (works on bytecode only) (D).
- 13.6 -> 13.8: one comment line ("bytecudes" -> "bytecodes") (M: `git diff` of peephole.cc). It comes from 2b9d3b06a5 "[regexp] Fix Trace copy constructor" (D: that commit changes 2 lines of peephole.cc, the same as the range diff stat).

### T4. Search help made by the compiler: Boyer-Moore-like skip, quick check, sample of the first subject

- What: for an unanchored pattern the compiler looks up to `kMaxLookaheadForBoyerMoore = 8` characters ahead (M: v8/v8@13.8.258.54 src/regexp/regexp-compiler.h:47), keeps a 128-entry set per position (two-byte chars taken mod 128) (M: :146-169), picks the best window and emits a skip: a single-char loop or a 128-entry table skip (M: regexp-compiler.cc:3009-3079, :3310-3354). Patterns that eat 2 chars or fewer get no skip (M: regexp-compiler.h:50). The "quick check" loads the next characters and does one mask-and-compare to drop an alternative (M: regexp-compiler.h:60-108; regexp-compiler.cc:1573-1600). A 128-char sample from the middle of the first subject feeds a frequency table that decides whether a char set is narrow enough (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:979-993; regexp-compiler.h:418).
- Bytecode limit: `RegExpBytecodeGenerator::CanReadUnaligned()` returns false (M: v8/v8@13.8.258.54 src/regexp/regexp-bytecode-generator.h:30), so `CalculatePreloadCharacters` gives 1 (M: regexp-compiler.cc:2732-2749). So in jitless 13.8 the quick check looks at 1 character, not 2 or 4 (D: from those two lines and the DCHECK at regexp-compiler.cc:1586-1587). `SkipUntilBitInTableUseSimd` is false in the base class (M: v8/v8@13.8.258.54 src/regexp/regexp-macro-assembler.h:115), so the bytecode gets no SIMD nibble table (D).
- Fast path: positions that cannot start a match are skipped 1..8 at a time without running the pattern (D: from the skip code). Slow path avoided: a full match attempt at each position.
- --jitless: yes, both are made by the shared compiler and emitted as bytecode (M: bytecode-generator.cc:334-344; D).
- 13.6 -> 13.8 (all in the shared compiler, so they change bytecode too; D: regexp-compiler.cc feeds both back ends):
  - 6d1d11242b "[regexp] Slightly faster and more compact code": in a success state `Trace::Flush` pushes nothing and does not update the position (M: commit message and hunk at regexp-compiler.cc:510-528 of the diff).
  - 0dd2318b52 "[regexp] Remove DeferredAction class": "No functional change intended", Trace 128 -> 120 bytes (M: message).
  - 6bb32bd2c1 "[regexp] Clean up state for fixed length loop": Trace one word smaller (M: message).
  - 74fa90e90a "[regexp] A lower compiler recursion limit for MACOS": `kMaxRecursion` 50 on macOS, 100 elsewhere (M: v8/v8@13.8.258.54 src/regexp/regexp-compiler.h:542-544). This can make a deep pattern less optimized on macOS only (G).
  - 215260306a reverts "[regexp] Fix common prefix extraction when reading backwards" (9afafebf59) (M: message). 9afafebf59 is an ancestor of both tags (M: `git merge-base --is-ancestor`), so 13.8 is back to the old prefix rule for look-behind (D).

### T5. Fixed-length loops (called "greedy loops" before 13.8)

- What: a greedy loop whose body has a fixed length (for example `\s*`, `.*`, `[a-z]+`) pushes no backtrack entry per turn; on backtrack it steps back by the body length (M: v8/v8@13.8.258.54 src/regexp/regexp-compiler.cc:2709-2723, :3233-3241, `EmitFixedLengthLoop` :3269; interpreter `CHECK_FIXED_LENGTH` src/regexp/regexp-interpreter.cc:581-586).
- Fast path: loops of single chars or classes with no captures inside (D: `FixedLengthLoopLengthForAlternative` must not return `kNodeIsTooComplexForFixedLengthLoops`, :3236-3239). Slow path avoided: one backtrack stack push and pop per character.
- --jitless: yes (bytecode `CHECK_FIXED_LENGTH`) (M: interpreter :581).
- 13.6 -> 13.8: rename only (df20105ccf), state clean-up (6bb32bd2c1) (M: messages).

### T6. Anchors: no search loop for `^` or sticky; end-anchored starts near the end

- What: the compiler adds the `.*?` search prefix only when the tree is not anchored at the start and the flags are not sticky (M: v8/v8@13.8.258.54 src/regexp/regexp-compiler.cc:4062). A pattern anchored at the end only, with a known max length, starts `max_length` before the end (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:1076-1083).
- --jitless: yes (compiler side) (D).
- 13.6 -> 13.8: no change (D: no commit on these lines in the log).

### T7. Atom RegExps: plain literals skip the regexp engine

- What: if the pattern parses as one literal (`simple`), or as an atom with no captures, and it is not `i`, not `y`, and not "few different characters", V8 stores `AtomRegExpData` and matches with string search (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:258-277). "Few different characters" = in the first 8 units, at least 3x as many units as different ones (M: regexp.cc:175-193): such patterns run faster in the regexp engine (M: comment :173-174).
- String search picks a method by pattern length: one char = `memchr` for one-byte (M: v8/v8@13.8.258.54 src/strings/string-search.h:199-246); under 7 chars = linear search (M: :43, :70-75); else an "initial" search that switches to Boyer-Moore-Horspool and then full Boyer-Moore when a "badness" count goes above 0 (M: :423-457, :506-529).
- Where it runs: `AtomExecRawImpl` (M: regexp.cc:396-510); CSA `RegExpExecAtom` uses `StringIndexOf` (M: v8/v8@13.8.258.54 src/builtins/builtins-regexp-gen.cc:1068-1153); the generic exec switches on the data type (M: builtins-regexp-gen.cc:625-914).
- Slow path avoided: compile + interpreter run for literal patterns (D).
- --jitless: yes (C++ / CSA only) (D).
- 13.6 -> 13.8: the global one-char case got SIMD (T18) (M: log).

### T8. RegExpData shared through the compilation cache; compile per encoding at first use

- What: `RegExp::Compile` looks up (source, flags) in `CompilationCacheRegExp` and reuses the same `RegExpData`, so every RegExp object with that source shares one compiled form (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:210-225, :285-288; src/codegen/compilation-cache.h:105-130, 2 generations :116). Bytecode is made at the first exec, one per subject encoding (one-byte / two-byte) (M: regexp.cc:294-317, :531-556, :724-739).
- --jitless: yes (D).
- 13.6 -> 13.8: the compilation-cache.cc changes are eval only (M: log shows ee5e4b792d, 0eb835447d, 005d23fe59, c75955ebb3, bada662c1a, all eval).

### T9. RegExp literal boilerplate in the literal feedback slot

- What: the Ignition handler `CreateRegExpLiteral` calls the CSA `CreateRegExpLiteral` (M: v8/v8@13.8.258.54 src/interpreter/interpreter-generator.cc:2499-2514). If the literal slot holds a `RegExpBoilerplateDescription`, it allocates `JSRegExp::Size()` bytes inline and copies the initial map, the data pointer, the source, the flags, and `lastIndex = 0` (M: v8/v8@13.8.258.54 src/builtins/builtins-constructor-gen.cc:481-539). The first evaluation only pre-initializes the slot; the second makes the boilerplate (M: v8/v8@13.8.258.54 src/runtime/runtime-literals.cc:595-644).
- Fast path conditions: a feedback vector exists and the slot has a boilerplate (M: builtins-constructor-gen.cc:486, :492). Slow path avoided: parse, cache lookup, flags parse, data creation; the shared data already holds the bytecode (D).
- --jitless: yes (handler and CSA are build-time code) (D).
- 13.6 -> 13.8: `LoadContextElement` -> `LoadContextElementNoCell` only (M: `git diff`).

### T10. The fast-RegExp check: maps and descriptor constness, not lookups

- What: one check says "this RegExp and its prototype are unmodified": RegExp species protector intact; object map == the initial RegExp map (only `lastIndex` own); `lastIndex` is a positive Smi; the prototype's map == the initial prototype map; and the `exec` descriptor (plus the `@@match` / `@@search` / `@@replace` / `@@split` one for those builtins) is still const, optionally with the value the original builtin (M: v8/v8@13.8.258.54 src/builtins/builtins-regexp-gen.cc:916-1040; src/codegen/code-stub-assembler.cc:18371-18446). The runtime copy checks the same, minus the value (M: v8/v8@13.8.258.54 src/regexp/regexp-utils.cc:139-184). Torque wrappers (M: v8/v8@13.8.258.54 src/builtins/regexp.tq:9-39).
- Slow path avoided: `Get(R, "exec")`, `Get(R, "flags")` (8 getter calls), `ToLength(lastIndex)`, `Get(R, @@match)` on every call (D: spec steps the fast path skips).
- Why constness works: a store to a const field must change the descriptor (map update), so the check sees it with no hook in plain stores (G: map-updater code not read here).
- --jitless: yes; no jitless implication touches constness (M: implication list :723, :843-857).
- 13.6 -> 13.8: context accessor renames only (M: diff of builtins-regexp-gen.cc).

### T11. `lastIndex` is a fixed in-object field

- What: `lastIndex` sits right after the header (M: builtins-constructor-gen.cc:501); fast load and store are one field access (M: builtins-regexp-gen.cc:150-179). `LoadLastIndexAsLength` skips `ToLength` for a positive Smi (M: regexp.tq:339-357; store :360-368).
- --jitless: yes (D). 13.6 -> 13.8: no change (M: no commit on regexp.tq).

### T12. String methods call the RegExp kernel directly

- What: `String.prototype.match` / `search`: if the argument passes `IsFastRegExpForMatch` / `ForSearch`, call `RegExpMatchFast` / `RegExpSearchFast` directly: no `GetMethod(@@match)` and no JS-level `Call` (M: v8/v8@13.8.258.54 src/builtins/string-match-search.tq:7-47). `replace`: a descriptor check on `REGEXP_REPLACE_FUNCTION_INDEX`, then `Builtin::kRegExpReplace` (M: v8/v8@13.8.258.54 src/builtins/builtins-string-gen.cc:1256-1287). `split` goes to `kRegExpSplit` (M: :1619).
- Slow path (only when the check fails): `GetMethod`, `Call` (M: string-match-search.tq:48-70).
- --jitless: yes (D). 13.6 -> 13.8: no change (M: no commit on string-match-search.tq).

### T13. The exec result: a fixed map with fields in the object

- What: `AllocateRegExpResult` uses `REGEXP_RESULT_MAP_INDEX`, size `JSRegExpResult::kSize`, with `index`, `input`, `groups` (and hidden fields for lazy `indices`) in the object, elements `PACKED_ELEMENTS` (M: builtins-regexp-gen.cc:55-148). Captures are `SubString` calls (M: :198-393). Named groups: a dictionary object built from the `capture_name_map`, whose names were internalized at compile time (M: builtins-regexp-gen.cc:198-393; v8/v8@13.8.258.54 src/regexp/regexp.cc:588-619).
- Slow path avoided: per-key `CreateDataProperty`, shape transitions, name interning per match (D).
- --jitless: yes (D). 13.6 -> 13.8: map load renames only (M: diff).

### T14. Registers and last-match info with no allocation per exec

- What: a static offsets vector of 128 ints is lent to each exec (M: v8/v8@13.8.258.54 src/execution/isolate.h:1549; builtins-regexp-gen.cc:417-458, free :460-493; src/regexp/regexp-result-vector.h:14-37). After a match the registers are copied into the context's `RegExpMatchInfo` (M: builtins-regexp-gen.cc:502-566; regexp.cc:896-923). A bigger vector is allocated only when the pattern has more registers (M: :417-458).
- --jitless: yes (D). 13.6 -> 13.8: no change (D: no commit on these files except renames).

### T15. `test()` makes no result object

- M: v8/v8@13.8.258.54 src/builtins/regexp-test.tq:11-34 uses `RegExpPrototypeExecBodyWithoutResult` (M: regexp.tq:86-120).
- --jitless: yes (D). 13.6 -> 13.8: no change.

### T16. `SubString`: slices and a one-char table

- What: length 0 gives the empty string; length 1 gives `StringFromSingleCharCode`, which for one-byte codes reads an isolate-wide single-character string cache (M: v8/v8@13.8.258.54 src/builtins/builtins-string-gen.cc:2057-2060, :2131-2136; src/codegen/code-stub-assembler.cc:8778-8793); length >= `SlicedString::kMinLength` (13) gives a sliced string (M: builtins-string-gen.cc:2078; src/objects/string.h:1137); else a copy (M: :2108).
- --jitless: yes (D). 13.6 -> 13.8: no change.

### T17. Global match in one builtin call

- What: `RegExp.prototype[@@match]` with `g` on a fast RegExp: atom data -> runtime `RegExpMatchGlobalAtom`; else `RegExpMatchGlobal` (M: v8/v8@13.8.258.54 src/builtins/regexp-match.tq:28-160, the branch :60-69). `RegExpMatchGlobal` calls `RegExpExecInternal_Batched` and pushes one `SubString` per match into a growable array; no result object and no `lastIndex` Get/Set per match (M: builtins-regexp-gen.cc:1880-2092). With bytecode the runner takes one match per batch ("Global loop in interpreted regexp is not implemented") (M: v8/v8@13.8.258.54 src/regexp/regexp.cc:1143-1206, the comment :1166), but the loop stays in built-in code (D).
- Atom global match: the result is the pattern string N times (a memset of one pointer), plus a small cache of (subject, pattern) -> (count, last index) (M: v8/v8@13.8.258.54 src/runtime/runtime-regexp.cc:2358-2441; src/regexp/regexp.h:266-285; regexp.cc:1403-1456).
- Conditions: fast RegExp (T10) and `g` (M: builtins-regexp-gen.cc:2054-2055). Final `lastIndex` is 0 (M: runtime-regexp.cc:2389-2390).
- --jitless: yes (D). 13.6 -> 13.8: see T18.

### T18. SIMD count for a global one-char atom (new in 13.8)

- What: for `str.match(/x/g)` with a one-char atom, a vector compare from a portable SIMD library counts matches lane by lane, reduces every 255 blocks, and keeps the last match block (M: v8/v8@13.8.258.54 src/runtime/runtime-regexp.cc:2165-2256; dispatch :2307-2354). Patterns of more chars use `StringSearch` in a loop (M: :2285-2305).
- --jitless: yes. It is runtime C++ and does not read `regexp_simd` (M: `git grep regexp_simd` finds no use in runtime-regexp.cc or regexp.cc; the flag text says "for regexp jit code", flag-definitions.h:2953).
- 13.6 -> 13.8: new. 36f07e9a04 landed, 4563957aaf reverted it, 1cb68a06f8 relanded it on 2025-05-06 with "Accumulate number of matches after a cache hit instead of overwriting them" (M: log and message; diffstat runtime-regexp.cc +95/-7).

### T19. Global replace with a string: three fast forms

- Dispatch (M: v8/v8@13.8.258.54 src/builtins/regexp-replace.tq:176-210):
  - no `$` in the replacement, global: `RegExpReplaceGlobalSimpleString`, batched exec plus `AppendStringSlice` of each gap and the replacement (M: regexp-replace.tq:148-157; builtins-regexp-gen.cc:2094-2154).
  - no `$`, not global: exec without a result, then two `SubString`s (M: regexp-replace.tq:159-173).
  - `$` in the replacement: runtime `RegExpReplaceRT` -> `IsUnmodifiedRegExp` -> `RegExpReplace` (M: v8/v8@13.8.258.54 src/runtime/runtime-regexp.cc:1910-1935, :1439-1551) -> `StringReplaceGlobalRegExpWithString`: `CompiledReplacement` parses the template once into parts (subject slices, capture refs) and applies them per match; a `ReplacementStringBuilder` stores subject slices as Smi pairs (M: runtime-regexp.cc:87-438, :653-735). Special cases: atom pattern (M: :572) and empty replacement (M: :738-839).
- --jitless: yes (D).
- 13.6 -> 13.8: 5c5d43f288 "Implement getting 'flags' property for RegExp.p.@@replace": the slow `RegExpReplaceRT` now reads `flags` (a spec fix, v8:13174) (M: message and diff). The fast paths do not change (M: no commit on regexp-replace.tq).

### T20. Global replace with a function

- What: `RegExpReplaceFastGlobalCallable`: `RegExpExecMultiple` collects all matches (and captures) in the runtime, then Torque calls the function per match and joins with `StringBuilderConcat` (M: regexp-replace.tq:98-134, :27-96; runtime-regexp.cc:1256-1435, :1556). Not global: `StringReplaceNonGlobalRegExpWithFunction` (M: regexp-replace.tq:185-188; runtime-regexp.cc:1582).
- --jitless: yes (D). 13.6 -> 13.8: no change in these lines (D).

### T21. Results caches

- What: `RegExpResultsCache`, 256 entries, 2-way (M: v8/v8@13.8.258.54 src/regexp/regexp.h:221-248; regexp.cc:1301-1400). Keys must be internalized strings (M: regexp.cc:1307, :1310, :1344). Two uses: `STRING_SPLIT_SUBSTRINGS` for `String.prototype.split` by a string with no limit (M: runtime-regexp.cc:841-921), and `REGEXP_MULTIPLE_INDICES` for `RegExpExecMultiple` when the subject is longer than 0x1000 units (M: runtime-regexp.cc:1282-1306, :1409-1430). Cleared only at full mark-compact GC, with the atom-global cache (M: v8/v8@13.8.258.54 src/heap/heap.cc:2725-2730).
- --jitless: yes; `regexp_results_cache` defaults to true and no jitless implication changes it (M: flag-definitions.h:2918; implication list).
- 13.6 -> 13.8: no change except the 1-char reland's cache count fix (T18) (M).
- Whether it hits on the 3 targets is open (R34 open question 3, M: ep9@origin/m2/m16 docs/research/34-jetstream-why.md:161). Runtime-built subjects are not internalized, so many calls miss (G).

### T22. Split with no splitter object

- What: `RegExp.prototype[@@split]` on a fast RegExp (permissive check), not sticky, limit undefined or a positive Smi: `RegExpPrototypeSplitBody` uses the RegExp itself with one match per exec, `SubString` pieces, `PACKED_ELEMENTS` (M: v8/v8@13.8.258.54 src/builtins/regexp-split.tq:21-71; builtins-regexp-gen.cc:1611-1640). No species lookup, no new RegExp with `y` (D: spec steps 4-10 skipped under the check). Slow: `Runtime_RegExpSplit`, the spec loop (M: runtime-regexp.cc:1734-1883).
- --jitless: yes (D). 13.6 -> 13.8: no change (M: no commit on regexp-split.tq).

### T23. Flags without 8 getter calls

- What: `FlagsGetter` reads the flag bits once on the fast path (M: regexp.tq:309-320; builtins-regexp-gen.cc:1155, `FastFlagGetter` :1488).
- --jitless: yes (D). 13.6 -> 13.8: no change.

### T24. Backtrack limit and the linear engine: off by default

- What: the experimental linear engine and the fallback after 50,000 backtracks are off by default (M: flag-definitions.h:2928, :2944, :2947; regexp.cc:1058-1072). Default node runs plain backtracking, like ep9 (D).
- --jitless: not used by default (M: flag defaults). 13.6 -> 13.8: no change (M: the flag diff shows no RegExp flag change except a list re-format of `js_regexp_escape`, which stays in `HARMONY_SHIPPING` in both tags).

### 1.1 All RegExp commits 13.6.233.17 -> 13.8.258.54

`git log --oneline 13.6.233.17..13.8.258.54` filtered on "regexp" gives 13 commits of 1019 (M). Plus the context and isolate clean-ups that touch the same files (M: path log).

| commit | what (M: message) | speed effect for jitless (D/G) |
|---|---|---|
| 1cb68a06f8 | Reland "Simdify global atom match with single character pattern" | faster `match(/x/g)` (T18) (D) |
| 36f07e9a04, 4563957aaf | first landing and its revert | none in the tag (D: reland is in) |
| 6d1d11242b | "Slightly faster and more compact code" (Trace::Flush in success) | smaller bytecode on success paths (G) |
| 6bb32bd2c1 | Clean up state for fixed length loop | none (D: message) |
| df20105ccf | Rename greedy loops to fixed length | none (M: rename) |
| 0dd2318b52 | Remove DeferredAction class | none intended (M: message) |
| 2b9d3b06a5 | Fix Trace copy constructor | correctness (G) |
| 74fa90e90a | Lower compiler recursion limit on macOS | maybe less optimized deep patterns on macOS (G) |
| 215260306a | Revert backward common-prefix fix | look-behind prefix rule as before (D) |
| 5c5d43f288 | `@@replace` slow path reads `flags` | slow path only (M) |
| 470f56da11 | [M138-LTS] Fix potential overflow on 32-bit builds | none on 64-bit (G) |
| c31f5c7608 | uint32_t in EscapeRegExpSource | none (G) |
| b70ce8a5d5, 0e3531bce8, 7e5b37c9b5, b592a780a0, cd4911e5a4, 9817b57c19, d2ab66c2a9, 22f8d41367, 65dde1578d | isolate / context / numerics / layout clean-ups | none for RegExp speed (G) |

D: from 13.6 to 13.8 the jitless RegExp path changed in one place that matters for speed (T18), plus small compiler changes (6d1d11242b). Everything else in sections T1-T24 is the same in both tags.

### 1.2 After 13.8 (for RX1, not for the target)

ep9's RX1 is ported from V8 at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0 (M: ep9@origin/m2/m16 crates/ep9_rx1/src/lib.rs:25). That commit is dated 2026-11-02 and `git describe --contains` gives 15.9.76~1; it is not in the 13.8 tag (M: git). Between 13.8 and it, 62 commits touch the interpreter, peephole and bytecode list (M: `git log 13.8.258.54..40f4b69c -- regexp-interpreter.cc regexp-bytecode-peephole.cc regexp-bytecodes.h`), among them "Support unaligned reads in bytecode" (90ff65c3e6), "Add new SKIP_UNTIL_ONE_OF_MASKED3 bytecode" (85bcca981e), "Add CheckSpecialClassRanges bytecode" (22ce8994af), "Add new peephole optimization" (a63b49495e), and "Revert multi-pass-peephole" (60524d5d9f) (M: log lines). RX1 already has unaligned multi-char loads (M: ep9@origin/m2/m16 crates/ep9_rx1/src/macro_assembler.rs:222-223), `SkipUntilOneOfMasked` / `SkipUntilOneOfMasked3` (M: crates/ep9_rx1/src/bytecode/peephole.rs:419, :470-479) and `check_special_class_ranges` (M: crates/ep9_rx1/src/bytecode/generator.rs:542). So RX1, once it runs, has more fast paths than the 13.8 interpreter (D).

## 2. ep9 now

### 2.1 The path of one `str.match(/^re/)` in ep9

```
CreateRegExpLiteral (Flow::Cold)            ops.rs:1703-1706
  -> create_literal -> new_regexp           regexp.rs:1162-1197, :1121-1144
     (new object; _slot unused)
String.prototype.match -> matcher_call      string/pattern.rs:601-617
  -> get_method -> regexp_symbol_method     pattern.rs:36-62; regexp.rs:828-839
     -> proto_value: own_get_with on        regexp.rs:775-789
        %RegExp.prototype% at each call
  -> cx.call(@@match builtin)               pattern.rs:615-616
     -> symbols.rs match_ -> flags_of       symbols.rs:104-122, :69-77
        -> regexp_exec -> builtin_match     exec.rs:452-464, :117-178
           -> program_index (first exec of  regexp.rs:1272-1284
              this object) -> compiled      regexp.rs:1294-1348
           -> RX0 exec            ep9_regexp lib.rs:660-717
        -> result_array -> match_array      exec.rs:495-512; regexp.rs:961-1006
```

(All lines M, `ep9@origin/m2/m16 crates/ep9_vm/src/` for `regexp.rs` and `interp/ops.rs`, `crates/ep9_builtins/src/` for `string/` and `regexp/`, `crates/ep9_regexp/src/` for `lib.rs`.)

### 2.2 Technique by technique

| T | ep9 code doing the same work | what it lacks |
|---|---|---|
| T1 | One engine in every mode: `type Engine = ep9_regexp::Rx0` (M: ep9@origin/m2/m16 crates/ep9_vm/src/regexp.rs:97); RX0 = a fork of a backtracking regexp crate (0.12.0) with 7 patches (M: ep9@origin/m2/m16 crates/ep9_regexp/src/lib.rs:15-29). RX1 "Nothing in the engine calls this crate yet" (M: ep9@origin/m2/m16 crates/ep9_rx1/src/lib.rs:21). | No bytecode engine in use. The source of that crate is a pinned checkout not in the tree (M: `git ls-tree` shows only `third_party/regress.commit` and patches), so its inner design is not read here (G). |
| T2 | RX0 steps; poll every 1024 steps (M: lib.rs:229; patch 0001 lib.rs:23). Hot: `try_at_pos` (M: pack1 jetstream-why/profiles.md:142). | Threaded dispatch unknown (G). RX1's runner is test only (M: ep9@origin/m2/m16 crates/ep9_rx1/src/bytecode/runner.rs:1-20, read before). |
| T3 | Patch 0005: literal prefixes, first-unit sets and `^` skip positions (M: lib.rs:27). RX1 has the peephole port (M: crates/ep9_rx1/src/lib.rs:17, :39). | No SKIP_UNTIL_* in RX0 (G: not in the patch table). |
| T4 | Patch 0005 first-unit sets (M: lib.rs:27). RX1 has `boyer_moore.rs`, `quick_check.rs` (M: file list, read before). | No look-ahead window over up to 8 positions and no mask-compare quick check in RX0 (G). |
| T5 | RX0 loop code `with_scm_loop_impl` 4.0% self in regexp-octane (M: profiles.md:142). | Whether it avoids a push per turn: unknown (G). |
| T6 | `^` skip (patch 0005, M: lib.rs:27); sticky = one attempt (patch 0002, M: lib.rs:24). | End-anchor start near the end: not seen (G). |
| T7 | None: every pattern compiles through RX0 (M: regexp.rs:1294-1348; lib.rs:628-658). `memmem` NEON 1.6% self shows a literal search inside RX0 (M: profiles.md table, read before; G: which part calls it). | No atom program, no StringSearch strategy pick. |
| T8 | Program cache: 256 entries by text, linear scan, SipHash, move-forward LRU (M: regexp.rs:177-260); plus a direct-mapped index (source string identity, flags) per GC epoch (M: regexp.rs:514, :1290-1300). One program serves Latin-1, UCS-2 and UTF-16 input (M: lib.rs:660-717, read before). | The index is emptied at each GC (M: regexp.rs:355-357). |
| T9 | `CreateRegExpLiteral` is `Flow::Cold`: always the cold body (M: ep9@origin/m2/m16 crates/ep9_vm/src/interp/ops.rs:1703-1706). `create_literal`: "The Literal slot records nothing yet (no boilerplate: every evaluation makes a new object)", `_slot` unused (M: regexp.rs:1162-1197). Each new object later gets a program-table entry at its first exec (M: regexp.rs:1272-1284) that the weak source sweeps (M: regexp.rs:161-175, :354). | No boilerplate, no shared program pointer in the object, a table entry per object. |
| T10 | `proto_value`: shape has 1 key `lastIndex`, prototype identity, then `own_get_with` on `%RegExp.prototype%` for the key at each call (M: regexp.rs:775-789). The doc says "a value store on it calls no hook, so no fuse can keep it" (M: regexp.rs:769-770). `exec_is_builtin` compares with a cached builtin (M: regexp.rs:812-826, read before). | No constness bit; one property lookup per check. Split's `species_constructor` does 2 Gets per call (M: ep9@origin/m2/m16 crates/ep9_builtins/src/regexp/symbols.rs:693-720, read before). |
| T11 | `lastIndex` in the first field with a cached object shape (M: regexp.rs:509, :702-725, :845-900, read before); wrappers `get_last_index` / `put_last_index` (M: ep9@origin/m2/m16 crates/ep9_builtins/src/regexp/exec.rs:468-488, read before). | Close to V8 (D). |
| T12 | `matcher_call` -> `get_method` -> `cx.call(m, regexp, [this])` (M: ep9@origin/m2/m16 crates/ep9_builtins/src/string/pattern.rs:601-617, :36-62). | A generic native call and a method lookup per `str.match`. |
| T13 | `match_array`: cached result shapes, `PACKED_ELEMENTS`, slices (M: regexp.rs:961-1006). Fields go out of line: `props::reserve_field` is a second allocation ("GC point (the out-of-line field cell)") (M: regexp.rs:996-997). Fast only with no named groups (M: exec.rs:495-512, read before); else per-key `create_data_property` (M: exec.rs:182-260, read before). | Fields in the object; a named-group fast path. |
| T14 | Spans buffer lent per exec, 4 inline (M: regexp.rs:155-158, :534-577); engine scratch reused (patch 0006, M: lib.rs:28). `note_match` per match: linear realm search + capture copy (M: regexp.rs:1528-1548, read before). | Close; the legacy note is per match (D). |
| T15 | `test` uses `regexp_exec` with no result array (M: ep9@origin/m2/m16 crates/ep9_builtins/src/regexp/proto.rs:50-65, read before). | Same as V8 (D). |
| T16 | VM `string::substring`: slices for 13+ units, copy below (M: ep9@origin/m2/m16 crates/ep9_vm/src/string.rs:900-946). Builtins `substring` copies into a `Vec<u16>` then `new_string_utf16` (M: exec.rs:58-69), used by `Exec::matched` (M: exec.rs:431), groups (M: :339), split pieces (M: symbols.rs:839, :859, :887, :940, :947, :956). A 256-entry single-char atom table exists (M: ep9@origin/m2/m16 crates/ep9_vm/src/runtime.rs:122-126, :494-496) but `substring` does not use it for length 1 (M: string.rs:920-925). | Slices in the builtins path; the 1-char table. |
| T17 | Global `@@match`: per match `regexp_exec` + `Exec::matched` + `create_data_property_index_or_throw` + a poll (M: symbols.rs:134-159). Each `regexp_exec` goes through `builtin_match`: get `lastIndex`, `ToLength`, exec, set `lastIndex` (M: exec.rs:117-178, read before). | One builtin loop with no `lastIndex` IO; atom result N times. |
| T18 | None. | SIMD count. |
| T19 | Replace: per match `regexp_exec`; a string replacement is applied at once by `replacement_of_record` (M: symbols.rs:317-329); the template is read at each match (M: symbols.rs:535-653, read before); the result is a `Vec<u16>` (M: symbols.rs:280) that becomes a new string at the end (D: `new_string_utf16` 5.9% in regexp-octane, profiles.md:142). | Template parsed once; slice builder; atom and empty-string forms. |
| T20 | Function replace: results list, then a call with an argument list per match (M: symbols.rs:330-423, read before). | Batched collection; results cache. |
| T21 | None (M: R34 says "ep9 has no such cache (M: grep)", ep9@origin/m2/m16 docs/research/34-jetstream-why.md:161). | Results caches (value unclear, T21). |
| T22 | Split: `SpeciesConstructor`, `flags_of`, a new flags string, `cx.construct(c, [rx, flags+"y"])` (M: symbols.rs:755-765); fast path `split_by_search` makes a second RegExp per call (M: symbols.rs:794-803, :900-915). | No objects per call. |
| T23 | `flags_of` with the `has_initial_flags` fuse and cached flag text (M: symbols.rs:69-77; regexp.rs:508, :1036-1096, read before). | Close (D). |
| T24 | No budget: "JavaScript has no backtrack limit" (M: lib.rs:23). | Same default (D). |

### 2.3 Measured cost

All profile numbers below come from builds before RX-GLUE-FAST: `profiles.md` (regexp-octane) at ad5fc8af and `profiles-rest.md` at b4224644, which is newer (M: pack1 jetstream-why/profiles-rest.md:23, :433). RX-GLUE-FAST merged in PR #66, inside b4224644..m17-p7 (M: pack1 PROGRESS.md:591-593, :780). No m17-p7 profile was read (M: none in the pack files read). So the glue numbers are upper bounds for today (D).

| workload | measure | value | cite |
|---|---|---|---|
| regexp-octane | `ep9_vm::regexp::exec` incl. | 44.6% | M: pack1 jetstream-why/profiles.md:142 |
| regexp-octane | RX0 backtracker | 35.0% (UCS-2 `try_at_pos` 23.4% self, Latin-1 7.3%, `with_scm_loop_impl` 4.0%) | M: profiles.md:142 |
| regexp-octane | `String.prototype.replace` incl. | 58.5% | M: profiles.md:142 |
| regexp-octane | `match_array` / interning / `new_string_utf16` | 12.3% / 9.6% (`hash_field` 4.4% self) / 5.9% | M: profiles.md:142 |
| regexp-octane | GC | 0.4% wall, 357 collections, 3.0 GB | M: profiles.md:142 |
| regexp-octane | runs per iteration | 613,715 regex runs, 37,265 `replace`, 1,285 `split` | M: pack1 jetstream-why/workloads.md:68 |
| regexp-octane | time per regex run (upper bound) | ep9 157 ns, node 36 ns | M: workloads.md:68 (D there: T / runs) |
| OfflineAssembler | all RegExp / engine / glue | 68.9% / 16.8% / 44.0% | M: pack1 jetstream-why/profiles-rest.md:96 |
| OfflineAssembler | glue parts | `CreateRegExpLiteral` 18.5%, interning 12.2%, `match_array` 8.7%, `get_method` 5.3%, cache scan 5.0% | M: profiles-rest.md:103 |
| OfflineAssembler | how it uses RegExp | up to 13 anchored literals per token, `str.match(/^.../)`, then `slice` | M: workloads.md:71 |
| OfflineAssembler | runs, time per run | 432,761 (334,542 `match` + 98,219 `test`); ep9 588 ns, node 177 ns | M: workloads.md:71 |
| js-tokens | all / engine / glue | 63.8% / 26.3% / 27.6% | M: profiles-rest.md:97 |
| js-tokens | glue parts | `match_array` 19.2% (`define_property_or_throw` 11.2%), interning 12.0% | M: profiles-rest.md:104 |
| js-tokens | runs, time per run | 389,825 runs, sticky `y` and `u` with `\p{ID_Start}`; ep9 381 ns, node 131 ns | M: workloads.md:74 |
| validatorjs | all / engine / glue | 18.5% / 7.7% / 6.2% | M: profiles-rest.md:98 |
| UniPoker | all / engine / glue | 13.2% / 8.4% / 2.8% | M: profiles-rest.md:99 |

Score vs V8 jitless (higher = closer), line b4224644 -> m17-p7 (M: pack1 PROGRESS.md:744-751):

```
regexp-octane     0.245 -> 0.368   (ep9 change 1.512)   PROGRESS.md:749
OfflineAssembler  0.271 -> 0.482   (1.765)              PROGRESS.md:744
js-tokens         0.342 -> 0.492   (1.456)              PROGRESS.md:750
validatorjs       0.368 -> 0.489   (1.332)              PROGRESS.md:751
UniPoker          0.348 -> 0.601   (1.756)              PROGRESS.md:745
```

What RX-GLUE-FAST covers today (M: regexp.rs:499-531): name atoms (`lastIndex`, `index`, `input`, `groups`, `indices`, `exec`), flag texts, the new-object shape, match shapes with no named group, the builtin exec, the flags fuse read, and a program index by string identity. What it does not cover (D: from 2.2): the object per literal evaluation (T9), the prototype lookup per check (T10), the generic call in `str.match` (T12), copies in builtin substrings (T16), the per-match loop with `lastIndex` IO (T17), the template per match (T19), split objects (T22), atoms (T7), the engine (T1-T6). The R34 share of the whole JetStream gap for row R is 20.1% (M: ep9@origin/m2/m16 docs/research/34-jetstream-why.md:109).

## 3. Levers for ep9

Sizes (G), as in profiles-rest: S = one function or one cache with tests, a few days; M = a fast path over a few files with fallbacks and tests, 1-3 weeks (M: pack1 jetstream-why/profiles-rest.md:426); L = more than 3 weeks (my addition, G). Every lever keeps the human fast-path switch (`call::human_fast_paths`) as the other glue paths do (M: regexp.rs:530-531). All copied V8 techniques run under --jitless (section 1).

### L1. RX-LIT-SITE: a literal boilerplate in the Literal slot

- Copies: T9 (+ T8: one shared compiled form).
- ep9 files: `crates/ep9_vm/src/regexp.rs` (`create_literal`, `new_regexp`, `program_index`, the `MATCHER` slot), `crates/ep9_vm/src/interp/ops.rs` (`CreateRegExpLiteral`: a hot body like `CreateArrayLiteral`'s `literal_site::fast_array`, M: ops.rs:1707-1708), `crates/ep9_bytecode/src/feedback.rs` (the Literal slot of opcode 0x6c, M: feedback.rs:172).
- Design: second evaluation stores (source, flag bits, shape, an `Rc` program handle id) in the slot; later evaluations allocate the object from the cached shape and set `MATCHER` to the shared program, with no table entry per object (D).
- Workloads: OfflineAssembler (`CreateRegExpLiteral` 18.5% of CPU before PR #66, plus the per-object first-exec lookup) (M: profiles-rest.md:103); validatorjs (G).
- Size: M (G).
- Risk: spec: each evaluation must still give a new object (§13.2.7.3; M: regexp.rs:1165-1166 cites it) with `lastIndex` 0 and its own identity: the copy keeps that (D). GC: the slot must hold only GC-safe values; the program must stay alive while a slot names it, so the program table needs a strong owner for slot programs, not the weak object owner (D: regexp.rs:138-143 owner is weak today). No observable side effect (D: no user code runs in literal evaluation).
- Test: a loop of 1e5 evaluations of `/a/g`: all objects distinct, `lastIndex` per object, one compile (a debug counter); same with GC stress; test262 `language/literals/regexp`.

### L2. RX-PROTO-FUSE: a fuse on `%RegExp.prototype%`'s methods

- Copies: T10 (descriptor constness + species protector).
- ep9 files: `crates/ep9_vm/src/regexp.rs` (`proto_value`, `exec_is_builtin`, `symbol_method`, the flags fuse at :1036-1096), the property store and define paths that must pop the fuse when `exec`, `@@match`, `@@replace`, `@@search`, `@@split`, `@@matchAll`, a flag getter, `constructor`, or `RegExp[@@species]` changes (G: exact files; the doc says plain value stores have no hook, M: regexp.rs:769-770).
- Design option (G): mark `%RegExp.prototype%` (and `%RegExp%`) with a shape bit "watched", so any store or define on them goes to the slow path that pops the fuse; then `proto_value` becomes a fuse read.
- Workloads: OfflineAssembler (`get_method` 5.3%, M: profiles-rest.md:103), js-tokens, regexp-octane (one check per exec), validatorjs (G).
- Size: M (G).
- Risk: a missed pop = wrong method called (spec break). Realms: one fuse per realm (D: RegExp objects of another realm have another prototype). GC: the fuse is a word, not a Value (D). Hot store path cost: the watched bit must cost nothing for other objects (G).
- Test: warm a loop, then replace `RegExp.prototype.exec` (data store, `defineProperty`, accessor) and check `match` / `replace` / `split` / `test` call it; test262 `built-ins/RegExp/prototype/Symbol.*` exec-override and species tests.

### L3. RX-STRING-DIRECT: `str.match` / `search` / `replace` / `split` go straight to the kernel

- Copies: T12.
- ep9 files: `crates/ep9_builtins/src/string/pattern.rs` (`matcher_call`, `replace`, `split`), `crates/ep9_builtins/src/regexp/symbols.rs` (expose the inner bodies), `crates/ep9_vm/src/abi/regexp.rs`.
- Workloads: OfflineAssembler (334,542 `match` per iteration, M: workloads.md:71), regexp-octane (37,265 `replace`, M: workloads.md:68), validatorjs (G).
- Size: S (G), after L2 (or with today's `proto_value` check).
- Risk: spec order: `GetMethod(regexp, @@match)` runs before `ToString(O)` (M: pattern.rs:608-617). With the check true, the method is the original builtin, the lookup has no side effect, and the builtin starts with `ToString(string)` (M: symbols.rs:113-114), so the order is the same (D). GC: none new (D).
- Test: `@@match` getter on the instance or the prototype counts calls; `String.prototype.match.call(obj, re)` with `obj.toString` side effects; test262 `built-ins/String/prototype/match`.

### L4. RX-SLICE: slices and the 1-char table in builtin substrings

- Copies: T16.
- ep9 files: `crates/ep9_builtins/src/regexp/exec.rs` (`substring` -> `Cx::substring`, M: ep9@origin/m2/m16 crates/ep9_vm/src/abi/mod.rs:1612-1618), `crates/ep9_vm/src/string.rs` (`substring` length 1 -> `single_char` atoms, M: runtime.rs:494-496).
- Workloads: regexp-octane (`new_string_utf16` 5.9%, M: profiles.md:142), js-tokens and OfflineAssembler result strings (G), split users (G).
- Size: S (G).
- Risk: a slice keeps its parent alive (as V8, M: string.rs:905). GC: `substring` is a GC point; callers already hold `Local`s (D). No observable change (strings are values) (D).
- Test: a big subject with many short and 13+ unit matches: same values; memory test for the parent kept alive; test262 `built-ins/RegExp` and `String.prototype.split`.

### L5. RX-GLOBAL-BATCH: one loop for global match and replace

- Copies: T17 (+ T18 for a one-char atom, + T14 statics once at the end).
- ep9 files: `crates/ep9_builtins/src/regexp/symbols.rs` (`match_`, `replace`), `crates/ep9_vm/src/regexp.rs` (an `exec_all` that loops inside the VM with `lastIndex` in a Rust local and the spans buffer), `crates/ep9_vm/src/abi/regexp.rs`.
- Workloads: regexp-octane (`replace` 58.5% incl., M: profiles.md:142), validatorjs and UniPoker (G).
- Size: M (G).
- Risk: spec: after a global match or replace, `lastIndex` is 0 (V8 sets it, M: runtime-regexp.cc:2389-2390; regexp-replace.tq:101, :106). Empty matches advance by `AdvanceStringIndex` with the unicode rule (M: symbols.rs:150-156). Legacy statics show the last match (V8 writes it once, M: runtime-regexp.cc:2421-2428). Interrupts: keep a poll in the loop (M: symbols.rs:136). GC: never hold the spans borrow across an allocation (M: rule at regexp.rs:524-525).
- Test: `/a*/g` on "baaab"; `/(?:)/gu` over surrogate pairs; `RegExp.lastMatch` after a global replace; `lastIndex === 0` after; a timeout interrupt inside a long global replace.

### L6. RX-REPLACE-TEMPLATE: parse the `$` template once, build from slices

- Copies: T19 (`CompiledReplacement`, `ReplacementStringBuilder`, the no-`$` and empty forms).
- ep9 files: `crates/ep9_builtins/src/regexp/symbols.rs` (`replacement_of_record`, `replacement_text`, `accumulate`), `crates/ep9_builtins/src/string/pattern.rs` (`get_substitution`).
- Workloads: regexp-octane (37,265 `replace` per iteration, M: workloads.md:68), validatorjs (G).
- Size: S to M (G).
- Risk: `$nn` and `$<name>` rules of GetSubstitution must stay exact (§22.1.3.19.1). With named groups, `Get(namedCaptures, name)` is not observable when `namedCaptures` is the engine-made groups object (D: no user code can reach it before the replace ends in the string form). GC: the builder holds slices of `S` (D).
- Test: test262 GetSubstitution tests (`$10` with 1..9 captures, `$0`, `$<` with no groups), long replacements near the string length limit (M: limit check at symbols.rs:321-324).

### L7. RX-SPLIT-DIRECT: split with no splitter and no second searcher

- Copies: T22.
- ep9 files: `crates/ep9_builtins/src/regexp/symbols.rs` (`split`, `split_by_search`, `species_constructor`).
- Workloads: regexp-octane (1,285 `split` per iteration, M: workloads.md:68), others (G).
- Size: S (G), after L2 (species part).
- Risk: spec: the splitter construction is observable through `constructor` and `@@species`; under the fuse it is not (D, as V8's permissive check plus the species protector). Limit: `ToUint32(limit)` can run user code, so keep V8's rule: fast only for undefined or a non-negative small int limit (M: regexp-split.tq:21-71). Pieces must equal the sticky loop's pieces (argued in M: symbols.rs:896-899).
- Test: test262 `built-ins/RegExp/prototype/Symbol.split/species-*`, limit `valueOf` order, unicode empty matches.

### L8. RX-ATOM: an atom program for plain literal patterns

- Copies: T7 (+ T18).
- ep9 files: `crates/ep9_regexp/src/lib.rs` (a program variant beside the RX0 backtracker, `Rx0::compile` / `exec`), `crates/ep9_vm/src/regexp.rs` (`Compiled`). SIMD search with runtime detect and dispatch on x86, aarch64, wasm (owner SIMD rules).
- Workloads: regexp-octane, validatorjs, UniPoker (G: the atom share is open question 1).
- Size: S (G).
- Risk: V8's rule: not `i`, not `y`, no captures, and not "few different characters" (M: regexp.cc:175-193, :258-277). With `u`/`v`, a lone surrogate in the pattern must not match half of a pair: exclude such patterns (G). Group names and indices: none for atoms (D). GC: none (Rust memory) (D).
- Test: differential test atom path vs RX0 on random literal/subject pairs (Latin-1 and UTF-16); the node golden pairs (M: lib.rs:35, `tests/golden/node-pairs.txt`, 535 cases).

### L9. RX-GLUE-EPOCH: keep the glue across minor GCs

- Copies: T21's lifetime rule (V8 clears its results caches only at full mark-compact, M: heap.cc:2725-2730) and V8's root strings for names (G: roots table not read here).
- ep9 files: `crates/ep9_vm/src/regexp.rs` (`ProgramTable::new` weak source :345-378, `Glue`), `crates/ep9_vm/src/atoms.rs` (static atoms for `lastIndex`, `index`, `input`, `groups`, `indices`, `exec`, `flags`; R3 says they are not static today, M: profiles-rest.md:110).
- Workloads: regexp-octane (357 collections, M: profiles.md:142), all RegExp rows (G).
- Size: S to M (G).
- Risk: GC safety: a minor GC that moves cells makes cached bits stale (rule at M: regexp.rs:517-521). Keep only values that cannot move or die (static atoms, old shapes), or re-validate after each GC (G: depends on open question 9).
- Test: `--gc-stress` with RegExp loops; fast-hit counters across GCs (`fast_hit!`, M: regexp.rs:837, :1004).

### L10. RX-RESULT-INLINE: result fields in the object; named-group fast path

- Copies: T13.
- ep9 files: `crates/ep9_vm/src/regexp.rs` (`result_shape`, `match_array`, `props::reserve_field` at :996-997), `crates/ep9_builtins/src/regexp/exec.rs` (`result_array`, `groups_object`), the array allocation with in-object fields (G: shape code file).
- Workloads: js-tokens (`match_array` 19.2%, M: profiles-rest.md:104), OfflineAssembler (8.7%), regexp-octane (12.3%) (M).
- Size: M (G).
- Risk: property order `index`, `input`, `groups` (`indices` with `d`); groups object has a null prototype and keys in pattern order; duplicate names take the group that matched (M: patch 0003 lib.rs:25). GC: one allocation instead of two lowers GC points (D).
- Test: `Object.keys` / `Object.getOwnPropertyNames` order; groups with duplicate names; `d` flag; test262 `built-ins/RegExp/named-groups`, `match-indices`.

### L11. RX1-STEP5: finish RX1 and switch from RX0

- Copies: T1-T6 (bytecode interpreter with threaded dispatch, SKIP_UNTIL_*, Boyer-Moore skip, quick check, fixed-length loops, anchors); RX1's base already has post-13.8 bytecode work (section 1.2).
- ep9 files: `crates/ep9_rx1/src/bytecode/runner.rs` (test runner -> production interpreter), `crates/ep9_regexp/src/lib.rs` (backend), `crates/ep9_vm/src/regexp.rs` (`type Engine`), `.github/scripts/dep-guards.sh` check 22 (M: ep9_rx1 lib.rs:22-23).
- Workloads: regexp-octane (engine 35.0%), js-tokens (26.3%), OfflineAssembler (16.8% incl. the 5.0% cache scan), UniPoker (8.4%), validatorjs (7.7%) (M: profiles.md:142; profiles-rest.md:96-99).
- Size: L (G); route MC-w66-2 (M: profiles-rest.md:106, :215).
- Risk: correctness of a new engine (case folding, lone surrogates in `u`/`v`, look-behind, back references); interrupt polling must match today's (M: patch 0001 lib.rs:23); backtrack stack growth and limit; one program per subject encoding as V8 (M: regexp.cc:294-317). GC: programs stay Rust memory with no Value (D: as RX0, M: ep9_regexp lib.rs:10-11).
- Test: RX0 vs RX1 differential on test262 RegExp, node golden pairs and month-end fuzz; the M5 gate: RegExp kernel at least 0.8x node --jitless (M: docs/research/34-jetstream-why.md:135).

### L12. RX-STATICS-CHEAP: legacy RegExp statics without a search per match

- Copies: T14 (one `RegExpMatchInfo` per native context, filled from registers; for global ops once at the end, M: runtime-regexp.cc:2421-2428).
- ep9 files: `crates/ep9_vm/src/regexp.rs` (`note_match` :1528-1548 uses a linear realm search; the object has a `REALM` slot, M: regexp.rs:110-127).
- Workloads: all RegExp rows, small each (G).
- Size: S (G).
- Risk: Annex B: statics must update on each successful builtin exec, and not for subclass or cross-realm cases (legacy bit, M: regexp.rs:110-127). GC: realm list is swept by the weak source (M: regexp.rs:358-362).
- Test: `RegExp.$1`, `RegExp.lastMatch` after exec, global replace, split; cross-realm RegExp.

### 3.1 Order (D from the shares above; sizes G)

```
lever              workloads (share it acts on, M at line b4224644)             size
RX-LIT-SITE        OfflineAssembler (CreateRegExpLiteral 18.5%)                  M
RX-GLOBAL-BATCH    regexp-octane (replace 58.5% incl.)                            M
 + REPLACE-TEMPL   regexp-octane                                                  S-M
RX1-STEP5          regexp-octane 35.0%, js-tokens 26.3%, OfflineAssembler 16.8%  L
RX-PROTO-FUSE      OfflineAssembler get_method 5.3%, all rows (per check)         M
 + STRING-DIRECT   OfflineAssembler 334,542 match/iter                            S
RX-RESULT-INLINE   js-tokens 19.2%, regexp-octane 12.3%, OfflineAssembler 8.7%   M
RX-SLICE           regexp-octane new_string_utf16 5.9%                            S
RX-ATOM            unknown share (open question 1)                                S
RX-GLUE-EPOCH      regexp-octane 357 GCs                                          S-M
RX-SPLIT-DIRECT    regexp-octane 1,285 split/iter                                 S
RX-STATICS-CHEAP   all, small                                                     S
```

Caveat: PR #66 already cut part of the glue shares (D: OfflineAssembler 0.271 -> 0.482, PROGRESS.md:744), so a new profile on m17-p7 should re-rank these before work starts (G).

## 4. Open questions

1. How many of regexp-octane's 241 programs (M: ep9@origin/m2/m16 crates/ep9_vm/src/regexp.rs:178-180) are atoms by V8's rule (regexp.cc:175-193, :258-277), and what share of runs use them? Needs the pattern list and a run counter.
2. Do V8's results caches hit on the 3 targets (R34 open question 3, M: docs/research/34-jetstream-why.md:161)? Keys must be internalized (M: regexp.cc:1307), so runtime-built subjects miss (G).
3. Does the node used for the 13.8 target build the interpreter with threaded dispatch? V8's GN default is on (M: BUILD.gn:298); node's own build files were not read (G).
4. Which node release ships V8 13.8, and is it the one the speed table will use? The pack names node v26.14.0 for counts (M: workloads.md:27) and node v24.22.1 for the golden (M: ep9_regexp lib.rs:35); their V8 versions were not checked here (G).
5. Why is regexp-octane mostly in the UCS-2 `try_at_pos` (23.4%) and not Latin-1 (7.3%) (M: profiles.md:142)? Two-byte input text, or ep9 string building that keeps strings two-byte? V8 compiles a one-byte program with tighter checks (M: regexp.cc:294-317; regexp-compiler.cc:2737-2742).
6. Feedback vectors: does jitless V8 have a feedback vector early enough for the literal boilerplate path (M: builtins-constructor-gen.cc:486) in these loops? (G: lazy feedback allocation not read.)
7. In regexp-octane, how many `replace` calls use a `$` template, a plain string, or a function? This picks L5 vs L6 first. Count with the wrapping method of `T/count.mjs` (M: workloads.md:27).
8. After PR #66, what is left of OfflineAssembler's glue? A new profile at m17-p7 is needed (M: no such profile read).
9. Does ep9's minor GC move cells? This decides how L9 can keep glue across GCs (M: the rule at regexp.rs:517-521 assumes a GC can free or move cells).
10. RX1 is based on post-13.8 V8 (section 1.2). Keep it (more fast paths than the target) or align with 13.8? D: the target is a speed bar, not a bytecode format, so keeping the newer port is fine; this is a product call to confirm.
11. 74fa90e90a lowers compiler recursion on macOS (M: regexp-compiler.h:542-544). Do Mac node --jitless numbers differ from Linux on deep patterns? Only matters for Mac runs (G).
