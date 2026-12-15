# R35 area D: JSON, strings and numbers in V8 13.8.258.54, and what ep9 can copy

Key: d-json-strings. Author: research agent (R35 workflow). Date: 2026-12-13.

Sources. V8: the local clone, read only through git objects at tag 13.8.258.54 (target) and
13.6.233.17 (the V8 of node 24.22, the base). ep9: git objects at origin/m2/m16 (head ba6461f5).
Profiles: the m16 data pack, local and not in the repo (paths given at
each use). Cite forms: `v8/v8@13.8.258.54 <path>:<line>`, `ep9@origin/m2/m16 <path>:<line>`. When
no tag is given in a V8 cite, the tag is 13.8.258.54. Marks: **M** = read in the named line,
**D** = derived (how is said), **G** = guess.

Workload ratios used below are ep9 / V8-jitless at m17-p7 on the provisional x64 VM (task text;
PROGRESS.md section 7 has the table, data/pack1/PROGRESS.md:596-845 **M**):
json-stringify-inspector 0.644, json-parse-inspector 0.988, validatorjs 0.489, Babylon 0.854,
js-tokens 0.492, Basic 0.546.

## 0. The short answer

```text
                      node 24.22 (V8 13.6.233.17)        V8 13.8.258.54 adds
JSON.stringify        fast path, SIMD/SWAR escape scan,   one persistent "JSON fast" bit per
                      segment buffer, per-call map cache  DescriptorArray (keys: memcpy, no scan)
JSON.parse            feedback maps, JSDataObjectBuilder  the same bit: memcmp the expected key,
                      unboxed number arrays               no scan, no intern
Number -> String      Grisu3 + bignum fallback            Dragonbox + radix-100 digit printer,
                      one number-string cache             "0".."99" preallocated, Smi/double caches
String hash           rapidhash (already)                 no speed change
UTF-8 / UTF-16        SIMD UTF library: ASCII check only  SIMD UTF library: length/validate/well-formed
```

- Most of the JSON speed that ep9 has to match was already in 13.6 (**M**: the commits 1dfceaf44a,
  e3204d589e, 5cbc55a855, 2e977cf48d, 9ccdc46cfd, 7ad549886a, 13cb6e3f70 are ancestors of
  13.6.233.17, checked with `git merge-base --is-ancestor`). The 13.8 changes are smaller and
  mostly make work that was per call into work that is done once per shape.
- Every technique in this area is C++ runtime or CSA/Torque built-in code, made when V8 is built.
  So all of them stay on under `--jitless` (**M**: JSON.parse/stringify are `BUILTIN(...)` C++
  functions, src/builtins/builtins-json.cc:17-53; jitless only turns off Turbofan, Sparkplug,
  Maglev, field type tracking and context cells and turns on `regexp_interpret_all`,
  src/flags/flag-definitions.h:843-854). The one jitless effect to keep in mind is that
  `track_field_types` is off (:843), which changes how often the JSON parser's object builder
  must generalize a field (**G** for the size of the effect).
- ep9's largest costs in these workloads map to V8 techniques as follows (profiles in section 2):
  stringify key quoting (28.1% of stringify) -> the "JSON fast" key bit; numbers to text (13.5%) ->
  digits written into the output with no heap string; the toJSON lookup (12.5%) -> a
  "may have interesting properties" map bit; parse find_transition + intern + key (18.9%) ->
  the expected-key memcmp with a feedback map; Basic's `toLowerCase` keys -> "return the same
  string when nothing changes".

## 1. V8 13.8 techniques in this area

Each item: what it does; where; the fast-path conditions and the slow path it avoids; jitless;
the 13.6.233.17 -> 13.8.258.54 change.

### T1. JSON.stringify fast path (FastJsonStringifier)

- What. A second stringifier that runs only when it can prove there are no side effects. It walks
  the object graph with an explicit stack, writes into a C++ buffer, and gives up (result
  `SLOW_PATH`) at the first thing it cannot prove safe; then the full slow stringifier restarts
  from the beginning. **M** v8/v8@13.8.258.54 src/json/json-stringifier.cc:1935-1950 (result
  codes), :2158-2316 (class), :3498-3566 (entry; the restart comment "TODO: Resume
  instead of restarting" is at :3556).
- Entry conditions. The flag `json_stringify_fast_path` is on (default true, **M**
  src/flags/flag-definitions.h:755), the replacer is undefined and the gap is undefined (**M**
  json-stringifier.cc:3491-3496 CanUseFastStringifier). Also the initial Object.prototype and
  Array.prototype maps must have no interesting properties and Array.prototype's prototype must be
  the initial Object.prototype (**M** :3130-3179, the checks at :3146 and :3150).
- Per object. A JSObject is fast if its map has no interesting properties, its prototype is the
  initial Object.prototype, it has fast (not dictionary) properties, empty elements and is not a
  custom-elements receiver (**M** :2320-2350). A JSArray is fast if its elements kind is
  PACKED/HOLEY SMI, ELEMENTS or DOUBLE; a holey array also needs the NoElements protector (**M**
  :2922-2956). Values are dispatched on instance type: strings, thin strings, HeapNumber,
  oddballs, symbol (-> undefined), primitive wrappers, and JS_OBJECT/JS_ARRAY (pushed on the
  explicit stack); anything else is `SLOW_PATH` (**M** :2536-2615). Primitive wrappers are fast
  only if `toString`/`valueOf` are the original built-ins and the StringWrapperToPrimitive
  protector holds (**M** :2641-2738).
- Slow path avoided. `Object::GetProperty` per key, `toJSON` lookups, handle scopes, the C++
  recursion, the IncrementalStringBuilder's ConsString parts (**M** the slow SerializeJSObject
  calls `GetPropertyOrElement` for non-field properties, :1352-1433; the builder makes a
  ConsString per part, src/strings/string-builder.cc:265-279).
- Interrupts and cycles. A global budget of 200000 steps between interrupt checks
  (`kGlobalInterruptBudget`, **M** :2305); arrays longer than 4000 get their own checks
  (`kArrayInterruptLength`, **M** :2306). The cycle check is lazy: it runs only when the budget
  runs out, builds an `unordered_set` over the explicit stack, and on a cycle returns `SLOW_PATH`
  so the slow path builds the TypeError (**M** :3264-3304). This is safe only because the fast
  path has no observable side effects, so finding a cycle late and restarting cannot be seen
  (**D** from the "no side effects" entry rules above).
- Encoding. It starts one-byte. At the first two-byte string it returns `CHANGE_ENCODING`; a
  two-byte stringifier continues from a copy of the explicit stack (`ResumeFrom`), and the result
  is the one-byte part followed by the two-byte part (**M** :3078-3127, :3498-3566).
- jitless: yes. It is C++ runtime code under `BUILTIN(JsonStringify)` (**M**
  src/builtins/builtins-json.cc:31-38). No jitless flag turns it off (**M**
  flag-definitions.h:837-854 do not name it).
