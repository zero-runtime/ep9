# T1-S4D: the ADR fill and amend list

Status: a plan note, the input of the H38 and H34 ADR PRs of lane L3 (no ADR file changes with this note). DL row T1-S4D.

From `t1-s4-design.md` (DS). Read at head b4224644. Marks: M, D, G as in DS. Round 2: rows A-1, A-2, A-4, A-8 to A-10, B-1 to B-3, B-8, B-10, C-1, C-4, C-5 changed and B-12, C-6 are new (`S/m2/m16/fwd/w8/t1s4d/fix-log.md`). Round 3: row A-1 changed (check 2, N-2).
Kind = clarify, fill or rewrite by `docs/adr/README.md` section 3.3. "Accept step" = the change needs the orchestrator + a review record (README 3.2), or it is part of the H38 Accept.
H38 is Draft today (M: H38 header; DL:7023 "H38 stays Draft"). Its T1 body rules freeze at M5 exit (M: H38:196-199), so no H38 row below is a G8 spend (D). [2026-12-14: H38 is Accepted since 2026-12-09; the Accept merge is 29a08e39 (row LANE-MERGES-11).]

## 1. The Accept (AR B14)

| # | ADR | Section | Change | Kind | Accept step |
|---|---|---|---|---|---|
| A-0 | H38 | Status | Draft to Accepted, with rows A-1 to A-10 in the text. Before stage S4b merges | status | **Yes: this is the Accept.** Review record by README 3.1 and 3.2. The cap row G8-CAP-C2 holds "H38 Accept 0 / +1" for the H14:66 row (M: DL:7032) |

## 2. H38 rows (in the Accept)

| # | Section | Exact new text (a dated note in the cell, so no line moves) | Kind |
|---|---|---|---|
| A-1 | H38-Q1 (`:183`) | "**Answered (T1-S4D).** The T1 body is written against 6 control seams: enter, return, throw, call, resume, leave to T0. Stage S4b fills them in the nested form of D2. The CALL car changes them to the threaded form: handler-ABI entry through stub 0xFD; a call pushes the frame in an `ep9_vm` entry and tail-jumps; the return pc is the address of a marker instruction in the caller's text (first byte 0xFB: `sti` on x86-64, `udf #0xFB` on aarch64), and the resume pad is the next instruction. The marker never runs and holds no offset field, so it passes `check_text`, and the `adr` to the pad passes the pad rule of `check_pads`. The 3 register jumps of the threaded form (call, return, leave) are not proven by `check_pads` as built, so threaded text is in no `has_pads` unit before route UNIT-PADS-WIRING gives the forms. No native level stays across a JS call. The car is read by the Spike B protocol. Its KILL keeps the nested form." | fill |
| A-2 | H38-Q2 (`:184`) | "**Answered (T1-S4D).** `IcCell(c)` is one 8-byte word reached by 1 load through x27 / r14 in both finalizers. In JIT code the word is the vector slot half. In a unit the word is a cache of that half (H35:36): the IC miss entry writes the vector slot first, then the cell. Both halves of a unit pair are weak, so a unit hit is a key match and a tag test of the value half before any use; `undefined` is a miss. On aarch64 the load reaches 32,760 B from x27; a site whose cell is past it calls the family entry. The FRAME 3 option ends with the NL-2 KILL." | fill |
| A-3 | H38-Q5 (`:187`) | "**Answered (T1-S4D).** v1 keeps the poll sample and adds a sample when a vector is made. Both are in cold Rust code. The time to T1 is measured at S4b on Octane-7 and TS. An exact T0 counter stays a later car." | fill |
| A-4 | H38-Q7 (`:189`) | "**Answered (T1-S4D).** 16 bytes per function. No loop alignment. One pad at each indirect entry (`bti c` / `endbr64`) and at each resume point (`bti jc` / `endbr64`). Measured at S6." | fill |
| A-5 | D2 (`:50`) | "[T1-S4D] The control forms of T1 sit behind 6 emitter helpers (H38-Q1). D2 names the form of S4b. `CompileRequest.control` carries the form as data." | fill |
| A-6 | D3 (`:51`) and "NL-2" (`:59-82`) | "[T1-S4D, the NL-2 KILL row] Step 2 (FRAME 3) is not built. The IC base of a frame is the FEEDBACK cell of its function, reached through fp-4 and the `FunctionInfo` word of step 1. T1 loads it 1 time per entry and per resume (2 loads) into x27 / r14. R12 and R13 and the NL-2 stage row have no object." This is the outcome that "Reopens if" bullet 1 names (`:203`) | rewrite of a Draft part (pre-freeze, no G8); it needs the DL KILL row first |
| A-7 | "Records (R15)" (`:96`) | "T1 code may load a feedback slot through x27 / r14 and test it. It calls an `ep9_vm` entry on a new bit, on an IC miss, and in the call record window. It stores nothing through x27 / r14. This inline load and test meets R15." | clarify |
| A-8 | D8 (`:56`) | "[T1-S4D] The samples: the budget poll at a `JumpLoop`, the budget poll at a call, the point where a vector is made, and (forced tier only) the first entry. The sample gives the hook its reason (`LoopPoll`, `CallPoll`, `VectorMade`, `Forced`), the frame address and the bytecode offset. The per-function word is `FunctionInfo.tier`: hotness, state and refusal cause. The per-isolate state of the tier is one opaque slot in the isolate, reached through `TierCx` and dropped with the isolate." | fill (tuning part) |
| A-9 | H38-Q8 (`:190`) | "[T1-S4D] The S4a PR adds the exports `CX_OUT_ACC`, `CX_HEAP`, `CX_TIER_OPS`, `CX_RT_INLINE`, `FI_VECTOR`, `FI_CONSTS` and the 3 heap hot block offsets in one step: VM_LAYOUT 1 to 2." | fill |
| A-10 | Stage table (`:151-163`) | S4a: "+ the inline table `Cx.rt_inline` (K4: 1 load) and the per-isolate tier state slot". S4b: "every opcode has a class: I inline, F family entry, S step entry (the new entry `step1`); no opcode refusal". S6: "the T0 arm is the CALL car, before S6; S6 changes no T0 handler". NL-2 car row: "KILL (A-6)" | fill |

