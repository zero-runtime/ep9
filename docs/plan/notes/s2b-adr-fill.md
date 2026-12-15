# S2b: ADR fill and amend list

Status: a plan note, the input of the H10, H11, H20, H21, H23, H38 and H40 ADR PRs of lane L8 (no ADR file changes with this note). DL row S2B-DESIGN.

Part of the S2B-D design (`s2b-design.md`, section 13). Paths are repo-relative. Read at head b4224644.
Rules used (M: `docs/adr/README.md:61-65`, `:72-80`, `:84`, `:109`):

```
 kind      Draft     Accepted (or a part before its freeze)     Frozen part
 clarify   author    orchestrator + review record               orchestrator + review record
 fill      author    orchestrator + review record               + gate output
 rewrite   author    + data                                     + benchmark + 2nd reviewer + DL line; G8 counts it
 a kind in dispute is a rewrite. G8 counts only rewrites of a Frozen part.
```

"Accept step" below means: must the ADR move from Draft to Accepted before this row can land.
"Lands with" names the merge of `s2b-design.md` section 11 (E-1, E-2, E-3, gate).

## 1. The rows

| # | ADR, section | Part and state | Kind | The new text, or the question it answers | Accept step | G8 | Lands with |
|---|---|---|---|---|---|---|---|
| A1 | H21, Open questions, H21-Q1 (`docs/adr/H21-shape-transitions.md:98`) | Build; Accepted until M7 start (`:62`) | fill | "**Filled (S2b, first form):** `notify_layout_change(cell)` tests one flag when no cycle is open. When a cycle is open it ends the cycle (fixpoint and end in one pause) and then returns, so no marker is in the cell and none can start a visit: the fallback of P4. Callers today: 0. `set_kind` asserts in debug builds that the old and the new kind have the same size, trace function and marker class; each in-place size change of a live cell asserts that no cycle is open. A handshake or a per-visit state replaces this form when a required in-place layout change has a measured call rate above 0 on a gate program." | No | 0 | E-2 |
| A2 | H21, H21-Q4 (`:101`) | Build; Accepted | fill | "**Filled (S2b):** 9 loom models, each 1 mutator and 1 marker, one with 2 markers (visit against slow store; revisit with a duplicate entry; the CAS BLACK to WHITE; card clear against dirty; shape store against visit; chunk publish and the end test; the P1-P3 transition in both store orders; a marker inside the cell when `notify_layout_change` starts; the P8 append and the move inside a table). Each has a rejected form that fails. TSan: one nightly job on the FREE stress mode; its CPU-hours are summed in the milestone report toward the 1,000 of 03 section 4." | No | 0 | E-2 |
| A3 | H21, Open questions, H21-Q1 (`:98`), a second paragraph after the A1 text. Not a note in the P1-P8 table: that table is the Design part, Frozen (`:61`). The Rules row checks (`:66-74`) get their test names in the same fill | Build; Accepted until M7 start (`:62`) | fill | "**Marker class (S2b build of the bailout worklist).** Each cell kind has a class. `Any`: the trace reads only word0 kind and flags, size words that never change after allocation, and the cell's own Value words over their full size; any marker thread traces it. `HeapThread` (the default): while the mutator runs, a helper that pops such a cell does not trace it; it moves the cell to the bailout worklist, and only the heap's thread traces it, at a safepoint tick and in the fixpoint. In a pause every marker traces every kind. A kind moves to `Any` by an audit row. P1 to P8 do not change: `Any` is the set of kinds for which a helper relies on P1 and P8." Test names for the Rules rows: `:69` loom L7; `:70` loom L8 and the debug asserts; `:72` loom L9; `:73` test U7 | No | 0; high +1 (see section 2) | E-1 (class), E-2 (list, names) |
| A4 | H21, H21-Q2 (`:99`) | Build; Accepted | fill | "**Filled:** No. T1 emits P3 transitions only (contract file, heading 4). A path that needs an in-place change calls the runtime." It is filled when T1 S6 lands, by the T1 lane | No | 0 | gate |
| A5 | H11, Rules and Decision text of the part "slow paths" (`docs/adr/H11-barrier-and-atomics.md:130`) | slow paths; Accepted until the S2b gate | fill | "**S2 slow path as built:** `barrier_slow` and `barrier_slow_shape` store with Release, run `fence(SeqCst)`, then: large host: dirty the card, and if BLACK and marked set GREY and push once; BLACK and marked: GREY and push on the mutator mark stack; BLACK and not marked: CAS BLACK to WHITE, then BLACK again if it is marked now; WHITE or GREY: done. The slow function finds the open cycle through the thread's cage list. The fast path and the barrier version do not change." | No | 0 | E-2 |
| A6 | H11, same part, the marker | slow paths; Accepted | fill | "**Marker as built (S2b):** at each visit, also a revisit: `gc_state = BLACK; fence(SeqCst)`; then read kind, size, slots and the word0 shape id (slots and shape id with Acquire; the shape store of the slow path is Release). BLACK at push time alone is not the rule. Mark bits are set with `fetch_or` by every thread while a cycle is open. The chunk table is a fixed-length table of atomics; the mutator publishes an entry with Release before any cell of that chunk, and no entry is removed while a cycle is open." | No | 0 | E-2 |
| A7 | H11, same part, cycle start, termination, scheduler | slow paths; Accepted | fill | "**Cycle as built (S2b):** start pause, concurrent mark, fixpoint pause, end, in the order of `s2b-design.md` section 4. No minor GC while a cycle is open. An explicit collect ends the open cycle and then runs the stop-the-world major GC. The scheduler is space-driven with a time cap: headroom H, fullness f, a mutator tax per 4 KiB tick, a stop-the-world end at f = 1. The numbers are tuning and are listed in a note 'S2b tuning'; they are not part of a frozen part." | No | 0 | E-2, E-3 |
| A8 | H11, H11-Q5 (`:119`) | slow paths; Accepted | fill | "**Filled (S2b):** out of line. The inline form stays a later option with a barrier-version bump; the trigger stays as proposed (the mutator slows down more than 10% while marking runs), read in the ON flip A/B." | No | 0 | gate or ON flip |
| A9 | H11, Validation, S2b line (`:108`) | slow paths; Accepted | fill | The definitions of V2 (checks V2.1 to V2.7) and V3 (V3.1 to V3.3) and the control list N1 to N13 of `s2b-v-tests.md`, with the test names as built. N2 is the old-value filter of H11-Q4 (`:118`) | No | 0 | E-1 (V2, V3), E-2 (controls) |
| A10 | H11, Freeze table row "slow paths" | - | clarify (Frozen step) | "The part 'slow paths' is Frozen at the S2b gate (date, gate row)." Written by the orchestrator at the gate | No | 0 | gate |
| A11 | H23, H23-Q7 "Are polls GC safepoints?" (`docs/adr/H23-limits-and-failure-policy.md:108`) | rules; Frozen | fill (open question) | "**Filled (S2b):** Yes, at the polls where the live top frame holds the Values. One cold function, `slow::gc_poll(cx, fp)`, runs the interrupt poll and then `Heap::safepoint()`. Its callers: the T0 `JumpLoop` and call polls, `RuntimeTable::poll`, the call poll of `RuntimeTable::call_any`, and each T1 poll entry. The poll of a function entry from Rust (`call::poll` and the 3 native entry sites) comes before the argument copy, where the code allows no GC point; it runs no GC work. A Rust poll with a null frame pointer (`Cx::poll_interrupt`, documented as 'Allocates nothing', and the other null-frame callers of `slow::interrupt`) runs no GC work; a long builtin gets a GC poll by a new `Cx` method when `GcStats` shows that it delays a fixpoint (03 section 4, 'long builtins'). The poll form, the budget and every charge are unchanged." | No | 0; high +1 (see section 2) | E-2 |
| A12 | H10, Rules row on root-source rescan (`docs/adr/H10-rooting.md:53`) | Frozen (whole) | clarify | "As built (S2b): the root sources are one list in `ep9_heap`; the fixpoint runs each one; control N3 skips one at a time and V2.3 or V3.1 fails." No check changes its result. A clarify PR changes no code (README `:74`), so this row is its own docs-only PR after E-2 | No | 0 | a docs-only PR after E-2 |
| A13 | (dropped in fix round 1) | - | - | No H09 row. H09 is Frozen (whole) and has no open question for the chunk table, so a new rule there is not a clarify and not a fill. The names `LargeHead` and `LargeTail` and every layout value of H09 stay. The publish rule of the atomic table is in A6 (H11 "slow paths", before its freeze) and in note P4 | - | 0 | - |
| A14 | H40, hook list (`docs/adr/H40-runtime-host-contract.md:27-28`, `:49`) | Draft; hook list is append-only | fill (append) | "Idle hook: the runtime calls `Isolate::before_block()` before the isolate thread blocks (event loop poll, `Atomics.wait`). It ends an open GC cycle. It runs no JS." | Rides the H40 Accept (DL RT-CALLS: Accept before the first HH PR). If H40 is still Draft, the author may add the row | 0 (append) | E-3 |
| A15 | H20, part 2, `Cx` method list (`docs/adr/H20-builtin-abi.md:88-89`) | append-only | fill (append) | Only if a builtin needs a GC poll: one new `Cx` method with a golden line. Not in the first build | No | 0 (append) | later |
| A16 | H38, Rules (R2 or a new line) | Draft | fill | One sentence: "A poll and every RuntimeTable call that can allocate is a GC point for E2: no store without a barrier into a cell that was allocated before it." T1 lane row; listed here for the contract only | Rides the H38 Accept | 0 | T1 lane |
| A17 | H11, barrier-version list: the TLAB limit rule (route MC-w33-9) | barrier contract; Frozen | fill | Owner: the first inline allocator (T1 lane). Not an S2b row; listed so that the count below is whole | No | 0 (T1's count) | T1 lane |

Plan-doc notes (not ADR rows; dated notes in `docs/plan/03-gc.md`):

| # | Place | Text |
|---|---|---|
| P1 | P03 section 4, row S2b (`:151`) | Note: the heap switch (name, env, default OFF), and "long builtins: none in the first build" |
| P2 | P03 `:118` "Mark bits are cleared by epoch" | Note: as built the start pause clears the mark words page by page; the epoch form is kept as the fix if the start pause is too long |
| P3 | P03 section 7 rows `:197`, `:200` | Note: the definitions of V2 and V3 and the 13 controls, by reference to H11 Validation |
| P4 | P03, new section "S2b as built" after the S2a one (`:206-246`) | Written with E-2: threads, cycle, switch, counters, measured pauses. With E-1 a first paragraph: the atomic chunk table ("KIND: no change; no ADR changes", the S2a form of `:206`) |
| P5 | `crates/ep9_heap/src/lib.rs:28-31` stage table | "S2b: built, default OFF" with E-2 |

## 2. The G8 count

```
 expected:  0     every row is a clarify, a fill of an open question, a fill of a part
                  before its freeze point, or an append
 high:     +2     A3  if a reviewer reads the marker class as a change of P1 or P4 (H21 Design, Frozen)
                  A11 if a reviewer reads "a builtin poll or an entry poll runs no GC work" as a change of a frozen H23 rule
```

- Why 0 holds for A3 (D): its text is in the H21-Q1 fill, which is the Build part (M: H21:62 lists the bailout worklist there). P1 to P8 keep their text. P4 already names a main-thread bailout worklist that markers do not take (M: H21:51). The class only says which cells go on it from the start.
- Why 0 holds for A11 (D): H23-Q7 is an open question with "needed by S2"; a fill of an open question is the fill kind (M: README:75). No charge, count or poll site changes.
- A kind in dispute is a rewrite (M: README:79; DL:7032 reason cell). So the cap row of the cycle that lands A3 and A11 needs an S2B line "0 / +2" before the first spend (M: DL:7032, "any other cycle-2 spend needs its own cap row first").
- Fix round 1 removed 2 more disputed rows, so +2 is the whole high reading: A13 is dropped (no H09 row), and A12 is a docs-only clarify PR (the clarify test "the PR changes no code" holds, M: README:74). As first written, both rode a code merge and each could be read as a rewrite.
- Not counted here: A16 and A17 are T1 lane rows.

## 3. Rows that this design does not need

| ADR | Why no row |
|---|---|
| H11 "barrier contract" (Frozen) | No change to the API, the fast path, the gc_state or threshold values, the emitter rule, E1 to E3 or the barrier version |
| H20 core (Frozen) | `HeapConfig` is a type of another crate, outside the core (M: H20:88-89). No `IsolateConfig` field, no `Cx` field |
| H13, H14, H35 | No RuntimeTable entry, no frame change, no unit format change from S2b |
| H22 | One isolate per thread stays; helpers are GC threads, not isolates |
