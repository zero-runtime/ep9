# T1-S4D: the S4 design of the baseline tier T1 (lane L3)

Status: a plan note (a design, not an ADR), copied from the design round of 2026-12-08 (round 3). DL row T1-S4D. In the copy only the cites of round files changed: the files that are not in the repo keep their scratch short form `S/...`. [2026-12-15: section 18 PRs merged so far: 1 S4a (PR #71, merge `0702ee8e`) and 2 the H38 Accept (PR #72, merge `29a08e39`), both row LANE-MERGES-11; 3 `ep9_tier` and the S-1 move (PR #94, merge `d3b71b23`) and 4a the S4b VM part (PR #96, merge `841aa865`: RuntimeTable entries 14-19), both in the 12-15 batch (row LANE-MERGES-13; class H0 by row T1-S4B-CALLS). PR 4 (the S4b translator) is not merged, so no T1 code runs yet (row MODES-CHECK-w72).] [2026-12-27: PR 4 is merged since 2026-12-15 (commit e6add7865) and the S6 heads 1 to 3b since 2026-12-18 (row T1-S6-H3B). T1 runs with `--tier=baseline`; it is off by default (row T1-DEFAULT).]

Date 2026-12-08. Base: line head b4224644. Scope: plan row PL:192, 12 items plus the base.
Marks: **M** = read or measured, **D** = derived, **G** = guess. Evidence detail: `S/m2/m16/fwd/w8/t1s4d/notes.md`. Round 2: the check findings are fixed here; `S/m2/m16/fwd/w8/t1s4d/fix-log.md` has the list. Round 3: the findings N-1 to N-7 of `S/m2/m16/fwd/w8/t1s4d/check2.md` are fixed here (same log).

## 0. Summary

1. **K4: 1 load.** `Cx` gets an inline copy of the RuntimeTable at a fixed offset. JIT text and unit text use the same form.
2. **TierHooks (S4a):** a `&'static` table of 3 function pointers in `ExecOptions`, and one opaque per-isolate state slot. The samples are in cold Rust code. 0 changed handlers.
3. **S4b compiles every opcode from day 1** with 3 template classes (I inline, F family entry, S step entry = a new entry `step1`). A refusal is a function cause, never an opcode.
4. **Q1:** the body is written against 6 control seams. S4b fills them in the nested form (H38 D2). The CALL car changes them to the threaded form: no native nesting.
5. **NL-2: write the KILL row now.** T1 loads its data register through `FunctionInfo.vector`. FRAME 3 is not in the CALL car.
6. **Q2:** one IC cell word per slot half, 1 load through x27 / r14 in both finalizers. On aarch64 the load reaches 32,760 B; a site past it is class F. In a unit the word is a cache of the vector slot, and a hit tests both halves.
7. **Seam S-1:** `ep9_baseline` is the translator only. Code space, hooks and the one builder go to a new internal crate `ep9_tier`. `ep9_rt` never calls the builder (H40 rule 6).
8. **`--force-tier=baseline`:** hooks on, vector at call 0, compile at first entry. The exit report prints the refusal list by cause; a stats build adds the bytecode share by class.
9. **Layout:** VM_LAYOUT 1 to 2 in the S4a PR for every `Cx` and `FunctionInfo` export of T1. The allocator PR is a `BARRIER_VERSION` list fill. Section 11 is the one change list.
10. **Order:** S4a, S4b, A3-thin, CALL car, S6, M5a read, S5a + S5b, inline allocation, S2b gate. H38 is Accepted before S4b merges.

## 1. Sources

| Short | File |
|---|---|
| PL, AR | `S/m2/m16/fwd/plan.md`, `S/m2/m16/fwd/arch-review.md` |
| RT | `S/m2/routes.tsv` |
| H14, H21, H33, H34, H35, H38, H40 | `docs/adr/H<n>-*.md` |
| P03, P09, P13 | `docs/plan/03-gc.md`, `09-milestones.md`, `13-execution-modes.md` |
| DL | `docs/decisions-log.md` |
| vm/, masm/, bl/ | `crates/ep9_vm/src/`, `crates/ep9_masm/src/`, `crates/ep9_baseline/` |

## 2. Base: K4, 1 load or 2 loads

```
 today    x28 -> [Cx.runtime_table] -> [RuntimeTable + 8i] -> call     2 loads
 chosen   x28 -> [Cx.rt_inline + 8i]                        -> call     1 load
```

Facts. The masm Runtime form is 1 register-relative load, and `check_register_loads` takes only `ldr Xt, [x28, #imm]` and `mov r64, [r15 + disp32]` (M: masm/unit.rs:605-606). `Cx::runtime_table` is a pointer (M: vm/interp/mod.rs:161). One `Cx` is built per isolate (M: vm/isolate.rs:310, :325). The table has 14 entries (M: vm/layout.rs).

| Option | Loads | Cost | Verdict |
|---|---|---|---|
| A: inline copy of the table in `Cx` | 1 | 1 KiB per isolate; 1 new export | **Taken** |
| B: a 2-load form, by an H34 fill | 2 | 1 more load in each table call; the check must accept a new form, so JIT and unit text differ or the check changes | Not taken |
| C: move the table into `Cx`, drop the pointer | 1 | changes the readers of `CX_RUNTIME_TABLE` that exist | Later clean-up |

Design of A.

- `Cx` gets `rt_inline: [usize; RT_INLINE_CAP]` as a new last field. The name `Cx.rt` is taken: it is the `Runtime` pointer (M: vm/interp/mod.rs:136, :188). `RT_INLINE_CAP` = 128 words. A compile-time assert holds table length <= cap.
- The isolate fills it 1 time from `native::RUNTIME_TABLE` when it builds `Cx`. Nothing writes it later.
- Entry i is `[x28 + CX_RT_INLINE + 8i]`. The A64 scaled offset reaches 32,760 B; `Cx` is about 3.2 KiB then (D).
- The text has no absolute address, so "the same bytes in 2 isolates" holds (R3).
- `Cx::runtime_table` and `CX_RUNTIME_TABLE` stay for the code that uses them.
- A production engine keeps its builtin entry table inline in the isolate data block for the same reason (M: notes N-3).

Class S and class F templates make 1 table call per instruction. So the saved load is on the hottest T1a path (D).

## 3. Base: the TierHooks API (stage S4a)

```rust
// crates/ep9_vm/src/tier.rs: new file, in every build, no cfg (R14)
pub struct TierHooks {
    pub on_hot:        fn(&mut TierCx<'_>, FunctionRef, HotReason),
    pub on_osr:        fn(&mut TierCx<'_>, FunctionRef, u32) -> usize, // loop entry pc; 0 = stay in T0
    pub on_invalidate: fn(&mut TierCx<'_>, CodeEntry),
}
pub enum HotReason { LoopPoll, CallPoll, VectorMade, Forced }
pub enum TierStart { Sampled, FirstEntry }      // FirstEntry = the forced tier (section 10)
// crates/ep9_vm/src/exec.rs
impl ExecOptions { pub const fn tier_hooks(self, h: &'static TierHooks, s: TierStart) -> ExecOptions }
```

- The field is private and `Copy`. Equality is the table address and the start value. This is the recipe of the `FuzzHooks` seat (M: vm/exec.rs:262-287). The setter is 1 new H20 golden line ("embed, not core").
- `TierCx` is a narrow view. It gives: a function (bytecode, counts, handler table, flags, "has a vector"); `install(fn, kind, range)` = `native::install_code` (M: vm/native.rs:1647); `refuse(fn, cause)`; `frame()` = the address of the running frame, as an id to compare and never to read; `offset()` = the bytecode offset of the poll; `state()` = the per-isolate slot (below).
- No hook: each sample is 1 null test in cold code. Jitless installs none (M: P13:196).

| Sample point (cold Rust, no `ep9h__` symbol) | Where | Reason |
|---|---|---|
| budget poll at a `JumpLoop` | `slow::interrupt_at`, after `feedback::ensure` (M: vm/interp/slow/mod.rs:160) | `LoopPoll` |
| budget poll at a call | `slow::call` (M: vm/interp/slow/call.rs:56) | `CallPoll` |
| a vector is made | `feedback::make` callers (M: vm/feedback.rs:111, :132) | `VectorMade` |
| first entry, only with `TierStart::FirstEntry` | `slow::count_entry` (M: vm/interp/slow/mod.rs:178) | `Forced` |

State per function: one new end field `FunctionInfo.tier: Cell<u32>` = hotness (24 bits, it saturates) + state (idle, installed, refused) + refusal cause (MC-w27-9, RT:123). v1 compiles on the isolate's own thread (M: H38:54), so there is no queue state.

State per isolate. The hook table is `fn` pointers with no captured state, so per-run state stays in the isolate (M: vm/exec.rs:279). The isolate's `Runtime` gets one opaque slot, `tier_state: Option<Box<dyn Any>>`, reached only through `TierCx::state()`. `ep9_vm` names no `ep9_tier` type. `ep9_tier` puts its code chunk, its `CodeSpace` and its counters there at the first compile, so an isolate that compiles nothing pays nothing. The slot drops with the isolate, after `Cx`, when no code of the isolate runs (M: vm/isolate.rs:247-251). No process-wide store holds a chunk.

Rules. No compile while a breakpoint needs T0. Hotness resets after a refusal. T1 compiles only a function that has a vector (R10). The slot write is the last publish step (R4).

Merge class: H0 (D). The PR shows 0 changed handlers in the R-C job and the R14 grep row (3 lines, M: vm/exec.rs:76, :149, :231).

## 4. Base: template classes and the S4b opcode set

```
 class I  inline         the T0 fast body as machine code; a miss calls the family entry
 class F  family entry   operands decoded at compile time; 1 table call to an ep9_vm entry
                         that runs the T0 fast body, then the T0 cold body   [2026-12-10: S4b as built, see the note at the end of this section]
 class S  step entry     rt.step1(cx, fp, off, acc): a NEW entry that runs the one instruction
                         at bytecode offset off with its T0 body; it records as T0 does
```

The opcode table has 161 entries: 157 opcodes that run, 2 prefixes (`Wide`, `ExtraWide`) and 2 reserved (`Illegal`, `TailCall`) (M: `crates/ep9_bytecode/src/opcodes.rs:57-61`, `:375`, `OPCODE_COUNT` = 0xa1).

**The `step1` entry.** No entry runs one plain instruction today. `step::<S>` takes a pc at a prefix byte and has arms only for opcodes with scalable operands (M: vm/interp/dsl.rs:1251-1265, :1306-1311). So `step1` is a new expansion in `ep9_vm`: the match-loop arm of each opcode (fast body, `settle`, cold function) without the loop; a prefix byte goes to `step::<S>`. It is in every build (R14; unit text calls it too). Its code size is about that of the match loop (G); its PR reports the size change of the jit and the jitless binary. `step1` is a new caller of the arm bodies, so its PR is the H0 part of S4b with an R-C 0 read (section 18, PR 4a).

```
 step1 and each class F entry: (cx, fp, off, ..) -> u64      the table ABI (M: vm/layout.rs:41-51, :74)
   plain: the next state is frame fp at the next instruction  -> returns acc (never 0)
   else : a jump, a frame push or pop, or a throw that error::unwind took to a handler
          or to the exit stub (M: vm/error.rs:312-345)
          -> Cx.out_fp, Cx.out_pc, Cx.out_acc hold the next T0 state; returns 0
 T1 code after the call:  result 0 -> load Cx.out_acc, then the leave seam (section 5)
                          else     -> go on with acc
 the 14 entries as built keep their form: 0 = exception pending, not unwound -> the throw seam
```

| Group | S4b | S6 |
|---|---|---|
| Constants and moves (`LdaZero`, `LdaSmi`, `Ldar`, `Star`, `Mov`, ...) | I | I |
| Jumps, `JumpLoop` (budget + poll), `SwitchOnSmi` | I | I |
| `Return`, `Throw`, `ReThrow` | seam (section 5) | seam |
| The Spike B set: `Add`, `AddSmi`, `Inc`, `TestLessThan` on int32 | I | I |
| Other int32 arithmetic and compares | F | I [2026-12-17, T1 S6 head 1, in the cell so no line moves:] built for 18 opcodes (the list is in H38:161); `Mul`, `Div`, `Mod`, `Exp`, the shifts by a register and `Negate` stay F |
| Calls and constructs | seam: `rt.call_any` | seam: threaded (CALL car) |
| Named load and store, global load, context slots | F | I: inline IC on the data register [2026-12-17, T1 S6 head 1:] built for the named loads only (own and prototype data fields); the stores, the global loads and the context slots stay F [2026-12-27: named stores (row T1-S6-H3B), global loads and context slots are inline too; the list of record is `crates/ep9_baseline/src/classes.rs`] |
| `LdaConstant` | F | I (needs `FI_CONSTS`) [2026-12-17, T1 S6 head 1:] not built, stays F [2026-12-27: built: class I in `crates/ep9_baseline/src/classes.rs`] |
| All other opcodes | S | S or F, by the share report (section 10) |
| `Wide`, `ExtraWide` | decoded at compile time | same |

- **Rule T-1.** The class table is a `match` with no wildcard arm, and a test walks every opcode. A new opcode with no T1 row fails the build (AR sec 4).
- **Rule T-2.** T1 code builds no pc. Every entry takes a bytecode offset (M: vm/native.rs:22). A pc that T1 code needs comes from `Cx.out_pc`, written by an entry. No absolute address (R3).
- **Refusals (function level).** No vector (R10); generator or async (M: vm/native.rs:664); class constructor until T1-CLASS-CTOR (RT:384); a breakpoint or a debug session; code range full (H38-Q4). No refusal names an opcode. [2026-12-30: async functions (PR #168), class constructors (PR #170), and sync and async generators (PR #312, row T1-GEN) compile in T1 now; generators stay refused only for unit text. A compile that finds no room first ends code that did nothing for a while (PR #284)]
- Class S is correct for every opcode: the worst case is a leave to T0. Its speed is the match-loop speed plus 1 call (G). The share report counts class S and the leaves by opcode, so it says which S rows move to F first. [2026-12-10, S4b PR 4a as built (DC-2; DL T1-S4B-CALLS):] The class F entries 18 `family_number` and 19 `family_access` take the `step1` form `(cx, fp, off, acc) -> u64`. T1 code passes no instruction operand (`acc` is the accumulator). The entry reads the instruction at `off` at run time, tests its family (`tier::family_of`), then runs it as `step1` does (M: vm/native.rs `step_entry`; vm/layout.rs `RuntimeTableTail`). So "operands decoded at compile time" in the class F line holds for the code of the translator only, not for the entry call. Why (M + D): the members have no common operand form (1 to 4 operands; 3 shapes in Number and 8 in Access; 9 members have no feedback slot; 3 also write a register), so one operand form per family needs 9 arguments, and 1 entry per shape needs 11 indices; T1 keeps each register in its frame slot (H38 D1), so `(fp, off, acc)` is the whole T0 state; an entry that takes values needs a second form of the T0 bodies; H13 fixes only the index, the offset and the type of an entry, so its body can change later with no new index. The limit: as built, a class F call costs a little more than a class S call (the family test). Until the entry body is tuned, class F in the share report (section 10) is a label, not a speed class, and "which S rows move to F first" has no speed meaning. DC-9: `tier::family_of` keeps its `_ => None` arm. Rule T-1 is for the class table of the translator (PR 4), and `None` is the safe value (class S is correct for every opcode). PR 4 adds a test that compares the 2 lists in both directions.

## 5. H38-Q1: the control seams and the call form

The translator writes 6 control seams through helper functions. Only the helpers know the form.

| Seam | Form N: nested (S4b, H38 D2) | Form T: threaded (CALL car) |
|---|---|---|
| enter | `NativeEntry (cx, fp) -> acc`; push the native record; load x27 / r14 | handler ABI `(cx, pc, fp, acc)`; pad; the same |
| return | restore; `ret` | restore; pop the frame; jump to `cx.table[*ret_pc]` |
| throw (an old-form entry gave 0: exception pending) | `acc = rt.unwind(cx, fp, off)`; then the leave seam [2026-12-16, T1 entries PR (T1-UNWIND-AT-FP; H13:173), in the cell so no line moves:] form N calls entry 21 `unwind_frame` instead: the walk stops at frame fp, so a throw through n nested T1 frames walks n frames, not about n*n/2 | the same [2026-12-16, T1 CALL car, in the cell so no line moves:] form T calls entry 7 `unwind` (the full walk), not entry 21: entry 21 stops at fp and gives the `Exit` stub when fp has no handler, but the caller of a form T frame is a VM frame (T0 or form T), so its handlers must be found; then the leave. The same holds for the step entries (14, 18, 19): they keep the return pc of a form T frame (no `Exit` stub), and a step result 0 with accumulator 0 goes to entry 7 |
| call | `rt.call_any`: 1 native level, 496 B (M: H14:66) [2026-12-16, T1 entries PR (T1-CONSTRUCT-RECORD; H13:173), in the cell so no line moves:] `Construct` calls entry 20 `construct` instead: the T0 arm, then a pushed callee frame in T0, nested; the construct site gets the T0 state | `rt.call_push`; drop the native record; jump to the callee |
| resume | none (the call returns) | resume marker + pad |
| leave to T0 (state in `Cx.out_fp`, `Cx.out_pc`; acc in the register) | `acc = rt.run_t0(cx, fp, off, acc)`; `ret` | jump to `cx.table[*out_pc]` (M: H38:53) |

`rt.run_t0` in form N (D). The state is in this activation (frame fp, or a frame above it): it runs T0 from there until frame fp returns and gives the result; for that run the return pc of frame fp is the exit stub, the entry-frame form (G: the S4b ticket checks the walkers). The state left the activation (`error::unwind` walks to a handler in an outer frame or to the exit stub, M: vm/error.rs:335-343): it sets the exception pending again and returns 0, and the native caller unwinds as today (M: vm/native.rs:199-202). S4b tests: a throw through `step1` with the handler in the frame, in the T0 caller, and with none.

```
 form T, a call from T1 function A to B (T0 or T1)

 A: [fp-1] = offset                      own offset slot (H14:73)
    x = rt.call_push(cx, fp, off, callee, resume = &P)   frame push in Rust; budget, window record; return pc = R
    drop A's native record ; br target                     target: cx.table[*code] (kind 0) or the entry (kinds 1, 3)
 B: ... Return: pop frame ; br cx.table[*ret_pc]
 R: marker                                1 instruction that never runs; its first byte is 0xFB
 P: bti jc / endbr64                      resume point, right after R: push record ; reload x27/r14 ; acc ; continue
```

- **Resume marker.** Byte 0xFB is a new internal stub byte `OP_RESUME_NATIVE`. The return pc R is the address of a marker instruction in A's text: `sti` on x86-64 (1 byte, FB) and `udf #0xFB` on aarch64 (1 word, low byte FB). The pad P is the next instruction. The T0 handler of 0xFB jumps to R + 1 (x86-64) or R + 4 (aarch64). There is no offset field, no table and no map, so the text is position independent and valid in 2 isolates (R3).
- **Why a real instruction.** `finalize_unit` decodes the whole x86-64 text from offset 0 and tests every aarch64 word (M: masm/unit.rs:200-201, :461-480, :511-527). Round 1 had 5 data bytes with a rel32 here; some rel32 values fail that decode. FB decodes as a 1-byte instruction (M: masm/x64.rs:254), and a `udf` word is no branch form (D).
- **How A names R.** A takes the address of P (`adr` / `lea [rip + P]`) and passes it. `rt.call_push` stores P minus the marker length. In aarch64 unit text the target of an `adr` must be `bti c` or `bti jc` (M: masm/unit.rs:682, :731-741). P is `bti jc`; an `adr` to the marker would fail.
- **What the car golden proves.** On both targets: `check_text` is clean for the whole call sequence, and `check_pads` is clean for the piece marker + `adr` + pad. It is not a `check_pads` pass of form T text. Form T has 3 register jumps: the call (`br target`), the return and the leave. Each one jumps through a table entry that an index picks, or through a call result. `check_pads` as built proves a `br` register only from an `adr`, from a load `[x27 or x28, #imm]`, or from 1 more load through such a register (M: masm/unit.rs:683, :789-846). An indexed load, and a call result moved into the jump register, are not in that list, and x27 gives no proof in T1 text because the enter seam writes it (M: masm/unit.rs:696-702). So each of the 3 jumps is `IndirectTargetNotProven` (D). `finalize_unit` runs `check_pads` only for a unit with `has_pads` (M: masm/unit.rs:202-205), and `finalize_jit` does not run it. So JIT text of form T is not held up, and form T text goes into no `has_pads` unit until the check has the forms: open item O-11 (route UNIT-PADS-WIRING, RT:355).
- **Walkers.** A return pc that is a stub means "the offset is in the frame's own offset slot" (M: H14:73). Today a walker knows a stub by its address (M: vm/error.rs:337). New rule: a return pc is a stub if its byte is >= 0xFB. Opcodes end at 0xa0 (M). The car audits every reader of `slot::RETURN_PC`.
- **No `ret` without a call.** Form T leaves by jumps only, so a shadow stack stays whole (M: H14:66).
- **Depth.** Form T has no native nesting. Recursion depth is the VM-stack depth, as in T0. This answers AR B15. In form N the forced-tier legs skip the 100k recursion test (M4 exit 6).
- **Frame push in Rust.** `rt.call_push` uses the T0 `push_frame` code, so there is 1 writer set. An inline push is later tuning.
- **Evidence.** The hot round trip of placement (b) read 14.618 [13.999, 15.006] against 18.604 to 21.110 for the nested forms (M: H14:105). G: the return by an indirect jump loses the return predictor. The car reads it by the Spike B protocol.

**The CALL car** (class C, guard form, AR A1):

| Part | Content |
|---|---|
| T0 | The `call_fast` arm for kinds 1 and 3 through `native_callee`; x86-64 as the out-of-line helper; the 3 forward sites; the construct arm (M: RT:330). Production handlers for 0xFD and 0xFB |
| T1 | The 6 seams in form T; `rt.call_push` |
| Arms | Arm R = form N (as S4b). Arm K = form T. `CompileRequest.control` carries the form as data |
| R-C list | The call handler family + the 2 stub handlers (count at the ticket) |
| Reads | Round trip (Spike B protocol); Ir per call; T262 set equal under the forced tier; guard cells; GR-n |
| KILL | T1 keeps form N and gets a depth rule. Form T code is removed |

**Item 1, the T0 sample run.** One run on the T0 build before the car ticket. A counting hook table (tools only) uses the S4a samples; it adds no VM code. Per poll the hook gets the function, the reason (`LoopPoll` or `CallPoll`), `frame()` and `offset()`. A poll is a sample of run time: 1 per budget period. Output: the share of all polls that are a `LoopPoll` after the first poll of the same activation. That is loop time that a call entry never reaches. Sets: Octane-7 and the TS workload. If the share is small on both, OSR stays after M5a (AR B1). The same table logs the time to T1 at S4b (AR C7).

- Why "after the first poll", and not after 2: a function is hot at its first poll (D8), and `interrupt_at` makes its vector there (M: vm/interp/slow/mod.rs:155-166). So T1 code exists from the next call on, and each later poll of the same activation is time that only OSR reaches.
- "The same activation": the key is the frame address, not the function. The table keeps a stack of records in its state slot, 1 per frame address: the function of the last poll at that address. Both poll sites pass the running frame (M: vm/interp/slow/mod.rs:160-162; vm/interp/slow/call.rs:56-59), and the VM stack grows up (M: vm/frame.rs:4). So a poll at frame F first drops each record above F: those frames returned. Then the poll is in the same activation if the record at F names the same function.
- Why not a key per function (the round 2 rule): with recursion the last poll of f can be in a deeper frame of f. The next poll of the outer frame then counts as a new activation, so the share reads low (check 2, N-1).
- The error has one direction. While an activation is live, no lower frame polls and no other function polls at its address, so its record stays and no later poll of it is missed (D). The hook sees no call entry, so a new activation of the same function at the same address, with no poll at a lower frame between, counts as the same one. The number is an upper bound (D). That fits the use: a small upper bound keeps OSR after M5a. One limit: a generator or async body resumes in a new frame (M: vm/generator.rs:14), so a poll after a resume at another address is not counted. T1 refuses those functions (section 4), so that time is outside the share in both tier forms (D).

## 6. Item 2: NL-2, write the KILL row now

| Per call round trip | FRAME 3 in the CALL car | KILL (taken) |
|---|---|---|
| T1 enter + resume | 1 + 1 loads of fp-9 | 2 + 2 loads: fp-4, then `FunctionInfo.vector` |
| Frame push | + 1 load, + 1 store | 0 |
| Handlers changed | about all (M: H38:163) | 0 |
| G8 | + 1 on H14 "frames core"; cycle 2 has no NL-2 cap line (M: DL:7032) | 0 |
| Depth with no locals | 104,855 to about 95,300 (M: H38:82) | no change |

Reasons.

1. For T1 the 2 forms differ by 1 load per round trip (D).
2. A bundle makes the CALL car an every-handler car. Its A/B then cannot read the call form alone (D).
3. FWD-MAIN stopped the NL-2 car (M: PL sec 2), and no cap row exists.
4. H38 "Reopens if" bullet 1 names this outcome: "T1 keeps the chain load at entry" (M: H38:203).

Cost of KILL: T0 keeps 3 loads at ring sites and 4 at the others (M: H38:62-63). The lost T0 gain was never measured; its bound was x1.018 to x1.032 on TS (M: H38:82). T1 takes those sites when it is ON.

The door stays open: only the enter seam, the resume seam and `rt.call_push` know the chain. KILL needs the export `FI_VECTOR` (section 11).

## 7. Item 4: H38-Q2, the IC cell map

```
 emitted form, both finalizers:   key  = [x27 + D + 16i]      value = [x27 + D + 16i + 8]

 finalize_jit    x27 = FEEDBACK cell of the function        D = 24
 finalize_unit   x27 = RW block of the unit                 D = the function's IC base in the RW block
```

- `IcCell(c)`, c = 2 * slot + half, is one 8-byte word and 1 load. The finalizer fills the displacement.
- **JIT:** the word is the vector slot half. There is no copy.
- **Unit:** the word is a **cache** of the vector slot half (the H35:36 reading). The IC miss entry in `ep9_vm` writes the vector slot first, then the cell pair. No T0 path and no profile reads the cell.
- A unit cell can be older than its slot. The hit makes the checks of the T0 hit (shape, and the handler's own validity), so an old pair is a miss or a right hit (D).
- **A half-cleared pair is a miss.** In the vector the value half is strong (M: vm/feedback.rs:56-59). In a unit the whole IC block is one weak range, so both halves are weak (M: vm/unit_loader.rs:387). A T0 miss rewrites the vector slot and not the unit cell. Then a handler cell that only the unit cell names can die while its key shape lives: the key matches and the value half reads `undefined`. Rule: a unit hit is a key match **and** a tag test of the value half before any use: the int32 handler tag, or the cell test before a load through it. `undefined` fails both. For an int32 handler the test is the tag test that the hit has anyway. For a cell handler (the global load, `hk::GLOBAL`; the add case, `hk::ADD`) the hit tests the cell tag before it loads through it. The T0 global hit has that test (M: vm/ic.rs:697-702). The T0 add hit does not: it takes each handler that is not an int32 as a cell (M: vm/ic.rs:583, :605). So the T1 add hit has 1 test more than its T0 form, in JIT text too, because the body is one form (R17) (D). A test: a unit pair with a cleared value half takes the miss entry.
- **Reach on aarch64.** The accepted load is `ldr Xt, [x27, #imm]` with an unsigned 12-bit scaled offset: 32,760 B at most (M: masm/unit.rs:605, :636-639). JIT: slots 0 to 2,045 of a function (a vector can have 2^24, M: vm/feedback.rs:63). Unit: the first 4,096 words of the RW block, link cells included (M: vm/unit_loader.rs:181; a unit can have 2^20 cells, H35:36). A site whose cell is past the reach is compiled as class F: the entry reads the vector. It is a site downgrade, not a refusal, and the share report counts it. x86-64 has a disp32 and no limit. A big unit can have most sites past the reach: open item O-9.
- Not taken, "point into" (H33:82 half 2): 2 loads per IC, a vector must exist before unit code runs, and the address pins the cell.
- The FRAME 3 option of Q2 ends with the NL-2 KILL.

ADR effect: an H34 fill for a register-relative JIT `IcCell` form (today Abs64 only, M: H34:36-41); an H33:82 wording change at the A3 gate. See `t1-s4-adr-fill.md`.

## 8. Item 5: the portable op set

```
 slot     ld_slot  st_slot                 frame slot through x26 / r13
 mem      ld  st  ld8                      base + displacement
 value    mov  mov_imm  untag_native       (untag = the eor of a native word)
 int32    is_int32  add32_ovf  sub32_ovf  cmp32
 flow     jmp  jcc  jump_table  bind  pad  (pad = bti c or bti jc / endbr64)
 table    call_rt(i)  br_reg               call_rt = load [x28 + CX_RT_INLINE + 8i], then call
 budget   budget_dec(cold label)           load, subtract, store, branch
 record   enter_record  leave_record       the native frame record pair
 resume   marker  addr(label)              form T: the 0xFB marker instruction; adr / lea of the pad
```

- Home: `bl/src/ops/{mod,a64,x64}.rs`, over `ep9_masm::enc` and `Assembler` (M: masm/stream.rs:376-519). It is one trait with no default method, so a missing arch form does not compile.
- Templates call `ops` only. They are written 1 time for both targets.
- `call_rt` is the only call op. Every table entry has the table ABI: `extern "sysv64"` on x86-64 on every OS, `extern "C"` on aarch64 (M: vm/layout.rs:41-51). The 2 barrier entries have it too (section 11 row 8).
- Each op has 1 golden per arch (R8). Each emitter test body also goes through `finalize_unit` (R17, RT:843).
- Encoder gaps to close at S4b (G): a byte load on aarch64, the x86-64 indirect call and jump forms. Each gets a golden.

## 9. Item 6: the T1 form of each T0 record point

T1 keeps the T0 budget arithmetic: 1 unit per call and per back edge, a poll at 0. So the call windows match (R11).

| T0 record point (M: vm/profile.rs:47-51) | T1 form |
|---|---|
| int32 operand or pair: implicit, writes nothing | Class I inline path. No record code |
| `Flow::Record`: a number pair that is not 2 int32; int32 overflow; unary on a double | The inline path fails its tag test and calls the family entry. The entry runs the T0 body and records |
| `Flow::RecordPair`: compares | The same |
| `Flow::JumpRecordCall`: a call in the window | Form N: `rt.record_call`, then `rt.call_any`. Form T: inside `rt.call_push` |
| `record_jump_loop`: only on the back edge that polls | Inside the poll entry `rt.poll_loop(cx, fp, offset, slot)` |
| Records in cold bodies (keyed kinds, `typeof`, for-in, closures) | Class S or F: the T0 body records |
| IC state | Inline hit stores nothing. A miss calls `rt.ic_miss_*` |

- A recording entry takes the site as an argument. It never finds a site by itself (M: P13:349, MC-w15-6). [2026-12-10, S4b PR 4a as built (H13:171; DL T1-S4B-CALLS):] Only 16 `record_call` and 17 `poll_loop` take the slot in (each checks it against the instruction at `off`). 14 `step1`, 18 and 19 take `(fp, off)` and run the T0 body at `off`: the site is the FunctionInfo of `fp` and the slot operand of the instruction at `off`. 15 `run_t0` runs T0 bodies, each at the site of its own frame. 14 at a `TestInstanceOf` reaches `property::instance_of`; its site read is right, because `enter` publishes `fp` and saves `off` first. See the dated note at the end of P13:349.
- The entry reads the mode inside `ep9_vm` (M: H38:96). `ep9_baseline` reads no mode name (R5).
- **The H38 sentence:** "T1 code may load a feedback slot through x27 / r14 and test it. It calls an `ep9_vm` entry on a new bit, on an IC miss, and in the call record window. It stores nothing through x27 / r14. This inline load and test meets R15."
- Later tuning (D): the window test and the poll test fold into 1 unsigned compare on the budget.

## 10. Item 8: what `--force-tier=baseline` means

1. It installs the T1 hook table, also while the default is OFF (AR A2).
2. It makes the feedback threshold 0, so each function has a vector at its first call. The value rides in `ExecOptions` as `TierStart::FirstEntry`. `Isolate::new_with` reads it 1 time and builds `Cx` with threshold 0, whatever `IsolateConfig::feedback_threshold` says (today the 2 values are apart, M: vm/isolate.rs:63, :319; vm/exec.rs:117-122). So the one builder returns `ExecOptions` only, and no caller sets a second value (AR B12).
3. It compiles at the first entry: sample reason `Forced`. Function 0 of a unit too.
4. A refused function runs in T0 and is counted. There is no silent fallback.
5. At exit it prints 2 tables.

```
 every build    functions          entered | compiled | refused, by cause
 stats build    executed bytecodes T1 class I | T1 class F | T1 class S | T0 ; leaves to T0 by opcode
```

- **Where the counts come from.** `Cx.tier_ops` is 4 words in every build (one layout). T1 code adds per basic block when `CompileRequest.count` is set (data, not a mode). No T0 counter of executed bytecodes exists today (M: git grep in vm/). T0 adds 1 per instruction in the arm head of each expansion, under a new `ep9_vm` feature `tier-stats`. This is the `ic-stats` form: a report build, off in every shipped build, kept out of the `ep9` graph by dep-guards check 11 (M: `crates/ep9_vm/Cargo.toml:36-38`; vm/ic.rs:1967-1968). It is no `jit` gate, so R14 holds. With the feature off, no handler byte changes (D; the R-C job shows it).
- The forced tier makes the same tier choices in both builds, because they do not depend on time (D). So a leg can run the plain build and take its share from a stats build of the same commit and input.
- The round 1 column "T0 bytecodes run" per refusal cause is dropped: it needs a counter per function.
- Readers: M5 exit item 2 (M: P09:144), the S2b gate (H21:74), the health-fuzz forced-tier profile (PL L3). Each leg records the T1 share: the gate legs run the plain build, and the share of a leg comes from a `tier-stats` report build of the same commit and input. The S4b share-report ticket sets the floor number; a leg below it is not a read.
- The flag is a diagnostic. This design promises no public output format.

## 11. Item 9: the one change list

All rows go to the L2 append ledger (AR B10). C3-b and C2-b cite this list.

| # | What | Where | Stage | Version or golden |
|---|---|---|---|---|
| 1 | `Cx` end fields: `out_acc` (the acc of a next T0 state, section 4); `heap` (pointer to the heap hot block); `tier_ops` (4 counters, section 10); `rt_inline` (last) | end of `Cx` | S4a | exports `CX_OUT_ACC`, `CX_HEAP`, `CX_TIER_OPS`, `CX_RT_INLINE` |
| 2 | `FunctionInfo.tier` | end field | S4a | none |
| 3 | exports `FI_VECTOR`, `FI_CONSTS`; the 3 hot block offsets (threshold 0, cursor 8, limit 16) as re-exports of the `ep9_heap` constants (M: `crates/ep9_heap/src/heap.rs:542-546`) | vm/layout.rs | S4a | with row 1: **VM_LAYOUT 1 to 2** (H38-Q8 reading, M: H38:190). The heap owns the 3 values under `BARRIER_VERSION` 2 (M: P03:140) |
| 4 | `ExecOptions::tier_hooks(table, TierStart)`; `Isolate::new_with` reads the start | vm/exec.rs, vm/isolate.rs | S4a | 1 H20 golden line |
| 4b | `Runtime.tier_state`, the per-isolate slot (section 3) | vm/runtime.rs | S4a | none |
| 4c | Feature `tier-stats`; the const `tier::STATS`; the T0 count line | `crates/ep9_vm/Cargo.toml`, vm/tier.rs, vm/interp/dsl.rs | S4b (PR 4a, H0) | dep-guards check 11 gets the name |
| 5 | RuntimeTable appends: `step1` (a new expansion, section 4; size reported in the PR), `run_t0`, `record_call`, `poll_loop`, family entries | vm/layout.rs, vm/interp/dsl.rs | S4b (PR 4a, H0) | H13 indices; no version (M: vm/versions.rs) |
| 6 | RuntimeTable appends: `call_push` | same | CALL car | H13 index |
| 7 | Stub byte 0xFB; 0xFD in production | vm/interp/mod.rs | CALL car | H14 Calls-table fill |
| 8 | RuntimeTable appends: `ic_miss_*`, `alloc_slow`, and 2 leaf entries `barrier_store(host, slot, v)`, `barrier_shape(host, id)` | vm/layout.rs | S6, allocator | H13 indices |
| 8b | The VO bit form and the TLAB limit rule for inline allocation | `BARRIER_VERSION` list (H11, MC-w33-9) | allocator | a list fill; a version step only if a heap value changes |
| 9 | `select()`: no change. JIT policy ranks Baseline today (M: vm/select.rs). T1 adds no kind byte | none | | none |
| 10 | Slot kinds: none for T1. Lazy (6) is C3-b's row; the debug copy is C2-b's row | vm/dispatch.rs | M4 lanes | their own rows |
| 11 | `install_code` takes the control form; a wrong form is a new `InstallError` cause | vm/native.rs:1647 | CALL car | none |

- **Row 8, the leaf entries.** The heap functions `barrier_slow` and `barrier_slow_shape` are `extern "C"` (M: `crates/ep9_heap/src/barrier.rs:189`, `:200`). On Windows x64 that is not the table ABI. So T1 calls 2 `ep9_vm` entries with the table ABI, and they call the heap functions. They are the first entries with no `(cx, fp, off)` and no `Runtime::enter`: they are not GC points. The table doc gets a "leaf entry" row.
- **Layout moves.** One VM_LAYOUT move (rows 1 and 3, S4a). P03:224 gives the TLAB top and limit exports to VM_LAYOUT, and P03:140 gives their values to `BARRIER_VERSION`; rows 3 and 8b follow both. If the VO form needs an export that S4a did not make, the allocator PR moves VM_LAYOUT 2 to 3: 1 ledger row (G).

Order on `FunctionInfo`: `tier` (this design), then the C3-b lazy state, then the C2-b debug copy. Each is an end field.

## 12. Items 3 and 10: seam S-1, the crates and the one builder

```
 ep9_baseline   translate(&CompileRequest) -> Result<CodeDesc, Refusal>
                deps: ep9_masm (no feature), ep9_bytecode, ep9_unit (site table). No ep9_platform. No feature.
 ep9_tier (new, publish = false)
                exec_options(preset, TierFlags) -> ExecOptions          every build
                feature jit: space (moved from ep9_baseline), the TierHooks table:
                  on_hot = request -> translate -> finalize_jit -> publish (D6 order) -> install
 build tool     request -> translate -> finalize_unit                   links ep9_masm[aot] only
```

- **S-1 (closes MC-w63-5, RT:845).** The translator makes no code-space call and no finalizer call. `CompileRequest` is plain data in `ep9_baseline`: bytecode, counts, handler table, slot count, target, control form, count flag, test controls. The caller fills it.
- Today `ep9_baseline` links `ep9_masm` and `ep9_platform` with `jit` (M: bl/Cargo.toml:18-19). After the move it links neither feature. R5 gets stronger: no `cfg(feature)` at all.
- **The code space owner.** The per-isolate state of `ep9_tier` (section 3) owns the chunk and the `CodeSpace`. Today `CodeSpace<'c>` borrows a chunk that the caller owns (M: bl/src/space.rs:137-160). The move PR makes it own the chunk, so one value drops unwind info, then memory, then the chunk, with the isolate. A chunk belongs to one isolate (M: bl/src/space.rs:27).
- **The form of "owns the chunk".** The state slot is `Box<dyn Any>`, so its value has no borrow (D). The safe API does not give that: `CodeChunk::commit(&mut self, ..)` returns a `CodeMemory<'_>` that borrows the chunk (M: `crates/ep9_platform/src/jit/mod.rs:318`). The form with no chunk borrow is `unsafe CodeMemory::commit(&Reservation, ..)` (M: jit/mod.rs:154), and `CodeRange::reservation()` is `pub(crate)` (M: `crates/ep9_platform/src/va.rs:783`).
  - **Taken: an owning commit in `ep9_platform`.** One new type in `jit/mod.rs` that takes a `CodeChunk<'static>` of the process range (M: va.rs:621, :695) by value and holds the chunk and its memory, the memory field first. Its drop decommits and then gives the pages back to the range (M: va.rs:831-835). The `unsafe` call stays in the crate that owns the reservation. `CodeSpace` holds this value and has no lifetime. Cost: 1 `ep9_platform` file. `crates/ep9_platform` is on the switch path list, so the change merges only in a window after a gate read (M: H38 R16, H38:128). The move PR is on the list already by its `Cargo.lock` package, so it is the same PR and the same window (D).
  - Fallback, if the `ep9_platform` change is refused: one `unsafe` lifetime erase in the unsafe module of `ep9_tier` (chunk in a box, memory field before the chunk, a safety note).
  - Not taken: `Box::leak` of the chunk. It is safe code, but the pages never go back to the range: a leak per isolate.
- **The builder (AR B12).** `ep9_tier::exec_options` is the only place that maps a preset and tier flags to `ExecOptions` (hooks and start inside). Callers (M): `ep9_cli` run.rs:157 and reprl.rs:339; `tools/test262` exec.rs:638 and agent.rs:521; and the host command that fills `RuntimeOptions.exec` (`ep9 run` at RT S6).
- **`ep9_rt` does not call it.** H40 rule 6: `ep9_rt` reads no mode name and passes the `ExecOptions` of its caller on (M: H40:72; `crates/ep9_rt/src/options.rs:14-15`, runtime.rs:107). The guards hold it: MODE (no preset name in `crates/ep9_rt/src`) and DEPS (5 engine crates only) (M: `.github/scripts/rt-guards.mjs:19-21`, `:29-30`). The `ep9rt` binary is in that package, so it runs the build default with no T1 hooks: open item O-8.
- The default returns no hooks until the M5a read row (AR A2). `TierFlags.force` turns them on.
- Jitless: `ep9_tier` without `jit` links no `ep9_baseline`, no `ep9_masm` (R6, dep-guards check 5).
- PR cost: 1 new `Cargo.lock` package (on the switch list, class H0) and new text for dep-guards checks 28-30.
- Fallback if the move is refused: keep `space` in `ep9_baseline` behind a `jit` feature. It costs 1 gate line and an R5 exception.

## 13. Item 7: the T0 fast-path list

**Rule F-1.** A T1 template never enters a cold body where T0 has a fast body before it. Classes F and S hold this by construction: they run the T0 body.

| T0 fast path (M: names from DL and RT) | T1 form |
|---|---|
| Implicit int32 arithmetic and compares | I |
| `call_fast`: T0 callee, same realm (vm/interp/ops.rs:429) | call seam |
| Forwarded `apply` / `call` (P13:842 note 5) | call seam: `rt.call_push` runs the forward test |
| CTOR-FIT, construct IC (car 1 = arm P, merged at DL:6971; P = CTOR-FIT + SHAPE-CACHE + SRC-HASH, DL:6951) | construct through the call seam [2026-12-16, T1 entries PR (T1-CONSTRUCT-RECORD), in the cell so no line moves:] through entry 20 `construct`: the T0 fast body (the IC hit) runs first, so rule F-1 holds |
| SHAPE-CACHE (car 1, DL:6951, :6969); MEGA-LEAN, LIST-FIT, NL-1 ring sites (car 3, DL:7027) | F at S4b; I at S6 |
| CHARCODE-2: keys on the host function pointer, never the name (car 2; MC-w64-1, RT:862) | F: the entry holds the seam; no feedback, no GC point, no budget unit |
| TO-BOOL-2 (car 2, DL:7011) | I for the tag tests; F else |
| Keyed fast paths (LEVER-11); global IC (RT:234) | F at S4b; I later |

Check: a golden file `crates/ep9_vm/tests/golden/t0-fast-paths.txt` lists each handler with an inline hit path. A test compares it with the class table: no such opcode may be class S. A new car adds its row in the same PR. The speed check is the forced-tier run: no BENCH-SET program is slower than its T0 run (ticket number).

## 14. Items 11 and 12

**A3-thin test list (lane L6 runs it after S4b).**

1. Each S4b emitter test body through `finalize_unit`: 0 text relocations, `check_register_loads` clean, pads present (R17).
2. A `.ep9u` with the S4b set; the A2 loader installs kind 3.
3. A run under GC-stress with a Value held only by the AOT frame across a collection. It fails with the frame scan off. It closes MC-w40-7-ROOT (RT:389).
4. The same text bytes in 2 isolates (R3).
5. The first K-A3 number on JITLESS-SET.
6. After the CALL car: kinds 1 and 3 enter through the one T0 arm; a class constructor in a kind 3 slot throws its TypeError (RT:330).
7. The 3 native-tier tests of M11-P3-STAR-LAZY (RT:650).

**The T1 x S2b contract** is the file `S/m2/m16/fwd/w8/contract/t1-side.md`. It has 9 rules: C-1 poll form, C-2 safepoint state, C-3 barrier, C-4 inline allocation, C-5 transitions, C-6 publish order, C-7 frames and roots, C-8 threads, C-9 the test. This design takes them as given. No T1 rework is needed for S2b if they hold (AR C3).

The S2b side (`S/m2/m16/fwd/w8/contract/s2b-side.md`) was read after it was written. The 2 sides agree on all 5 topics (D). Round 2 changed 3 T1 rows after the contract check: C-1a now lists the T1 poll entries (`poll`, `poll_loop`, `call_any`, `call_push`) and sends each to the one GC-poll seat `slow::gc_poll` of the S2b side; C-3c names the 2 leaf barrier entries with the table ABI (section 11 row 8); C-7c takes the half-cleared pair rule of section 7. The S2b side asks T1 for 3 things, and this design gives them: the share report (section 10), where the T1 share of a gate leg comes from a `tier-stats` report build of the same commit and input, and the gate legs run the plain build; a test-only control `CompileRequest.drop_barrier` that leaves out the barrier call of one store kind, so that V2 must fail; and a gate read after S6 and the first inline allocator.

One point is open between the 2 sides (check 2, N-6). The S2b side (ask 1), the S2b design (its section 11) and its test E5 say that the forced run prints the T1 share (M: read 2026-12-08). In this design the forced run of a plain build prints the function counts and the refusals, and only a `tier-stats` build prints the share. The S2B-D owner has those 3 lines. Until they take the sentence above, E5 cannot pass on a plain build.

## 15. H38-Q5 and H38-Q7

- **Q5.** v1 keeps the poll sample (D8) and adds the `VectorMade` sample. Both are cold, so neither is a car. Measure the time to T1 on Octane-7 and TS at S4b, not at S6 (AR C7). An exact T0 counter stays a later car.
- **Q7.** 16-byte alignment per function. No loop alignment. One pad at each indirect entry (`bti c` / `endbr64`) and at each resume point (`bti jc` / `endbr64`, section 5). Measure at S6 (G).

## 16. The car plan

```
 first       S4a (H0)  ->  H38 Accept  ->  S4b: VM part (H0), then the translator (lane, T1 OFF by default)  ->  A3-thin (L6)
 next        CALL car (C, guard form)   ->  S6 inline ICs (lane)          ->  M5a read
 after M5a   S5a JumpLoop cold arm (C, guard form; R-C = the JumpLoop cold handlers)  +  S5b OSR code (lane)
 then        inline TLAB allocation + int32 paths  ->  S2b gate read  ->  M5b read
```

- The S4b VM part changes the handler file `vm/interp/dsl.rs`, so it is its own PR with an R-C 0 read (section 18, PR 4a). If R-C shows a changed handler, that part is class C: a guard-form car with no gain claim (M: DL:7029).
- S5a rides the next feature car as a guard-form member; it has no gain claim (AR A1).
- S6 needs no T0 handler change after the CALL car (D).
- The S2b gate read comes after S6 and the first inline allocator (AR A3).

## 17. Owner calls

| Call | Options | Cost | This design |
|---|---|---|---|
| T1-WX-OWNER-CALLS (RT:861): a hardened macOS build; is a bare-metal Mac run the MapJit gate | (a) decide before S4b merges; (b) keep open | (b): the Mac MapJit job stays advice only (AR B13) | Takes (b) as the current state |
| A public `ep9` facade crate and a public `TierHooks` (P13 names it; none exists, AR B12) | (a) internal `ep9_tier` now; (b) facade first | (b): an API promise before T1 runs JS | Takes (a); no public API promise |
| Windows x64 T1 legs if the Windows VM goes (AR C10) | keep or drop the leg | drop: Win64 unwind forms lose their test | Keeps the Win64 forms |

No M5 gate number changes (M: P09:143-144).

## 18. What code changes first

| # | PR | Files | Tests |
|---|---|---|---|
| 1 | S4a (H0) | vm/tier.rs (new), vm/exec.rs, vm/interp/mod.rs (`Cx` end fields), vm/isolate.rs, vm/runtime.rs (`tier_state`), vm/function_info.rs, vm/layout.rs, vm/versions.rs, vm/interp/slow/mod.rs, slow/call.rs, vm/feedback.rs | R14 grep row; R-C 0 handlers; layout pins (the `layout5` form); a counting hook table sees each sample with its reason, frame and offset; no hook = same FactSnapshot; the state slot drops 1 time with the isolate; `FirstEntry` gives `Cx` threshold 0 |
| 2 | ADR rows | H38 fills + Accept; H34 fills (`t1-s4-adr-fill.md`) | adr-lint; review record |
| 3 | `ep9_tier` + S-1 move (H0; in a window, R16) | new crate; `space.rs` and its 3 test files move, and `CodeSpace` owns its chunk; `crates/ep9_platform/src/jit/mod.rs` (the owning commit, section 12); the tier state type; bl/Cargo.toml; dep-guards | R-C 0 handlers; dep-guards 5, 28-30; the stub runner on 4 targets; an isolate with installed code drops clean; 2 isolates in 1 process share no chunk; after the drop of 2 isolates the range has the pages of both chunks back |
| 4a | S4b VM part (H0) | vm/layout.rs appends (section 11 row 5); vm/interp/dsl.rs (`step1`, the family entries, the `tier-stats` count line); `crates/ep9_vm/Cargo.toml` and vm/tier.rs (row 4c) | **R-C: 0 changed handlers, feature `tier-stats` off**; the appends in ledger order in a batch slot; `step1` results: plain, jump, frame push, and a throw with the handler in the frame, in the T0 caller, and none; the size report |
| 4 | S4b translator (lane, off the switch path list) | bl/src/{request,translate,classes}.rs, bl/src/ops/, bl/src/templates/ | R1, R2, R10; rule T-1; goldens; `finalize_unit` round trip; T262 dirs under the forced tier; the share report |
| 5 | A3-thin (L6) | section 14 list | section 14 |
| 6 | CALL car | section 5 table | section 5 reads; the golden of the call sequence on both targets: `check_text` for all of it, `check_pads` for the piece marker + `adr` + pad (the 3 form T jumps wait for O-11) |

PR 1 is first because PR 3, PR 4a and PR 4 need its exports. PR 2 must be Accepted before PR 4a and PR 4 merge (AR B14). PR 4a is apart from PR 4 because FWD-MERGE gives an on-list merge with no handler change the class H0 only with an R-C 0 read (M: DL:7029). `step1` and the family entries call the arm bodies of the handlers, and a new caller can change how the compiler inlines them into the old handlers (G). The R-C job is the proof. If it shows a changed handler, PR 4a is a guard-form car.

## 19. Open items

| # | Item | Mark | Due |
|---|---|---|---|
| O-1 | Readers of `slot::RETURN_PC` that must take the stub-byte rule: no count yet [2026-12-16, T1 CALL car:] the count: 2 readers need the rule, `error::unwind` (through `error::caller_offset`) and the throw of a derived constructor's result when the construct stub frame returns to R (`interp::derived_construct_error`, through `interp::construct_throw_pc`; the R byte only, not the `Exit` stub of form N `construct_run`); the other readers of a return pc are safe; the list is in the car PR | G | CALL car ticket |
| O-2 | The control form of a unit: which header number names it (H35 fill). A2 units use `NativeEntry` today | G | A3 gate |
| O-3 | Shared unit text under `ics_only` and `full` (H33:82 half 1): v1 calls the entry; a tag-keyed inline path is the S6 choice [2026-12-17, T1 S6 head 1:] no tag is needed: the inline path reads the slot words at run time and its text does not depend on the feedback mode, so the JIT and a unit take the same stream | D | S6 |
| O-4 | 2 loads to the barrier threshold through `Cx.heap`: measure | G | S6 |
| O-5 | Class S cost against T0; which rows move to F first | G | S4b share report |
| O-6 | Is a new stub handler (0xFD, 0xFB) a class C change by itself? The design treats it as part of the car [2026-12-16, T1 CALL car:] yes: the stubs 0xFD and 0xFB are part of the car, and H15 counts it (+1; 292 handlers) | D | car ticket |
| O-7 | Not read for this design: P04, P05, H24, H29, H37. H40 was read at rule 6 only (list in `S/m2/m16/fwd/w8/t1s4d/notes.md`) | M | check |
| O-8 | The `ep9rt` binary gets no T1 hooks: its package has no `ep9_tier` edge (rt-guards DEPS, H40 rule A-2). After the default flips at M5a it stays T0 unless H40 gives the edge, or `ep9 run` is the one runtime entry | D | RT S6 join (lane L5) |
| O-9 | aarch64 unit text: IC cells past 32,760 B are class F. A wider form is (a) a second accepted load form in `check_register_loads` (an H34 fill), or (b) a base per function | G | A3 gate, with the first K-A3 number |
| O-10 | The code size of `step1` in the jitless binary | G | PR 4a |
| O-11 | Form T text in a `has_pads` unit: `check_pads` has no form for the 3 register jumps (section 5). It needs (a) a table jump through x28 with an index register, and (b) a proof for the call target. For (b) the target can ride in a `Cx` word that `rt.call_push` writes and that T1 loads through x28: the load form as built (G). Each new form is a masm change with its own goldens; a new `Cx` word is a layout row at that gate | D | A3 gate, with O-2 (route UNIT-PADS-WIRING, RT:355) |