## 3. Other ADRs

| # | ADR | Section | Change | Kind | Accept step |
|---|---|---|---|---|---|
| B-1 | H34 | "JIT finalize forms (gated)" (`:36-41`) | Answers K4. New text: "Runtime, JIT form and unit form: `ldr Xt, [x28, #CX_RT_INLINE + 8i]` / `mov r64, [r15 + CX_RT_INLINE + 8i]`, 1 load. `Cx` holds an inline copy of the table. `check_register_loads` takes this form as built." | fill | Yes, with the S4a PR |
| B-2 | H34 | same | "IcCell, JIT form: a load `[x27 + 24 + 8c]` / `[r14 + 24 + 8c]` through the data register. On aarch64 the offset is at most 32,760 B (slots 0 to 2,045); a cell past it has no inline form. The Abs64 form stays for T2." | fill | Yes, before S6 code |
| B-3 | H14 | Calls table (`:54-60`) | New rows: "T1 to JS (threaded): frame push by `RuntimeTable::call_push`, tail jump; return pc = a marker instruction (first byte 0xFB) in the caller's text, right before the resume pad". "T0 `call_fast` to kinds 1 and 3: frame push, stub 0xFD" as a production row | fill (H38-Q1 names it so, M: H38:183). **G: a reviewer can call it a rewrite of a Frozen part. Then it is G8 +1 and needs its own cap row before the car MERGE (M: DL:7032 "any other cycle-2 spend needs its own cap row first")** | Yes, at the CALL car MERGE |
| B-4 | H14 | "Positions and unwinding" (`:73`) | "A return pc is a VM stub if its byte is >= 0xFB. A stub can lie in the text of a code object." | clarify of how a stub is known (G: or fill) | With B-3 |
| B-5 | H14 | `:66` | The clarify that H38:134 lists: T1 uses x27 / r14 as its data register | clarify (cap row exists) | In A-0 |
| B-6 | H33 | `:82`, half (2) | "the FeedbackVector is the store, and a unit IC cell is a cache of its slot (H35:36)" in place of "unit IC cells point into it" | G: fill at the A3 gate (H33:93); the kind is the A3 reviewer's call | At the A3 gate. Proposed now |
| B-7 | H35 | `:36` | No change. Open: which header number names the control form of a unit (DS O-2) | fill | At the A3 gate |
| B-8 | H13 | RuntimeTable indices | Appends after index 13, in ledger order: `step`, `run_t0`, `record_call`, `poll_loop`, the family entries (S4b); `call_push` (CALL car); `ic_miss_*`, `alloc_slow`, `barrier_store`, `barrier_shape` (S6 and the allocator). `step` of round 1 is `step1`, a new expansion. The 2 barrier entries are leaf entries: the table ABI, no `(cx, fp, off)`, no `Runtime::enter`, not a GC point; they call `ep9_heap::barrier_slow` / `barrier_slow_shape`. The table doc gets a "leaf entry" row | append rows (no version, M: `crates/ep9_vm/src/versions.rs`) | No. Ledger rows |
| B-9 | H20 | golden list | 1 new line: `ExecOptions::tier_hooks`, class "embed (not core)" | fill | No. With the S4a PR |
| B-10 | H11 | `BARRIER_VERSION` list | At the allocator PR: the TLAB limit rule and the VO bit form join the list (MC-w33-9, RT:260). G: no version step if the rule only writes down what the heap does today. The 3 hot block offsets are exported from `ep9_vm::layout` in the S4a move (P03:224); their values stay under `BARRIER_VERSION` (P03:140) | fill | Yes, at the allocator PR |
| B-11 | H21 | `:74` | No change. The check "the S2b gate under `--force-tier=baseline`" gets its meaning from DS section 10 | none | No |
| B-12 | H40 | rule 6 (`:72`), rule A-2 | No change. The one builder is called outside `ep9_rt`; `ep9_rt` passes the `ExecOptions` of its caller on. Open: the `ep9rt` binary has no `ep9_tier` edge (DS O-8) | none | No. The RT S6 join decides O-8 |

