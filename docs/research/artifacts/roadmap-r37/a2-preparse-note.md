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
| Which texts | Eval code whose unit has stubs, with an arena of at most 64 MiB. Never `Function()`. With `on` that is a text of 16 KiB or more whose top level makes no call |
| How many | 1 per caller thread: the newest lazy text |
| When E uses it | The text bytes, the `EvalContext` and the `CompileOptions` are equal. Else E is a new compile |
| When it is dropped | After its 1 use; at any other front-end job of the thread; at each collection (`LazyEvalHooks::release`); when the hooks are replaced; at the end of the isolate or of the thread |
| A realm switch | No effect: it holds no JS value and no realm |
| GC stress | A collection at each allocation drops it before the first call; E is then a new compile |

## The walks that do not run

The results are the same; a build with debug assertions still runs each walk and compares.

| Walk over the AST | Not run when |
|---|---|
| The set of permitted `new.target`, `super` and private names | The caller permits none of them |
| The second depth check, after the completion rewrite | 2 x depth + 4 is under the cap and fits the stack |
| The checks for `arguments` and private names | No field initializer, and no private name token in the text |

Also: the depth pre-scan does less work per token (a digest over 327,132 corpus estimates does not
move), and the VM copies an ASCII text as bytes.

## Numbers

Instructions (cachegrind, the whole process, medians of 3 runs) and peak memory (medians of 5 runs),
Linux arm64, `on` against `off`, from `.github/scripts/eval-lazy-ir.mjs`. "A1" is the base of this work.

| Case | Instructions, A1 | Instructions, now | Memory, A1 | Memory, now | Aim |
|---|---|---|---|---|---|
| 1 MB text, 2,000 functions, all called | 1.390 | **1.074** | 1.103 | 1.087 | 1.25 |
| 1 MB text, 200 functions with 9 inner ones each, all called | 1.367 | **1.027** | 1.064 | 1.042 | 1.25 |
| 1 MB text, 1 function called | 1.398 | **1.074** | 1.103 | 1.087 | 1.25 |
| 4 MiB in texts of 16, 64 or 256 KiB, each called after its eval | 1.384 to 1.386 | **1.066 to 1.086** | 1.181 to 1.206 | 1.192 to 1.210 | 1.25 |
| the same texts, no function called | 0.555 to 0.558 | 0.528 to 0.531 | 0.768 to 0.834 | 0.767 to 0.895 | - |
| 1 MB text, no function called | 0.561 | 0.534 | 0.985 | 1.033 | memory 1.05 |
| 10,000 texts of 2 small functions, all called | 1.001 | 1.001 | 0.998 | 1.000 | 1.10 |
| first-inspector-code-load (2 MB bundle, 5 iterations) | 0.359 | **0.317** | - | 0.739 | 0.27: **not met** |
| Basic, Box2D, js-tokens, FlightPlanner (no eval text) | 1.000 | 1.000 | - | 1.000 | - |

| M instructions | off, A1 | off, now | on, A1 | on, now |
|---|---|---|---|---|
| 1 MB text, 2,000 functions, all called | 1,178.8 | 1,115.5 | 1,638.4 | 1,198.5 |
| 1 MB text, no function called | 1,147.8 | 1,084.7 | 643.8 | 579.7 |
| first-inspector-code-load | 8,161.8 | 7,673.5 | 2,928.3 | 2,432.9 |

- The eager side is faster too: 5% to 6% on these texts. So the ratios do not show the full gain.
- first-inspector, the parts (on / off): 0.359, then 0.348 with the 3 walks, 0.336 with the copy of the
  text, 0.317 with the pre-scan. 0.27 needs a parser mode that skips inner bodies (an oxc change), or a
  cheaper semantic and scope pass.

## Limits

- "Eval many texts, call them later": only the newest text keeps its state. Each other text costs U + E,
  as in A1 (about 1.38).
- A collection between the eval and the first call drops the state. In the 256 KiB case this happens for
  a part of the texts (1.065 with no release at a collection, 1.086 with it).
- A text that is never called holds its data until the next collection: 2.7 MiB more at the peak of the
  1 MB case.
- The cap counts the arena only. The semantic and the scope data are outside the arena and come on top.
- Measured on arm64 only.

## The checks

- `keep::tests`: the bytes of E from the state and from a new compile; each part of the key alone stops a
  use; every way to drop the state; errors and panics reach the caller that waits.
- The corpus step of CI: 54,522 files, each compiled eager, lazy, eager again. 32,883 of them use the
  state; 0 differ in a byte or an error. The debug run also compares the 3 walks on each file.
- The REPRL host compiles E twice, from the state and anew, and crashes on a difference.
- `ep9_vm` `tests::eval_lazy` (1 release per collection) and `crates/ep9_builtins/tests/eval_lazy.rs`
  (which call uses the state, with many texts, 2 realms and GC stress).
