# A2 PREPARSE part 1: a cheaper first pass over a lazy eval text

Lane L1 of R37 section 5.6, after `a1-eval-lazy-note.md` (A1). With A1, a lazy eval text is parsed at
the eval (the lazy unit U) and parsed again at the first call of one of its functions (the eager unit
E). Part 1 removes the second parse for the newest text and makes the first pass cheaper. The default
of `--lazy-eval` does not change: it is `off`.

## The kept parse state

```
caller thread (the VM)                    front-end worker of that thread
eval(text)  lazy entry ---- job --------> pre-scan, parse, checks, semantic, scope pass
                                          U goes out; the job waits with its data on its stack
first call  eager entry --- a request --> code generation only
            E <-------------------------- the job ends, its data is dropped
```

| Question | Answer |
|---|---|
| What is kept | The oxc arena, the semantic and the scope data of 1 eval text, on the stack of the worker job that made U. `crates/ep9_frontend/src/keep.rs` |
| Who owns it | That stack frame. It also holds the text (`Arc<Key>`) and drops it last, so the data cannot outlive its text. No `unsafe`; no oxc type leaves the thread |
| Which texts | Eval code whose unit has stubs, with an arena of at most 64 MiB: a text of at most 1.4 MB. Never `Function()`. With `on` that is a text of 16 KiB or more whose top level makes no call |
| How many | 1 per caller thread: the newest lazy text |
| When E uses it | The text bytes, the `EvalContext` and the `CompileOptions` are equal. Else E is a new compile |
| When it is dropped | After its 1 use; at any other front-end job of the thread; at each collection (`LazyEvalHooks::release`); when the hooks are replaced; at the end of the isolate or of the thread |
| A realm switch | No effect: it holds no JS value and no realm |
| GC stress | A collection at each allocation drops it before the first call; E is then a new compile |

## The walks that do not run

The results are the same. A build with debug assertions and each test build of `ep9_frontend` (also in
release) still run each walk and compare.

| Walk over the AST | Not run when |
|---|---|
| The set of permitted `new.target`, `super` and private names | The caller permits none of them |
| The second depth check, after the completion rewrite | 2 x depth + 4 is under the cap and fits the stack |
| The checks for `arguments` and private names | No field initializer, and no private name token in the text |

Also: the depth pre-scan does less work per token (a digest over 327,132 corpus estimates does not
move), and the VM copies an ASCII text as bytes.

## Numbers

Instructions (cachegrind, the whole process, medians of 3 runs) and the peak RSS of the process (medians
of 5 runs for A1, of 9 runs now), Linux arm64, `on` against `off`, from
`.github/scripts/eval-lazy-ir.mjs`. "A1" is the base of this work. Spread: (max - min) / median of the 9
runs, the larger one of the 2 sides.

| Case | Instructions, A1 | Instructions, now | Peak RSS, A1 | Peak RSS, now | Its spread | Aim |
|---|---|---|---|---|---|---|
| 1 MB text, 2,000 functions, all called | 1.390 | **1.074** | 1.103 | 1.087 | 0.000 | 1.25 |
| 1 MB text, 200 functions with 9 inner ones each, all called | 1.367 | **1.027** | 1.064 | 1.042 | 0.002 | 1.25 |
| 1 MB text, 1 function called | 1.398 | **1.074** | 1.103 | 1.087 | 0.001 | 1.25 |
| 4 MiB in texts of 16, 64 or 256 KiB, each called after its eval | 1.384 to 1.386 | **1.066 to 1.086** | 1.181 to 1.206 | 1.191 to 1.232 | 0.005 to 0.075 | 1.25 |
| the same texts, no function called | 0.555 to 0.558 | 0.528 to 0.531 | 0.768 to 0.834 | 0.766 to 0.859 | 0.008 to 0.062 | - |
| 1 MB text, no function called | 0.561 | 0.534 | 0.985 | 1.033 | 0.001 | memory 1.05 |
| 10,000 texts of 2 small functions, all called | 1.001 | 1.001 | 0.998 | 1.000 | 0.007 | 1.10 |
| first-inspector-code-load (2 MB bundle, 5 iterations) | 0.359 | **0.317** | - | 0.738 | 0.021 | 0.27: **not met** |
| Basic, Box2D, js-tokens, FlightPlanner (no eval text) | 1.000 | 1.000 | - | 1.000 to 1.001 | 0.002 to 0.010 | - |

| M instructions | off, A1 | off, now | on, A1 | on, now |
|---|---|---|---|---|
| 1 MB text, 2,000 functions, all called | 1,178.8 | 1,115.5 | 1,638.4 | 1,198.5 |
| 1 MB text, no function called | 1,147.8 | 1,084.7 | 643.8 | 579.7 |
| first-inspector-code-load | 8,161.8 | 7,673.5 | 2,928.3 | 2,432.9 |

- The peak RSS of the texts of 256 KiB is not steady: with no call, the `off` side alone gave 72.3 to
  76.1 MiB in 6 runs of the script. So a step of less than 0.08 there says nothing.
- The eager side is faster too: 5% to 6% on these texts. So the ratios do not show the full gain.
- first-inspector, the parts (on / off): 0.359, then 0.348 with the 3 walks, 0.336 with the copy of the
  text, 0.317 with the pre-scan. 0.27 needs a parser mode that skips inner bodies (an oxc change), or a
  cheaper semantic and scope pass.

## Limits

- "Eval many texts, call them later": only the newest text keeps its state. Each other text costs U + E,
  as in A1 (about 1.38).
- A collection between the eval and the first call drops the state. In the 256 KiB case this happens for
  a part of the texts (1.065 with no release at a collection, 1.086 with it).
- **The kept data is large: about 64 B per source byte.** The 1 MB text holds 65 MiB of C heap: an arena of 49 MiB
  (48 B per source byte; 32 MiB of it used) and 16 MiB of semantic and scope data. The peak RSS grows only
  by 2.7 MiB (56.9 to 59.6), because without the keep the same data is there too, at the parse. The keep
  changes how long it stays.
- A text that is never called holds this data until the next collection, compile or isolate end. **An idle
  program has no next collection, so it holds the data with no limit in time.**
- The cap counts the arena only, so it is a text of 1.4 MB. A larger text keeps nothing, and its first call
  costs U + E as in A1. The 2.1 MB text of first-inspector (an arena of 97 MiB) is such a text; that run
  calls nothing of it.
- Measured on arm64 only.

## The checks

- `keep::tests`: the bytes of E from the state and from a new compile; each part of the key alone stops a
  use; every way to drop the state; errors and panics reach the caller that waits.
- The corpus step of CI (release, each target): 54,522 files, each compiled eager, lazy, eager again as an
  indirect eval. 32,883 of them use the state; 0 differ in a byte or an error. 16 lazy texts are over the
  cap; more than 1 in 100 fails the step.
- The same step runs the 3 walks on each file and compares, because it is a test build. It finds a wrong
  private name rule (3,516 files). It does not find a depth bound that is too small: no corpus text
  comes near the bound. The unit tests of `eval.rs` do, with nesting shapes, and with texts whose depth
  passes the cap only after the rewrite.
- The REPRL host compiles E twice, from the state and anew, and crashes on a difference.
- `ep9_vm` `tests::eval_lazy` (1 release per collection) and `crates/ep9_builtins/tests/eval_lazy.rs`
  (which call uses the state in `on` and `force`, with many texts, 2 realms and GC stress).
- Each host (the CLI, `ep9_rt`, the test262 runner): `release` of its hook tables drops the state.