## 4. Plan text (dated notes, no line moves)

| # | File | Section | New text |
|---|---|---|---|
| C-1 | P13 | seam S-2 (`:187-192`) | "`on_hot(fn, reason)`, reason = LoopPoll, CallPoll, VectorMade or Forced. `on_osr(fn, offset)` returns the loop entry pc, or 0. The table is `&'static`; equality is its address. The setter also takes the start (Sampled or FirstEntry); FirstEntry makes the feedback threshold of the isolate 0. The isolate holds one opaque tier state slot." |
| C-2 | P13 | seam S-1 | "The T1 translator is `CompileRequest` in, `CodeDesc` out. It calls no finalizer and no code space. The caller picks the finalizer (closes MC-w63-5)." |
| C-3 | P13 | `:264` | "The planned `hotness` cell is part of `FunctionInfo.tier` (T1-S4D)." |
| C-4 | P13 | section 11A (`:818-842`) | "The one builder from a preset and tier flags to `ExecOptions` (hooks and start inside) is `ep9_tier::exec_options`. Each host that builds an isolate or fills `RuntimeOptions.exec` calls it; `ep9_rt` does not (H40 rule 6). The T1 producer is OFF by default until the M5a read row." |
| C-5 | P09 | `:144` | "`--force-tier=baseline`: hooks on, vector at call 0, compile at first entry, refusals counted; the run prints the function counts and the refusal list by cause. A `tier-stats` report build of the same commit prints the T1 share of executed bytecodes by class." |
| C-6 | `crates/ep9_vm/Cargo.toml`, dep-guards check 11 | features | "`tier-stats`: the T0 count of executed bytecodes for the tier share report. Off in every shipped build; never in the `ep9` graph (the `ic-stats` form)." |

## 5. Not changed

H38 D1, D4, D5, D6, D7, D9 and R1 to R11, R14, R16, R17: this design keeps them as written (D). R5 gets stronger in code (no feature gate at all in `ep9_baseline`); its text can stay.
