# A1 EVAL-LAZY: lazy compile of eval code

Lane L1 of R37 section 5.6. The inner functions of an eval text compile at the first call of one of
them, not at the eval. The rows: H04-Q1, H04-Q2, the H14 kind byte 5, the H20 part-2 note (all of
2026-12-17).

## The switch

`ep9_frontend::LazyEval` (`crates/ep9_frontend/src/bytecodegen/lazy_unit.rs`). Its constant `DEFAULT`
is the one place of the default; every host reads it.

| Value | Eval code | `Function()` bodies |
|---|---|---|
| `off` | eager | eager |
| `on` | lazy (mode Auto), if the text has 16 KiB or more and its top level makes no call | eager |
| `force` | lazy (mode Force), every text with an inner function | lazy (mode Force) |

| Host | How it is set |
|---|---|
| `ep9`, `ep9rt`, the test262 runner | `--lazy-eval off\|on\|force` |
| the REPRL host (Fuzzilli) | `EP9_REPRL_LAZY_EVAL` |
| `ep9_rt` as a library | `RuntimeOptions::lazy_eval` |
| an embedder of `ep9_vm` alone | `Isolate::set_lazy_eval_hooks`; with no hooks every unit is eager |

The JSON of a test262 run has `lazy_eval` and `lazy_eval_default`, and `cargo xtask m3-exit` refuses a
run where they differ.

## What is built

```
eval(text) / Function(...)
   |
   v
front end (one worker job, every early error first, as in the eager path)
   on:    a text under LazyEval::MIN_TEXT (16 KiB)             -> the eager unit E
   codegen of function 0
   on:    function 0 holds a call op (H-CALL)                  -> the eager unit E
   else   unit U: function 0 and the scope table as in E, one stub per other function
          (stub = the function's meta, body "LdaUndefined; Throw")
   |
   v
VM: load U; every stub's slot kind = LAZY (byte 5, VM-private)
   first call of a closure of U (every call path tests the slot kind; LAZY goes cold)
   resolve (a GC point): E through the eval cache with the eager key (or the eager hook),
   loaded once per U; the scope tables equal; the closure's meta equal in U and E;
   point the closure at E's function; run it. A failure is kept and thrown at every call.
```

Always eager: realm scripts, modules, `$262.evalScript`, `Cx::evaluate_script`, a text that holds
U+FDD0, a unit with one function, `embed_source = false`.

The size rule and H-CALL are speed rules. They change no result but the place of an R2 error (below).

## The contract rows

| Item | What is built |
|---|---|
| H04-Q1, the lazy dispatch state | Kind byte 5 (`LAZY`, H14): VM-private, no `DispatchKind` variant, never in a unit file. The cold call path compiles. Other than the proposed default says, the stub keeps its slot; each closure is pointed at E once (one INFO word) |
| H04-Q2, the same bytes | By construction: every function that runs comes from E, the eager compile of the same input |
| H04-Q4, the context flags for a re-parse | Not used: the whole text compiles again with its stored `EvalContext`. The question stays open for a compile of one function |
| The H04 Rules rows "has bytecode" and "checks the slot kind first" | Unchanged: a stub's body verifies; `LAZY` is not `Interp`, so every path goes cold |

## The call sites (slot kind and `is_bytecode` reads)

| Site | What it does with LAZY |
|---|---|
| `interp/slow/call.rs` call and construct | resolve inside the `!runs_bytecode` branch (a GC point like `count_call`; before the receiver of a construct) |
| `call.rs` `call_bytecode` | `call_lazy_from_rust`: f, this, new.target and the arguments go to the scanned scratch area; resolve; call with the copies |
| `call.rs` `construct_function_object` | not changed: its callee reaches `call_bytecode`, whose copy holds the receiver too |
| `call.rs` `run_resumed` | `debug_assert` not LAZY (a generator object exists only after its function ran) |
| `ops.rs` call fast forms, `callee_runs_here`, `construct_ic.rs`, `forward_target`, `hot_stub` | LAZY is not Interp: the cold path |
| `native.rs`, `tier.rs` | read only the kinds of functions that ran |
| `error.rs`, `instance_ic.rs`, `natives.rs` | read `is_bytecode` (a flag a stub has too) of running frames or of closures |

`LoadedUnit::lazy_twin` joins E to U, and the private-name walks compare units with `same_code`: E's
functions run in contexts that U's function 0 made. `EvalReferrer::twin` copies U's referrer for E; a
referrer realm is then in one weak slot per unit, and the GC clears a slot only when the realm is dead.

## Documented behavior (risk R2)

An error that only code generation finds (`Unsupported`, `Limit`, `Internal`) inside an inner function
moves from the eval to the first call of any lazy function of that text, not only of the function that
holds it: E is compiled as a whole, and its failure is kept for the unit. Example: a class
auto-accessor (`accessor x = 1`, an unsupported construct) in `g` of the text
`function a() { return 1 } function g() { class C { accessor x = 1 } }` makes the first call of `a`
throw (test `an_unsupported_nested_construct_fails_every_function_of_its_text`). Every SyntaxError and
every parse-time or pass-time RangeError stays at the eval.

