# The R37 roadmap round: the 2 reviews, the verify file and the parts of the roadmap

- These are the files behind [R37](../../37-roadmap-r37.md). Round of 2026-12-13; ep9 at `origin/m2/m16` = 069903f5 (the reviews read ba6461f5; the 1 commit between them adds 1 decisions-log row, GR9-READ, and moves no cited line).
- Nothing was built or run for any file here. No VM job ran.
- Marks in the files: **M** = read at the named source in this round; **D** = derived (the step is given); **G** = a guess. Every size, token number and aim date is G.
- Where a review and `verify.md` differ, `verify.md` holds. Where `verify.md` and R37 differ, R37 holds (the 2 critiques of the design changed some inputs; see `critique.md`).

## Files

| File | What it holds | Evidence of |
|---|---|---|
| `review-a.md` | Review A (Fable): the engine side of the outside report (EX1-EX3, MX, E1-E7, P0, P2.1, P2.3, P3.1), 18 items | R37 section 2 |
| `review-b.md` | Review B (Fable): the toolchain side (V1-V6, TK, P1, P2.2, P3.2, P4.1), 20 items | R37 section 2 |
| `verify.md` | The adversarial verify (Fable): the final verdict on each of the 38 items, the 7 points both reviews missed, the false and stale facts, and the roadmap input list | R37 section 2 |
| `lanes.md` | Tokens (G), seats, the pause order and the slot map | decisions-log row R37-LANES |
| `eval-lazy-order.md` | The order of lazy compile for eval code: its terms, the prototype line, the H04 lines | decisions-log row R37-EVAL-LAZY-ORDER |
| `pin-rule.md` | Why no gate cell moves, the line table, how a cell can move later, the 5-cell run and its terms | decisions-log row R37-PIN-RULE |
| `lever-read.md` | How a speed lever is read, and the class C slot order | decisions-log row R37-LEVER-READ |
| `m3-exit-plan.md` | The M3 exit state, findings 1 and 2, and the plan for one quiet head | R37 sections 3.2 and 4 |
| `m4-exit-state.md` | The M4 exit state and what freezes at M4 exit | R37 section 3.3 |
| `calendar.md` | The near calendar 2026-12-14 .. 2027-01-18 (aims) and the VM hours | R37 sections 6.5 and 11 |
| `routes-new.tsv` | The new route list: CF-1 .. CF-7, TC-1 .. TC-10, the speed steps, OW-1 .. OW-15 (id, due, owner, note). Every due date is an aim (G); every gain is R35's (D from G factors); every size is G | R37 sections 5, 7, 8, 10 |
| `critique.md` | The 31 findings of the 2 critiques of the first design, and what each changed | R37 (the design history) |
| `a1-eval-lazy-note.md` | A1 EVAL-LAZY (lane L1, `--lazy-eval`): what is built, the switch and the one place of its default, the size rule, the H04, H14 and H20 rows, the call sites, the R2 behavior, the measured good and bad cases. Added after the round | R37 section 5.6 |
| `a2-preparse-note.md` | A2 PREPARSE part 1 (lane L1): the kept parse state of the newest lazy eval text, the walks that do not run, the numbers before and after, the limits. Added after the round | R37 section 5.6 |

## Not in the repo

- The outside report: owner input of 2026-12-13, 176 lines, sha256 prefix `4a18c1092d58b05d`. It audited ep9 at an old commit, 2e20b5e. It is the owner's file. The files here cite it as "the report" and by its line numbers (`L<n>`); they summarize its claims and quote only short phrases.
- The 3 facts files that the reviews cite: [SE] (S, E in review B) = the engine state file, [ST] = the toolchain state file, [FX] (X in review B) = the outside facts file. Scratch files of this round.
- The forward plan of 2026-12-04 (FP) and its maps; the orchestrator log (entries M6-ORCH-n); the routes board. Scratch files; the decisions log cites the forward plan as the evidence of row FWD-MAIN.
- The first roadmap design, the 2 critiques and the final design. R37 and the files here hold their content.

## How the copies differ from the originals

- `review-a.md`, `review-b.md` and `verify.md` keep the line count and the line numbers of their originals, because they cite each other and R37 cites them by line. Each edit is inside one line.
- Local file paths of the scratch files are replaced by their names in words (for example "the outside report (owner input of 2026-12-13, not in the repo)").
- A linter product name reads "the oxc linter". A toolchain product name and its build command read "a Vite build wrapper". A lint preset name that the report gives reads "the lint preset that the outside report names".
- 2 web addresses read as the page they name (the Rolldown reference page for `output.format`; the Linux kernel page on x86 shadow stacks).
- One sentence is cut down to the plan rule it cites (D12, `docs/plan/11-decisions.md:98`), and the text of one planned DL row is cut down to its order rule.
- A garbage-collector name of another runtime reads "Mono's collector".
- V8 version strings (for example 13.8.258.54) are kept as they are.
- Stale points that the copies keep, as evidence: both reviews say `origin/m2/m16` = ba6461f5 and that GR-9 is not in the repo; review A cites R-TS 1.0027 / 1.0086 (GR-8). The true facts at 069903f5 are in `verify.md` section 4 and in R37 section 2.4.

## The id map (old -> new)

The 3 copies keep their own ids. R37 and the other files here use the new ids, because the old ones clash with ids the plan already has.

| Old (verify.md, the first design) | New | Why |
|---|---|---|
| R1-R10 (roadmap decisions) | RM-1 to RM-12 | R = research tags; H38 rules |
| C1-C6 (verify), C1-C7 (first design) | CF-1 to CF-7 (a contract before its freeze gate) | C-01 to C-27 of `docs/plan/13-execution-modes.md` |
| T1-T10 (toolchain) | TC-1 to TC-10 | T1 = the baseline tier |
| O1-O7 (verify), O1-O10 (first design) | OW-1 to OW-15 (owner items) | "Owner O1" of decisions-log row M2X-MAC-PRE |
| H3 (the head of the M3 exit read) | M3H | H3 = ADR H03 |
| L1 (the lane) | "lane L1", in full, every time | L1 = the lazy-compile stage of `docs/plan/01-front-end.md` section 8 |

`verify.md` C1 = CF-1, C2 = CF-2, C3 = CF-3, C4 = CF-4, C5 = CF-5, C6 = CF-6; CF-7 is new (the M4 exit parts). `verify.md` T1-T10 = TC-1 to TC-10, with the same order. `verify.md` O1-O7 = OW-1 to OW-7.
