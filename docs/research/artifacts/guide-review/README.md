# The guide review: the 3 maps, the fact check, the 2 reviews and the verify file

- These are the files behind [R36](../../36-architecture-guide-review.md). Round of 2026-12-13; ep9 at `origin/m2/m16` = ba6461f5. All 7 files are read-only work: nothing was built or run, and no VM job ran.
- Marks in the files: **M** = read in the named line or file; **D** = derived (the way is given); **G** = a guess.
- The final verdicts are in `verify.md` and in R36. Where a review and `verify.md` differ, `verify.md` and R36 hold.

## Files

| File | R36 label | What it holds |
|---|---|---|
| `map-core.md` | [MC] | What ep9 decided and built for guide items G3, G4, G5, G6, G7 and G19 (calls, value form, shapes, elements kinds, fuses, spec traps), with the measures that bear on each |
| `map-exec.md` | [MX] | The same for G1 and G8-G14 (modes, ICs, op lists, bytecode, IR, code generator, tier-up, deopt) |
| `map-gc.md` | [MG] | The same for G15-G18 and G20 (nursery and bump allocation, mark-region heap, write barrier, stack scan, the roadmap) |
| `facts.md` | [F] | A fact check of 102 guide claims: TRUE 52, PARTLY 36, FALSE 3, UNSUPPORTED 11 |
| `review-a.md` | [RA] | Architecture review A (Fable): verdicts on G3-G12, change C1 and side finding S1 |
| `review-b.md` | [RB] | Architecture review B (Fable): verdicts on G1, G2 and G13-G21, notes F1-F5 |
| `verify.md` | [V] | The adversarial check of both reviews (Fable): the final verdicts, the ranked work list (C1, P1, S1) and 11 corrections inside the round |

## Not in the repo

- `guide.md`: the owner's input, an outside architecture guide given by the owner. 307 lines, sha256 `7ab201de9c9d717c2edb6df72306851d2b5cf8c2c79336155ea3dbf63ee794c0`. Its author had no access to the ep9 repo (its line 3 says so). The files cite it as `guide.md:<line>`.
- The JetStream driver lines that `verify.md` read are in the git-ignored checkout `third_party/bench-jetstream` (pinned by `third_party/bench-jetstream.commit`).

## How the copies differ from the originals

- Each copy keeps the line count and the line numbers of its original, because the files cite each other by line (for example `map-core.md:55`, `facts.md:35`). Each edit is inside one line.
- The originals held no absolute local path. Engine cites name the read-only engine clones: `v8@` = the V8 clone, `webkit@` = the JSC clone, `node@` = the node clone. The originals named the SpiderMonkey clone by the browser tree it sits in; those cites now read `SpiderMonkey@` (the SpiderMonkey clone).
- Names of projects that are not JS engines are replaced by a tag in square brackets:

| Tag | Generic class |
|---|---|
| [Rust-codegen] | a Rust code generator library ([its object crate], [its JIT crate], [its module crate], [its codegen crate], its host repo and project chat) |
| [C-backend] | a C compiler backend library ([an outside assembler / disassembler] = its test tools) |
| [C-compiler], [C-compilers] | C compilers |
| [asm-crate] | a Rust dynamic-assembler crate |
| [Rust-GC-kit] | a Rust GC toolkit |
| [Rust-engine-1], [Rust-engine-2], [Rust-engine-3] | 3 Rust research JS engines |
| [browser-JS-engine] | the JS engine of a small independent browser |
| [AOT-JS-compiler] | a JS-to-native AOT compiler |
| [Python-JIT], [Python-JIT design note] | a Python JIT and its design note |
| [Lua-tracing-JIT], [reference Lua interpreter], [Lua-JIT-generator] | a Lua tracing JIT, the reference Lua interpreter, a Lua interpreter and baseline-JIT generator |
| [PE-tool] | a partial-evaluation tool that ships a precompiled IC stub corpus |
| [JVM], [JVM-AOT], [2 JVM collectors] | a JVM, its removed AOT compiler, 2 of its collectors |
| [managed-runtime], [its ready-to-run] | a managed-code runtime and its precompiled code |
| [AOT-language-VM] | a language VM with an AOT mode |
| [dead-code-study] | a 2021 study of unused JS functions on web pages |
| [Hermes-host-framework] | the mobile app framework that ships Hermes |
| [SpiderMonkey-blog], [browser] | the blog and the browser of the SpiderMonkey team |
| [iOS-vendor] | the vendor of iOS |
| [hosted-CI] | the hosted CI runners |
| [Rust crate docs] | the Rust crate documentation site |

- Other one-line edits: a V8 version string and a spec clause number are written in a form that a 4-number address pattern does not match; the owner note is named by its subject (the V8 13.8 target); the binary name of the Rust compiler reads "the Rust compiler"; an ep9 run name and an IR acronym of the code generator library read "compile-speed run" and "IR"; "an [C-backend]" reads "a [C-backend]".
- Platform names (operating systems, CPUs, ABIs), standards, venues, the benchmark suites ep9 runs, and bibliographic sources are kept. Person names are not used: authors are named by role (for example "its author", "6 authors").