## What it gives and what it costs

Counts are instructions (cachegrind, the whole process, medians of 3 runs, Linux arm64), from
`.github/scripts/eval-lazy-ir.mjs` at the commit that adds the size rule. The row "before the size
rule" and the 4 programs with no eval text are from 2 commits before it.

| Case | on / off, instructions | on / off, peak RSS | Line |
|---|---|---|---|
| first-inspector-code-load (2 MB bundle, 5 iterations) | 0.359 | - | - |
| 1 MB text, no function called | 0.561 | 0.985 | - |
| 1 MB text, 1 function called | **1.398** | 1.103 | - |
| 1 MB text, 2,000 functions, all called | **1.390: above** | 1.103 | 1.35 |
| 1 MB text, 200 functions with 9 inner ones each, all called | **1.367: above** | 1.064 | 1.35 |
| 4 MiB in texts of 16, 64 or 256 KiB, all called | **1.384 to 1.386** | **1.190 to 1.213** | - |
| the same texts, no function called | 0.555 to 0.558 | 0.767 to 0.825 | - |
| 10,000 texts of 2 small functions, all called | 1.001 | 1.001 | 1.10 |
| the 10,000 small texts, before the size rule | **1.573: above** | **1.526: above** | 1.10 |
| Basic, Box2D, js-tokens, FlightPlanner (no eval text) | 1.000 | - | - |

```
text of any size >= 16 KiB           eager        lazy (on)
  nothing called after the eval      E            U                 U is 0.45 to 0.5 of E
  1 function called, or all          E            U + E             the first call compiles all of E
```

- U costs 0.45 to 0.5 of E, because it still needs the lexer, the parser, the semantic pass and the scope
  pass of the whole text; only the code generation of the inner functions is saved.
- The ratio of a text that is called does not depend on its size (1.385 at 16, 64 and 256 KiB), so no
  size limit can bring it under 1.35. Reading the program file is 147 M of the 1,179 M instructions of the
  1 MB case and is the same on both sides; without it the ratio is 1.45.
- **One call is enough to lose the gain**: E is compiled as a whole. This is the price of no
  per-function compile. Choices: a compile of one function (H04-Q4, L1 full form), or a rule at run time
  that goes back to eager in an isolate whose lazy texts are mostly called. Neither is built.
- The size rule gives up the gain of texts under 16 KiB that are never called (0.57 to 0.59 at 1 and
  4 KiB, before the rule). 16 KiB is a choice, not a measurement.
- The sealed read of the prototype (2026-12-17, before the size rule; `provisional (no gate host)`) gave
  first-inspector-code-load on/off 2.495 on x64 and 2.700 on arm64 in score. Its texts have 2.1 and
  2.7 MB, and its instruction count is the same with and without the size rule (8,163 and 8,160 M off,
  2,928 M on).
- Memory kept by the front end: 0 bytes (no arena cache). The VM keeps U, and after a call U and E, each
  with its copy of the text; units are not freed. So the peak RSS grows with the number of called texts:
  1.10 for 1 text of 1 MB, 1.21 for 4 MiB of texts. [2026-12-17, A2 PREPARSE part 1: the front end now
  keeps the parse state of the newest lazy text until its first call or the next collection. The bad case
  is 1.03 to 1.09 in instructions; its peak RSS does not go down, it is 1.04 to 1.23;
  `a2-preparse-note.md`]

## The checks

- Front end: the eager bytes do not move (corpus digest); U against E on hand texts and on the whole
  corpus (header, source, scopes, function 0, each direct child's meta, stubs; the release run of the
  CI corpus step calls it); early errors equal in both entries; H-CALL; the size limit at one byte
  less, at the limit and in bytes.
- VM (hand-built units, fake hooks, every dispatch, GC stress): calls from bytecode and from Rust,
  construct, one eager compile per U, a kept failure, a meta mismatch, arguments that only a Rust `Vec`
  holds at the first resolve.
- JS (`crates/ep9_builtins/tests/eval_lazy.rs`): off = on = force (node v24 lines), plain and under GC
  stress; where lazy is taken and when E compiles; the R2 cases; `resolve_under_gc_stress`; the private
  names of the caller's class. `tests/module.rs`: `import()` in lazy functions, in the 3 modes.
- `tests/lazy_force.rs` (release builds) runs the 9 JS test files that have compiler hooks once more
  with the `force` hooks, whatever the default is.
- Each host, and an agent isolate of the test262 runner, has a probe test that the default and each
  value reach `eval`. The tests read `LazyEval::DEFAULT`, so none of them fails if the default changes.
- The REPRL host compares U with E at every lazy compile and crashes on a difference, so a fuzz run with
  `EP9_REPRL_LAZY_EVAL=force` sees it.
- test262: few of its eval texts have 16 KiB, so a run with `on` takes the eager path almost everywhere.
  **The run with `force` covers the lazy path.**
