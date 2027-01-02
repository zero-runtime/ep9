# H43: Optimizing tier T2

| Field | Value |
|---|---|
| Status | Draft (2027-01-01) |
| Fix by | Before T2 is on by default |
| Freeze point | Decision 1, 2, 3 and 7 and the Rules at M7 exit; the numbers of Decision 4 and 5 are tuning and have none |
| Origin | The owner on 2027-01-01: "Connect ep9_opt to the compiler and to the runtime." (row AOT-ROADMAP, OA-1) |
| Crates | `ep9_opt` (graph, passes, registers, text); `ep9_tier` (`t2.rs`: when, and what comes after an exit); `ep9_vm` (`tier/opt.rs`: the slot; `facts_export/live.rs`: the ids of an isolate; RuntimeTable entry 33) |
| Owner (plan role) | JIT lead |
| Validated by | `ep9_tier` `tests/t2_run.rs`, `tests/t2_random.rs`; `ep9_opt` `tests/`; `ep9_cli` `tests/debugger.rs`; test262 with `--force-tier=opt` |
| Plan sources | [04 §2](../plan/04-execution.md), [13](../plan/13-execution-modes.md), [09 §9.8](../plan/09-milestones.md) |

## Context

- `ep9_opt` was a crate that nothing called (row T2-CRATE of the decisions log, which gave this ADR the number H41; that number went to
  another ADR).
- Depends on H14 (the frame, the slot), H16 and H30 (facts), H24 (a debugger), H25 (native words), H29 (exits), H32 (what a failed check
  does), H34 (kinds of relocation) and H38 (T1, whose seams T2 has).

## Decision

**T2 compiles one function from guesses, and each guess has a check.**

```text
 T0 ──samples──> T1 ──3 samples in T1 code──> T2 ──a check fails──> T0 (this frame) ──its next poll──> T1 ──> T2
                                              │ 2 exits at one place, or 8 in all: the T1 code gets the slot again,
                                              │ and the next compile has the new records; 8 codes at most
 a frame that is in a loop: T1 text ──its poll──> T2 code that starts at the header of that loop
```

1. **The crate knows no VM.** `ep9_opt` gets bytecode, facts and numbers (`CompileRequest`, `OptLayout`), and gives text, relocations, deopt
   bytes in the H29 form and unwind rows, or a reason why there is no code. Nothing of a file, a name of a program or an address of Rust
   goes in. `ep9_tier` is its one caller in the engine, and `ep9c` is the one for units. In a compile for a unit the ids of `LiveIds` are numbers of
   links, which the VM fills at an exit (H08:23).
2. **Three kinds of facts.** The records of the feedback slots (H16); the ids of this isolate (`LiveIds`: ShapeIds, holders, validity cells
   and functions, from the entries of the inline caches); what the bytecode itself says. Only the last kind has no check.
3. **One exit for each check.** A stub of one call instruction, one shared exit, RuntimeTable entry 33, and T0 goes on at the instruction of
   the check with the same VM frame. Every live register is in its frame slot at each call and each poll, so a throw, a debugger and the
   garbage collector see the frame of T0. No record of a poll or of a call is written.
4. **When.** 3 samples in T1 code; the numbers of the diagram after an exit; a slot whose check failed in 2 codes has no check in the next
   one. `pass/worth.rs` weighs typed work against generic work by the loops around it, and refuses a function that gains nothing. A refusal
   is for ever, but the one for "no room in the code memory". In the preset hybrid a small function that runs optimized code of its unit has no
   records, so it leaves that code before its body goes into the text of a caller (H33:23).
5. **Calls.** What the fact of a call names decides. All numbers are for one function and are tuning.
   - A small function with no loop and no call (48 instructions) is in the text of its caller. An exit in it runs the whole call again, so its
     checks come before its first effect.
   - A function with no loop (80 instructions) can be there with a frame of its own, in form T. An exit goes on in the middle of it, and T0 gets
     each frame (H29:112). No check in it comes after an effect of its instruction.
   - All such bodies have 1,200 instructions together and are at most 3 deep.
   - Any other known function of bytecode: the text writes its frame and jumps to its code. 2 to 4 functions are a chain of tests.
   - Each other call is a site of T1 text in form T: the callee is a jump away, and nothing but the VM frame lives over it. In form N a call is a
     table call.
6. **Loops.** A frame does not wait for its next call: the poll of its T1 code goes on in T2 code that starts at the header of its loop, the
   innermost loop first. Such code has no slot, and a function has at most 12.
