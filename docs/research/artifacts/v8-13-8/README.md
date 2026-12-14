# V8 13.8 --jitless: the 7 area notes

- These are the files behind [R35](../../35-v8-13-8-optimizations.md). Round of 2026-12-13.
  - V8: `v8/v8@13.8.258.54`, with `13.6.233.17` for what changed. All reads used git objects of the V8 clone.
  - ep9: `ep9@origin/m2/m16` (ba6461f5).
- Marks in the notes: **M** = read in the named code line or file; **D** = derived, and the note says how; **G** = a guess.
- The notes are copies, and each edit stays inside one line. So each copy keeps the line count and the line numbers of its original. The edits:
  - Local absolute paths are gone. The data pack is "data pack 1" or `pack1/`. The scratch files of earlier rounds are named by file name only, with their round tag (AAF, PSF, JPF, JSF).
  - Names of other projects are written as generic classes: "a portable SIMD library", "a SIMD UTF library", "a fast float-parsing library", "a sampling profiler", "the parser crate". ep9's RegExp engine is written as RX0. Code names in backticks and ep9 repo paths stay as they are, except: the 2 TODO comments of area D lose their owner handle; the dragonbox call (areas D and G) loses its outer namespace; the float parser call of area D names its library in words.
  - In area E, two cites of the private-name slow path are written as `private.rs` in `crates/ep9_vm/src/interp/slow`.
  - In area G, one URL line names the canary bucket path in a generic form.
  - The fixes of the R35 check (R35-1 to R35-12) are applied in the copies where a note has the same text. Each fix stays inside one line:
    - area A: 3 lines name "the semantic crate" (R35-11); the V8 times in the section 0 picture are marked node 24 (R35-7); the 13.6 hit pattern line (R35-3);
    - area F: the Star lookahead list is 36 opcodes plus DebugBreak0 (R35-5); the PGO row names `v8_enable_builtins_optimization` (R35-1);
    - area G: the commit counts (R35-6); the 13.6 eval cache, 22 misses and 98 hits (R35-3); node 25 ships 14.1 (R35-12); the pin args and the sandbox cite (R35-1, R35-2); the JSON loop range is G (R35-8).
- The lever IDs in R35 are the area letter plus the lever number in the note: A1 = area A, lever 1. R35 section 9.3 lists the 8 levers that it merged.

## Files

| File | Area | What it holds |
|---|---|---|
| `area-a-parse-compile.md` | A | Parse, compile and code caches. Lazy compile, preparse data, the eval cache (13.8 caches at the first put and reuses the JSFunction), hashing, the register optimizer, no verifier. 20 techniques, 13 levers, 9 questions |
| `area-b-promise-async.md` | B | Promise, async/await, microtasks and generators. Protectors, the thenable job shortcut, PromiseResolve with no capability, Promise.all fast lanes, the microtask ring buffer, generator ops. 20 techniques, 13 levers, 12 questions |
| `area-c-regexp.md` | C | RegExp under `--jitless`. The Irregexp bytecode interpreter, peephole skips, atoms, literal boilerplates, the fast-RegExp check, global match and replace, the 13.8 SIMD one-char count. 24 techniques, 12 levers, 11 questions |
| `area-d-json-strings.md` | D | JSON, strings and numbers. The stringify fast path, the 13.8 JSON fast bit for stringify and parse, Dragonbox, number-string caches, the parse object builder, string hashing. 18 techniques, 14 levers, 9 questions |
| `area-e-objects-arrays.md` | E | Objects, ICs, arrays and other built-ins. Maps, keyed load modes, the NoElements protector, Array built-in loops, Proxy, private names, for-in, the key-concat cache. 22 techniques, 13 levers, 9 questions |
| `area-f-interp-gc.md` | F | Interpreter core and heap. Dispatch, Star lookahead, scaled handlers, inline allocation, LABs, the scavenger, the page pool, marking and sweeping; the node build facts. 24 techniques, 15 levers, 9 questions |
| `area-g-delta-tiers.md` | G | What 13.6 -> 13.8 changes under `--jitless` (commit counts and the speed commits), the comparator pin and the 2x2 check, and V8's JIT tiers for T1. 13 techniques, 11 levers, 8 questions |

## Not in the repo

- Data pack 1 (`PROGRESS.md` and the R34 `jetstream-why/` notes): local files of the round. R35 cites PROGRESS 7.1 and 7.2 by section. The R34 files that are in the repo are in [../34/](../34/README.md).
- The scratch files of earlier rounds that the notes name: the AAF, PSF, JPF and JSF handoffs, profiles and splits.
- The local shell installs (`third_party/shells/`, made by `scripts/sync-shells.sh`, not in git) and the local node clone that areas F and G read.
- The two small timing loops of area G (section 0.3): Mac runs with no saved script.