- 13.6 -> 13.8. The fast path itself is from 1dfceaf44a (2024-11-27, "Reland [json] Fast-path for
  stringify"), already in 13.6 (**M** ancestor check). In the range: 147949a03e moves the per-call
  map cache into the DescriptorArray (T2); 7a68d07949, ec978faad8 fix it; 1edbb498bd "Copy map
  cache after resume"; 753d3760c6 adds `SBXCHECK_LT(found_char, 0x60)` so the escape table is
  never read out of bounds (**M** json-stringifier.cc:3400); 1ae08d54d3 / 281cd945b2 sandbox
  length checks (MaxEscapedStringLength as size_t, **M** :2452). Diffstat for json-stringifier.cc:
  285 lines changed (**M** `git diff --stat`).

### T2. The persistent "JSON fast iterable" bit (stringify side) - new in 13.8

- What. Two bits in each DescriptorArray's flags: `kJsonFast` (0b00), `kJsonSlow` (0b01),
  `kUnknown` (0b11) (**M** src/objects/descriptor-array.h:64-75; the field is 2 bits,
  descriptor-array.tq:18-22). `kJsonFast` means: no symbol key, all keys enumerable, all keys
  one-byte with no character that needs an escape, all properties in fields (**M**
  descriptor-array.h:65-71). A new array starts as `kUnknown` (**M** src/objects/objects.cc:3926).
  `SetKey` turns `kJsonFast` back to `kUnknown` (**M** descriptor-array-inl.h:236).
- Use in stringify. `SerializeJSObject` switches on the state (**M** json-stringifier.cc:2740-2767).
  In `ResumeJSObject<kJsonFast>` the per-key symbol / DontEnum / field-location / escape checks
  are skipped (**M** :2788, :2837, :2876) and the key is written with one `EnsureCapacity`, a
  comma, a quote and a memcpy (`AppendStringNoEscapes`), with no escape scan (**M** :2456-2509).
  In `kUnknown` it checks each key with `IsFastKey` (**M** :558-569, :2829) and, if all pass and
  every descriptor was visited (`nof_descriptors == number_of_descriptors`), sets `kJsonFast`
  (**M** :2913-2918). The "every descriptor" rule is the fix 7a68d07949 (**M** commit subject).
- Slow path avoided. A per-key escape scan of the key text and four per-key checks. In 13.6 the
  same knowledge lived in a per-call `ZoneUnorderedMap<Map,bool>` that every call rebuilt (**M**
  commit 147949a03e subject "Move local fast-map-cache to DescriptorArray").
- Why it is safe across maps. Many maps share one DescriptorArray; a map with fewer own
  descriptors sees a prefix. So the bit may be set only after all descriptors were checked
  (**D** from the fix 7a68d07949 and from :2913-2918). `IsFastKey` is tied by LINT to
  `String::DoesNotContainEscapeCharacters` (**M** src/objects/string.h:593, added in a8004a053f).
- jitless: yes (C++ runtime; the bit is plain heap data). **D**.
- 13.6 -> 13.8. New: a8004a053f "Add flags to DescriptorArray" (2025-04-14), 147949a03e,
  7a68d07949, ec978faad8 (**M** `git log` of src/json and src/objects).

### T3. The same bit in JSON.parse: expected-key memcmp - new in 13.8

- What. When the parser has a feedback map (the map of the previous sibling object, see T13) and
  that map's DescriptorArray is `kJsonFast`, it compares the next key's source characters
  directly with the expected descriptor key (`FastKeyMatch`: memcmp plus the closing quote) and
  does not scan the key for escapes or look it up in the string table (**M**
  src/json/json-parser.cc:1489-1493 FastKeyMatch, :1508-1535 GetFastKeyChars,
  :1539-1676 ParseJsonObjectProperties<state>). In `kUnknown` it checks escape, DontEnum, field
  location, symbol and two-byte keys and then sets `kJsonSlow` or `kJsonFast` (**M** :1642,
  :1659-1664). Dispatch on the state is at :1679-1733 (**M**).
- Fast-path conditions. A feedback map exists; the key bytes match the expected key exactly;
  the key has no escape. Any mismatch falls to the `kJsonSlow` loop for the rest of the object
  (**M** :1584, :1652, :1670).
- Slow path avoided. `ScanJsonPropertyKey` with its escape scan, the string-table lookup (hash
  + probe), and the transition search.
- jitless: yes (C++). **D**.
- 13.6 -> 13.8. New: 58c8508f30, reverted by 58daaa15ef, relanded as e7ea770506 "[json] Avoid
  scanning for char escapes for fast iterable keys in parser"; then 5fdab0114d, 0d56aee89a,
  a22ff001a2 "Reload number of descriptors in each iteration", 472c23c5db "Early return if
  Expect() fails", f29abbb8e0 "Ensure descriptor array access is in bounds" (**M** `git log`).
  The number of bug-fix follow-ups (five) shows the shared-DescriptorArray rules are easy to get
  wrong (**D**). Diffstat json-parser.cc: +319 lines net change in the range (**M**).

### T4. Escape-scan kernels for stringify

- What. One-byte strings of 32 or more characters use a SIMD scan from a portable SIMD library; shorter ones use a SWAR
  scan on 4 bytes at a time; two-byte strings use a scalar loop (**M**
  json-stringifier.cc:3309-3317 picks, `kUseSimdLengthThreshold = 32` at :3312; SWAR :3352-3363;
  SIMD :3368-3414; two-byte scalar :3420-3487 with a TODO comment "Add SIMD version" at :3425).
- SIMD details. `hw::FixedTag<SrcChar, 16>` (one 128-bit vector, **M** :3377), compares `< 0x20`,
  `== 0x22`, `== 0x5C`, `AllFalse`, `FindKnownFirstTrue` (**M** :3368-3414). That library is used with
  a static, build-time target only: there is no `HWY_DYNAMIC_DISPATCH` in src/json, src/strings
  or src/objects/string.cc (**M** by `git grep`). So x86-64 builds get the build baseline
  (SSE2/SSSE3 class) and do not pick AVX2 at run time (**D** from the static target; the exact
  baseline flags of node's build are **G**).
- SWAR. `NeedsEscape(uint32_t)` checks for bytes `< 0x20`, `0x22`, `0x5C` and bytes with the top
  bit set (**M** :521-538).
- jitless: yes. **D** (C++).
- 13.6 -> 13.8. The SIMD scan is e3204d589e (2025-01-17) and SWAR 5cbc55a855 (2025-02-27), both
  in 13.6 (**M** ancestor check). The range adds only `SBXCHECK_LT` (753d3760c6) and the
  `DoNotEscape(chars)` helper used by the key bit (**M** :540-556).

### T5. The stringify output buffer

- What. `OutBuffer` starts in a 256-byte stack buffer (**M** :1880), then grows in zone segments
  that start at 2 KB and double to 32 KB (**M** :1870-1871); a grow never copies old data;
  `Extend` is `V8_NOINLINE V8_PRESERVE_MOST` so the hot path stays small; the final string is
  made once (`NewRawOneByteString` + `CopyTo`) (**M** :1803-1933, :3498-3566).
- Slow path avoided. Copying the buffer on every growth (a doubling vector copies about 1x the
  final size in total, **D**), and the slow builder's ConsString parts.
- The slow stringifier also starts in a 2 KB array inside the object (`one_byte_array_
  [kInitialPartLength]`, **M** :426, :454) and doubles up to 16 KB parts (**M** :427-428).
- jitless: yes. **D**.
- 13.6 -> 13.8. Segments 2e977cf48d and the stack start 9ccdc46cfd are in 13.6 (**M** ancestor
  check). ee49970a95 (8-byte aligned allocations) is in the range (**M** `git log`).

### T6. Numbers in stringify: digits straight into the buffer

- What. A Smi is printed with `IntToStringView` into a stack buffer and appended; a HeapNumber is
  printed with `DoubleToStringView` into a 100-char stack buffer and appended. No heap string, no
  number-string cache (**M** json-stringifier.cc:2358-2380).
- jitless: yes. **D**.
- 13.6 -> 13.8. The code path is the same; the double printer under it changed (T7).

### T7. Dragonbox shortest double-to-string - new in 13.8

- What. `DoubleToStringView` sends int32 values to `IntToStringView`, else calls
  `dragonbox::to_decimal(v)` and prints the significand with `SignificandToChars`, which uses
  radix-100 tables and multiply-shift digit splitting (`Convert8Digits`, `ConvertUpTo9Digits`),
  then lays out the digits by the ECMA rules (**M** src/numbers/conversions.cc:26 include,
  :40-202 tables and digit code, :1131-1195 DoubleToStringView, :1146 the dragonbox call,
  :1197-1212 IntToStringView).
- Slow path avoided. 13.6 used FastDtoa (Grisu3) with a BignumDtoa fallback when Grisu3 cannot
  decide (**M** v8/v8@13.6.233.17 src/base/numbers/dtoa.cc:60, :76). Dragonbox never needs a
  bignum fallback (**G** from its published design; I did not read the vendored source, which is
  outside src/).
- Scope. Only the shortest form (Number::toString radix 10). toFixed / toPrecision /
  toExponential still use the old dtoa modes (**D**: afb4ab89ec changes DoubleToStringView only).
- jitless: yes. **D**.
- 13.6 -> 13.8. 2fc4f9545b "[third_party] Add dragonbox" (2025-04-28) and afb4ab89ec
  "[conversions] Use dragonbox to convert doubles to Strings" (2025-04-30) (**M**). DEPS pins
  dragonbox at 13.8 DEPS:250-251; BUILD.gn:6365 adds the dep (**M**).

### T8. Number-string caches and preallocated "0".."99" - new in 13.8

- What. `SmiToString` returns a string from `preallocated_number_string_table` for 0..99 before
  any cache (**M** src/heap/factory-base.cc:1086-1097; the table size constant is
  kPreallocatedNumberStringTableSize = 100, src/common/globals.h:2916). The single number-string cache was split
  into a SmiStringCache and a DoubleStringCache with raw double keys (**M** factory-base.cc:1040-1080
  double path, :1084-1125 Smi path; flags `smi_string_cache_size` 8192 and
  `double_string_cache_size` 4096 at flag-definitions.h:761-762). Both caches are cleared at a
  mark-compact prologue only, not at a scavenge (**M** src/heap/heap.cc:2725-2735).
- Slow path avoided. Formatting and allocating the string again; doubles evicting Smi entries
  (**M** commit message of db1cbfa124: "avoid eviction of Smi entries by double entries").
- jitless: yes; the CSA side (`CheckPreallocatedNumberStrings`, code-stub-assembler.cc:9113-9128,
  **M**) is a built-in made at build time. **D**.
- 13.6 -> 13.8. 3ab3c926f6 "[runtime] Preallocate number strings for [0-100)" (2025-04-29),
  db1cbfa124 "Split NumberToString cache to caches for Smis and doubles" (2025-05-08), 2a54b9e2bb
  "Support raw double keys in DoubleStringCache" (2025-05-08), 7fe7e50354 big-endian fix (**M**).

### T9. Slow-path stringify helpers (used with a replacer, gap, toJSON, getters)

- What. `SimplePropertyKeyCache`: 64 entries, indexed by `(ptr >> 4) & 63`, holding internalized
  one-byte keys that needed no escape last time; a hit writes `"key":` with a memcpy rounded up to
  4 bytes (**M** json-stringifier.cc:338-386, :1661-1705, insert at :1739). It is cleared by a GC
  epilogue callback (**M** :342-343, :377-379). The slow path also keeps no cycle stack until
  nesting passes 10; then it returns `NEED_STACK` and restarts with the stack on (**M** :789-799,
  :623-628).
- jitless: yes. **D**.
- 13.6 -> 13.8. No change in the range for these parts (**D**: not named in the commit list).

### T10. JSON.parse scanner

- What. Token and character-class tables (`one_char_json_tokens[256]`,
  `character_json_scan_flags[256]`, **M** json-parser.cc:37-68, :70-130); whitespace skip with
  `std::find_if` over the table (**M** :575-586); string scan with a scalar `std::find_if` over the
  flag table, no SIMD in the parser (**M** :2455-2546); recursive descent when there is no reviver,
  with a fall back to the iterative parser when `StackLimitCheck` trips (**M** :541-560,
  :1679-1733). Keys that are array indices are parsed as integers while scanning (**M** :601-644).
- jitless: yes. **D**.
- 13.6 -> 13.8. `DecodeString` was rewritten to find the next backslash with `std::find` and copy
  runs with `copy_n` (**M** :2382-2452 vs the 13.6 file). The scan loop is otherwise the same
  (**D** from the diff).

### T11. JSON.parse object build (JSDataObjectBuilder) and feedback maps

- What. Keys and values of an object are collected on `property_stack_`; at `}` the builder
  finds the final map (expected final map first; then `TransitionsAccessor::ExpectedTransition`
  on the raw key characters, which needs no internalized key; then `FindTransitionToField`; then
  `Map::CopyWithField`), allocates the object once with that map, and writes in-object fields in
  order (**M** json-parser.cc:744-1217, ExpectedTransition at :1018, CreateAndInitialiseObject
  :892-1000). All double fields of one object share one folded allocation
  (`FoldedMutableHeapNumberAllocation`, **M** :646-711, :935-949), and without a reviver the
  HeapNumbers are known to be uniquely owned (**M** :751, :1357). The start map comes from
  `ObjectLiteralMapFromCache(native_context, expected_property_count)` (**M** :1152).
- Feedback. Inside an array, the map of the previous JSObject element is the feedback for the
  next object, unless that map is detached (**M** :1833, :2086). This is what makes T3 hit on
  arrays of records.
- Slow path avoided. Adding properties one by one (a map transition and maybe a backing-store grow
  per property), and the string-table lookup per key when the transition key matches.
- jitless: yes (C++), but with `track_field_types` off under jitless (**M**
  flag-definitions.h:843) field type generalization takes a different route (**G** how much).
- 13.6 -> 13.8. The builder is in 13.6 (**D**: the 13.8 diff does not add it). The new
  ParseJsonObjectProperties (T3) wraps it.

### T12. JSON.parse arrays

- What. While every element is a number, elements go into `smi_elements_` / `double_elements_`
  with no HeapNumber; at `]` the array is allocated once with PACKED_SMI or PACKED_DOUBLE
  elements of the exact length; at the first non-number the collected numbers move to the
  general element stack (**M** json-parser.cc:1736-1851, the number loop :1756-1811,
  :1815-1821). General arrays are built once with the right elements kind (**M** BuildJsonArray
  :1366-1402).
- jitless: yes. **D**.
- 13.6 -> 13.8. No change found (**D** from the diff).

### T13. JSON.parse strings and numbers

- Strings (**M** MakeString json-parser.cc:2341-2378): length 0 -> the empty-string root;
  length 1 -> `LookupSingleCharacterStringFromCode`; a key (or a short value) with no escape is
  internalized straight from the source (`InternalizeSubString` when the source may move, else
  `InternalizeString(chars)`), with no intermediate string; a hint string is reused when the
  characters match. One-byte string values shorter than 10 characters are internalized
  (`kMaxInternalizedStringValueLength = 10`, **M** :2484-2488), so repeated short values share
  one string.
- Numbers (**M** :2192-2302): up to 9 digits with no fraction or exponent become a Smi with no
  conversion call (`kMaxSmiLength = 9`, :2237-2241); others call `StringToDouble`, which uses
  the fast float-parsing library's `from_chars` (**M** src/numbers/conversions.cc:891-902).
- jitless: yes. **D**.
- 13.6 -> 13.8. e24d33c2bb "Drop SingleCharacterStringTable" moves one-byte single-character
  strings into read-only roots (**M** commit message). The fast float-parsing library use is the same in both (**M**
  13.6 and 13.8 conversions.cc).

### T14. JSON.parse source handling

- What. A SlicedString source is read in place through its parent with an offset; an external
  string cannot move; an on-heap string registers a GC epilogue callback that updates the
  character pointers if the source moves (**M** json-parser.cc:312-344; json-parser.h:388-401
  UpdatePointers). `Parse` runs inside `HighAllocationThroughputScope` (**M** json-parser.h:166-170).
- jitless: yes. **D**.
- 13.6 -> 13.8. No change (**D**).

### T15. JSON.parse with a reviver and source text access

- What. `JSON.rawJSON` / `JSON.isRawJSON` are installed in both versions (**M**
  src/init/bootstrapper.cc 13.8:3548-3550; 13.6:3602). The parser tracks value nodes only when the
  reviver is callable (`should_track_json_source`, **M** json-parser.cc:545-546), using the
  iterative parser.
- jitless: yes. **D**.

### T16. String hashing and the string table

- What. rapidhash over bytes (**M** src/strings/string-hasher-inl.h:27, :54-68). A two-byte string
  whose units are all <= 0xFF is hashed like its one-byte form, packing 8 units per step with
  SSE2 `packus` or NEON `vmovn` (**M** :43-52 and src/strings/string-hasher.cc:27-56). Strings longer
  than 16383 (`kMaxHashCalcLength`, **M** src/objects/string.h:520) get a hash from the length
  only (**M** string-hasher-inl.h:90-98). Array-index strings get an index hash (**M** :100+,
  :222-290). The string table uses open addressing with quadratic probing (**M**
  src/objects/string-table.cc:80-82) and a lock-free read, then a mutex and a re-check to insert
  (**M** :392-470).
- jitless: yes. **D**.
- 13.6 -> 13.8. rapidhash is already in 13.6 (**M** 13.6.233.17 string-hasher-inl.h:27, :57, :67).
  The range changes only NEON types (3441b9d4ad) and a rename in string-table.cc (4628178ef2)
  (**M** `git diff`).

### T17. Case conversion returns the same string when nothing changes

- What. `toLowerCase` on a one-byte string of 24 characters or fewer converts in CSA through a
  Latin-1 table into a new string, and if no character changed it returns the original string,
  "to preserve e.g. internalization" (**M** src/builtins/builtins-intl-gen.cc:165-216, the
  `kMaxShortStringLength = 24` at :178 and `GotoIfNot(var_did_change, &return_string)`
  at :216). Longer one-byte strings call C `ConvertOneByteToLower` (`FastAsciiConvert`, **M**
  src/objects/intl-objects.cc:319-363). The runtime path also returns the source when a short
  string is already lower ASCII (**M** intl-objects.cc:385-389).
- Why it matters. A returned internalized string keeps its cached hash and pointer identity, so a
  following `Map.get` hashes nothing and compares by pointer (**D**).
- jitless: yes (CSA built-in). **D**. node is built with ICU, so the Intl variant is the one used
  (**G** for node's build flags).
- 13.6 -> 13.8. No speed change (**M** `git log` shows only sandbox, temporal and API commits for
  these files).

### T18. Smaller string items in the range

- Property-key string-add cache: for `o["lit" + s]`, a new bytecode
  `Add_LhsIsStringConstant_Internalize` keeps a per-site dictionary from `s` to the internalized
  result (**M** commit 3505cd6fac; src/interpreter/bytecode-generator.cc:7552-7600;
  src/ic/binary-op-assembler.cc:357-449; flag `cache_property_key_string_adds` default true at
  flag-definitions.h:758). The handler is an Ignition built-in, so it runs under jitless, but it
  needs a feedback vector and uses the plain add when there is none (**M**
  binary-op-assembler.cc:378-387, the check at :380); under jitless feedback vectors are still made (**G**).
- StringCompare: a fast path when both strings are SeqTwoByte (**M** 52c6287478;
  builtins-string-gen.cc:819-839). CSA built-in, jitless yes (**D**).
- The SIMD UTF library: 13.8 uses it for UTF-8 length from Latin-1, UTF-16 validation, UTF-8 validation and
  well-formed UTF-16 (**M** string-inl.h:1216, unicode-inl.h:66, unicode.cc:237, :244; commits
  6719d4e844, aa1fe4b4c1, ae6640faf3, 308ae26fa8). These are embedder (API) paths, not JSON hot
  paths (**D** from the call sites). Whether that library picks its kernel at run time is **G** (its
  source is not under src/).
- Flatten: `String::Flatten` returns direct strings at once; a cons string is flattened once into
  a new flat string and the cons keeps it as `first` with an empty `second` (**M**
  string-inl.h:880-935, :943-978). ConsString and SlicedString both need at least 13 characters
  (**M** string.h:1036, :1137). No change in the range (**D**).

## 2. ep9 now

### 2.1 JSON.stringify

```text
stringify (stringify.rs:74)
  -> write_value (334-392) per value
       resolve (258-311): GetV(value,"toJSON") for every object (268)
       number: cx.to_string -> heap string -> flatten -> json_push_flat (365-367)
       object: enter (397-419): check_native_stack, depth, linear cycle scan (408)
         serialize_object (435-494): cx.json_members (456) else enumerable_own_keys (466)
           json_members (abi/json.rs:116-168): poll per key (137-141), poll per key (154),
                                               field_get if shape unchanged (156-164)
           member (497-538): quote(key) with a full escape scan every time (528)
         serialize_array (561-600): serialize_property per index (585) -> cx.get_index
  -> json_text_finish (202)
```

- Code. ep9@origin/m2/m16 crates/ep9_builtins/src/json/stringify.rs:74 (entry), :258-311
  (resolve; `cx.get_v(value, state.to_json)` at :268), :334-392 (write_value; numbers :361-370),
  :397-419 (enter; cycle scan `(0..state.depth).any(...)` at :408), :435-494 (serialize_object),
  :497-538 (member; `quote(cx, state, s)` at :528), :561-600 (serialize_array) (**M** all).
  crates/ep9_vm/src/abi/json.rs:116-168 json_members (**M**). crates/ep9_vm/src/string/json_quote.rs
  (the escape kernels; AVX2 / SSE2 / NEON / simd128 / SWAR / scalar picked once per process,
  json_quote.rs:27-38; CHUNK 4096 :75, SLACK 32 :79, GROW 6 :82) (**M**).
- What ep9 already has that V8 13.8 does not: run-time AVX2 on x86-64 and a SIMD body for
  two-byte sources (**M** json_quote.rs:33-38 vs V8 :3425 TODO and the static SIMD-library target).
- What it lacks, against T1-T9:
  - No per-shape (or per-key) "needs no escape" fact: every key of every object is quoted with a
    full scan (**M** stringify.rs:528 calls `quote` on each member). V8 13.8: T2.
  - Numbers go through a heap string and the number cache (**M** :365-367). V8: T6. ep9 already
    has a printer that writes into a stack buffer with no heap allocation,
    `numconv::number_to_ascii` (**M** crates/ep9_vm/src/numconv.rs:81-89), but stringify does not
    call it (**D** from :365).
  - The double printer is `core::fmt` `{x:e}` (Grisu with a Dragon fallback inside Rust std),
    then a re-parse of mantissa and exponent, then an `even_tie` check (**M** numconv.rs:127-168;
    even_tie :209-249 does u128 math and returns early for binary exponents below -26 or values
    of 1e18 or more, :223-232). The module doc says a Dragonbox port (ep9_numconv,
    dragonbox_ecma) is the plan (**M** numconv.rs:5). V8 13.8: T7.
  - `GetV(value, "toJSON")` is a full property lookup per object (**M** :268). V8: the
    interesting-properties map bit plus the initial-prototype checks skip it (T1, **M**
    json-stringifier.cc:2326, :2344; the bit is set when a key `IsInteresting`, which is true for
    `toJSON`, `get` and interesting symbols, **M** src/objects/name-inl.h:250-256 and
    src/objects/map-inl.h:810-812; dictionary maps always have it, **M** src/objects/map.cc:1414).
    ep9 shapes have no such bit (**M** crates/ep9_vm/src/shape.rs:160-179 lists the flags:
    EXTENSIBLE, DICTIONARY, PROTOTYPE, UNIQUE, and the level bits at :1763-1771).
  - Two interrupt polls per key in the fast member walk (**M** abi/json.rs:137-141 and :154),
    a native-stack check and a linear cycle scan per object (**M** stringify.rs:402, :408). V8
    polls once per 200000 steps and checks cycles lazily (T1).
  - Arrays read element by element through `cx.get_index` (**M** stringify.rs:252, :585). V8
    loops over the elements store by kind (T1). ep9 has the matching guard: the static fuse
    "no-elements prototypes" (**M** crates/ep9_vm/src/fuse.rs:207).
  - The output is a `Vec<u8>` / `Vec<u16>` (`JsonText`, **M** json_quote.rs:101-112) that grows by
    reallocation (**G** that the 6.7% memmove below is mostly this growth plus the final copy).
- Measured cost (Mac, a sampling profiler, 10 runs, after JSON-STRINGIFY-FAST):
  the JSF scratch file `split-after.txt:1-8` (**M**):
  stringify root 228.5 ms/run (93.2% of the isolate); inside it walk + text buffer 30.2%
  (69.1 ms), quote strings 28.1% (64.2 ms), numbers to text 13.5% (30.9 ms), Get / toJSON 12.5%
  (28.5 ms), alloc slow path 10.1% (23.1 ms), IsArray / LengthOfArrayLike / cycle 5.6% (12.7 ms).
  Top self in the isolate (analyze-after.txt:28-40, **M**): json_quote 15.0%, memmove 6.7%,
  serialize_object 4.4%, member 4.1%, resolve 4.1%, quote 3.9%, grisu format_shortest_opt 3.4%,
  enter 3.1%, memset_pattern16 3.1%, write_value 2.8%, get_with_receiver 2.4%.
- The workload text. Object members hold 99,001 integers of fewer than 10 digits and 22,662
  decimals, nearly all with 16-17 significant digits (e.g. `19.677844667981844`) (**M** by a grep
  of third_party/bench-jetstream/SeaMonster/inspector-json-payload.js for `:<number>` followed
  by `,`, `}` or `]`; array elements are not counted). The text has 296,267 keys of 147 distinct
  names in 113 key orders (**M** JPF `pr.body`:39). So every key text is quoted about 2,000
  times per run with the same result (**D**: 296,267 / 147).

### 2.2 JSON.parse

```text
parse (parse.rs:46-60): no reviver and json_parse_text != None -> fast.rs
  json_parse_text (abi/json_parse.rs:36-55): flatten; a SLICED text -> None (slow loop + Vec<u16>)
fast.rs run (500-593), poll per value (502)
  '{' -> cx.new_object() at once (508)
  member: key (597-620) -> intern (624-651: 64-slot KeyCache, else cx.json_key = atom intern)
          cx.intern(k) + cx.json_member (573-574): find_transition + own_add_on
          else create_data_property_or_throw (575)
  array element: append_element (555) -> create_data_property_index_or_throw (parse.rs:338-345)
  string value: cx.json_string -> new cell copy (683-692; abi/json_parse.rs:114-127)
  number: number_value (274-292): <=15-digit integer fold, Clinger fast path, else f64 parse
```

- Code (**M** all): ep9@origin/m2/m16 crates/ep9_builtins/src/json/parse.rs:46-61,
  :338-345; crates/ep9_builtins/src/json/parse/fast.rs:117-137 (SWAR `plain_end`, 8 bytes per
  step), :274-292 (number_value), :305 (exact_decimal), :371-377 (KeyCache: 64 slots, keys up to
  24 units, turned on after 32 keys), :500-593 (run), :624-651 (intern), :683-700 (string);
  crates/ep9_vm/src/abi/json_parse.rs:36-55, :100-109 (json_key: `atoms::intern_latin1/utf16`),
  :114-127 (json_string: always a new cell), :147-174 (json_member: `shape::find_transition`
  then `props::own_add_on`); crates/ep9_vm/src/shape.rs:1088-1111 (find_transition: a one-child
  word, else a table scan up to TABLE_SCAN_MAX, then a binary search; is_transition_to).
- What it lacks, against T3 and T10-T14:
  - No feedback shape: each member hashes its key (KeyCache or atom intern) and searches the
    transition table, even when the previous sibling had the same keys in the same order (**M**
    fast.rs:573-574, json_parse.rs:167). V8: T3 + T11.
  - The object is made at `{` and grows member by member (**M** fast.rs:508, json_parse.rs:172).
    V8 builds at `}` with the final map (T11).
  - Arrays grow element by element (**M** fast.rs:555 -> parse.rs:344). V8 collects and allocates
    once, unboxed for number arrays (T12). ep9 has elements kinds in the shape (**M**
    shape.rs:181-185) and stores doubles unboxed in a Value (**M** shape.rs:198 comment, H6).
  - Every string value is a new cell, also "" and 1-char values (**M** json_parse.rs:114-127).
    ep9 has a single-character table (**M** crates/ep9_vm/src/atoms.rs:24-25) and a weak atom
    table (**M** atoms.rs:16-24) that could hold short values. V8: T13.
  - A SLICED text takes the slow loop with a full `Vec<u16>` copy (**M** json_parse.rs:45-52;
    parse.rs:61). V8 reads a slice in place (T14). The JPF handoff names this "Fix B" (**M**
    JPF `handoff.md`).
- Measured cost (Mac, 10 runs, after JSON-PARSE-FAST):
  JPF `after-split.txt` (**M**): parse::parse 59.9% inclusive of the isolate;
  direct callees: self 11.8%, find_transition 8.8% (lower_bound 4.7%, is_transition_to 1.8%),
  Fast::intern 6.8%, Cx::json_string 6.6%, own_add_on 5.8%, Fast::string 3.8%, Fast::key 3.3%,
  alloc_with_shape 3.3%, define_index 2.4%, atomize 1.5%, f64 from_str 0.8%. Top self: sha256 8.1%
  (realm load, outside the timed loop), memset 3.5%, field_init 2.4%, string::hash 1.9%.
  Workload text: 7.3 MB ASCII, 71,624 objects, 16,301 arrays, 296,267 keys (147 distinct), 113 key
  orders, 133,210 strings, 122,955 numbers (**M** JPF `pr.body`:39).
- json-parse-inspector is at 0.988 of V8 jitless (**M** PROGRESS.md 7.x). The levers below are
  for the remaining gap to V8 13.8 (which adds T3 on top of 13.6) and for headroom (**D**).

### 2.3 Numbers and number strings

- Number::toString: integers below 2^31 print directly; others through `core::fmt` + re-parse +
  even_tie (**M** numconv.rs:106-170). `number_to_ascii` writes into a stack buffer (**M** :81-89);
  `number_cell` makes the heap string (**M** :94-97).
- ToString(number): `conv::number_string` = a lookup in a 1,024-entry direct-mapped cache, else
  `number_cell`, then a cache store (**M** crates/ep9_vm/src/conv.rs:238-246). The cache is emptied
  at every GC (**M** atoms.rs:30-34). V8 13.8: 0..99 never miss; Smi and double caches are split,
  8192 / 4096 entries, cleared only at mark-compact (T8).
- StringToNumber: `str::parse::<f64>` after a grammar check (**M** numconv.rs:6). Rust's parser is
  an Eisel-Lemire class algorithm like the fast float-parsing library (**G**, from Rust std history; not read here).
  JSON numbers: <= 15-digit integers fold, Clinger fast path, else `f64` parse (**M**
  fast.rs:274-292). Cost 0.8% of parse (**M** profile above): not a lever.

### 2.4 Strings

- Hash: SipHash-1-3 over UTF-16 code units, four units per 64-bit word, so a Latin-1 string is
  widened to 16-bit units first (**M** crates/ep9_vm/src/string.rs:45-48, :1252-1265); no length
  cap for long strings (**M** :1252-1265 hashes all units); a cached array index re-hashes the
  index with `sip13_word` on every `table_hash` call (**M** :1067-1075). The key is random per
  process and a hash never reaches bytecode, units, snapshots or property order (**M** :46-48,
  W4-HASH, H12). V8 hashes bytes with rapidhash, 8 Latin-1 chars per step (T16).
- Case mapping: `toLowerCase` copies the units into a `Vec<u16>` (`units`, **M**
  crates/ep9_builtins/src/string.rs:294-312), maps into a new `Vec<u16>` (**M**
  string/case.rs:40-52 for ASCII), and makes a new UTF-16 string (**M** case.rs:89-90,
  string.rs:321-323). It never returns the same string. V8: T17.
- Other String.prototype methods copy units the same way (`units(cx` appears 14 times in
  string/proto.rs, 15 in pattern.rs, 6 in annex_b.rs, **M** `git grep -c`); `trim` copies the whole
  string and then copies the trimmed part again (**M** proto.rs:639-668). `indexOf` and `includes`
  already read in place (**M** proto.rs:217, :244).
- Basic uses `toLowerCase` on every variable lookup and store: `CaselessMap.set/has/get` each call
  `key.toLowerCase()` (**M** third_party/bench-jetstream/ARES-6/Basic/caseless_map.js:38, :43, :48)
  and the parser lowers each command token (**M** parser.js:67, :323). Basic also scans with
  anchored RegExps and `RegExp.rightContext` (**M** lexer.js:38-61), which is the RegExp area.
- No profile exists for Basic or Babylon (**M** data/pack1/jetstream-why report.md:78, :88 mark
  the cause "?"; per-workload.md:58, :68). So any Basic / Babylon gain below is **G**.
- validatorjs: the pre-PR#66 profile was led by `install_stack` 34.9% from `Parser::error`
  (fixed by ERR-STACK-LINES) and `line_column` 7.6% (**M**
  data/pack1/jetstream-why/profiles-rest.md:330-361). Its string work runs inside RegExp calls
  (31,602 RegExp executions, 3,375 split, 2,866 replace per run, **M** workloads.md:75). So this
  area moves validatorjs little (**D**).
- js-tokens: one large sticky RegExp plus slicing (**G**: not profiled in this area); RegExp area.

## 3. Levers for ep9

Sizes: S = under about 150 lines, M = 150-500, L = over 500 (all **G**). "Workloads" names the
JetStream workloads the lever should move, with the profile share it attacks.

### L1. JSON-KEY-FAST: key text that needs no escape, known once

- Copies: T2 (and T9's key cache for the slow path).
- Plan. Step a: one bit in the string cell header of an atom, "one-byte and needs no JSON escape",
  computed once on first quote (the scan ep9 already does) and read on every later quote. Step b
  (optional): a shape-level bit "all enumerable string keys are fast, no symbol, no accessor",
  set only after a full walk of the shape's keys, so `json_members` can write `"key":` with one
  reserve and a memcpy and skip the per-key attribute checks.
- ep9 files: crates/ep9_vm/src/string.rs (hash-field or flag bit), crates/ep9_vm/src/abi/json.rs
  (json_members: hand the bit to the callback), crates/ep9_builtins/src/json/stringify.rs
  (member :497-538: a no-scan path), crates/ep9_vm/src/string/json_quote.rs (a `push_key_plain`),
  crates/ep9_vm/src/shape.rs for step b.
- Workloads: json-stringify-inspector (quote 28.1% of stringify; 296,267 key writes per run over
  147 distinct names, **D** from section 2.1). Others that stringify records (**G**).
- Size: step a S; step b M.
- Risks. Spec order: none, the key text is a pure function of the key (**D**). Observable side
  effects: none. GC safety: a bit in the cell, no pointer. Step b must follow V8's lesson: set the
  bit only after every key was checked, and clear it when a key is added that is not fast; ep9
  `shape::add` copies flags to children (**M** shape.rs:171-173), so a copied bit would be wrong for a
  child that adds a bad key (**D**). Two-byte keys and lone surrogates stay on the scan path.
- Test idea. Keys with `"`, `\`, U+0000-U+001F, U+007F, U+00E9 (no escape in JSON), a lone
  surrogate, a two-byte key; the same object before and after adding a bad key; compare output
  byte for byte with the scan path (the FASTDIFF switch) over test262 JSON.stringify and the
  inspector payload.

### L2. JSON-NUM-DIRECT: numbers into the JSON text with no heap string

- Copies: T6.
- Plan. In write_value, for a finite number call `numconv::number_to_ascii` into a stack buffer
  and push the ASCII bytes into `JsonText`; int32 values first through the existing integer path.
- ep9 files: crates/ep9_builtins/src/json/stringify.rs:361-370; crates/ep9_vm/src/abi/json.rs (a
  `json_push_number`); crates/ep9_vm/src/numconv.rs (export only).
- Workloads: json-stringify-inspector (numbers 13.5%, "alloc slow path" 10.1% in part: 121,663
  number strings per run no longer allocated, **D** from the counts in 2.1; the share of the
  alloc row that is number strings is **G**).
- Size: S.
- Risks. Output must equal ToString(Number): the same function makes both (**D**). -0 must print
  "0" (ToString(-0) is "0"); NaN/Infinity print "null" as now (**M** :368-369). No GC point is
  removed from an observable place: ToString of a number has no user code (**D**).
- Test idea. -0, 0, 2^31-1, 2^31, 2^53+2, 1e21, 1e-7, 5e-324, 1.7976931348623157e308, 0.1+0.2,
  boxed Number objects (they unwrap first, :258-311); byte-compare with the old path.

### L3. DRAGONBOX-ECMA: shortest double printing without core::fmt and re-parse

- Copies: T7.
- Plan. The planned ep9_numconv Dragonbox port (numconv.rs:5) with a radix-100 digit writer like
  V8's SignificandToChars, writing the ECMA layout directly. No `{x:e}` text, no re-parse.
- ep9 files: crates/ep9_vm/src/numconv.rs (write_number :106-170, even_tie :209-249), a new
  crate or module for the port (licence check needed for any vendored code).
- Workloads: json-stringify-inspector (22,662 16-17-digit decimals per run; grisu self 3.4% of the
  isolate plus the re-parse, **M** analyze-after.txt); any Number-to-String heavy code (Basic
  PRINT output, **G**).
- Size: M (tables plus code); L if written from the paper.
- Risks. ECMA Number::toString picks the closest of the shortest candidates and, on a tie, the
  even one (the reason ep9 has even_tie, **M** numconv.rs:162-168). The Dragonbox rounding policy
  must give the same digits (V8 uses default policies, **M** conversions.cc:1146; equality with
  ECMA on ties is **G** until tested). No GC, no side effects.
- Test idea. Exhaustive check over all float32-widened doubles and 10^9 random doubles against the
  current printer; the known tie cases that even_tie handles; subnormals; powers of two near
  2^-1074 and 2^1023.

### L4. JSON-TOJSON-SKIP: skip GetV("toJSON") when no object on the chain can have it

- Copies: T1's map bit `may_have_interesting_properties` plus the initial-prototype checks.
- Plan. A shape flag "may have toJSON" set by `shape::add` when the key is the `toJSON` atom
  (dictionary shapes count as "may"), and a new static fuse "no toJSON on Object.prototype and
  Array.prototype, and Array.prototype's proto is Object.prototype" (append to the H31 list,
  fuse.rs:200-212). In resolve, an ordinary object (not a proxy) whose shape lacks the flag and
  whose proto is the realm's Object.prototype or Array.prototype with the fuse intact skips
  `get_v`.
- ep9 files: crates/ep9_vm/src/shape.rs (flag), crates/ep9_vm/src/fuse.rs (static fuse, append
  only), crates/ep9_builtins/src/json/stringify.rs:258-311, crates/ep9_vm/src/abi/json.rs.
- Workloads: json-stringify-inspector (Get / toJSON 12.5%; resolve self 4.1%).
- Size: M.
- Risks. Spec order: GetV is observable only through a getter or a proxy on the chain; the
  checks must exclude both (**D**). Unlike V8's fast path, ep9 mixes user code (a toJSON on some
  inner object, a getter) with the fast walk, so user code can add `Object.prototype.toJSON` in
  the middle of a call; the fuse must be read per object, not once per call (**D**). Date has
  `toJSON` on Date.prototype: its proto is not Object.prototype, so it stays slow (**D**). BigInt
  values go to BigInt.prototype: keep GetV for them (**D**). Cross-realm objects: compare with the
  object's own realm's intrinsics (**G** on the cheapest form).
- Test idea. Define `Object.prototype.toJSON` inside an inner toJSON and check the later objects
  call it; `Object.setPrototypeOf(Array.prototype, p)` with `p.toJSON`; a proxy in the graph; a
  getter named toJSON; objects from another realm; test262 JSON.stringify.

### L5. JSON-WALK: fewer polls, dense arrays by kind, cheaper cycle check

- Copies: T1 (interrupt budget, array loops by elements kind, lazy cycle check).
- Plan. (a) In `json_members`, one poll per object or per N keys instead of two per key, if the
  poll rule allows it (see open question 3). (b) In serialize_array, when the array is dense with
  a known elements kind and the "no-elements prototypes" fuse holds (**M** fuse.rs:207), read the
  elements store directly; a hole reads as undefined -> "null" only when the fuse proves no
  prototype has an index property. (c) Keep the linear cycle scan for shallow depth (inspector
  objects are not deep, **G**) and switch to a small hash set past a depth like 16.
- ep9 files: crates/ep9_vm/src/abi/json.rs:116-168, crates/ep9_builtins/src/json/stringify.rs
  :397-419, :561-600, crates/ep9_vm (an elements read API under the fuse).
- Workloads: json-stringify-inspector (walk 30.2%, IsArray / length / cycle 5.6%).
- Size: M.
- Risks. Spec order: SerializeJSONArray does Get(value, index) per index; a direct read is equal
  only for an ordinary array with no accessors on the elements and no index properties on the
  chain (**D**). The array can change during the walk through user code (toJSON of an element):
  re-check length and kind after any user call (**D**). A lazy cycle check like V8's is not
  allowed in ep9's mixed walk, because user code may run before the cycle is found (**D**), so (c)
  keeps the check eager. Polls: an interrupt (termination, time limit) must still be seen in
  bounded time (**G** on the bound the rule requires).
- Test idea. Arrays with holes and `Array.prototype[3] = 'x'`; arrays mutated by an element's
  toJSON; a 10^6-element array with a termination request; deep cycles; test262.

### L6. JSON-PARSE-FEEDBACK: the previous sibling's shape and a key memcmp

- Copies: T3 + T11's feedback map.
- Plan. In fast.rs keep, per open array, the final shape of the previous object element. For the
  next object, walk that shape's key list: if the next key's source bytes equal the expected key's
  text (no escape in the source), take the expected child shape (check
  `shape::is_transition_to`, shape.rs:1106-1111) and skip intern, KeyCache and find_transition.
  On the first mismatch, fall back to today's path for the rest of the object.
- ep9 files: crates/ep9_builtins/src/json/parse/fast.rs (:500-593, :597-651),
  crates/ep9_vm/src/abi/json_parse.rs (a `json_member_expected`), crates/ep9_vm/src/shape.rs
  (read the key list of a shape chain).
- Workloads: json-parse-inspector (find_transition 8.8% + Fast::intern 6.8% + Fast::key 3.3% +
  atomize 1.5% + string::hash 1.9%; 113 key orders over 71,624 objects, so most objects repeat a
  sibling's order, **D**).
- Size: M.
- Risks. GC safety: the expected shape must be held in the rooted Local list (shapes reached only
  through weak transitions can die, **M** json_parse.rs:170-171 comment says transitions are
  weak). Spec order: CreateDataProperty on a fresh ordinary object has no observable effect, so
  which internal path runs cannot be seen (**D**). Duplicate keys (`{"a":1,"a":2}`) must not take a
  transition for the second `a` (**D**). Keys with escapes must decode first. V8 needed five
  fixes for its version (T3), mostly about stale descriptor counts; ep9 shape chains are per
  shape, not shared arrays (**G** that this removes that class of bug).
- Test idea. Arrays of records with the same order, a changed order in the middle, an extra key,
  a missing key, duplicate keys, a key with `a`, Latin-1 and UTF-16 texts; run under
  `--gc-stress` (test262-gc).

### L7. JSON-PARSE-BUILD-AT-CLOSE: make the object at `}` with its final shape

- Copies: T11 (JSDataObjectBuilder).
- Plan. Keep (key, value) pairs on the rooted list until `}`; then find or make the final shape
  (with L6, usually known), allocate the object once with the right number of in-object slots, and
  write the fields in order. Index keys go to elements as now.
- ep9 files: crates/ep9_builtins/src/json/parse/fast.rs, crates/ep9_vm/src/abi/json_parse.rs,
  crates/ep9_vm/src/props (own_add_on), the object allocation API in crates/ep9_vm.
- Workloads: json-parse-inspector (own_add_on 5.8%, alloc_with_shape 3.3%, field_init 2.4%,
  memset 3.5%).
- Size: L.
- Risks. Spec order: without a reviver nothing can observe the object before `}` (**D**); with a
  reviver the slow path is used (**M** parse.rs:46-60). Duplicate keys keep the first position
  and the last value (**D** from CreateDataProperty semantics). Heap limit: the place where an
  out-of-memory error is raised moves (**G** whether ep9 treats that as observable). GC: pending
  values stay in the rooted list (**D**).
- Test idea. Duplicate keys, `__proto__` as a key (an ordinary key in JSON.parse), index keys
  mixed with names, 0 / 1 / 200 keys, max heap set low; byte-compare `Object.keys` order and
  values with the current path.

### L8. JSON-PARSE-ARRAYS: collect, then allocate once with the elements kind

- Copies: T12.
- Plan. Collect elements of an open array on the rooted list (numbers unboxed in a side buffer
  while every element is a number); at `]`, allocate the array with the exact length and the
  elements kind (int32 / double / any).
- ep9 files: crates/ep9_builtins/src/json/parse/fast.rs:550-565, crates/ep9_builtins/src/json/parse.rs
  :338-345, the elements API in crates/ep9_vm.
- Workloads: json-parse-inspector (16,301 arrays; define_index 2.4%).
- Size: S-M.
- Risks. No observable effect before `]` (**D**). Elements-kind bits must match what the rest of
  the VM expects (**M** shape.rs:181-185). GC: the side buffer holds no pointers when it holds only
  numbers (**D**).
- Test idea. `[]`, `[1]`, `[1, 2.5]`, `[1, "a"]`, `[[...]]`, 10^6 numbers; then push / sort on
  the result to check the kind is valid.

### L9. JSON-PARSE-SHORT-STRINGS: share "", 1-char and short values

- Copies: T13.
- Plan. In `json_string`: length 0 -> the empty-string atom; length 1 (Latin-1) -> the
  single-character table (**M** atoms.rs:24-25); one-byte values shorter than 10 units -> intern
  as an atom (the table is weak, **M** atoms.rs:16-24).
- ep9 files: crates/ep9_vm/src/abi/json_parse.rs:114-127, crates/ep9_vm/src/atoms.rs.
- Workloads: json-parse-inspector (json_string 6.6%, Fast::string 3.8%; 133,210 strings).
- Size: S.
- Risks. Strings have no identity in JS, so sharing is not observable (**D**). Many distinct short
  values grow the atom table until the next GC (**D**); V8 has the same trade (**D**). An atom
  later used as a property key is a plus (no atomize).
- Test idea. Count allocations on the payload; 10^6 distinct 9-char values for table growth; GC
  stress.

### L10. JSON-PARSE-SLICE-IN-PLACE ("Fix B")

- Copies: T14.
- Plan. For a SLICED text, read the parent's units with an offset instead of the slow loop with a
  `Vec<u16>` copy.
- ep9 files: crates/ep9_vm/src/abi/json_parse.rs:36-55, crates/ep9_builtins/src/json/parse.rs:46-61.
- Workloads: only code that parses a substring (**G** which JetStream workloads do; the inspector
  workload's text kind is open question 6).
- Size: S-M.
- Risks. The reason it was not done is written at json_parse.rs:45-49 (**M**): atomize can turn a
  SLICED cell THIN in place, and a copy could pass `max_heap_bytes` where the spec steps do not.
  Holding the parent (not the slice) in a Local removes the first issue (**G**).
- Test idea. `JSON.parse(big.slice(1, -1))` with a key in the slice atomized during the parse;
  heap limit tests.

### L11. STRING-HASH-BYTES: hash Latin-1 bytes 8 per step

- Copies: T16.
- Plan. Keep a keyed, per-process-seeded hash (W4-HASH, H12), but feed Latin-1 strings as bytes
  (8 per 64-bit word) and narrow an all-Latin-1 UTF-16 string to the same bytes, so both forms
  still hash alike (ep9's current rule, **M** string.rs:45-46). Store the table hash of an index
  string once instead of re-hashing in `table_hash` (**M** :1067-1075). A faster keyed function
  than SipHash-1-3 is a separate security call (open question 4).
- ep9 files: crates/ep9_vm/src/string.rs (:1032-1080, :1252-1290), crates/ep9_vm/src/atoms.rs.
- Workloads: json-parse-inspector (string::hash 1.9%, atomize 1.5%); Basic (a new lowered string
  is hashed on every Map access, **D** from 2.4; less after L12); Babylon (identifier interning,
  **G**).
- Size: M.
- Risks. All tables that persist a hash (none may, H12) and all tests that print hash order must
  be checked (**G**). Halving the words per hash keeps the same SipHash quality (**D**: same
  function, a different packing of the same units, with the length in the last word).
- Test idea. Latin-1 and UTF-16 forms of one text hash the same; rope hash equals flat hash
  (**M** :46 rule); a hash-flood test with chosen keys.

### L12. STRING-CASE-SAME: case mapping without copies, same string when unchanged

- Copies: T17.
- Plan. For a flat Latin-1 string: scan for the first character that changes (an ASCII upper case
  letter or a non-ASCII one); none -> return the input string; else map into a new Latin-1 cell
  (for toLowerCase in the root locale, Latin-1 stays Latin-1 and the length stays, the invariant V8
  notes at intl-objects.cc:374-377, **M**). No `Vec<u16>` copy.
- ep9 files: crates/ep9_builtins/src/string/case.rs:40-91, crates/ep9_builtins/src/string.rs
  :294-323.
- Workloads: Basic (every CaselessMap get / set / has lowers its key, **M** caseless_map.js:38-48;
  gain **G**, no profile); validatorjs (19 toLowerCase and 21 toUpperCase call sites in the
  bundle, **M** grep of validatorjs/dist/bundle.es6.js; run counts unknown).
- Size: S.
- Risks. Spec: the result is a String value; returning the same value is not observable (**D**).
  toUpperCase of U+00FF and U+00B5 leaves Latin-1, and U+00DF becomes "SS" (**D** from Unicode
  data), so upper case needs the full path for those. Final_Sigma only matters for U+03A3, not
  Latin-1 (**D**).
- Test idea. "", "abc", "ABC", "aBc", "À", "ß".toUpperCase(), "ÿ".toUpperCase(),
  "µ".toUpperCase(), lone surrogates; test262 String.prototype.toLowerCase / toUpperCase.

### L13. NUM-STRING-CACHE: never miss on 0..99, keep entries across minor GCs

- Copies: T8.
- Plan. A static table of the strings "0".."99" (as atoms that never die, like the
  single-character table) checked before the 1,024-entry cache; let the cache survive a GC by
  rooting or by clearing only on a full collection, the V8 rule (**M** heap.cc:2725-2735).
- ep9 files: crates/ep9_vm/src/atoms.rs:501-544, crates/ep9_vm/src/conv.rs:238-246.
- Workloads: Basic, Babylon, any code that makes index keys or prints small numbers (**G**, no
  profile).
- Size: S.
- Risks. The cache is emptied at every GC today so no entry outlives a GC point that could free
  its string (**M** atoms.rs:30-34); keeping entries means the cache must be a root or the entries
  weak (**D**).
- Test idea. String(i) for i in 0..1000 with GCs in between; check identity is not relied on;
  GC stress.

### L14. JSON-TEXT-SEGMENTS: no copy on growth

- Copies: T5.
- Plan. Grow `JsonText` by adding segments (start small, double to a cap), and copy all segments
  once into the final string cell.
- ep9 files: crates/ep9_vm/src/string/json_quote.rs:101-210, crates/ep9_vm/src/abi/json.rs:56-67.
- Workloads: json-stringify-inspector (memmove 6.7% self of the isolate; how much of it is buffer
  growth is **G**).
- Size: M (every push path must handle a segment end; the SIMD bodies store up to SLACK past the
  end, **M** json_quote.rs:77-79).
- Risks. The max string length check must still throw the RangeError at the same point (**D**).
  No GC: the buffer is Rust memory (**M** JsonText is a Vec).
- Test idea. Outputs of 0, 255, 256, 2 KB, 32 KB, 7 MB; a widen to UTF-16 in the middle of a
  segment; MAX_STRING_LENGTH overflow.

### Not levers (checked)

- A SIMD scan for JSON.parse string ends: V8 has none (scalar `find_if`, T10), and ep9 already
  has SWAR (**M** fast.rs:117-137). Not a V8 technique to copy.
- Two-byte SIMD quote and run-time AVX2: ep9 already has both and V8 does not (section 2.1).
- JSON number parsing: 0.8% of parse (**M**); Rust's parser plus Clinger is enough.
- SIMD UTF library paths in 13.8: embedder UTF-8 paths, not used by these workloads (**D**).
- Property-key string-add cache (T18): helps `o["lit" + s]`; no profile ties it to the six
  workloads (**G**); belongs to the interpreter area.

## 4. Open questions

1. No profile exists for Basic or Babylon (**M** report.md:78, :88). L11-L13 gains there are
   guesses until a profile names string hashing, case mapping or number strings.
2. The Mac profiles use node v26 / V8 14.6 as the reference while the VM ratios use node 24.22 /
   V8 13.6 (**M** profiles-rest.md:136-139, R8). A V8 13.8 jitless run on the VM is needed to see
   how much T2/T3/T7 move V8 itself on these two JSON workloads.
3. Poll rule. json_members polls twice per key on purpose ("EnumerableOwnProperties step 3: a poll
   per key", **M** abi/json.rs:136, :153). Which decision fixes this (DL M2-P2-POLL is the likely
   one, **G**) and does it allow one poll per object or per N keys (L5a)?
4. Hash policy. Does H12 / W4-HASH allow a non-PRF keyed hash (V8's rapidhash) or a length-only
   hash for very long strings (V8's kMaxHashCalcLength)? L11 assumes SipHash stays and only the
   packing changes.
5. Dragonbox tie rule. Does the chosen Dragonbox policy give ECMA's "even on a tie" digits in every
   case, so `even_tie` can go? Needs the exhaustive test in L3.
6. Is the json-parse-inspector text a SLICED string in ep9 (it is built by the harness)? If yes,
   L10 matters for that workload; if no, L10 is only for other code. The JPF handoff's Fix A says
   a SLICED text takes the slow loop (**M** JPF `handoff.md`), but not whether the workload
   hits it.
7. The harness Proxy pops ep9's no-elements fuse (**M** profiles-rest.md:438). If it stays popped,
   L5b's hole handling cannot use the fuse in JetStream; dense packed arrays still can.
8. Under jitless V8 turns off field type tracking (**M** flag-definitions.h:843). Does that make
   V8-jitless's JSON.parse builder generalize fields more often than V8 with JIT, and so make the
   V8-jitless target easier than the JIT one on json-parse-inspector? (**G**)
9. ep9 transitions are weak (**M** json_parse.rs:170-171 comment). Under a GC between two sibling
   objects, can L6's expected shape still be a valid transition target, or must it be
   re-validated? (GC stress test in L6.)