7. **Roots are strong** from the compile until the memory of the text is given back. A shape that dies gives its id to the next one, so a
   weak key is not enough.
8. **Off by default.** `--tier=opt` and `--force-tier=opt`. With no flag no line of T2 runs.
9. **Not in T2 v1:** a compile on another thread, a slow path beside a check, objects that stay out of the heap
   (but for one that only an exit needs: the exit makes it, H29:93), `BigInt` as 64 bits.

## Rules

| Rule | Check | From |
|---|---|---|
| T2 never changes what a program prints | `t2_random` (random programs, T2 against T0, in both control forms, with a collection at each 37th allocation, a wrong value in each dead register, each check made to fail and a leave at each instruction); test262 with `--force-tier=opt` | the merge |
| The seams of T2 are those of T1, byte by byte | `ep9_opt` `tests/seams.rs` (`the_twins_of_t1`) | the merge |
| A native word of the frame has one reader in `ep9_opt` | `cargo xtask extref-lint`, the list `OPT_FIELD` (H25:56) | the merge |
| An exit never does an effect a second time, also in a body with a frame | `ep9_tier` `tests/t2_run.rs`; `ep9c` `tests/native.rs`, `a_constructor_that_counts_counts_once` | OPT-CALLS |
| Only `ep9_tier` depends on `ep9_opt` in the engine, with the feature `jit` | dep-guards 29 | the merge |
| No pointer into an element store lives over a call. One that lives over the polls of a loop is in a loop with no step, no call and no store that can change a kind or move the store (rules H1, H5 and H6 of `pass/hoist.rs`): `shift` moves the start of a store (H09-Q2). The address of a typed array follows rule V6 of `ir/verify.rs`: no safepoint in its life | `ep9_opt` `tests/build.rs`, `the_elements_cell_is_read_once_only_where_it_stays`; `tests/ir.rs`, `v6_no_inner_address_across_a_poll` | the merge; OPT-ELEMS |
| The polls of a loop come at the back edges where T0 has them, and each unit is charged once, also where the budget is in a register | `ep9_tier` `tests/t2_poll.rs` | OPT-ELEMS |
| No T2 code runs for a function while a client of the debugger is connected | `ep9_cli` `tests/debugger.rs` (H24:75) | the merge |

## Consequences

- **Gains.** With calls, properties and elements (rows OPT-CALLS, OPT-PROPS, OPT-ELEMS): 18 typed programs at 0.903 of node with its JIT on
  linux-x64 and 0.868 on linux-arm64; 34 JetStream programs 1.294x and 1.284x of T1 (1.138x and 1.157x before).
- **Costs.** 847 KB more in the stripped binary on x64 and 768 KB on arm64. `regexp-octane` has 0.94 of its T1 score: functions that T2 looks
  at and refuses cost 17 ms on the thread of the program.
- **Follow-ups.** 6 and 7 of the 34 JetStream programs are more than 2% below T1; the largest loss is `OfflineAssembler`, 0.90 and 0.88. The budget
  of an inner loop with no step in it is in a register (`pass/poll.rs`).

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H43-Q1 | A compile on another thread | T2 on by default | The facts are a copy already; the ids of the isolate need a second look at the publish |
| H43-Q2 | May the budgets differ per platform? | with H32, the A4 gate | no |

## Reopens if

- The heap starts to move cells: text names them by address (Decision 7).
- A program needs more than 8 frames at one exit (H29:112).

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2027-01-01 | draft | T2-SEAM: written from the code and the record texts of the t2-seam lane (M6-ORCH-3664) | the agent that joined the 5 AOT lanes (Claude, Opus) |
| 2027-01-01 | draft | OPT-CALLS: Decisions 1, 5 and 9, the diagram, 1 rule and the second reason to reopen, as built (M6-ORCH-3665) | the agent that joined the 4 lanes (Claude, Opus) |
| 2027-01-01 | draft | OPT-PROPS: the bound of Decision 5, and the objects of exits in Decision 9 (M6-ORCH-3665) | the agent that joined the 4 lanes (Claude, Opus) |
| 2027-01-01 | draft | OPT-ELEMS: 2 rules, the gains and the follow-ups (M6-ORCH-3665) | the agent that joined the 4 lanes (Claude, Opus) |
| 2027-01-01 | draft | AOT-HYBRID: 1 sentence in Decision 4 (M6-ORCH-3666) | the agent that joined the 4 lanes (Claude, Opus) |
