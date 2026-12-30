# T1 x S2b contract: the T1 side

Status: a plan note, the contract between the T1-S4D and S2B-D designs of 2026-12-08: the T1 side (round 3), then the S2b side (round 4), each as written. In the copy only the cites of round files changed. Check 2 finding N-6 (where the T1 share of a gate leg comes from) is closed on both sides: a `tier-stats` report build of the same commit and input. DL rows T1-S4D and S2B-DESIGN.

From the T1-S4D design (`t1-s4-design.md`). Read at head b4224644. Paths are repo-relative.
Marks: **M** = read, **D** = derived, **G** = guess. P03 = `docs/plan/03-gc.md`. H21 = `docs/adr/H21-shape-transitions.md`. H38 = `docs/adr/H38-baseline-tier-t1.md`.
"T1 code" = code that the T1 translator emits, through `finalize_jit` or `finalize_unit`. "GC point" = a table call that can collect, a poll, an allocation slow path.
Round 2 (after `S/m2/m16/fwd/w8/contract/check.md` C-2, C-3, C-5): rows C-1a, C-1c, C-3c, C-7c and the 2 first asks changed.
Round 3 (after `S/m2/m16/fwd/w8/t1s4d/check2.md` N-5, N-6, N-7): rows C-4g, C-7c and item 1 of C-9 changed.

```
 T1 code                                   rule
 -------                                   ----
 back edge, call: budget - 1, poll at 0    C-1  the poll form as built
 at each GC point: registers in the frame  C-2  the safepoint state
 store of a Value into a heap cell         C-3  check, then store or slow call
 inline allocation (after S6)              C-4  bump, word0 WHITE, VO bit, slow entry
 add-property transition (after S6)        C-5  storage first, shape last
 publish of a code object                  C-6  no heap store
 frames and registers                      C-7  what the GC can see
 threads                                   C-8  the isolate thread only
 the gate read                             C-9  share report + a control that must fail
```

One line: **T1 keeps the rules that H11, H21 and H38 already state, and asks S2b for no new hook.** A T1 change to a row below is a contract change and needs a DL row.

## 1. GC poll form (`Cx::budget` as built, else the change rides the T1 hook car)

**T1 side: `Cx::budget` as built. T1 puts nothing on the hook car for S2b.** (D)

| Rule | T1 code does | Source |
|---|---|---|
| C-1a | 1 budget unit per taken back edge and per call, as T0 does. At budget <= 0 it calls a T1 poll entry of the isolate table. The list is closed: `poll` (entry 0, as built), `poll_loop` (a back edge, stage S4b), `call_any` (the call poll of the nested form, as built), `call_push` (the call poll of the threaded form, the CALL car). Each one runs the one GC-poll seat at budget <= 0: `slow::gc_poll(cx, fp)` = the interrupt poll, then `Heap::safepoint()` (the same name and words as section 1 of the S2b side, which owns the seat). A new T1 poll entry is a contract change: it is added to this list and it calls the seat. [2026-12-17, T1 S6 head 3, in the cell so no line moves:] The direct call of form T takes its unit in the leaf entry 23 `call_frame` (H13:176). The leaf is no poll entry: when the unit would end the budget it changes nothing, and the call goes through `call_push`, which polls. So the list stays closed | M: `crates/ep9_vm/src/interp/mod.rs:71`, `:140`; `crates/ep9_vm/src/interp/ops.rs:1790-1798`; `crates/ep9_vm/src/native.rs:347-353`, `:366-368` |
| C-1a2 | A class F or class S entry runs a T0 body inside `ep9_vm`. A poll in that body is a T0 poll, on the T0 list of the S2b side. A builtin poll (`Cx::poll_interrupt`) is no T1 poll entry and no GC point | M: `crates/ep9_vm/src/interp/slow/call.rs:56-59`; `crates/ep9_vm/src/abi/index.rs:88-95` |
| C-1b | Each loop keeps its back-edge poll. A removed poll needs a DL row | D |
| C-1c | The T1 poll entries of C-1a are the only polls where T1 can stop for the heap. T1 code tests no GC flag and no interrupt bit inline | D |
| C-2a | At each GC point every register of the function is in its frame slot. Only the accumulator is outside, and the table call takes it as an argument or the template saves it in a frame slot first | M: H38 D1 `:49`, R1, R2 `:113-114` |
| C-2b | No Value lives across a table call in a caller-saved register | M: H38 R2 |
| C-2c | T1 code keeps no heap state across a GC point: not the threshold, not a gc_state byte, not the TLAB cursor or limit | M: P03:106 |
| C-2d | An E2 region (stores with no barrier into a new cell) holds no poll and no table call | M: P03:136 |

T1 needs from the heap: it never writes `Cx::budget`, adds no interrupt bit, and asks for no stack map (M: H38 D4 `:52`).

## 2. Barrier emitter rule

**T1 side: the `BARRIER_VERSION` 2 form, out of line, at every store of a Value into a heap cell.** (M: P03:140-141; `crates/ep9_heap/src/barrier.rs:50`)

| Rule | T1 code does | Source |
|---|---|---|
| C-3a | The check as frozen: `if is_cell(v) && host.gc_state <= threshold { call slow } else { store }`. The slow call does the store | M: P03:105 |
| C-3b | The threshold and the gc_state are loaded at each store. No GC point sits between the check and the store | M: P03:106 |
| C-3c | The slow call goes through the isolate table, by 2 new `ep9_vm` entries: `barrier_store(host, slot, v)` and `barrier_shape(host, id)` (H13 appends, a T1 row in the ledger). They have the table ABI: `extern "sysv64"` on x86-64 on every OS, `extern "C"` on aarch64. They call `ep9_heap::barrier_slow` and `barrier_slow_shape`, which are `extern "C"` (the Win64 ABI on Windows x64, so T1 code cannot call them with its one table-call form). They are leaf entries: no `cx`, `fp` or offset, no `Runtime::enter`, not a GC point. T1 code never calls a heap address [2026-12-17, T1 S6 head 3b, in the cell so no line moves:] changed (proposed, 1 DL row): T1 calls no barrier entry of its own, and the 2 entries are not built. When the test of C-3b fires, the site goes to its miss entry (19 `family_access`) with nothing written. The T0 body there does the whole store with `barrier_slow`. So a fired barrier costs 1 table step. Between cycles (threshold GEN) the object is then GREY, so the next stores into it are inline. While S2 marks, the threshold is MARKING and every object fires, so each named store of a cell is 1 table step. The result is the same; S2b measures the cost and can ask for the 2 entries | M: P03:141; H21 P7 `:54`; `crates/ep9_vm/src/layout.rs:41-51`, `:74`; `crates/ep9_heap/src/barrier.rs:189`, `:200` |
| C-3d | One check per stored cell value. Elisions E1, E2, E3 only. No check is shared by 2 stores | M: P03:135-137 |
| C-3e | A copy of 2 slots or more goes through a runtime entry until a bulk barrier entry exists | D |
| C-3f | Stores into frame slots are root stores: no barrier (E3) | M: P03:137 |

Reach of the threshold: `Cx.heap` holds the address of the heap hot block; the threshold is at offset 0 (M: `crates/ep9_heap/src/heap.rs:542`). That is 2 loads per check (G: measure at S6). T1a (stage S4b) emits no heap store: classes F and S store inside `ep9_vm`. [2026-12-17, T1 S6 head 2, in the line so no line moves:] T1 text now has 1 kind of heap store: `SetKeyedProperty` of a number over a present element of an Array. Its value is no cell (a tag test just before the store; a raw f64 for an ELEMENTS_DOUBLE cell), so it is elision E1 of C-3d and reads no threshold. Each store of a cell still goes through `ep9_vm`; the slow call of C-3c is open until the named store. [2026-12-17, T1 S6 head 3b:] T1 text now stores cells too: the named store of an existing slot (`ep9_baseline` `templates/store.rs`). It loads the threshold through `Cx.heap` (2 loads) and the gc_state of the object or of its field store just before the write, with no GC point between them. A number and an immediate skip the test (E1).

## 3. WHITE allocation + TLAB retire for inline allocation

T1 has no inline allocation before the allocator PR that follows S6. Until then every allocation is a table call.

| Rule | T1 code does | Source |
|---|---|---|
| C-4a | It reads cursor and limit from the heap hot block (offsets 8 and 16) at each allocation | M: `crates/ep9_heap/src/heap.rs:544`, `:546` |
| C-4b | It bumps only up to the limit. Past the limit it calls the allocation entry, which is a GC point. Limit 0 (GC-stress, or after a pause) always takes the entry | M: `crates/ep9_heap/src/heap.rs:252-262` |
| C-4c | Write order: word0 first (shape id, gc_state WHITE, kind, flags), then the VO bit, then the field stores under E2 | M: `crates/ep9_heap/src/heap.rs:18-21`; P03:121 |
| C-4d | It never writes a BLACK cell, a mark bit or a line mark | M: P03:121 |
| C-4e | A new cell becomes reachable only by a barriered store or by a root (frame slot, or a register that the conservative scan sees) | M: P03:136 |
| C-4f | T1 code does not retire a TLAB. The heap retires it in each pause. T1 only sees limit = 0 after that | M: P03:119 |
| C-4g | Stage S4a exports the 3 hot block offsets from `ep9_vm::layout` (design section 11 row 3, VM_LAYOUT 1 to 2). The allocator PR adds the VO form, and the TLAB limit rule joins the `BARRIER_VERSION` list (MC-w33-9): every word between the cursor and the limit already holds `undefined`, so an inline cell writes only word0 and the VO bit. VM_LAYOUT moves again only if the VO form needs a new export (G) | M: RT:260 (`S/m2/routes.tsv`); `crates/ep9_heap/src/heap.rs:18-21` |

## 4. H21 P3 order for emitted shape transitions

T1 emits no transition before S6. From S6 on:

| Rule | T1 code does | Source |
|---|---|---|
| C-5a | New storage first, new shape last. The storage pointer store uses the slot barrier. The shape store uses the shape form with `barrier_slow_shape` | M: H21 P3 `:50`, P7 `:54`, `:74` |
| C-5b | The value store of an add-property transition comes before the shape store | D |
| C-5c | A new storage cell is filled under E2 with no GC point, then published by the barriered store | M: P03:136 |
| C-5d | No in-place layout change in T1 code: no kind change, no size change. Such a path calls the runtime | M: H21 P4 `:51`, `:74` |

## 5. Publish order vs a running marker

| Rule | T1 does | Source |
|---|---|---|
| C-6a | Publish order: write, close (RX + icache flush), unwind info, registry entry, jitdump, dispatch slot last. No step stores into the heap | M: H38 D6 `:54`, R4 |
| C-6b | The body holds no heap constant and no absolute address. So a marker has nothing to trace in T1 code | M: H38 R3 `:115` |
| C-6c | T1 code stores nothing into the FEEDBACK cell. Records and IC misses go through `ep9_vm` entries, which use the barrier of `ep9_vm` | M: H38 R15 `:127` |
| C-6d | T1 code is never freed in v1 (H38-Q4). A free, or a heap constant in code, needs a new contract row first [2026-12-27, PR #284, row T1-CODEMEM: not true any more: T1 code that did nothing for a while ends, in whole chunks of 512 KiB, on the thread of the isolate and never in the GC. The contract row for S2b that this cell asks for is not written: open before S2b.] | M: H38 `:186` |
| C-7a | A T1 frame is the shared VM frame. The precise VM-stack scan covers it. T1 adds no frame kind and no header word | M: H38 D1 `:49`; P03:38-54 |
| C-7b | Native registers and the native record are covered by the conservative scan. The data register x27 / r14 holds the FEEDBACK cell address across calls: this needs a heap that does not move that cell | M: H38 `:206` |
| C-7c | The IC cells of a unit RW block are one weak range: the key half and the value half are each weak, and the GC clears each word alone. (In the vector the value half is strong.) So a pair can keep its key and lose its value half. Rule: a unit hit is a key match and a tag test of the value half before any use: the int32 handler tag, or, for a cell handler (the global load, the add case), the cell test before a load through it. `undefined` fails both, so a cleared half is a miss | M: `docs/adr/H35-aot-unit-format.md:36`; `crates/ep9_vm/src/unit_loader.rs:387`; `crates/ep9_vm/src/feedback.rs:56-59` |
| C-8a | T1 compiles, publishes and runs on the isolate thread. No compile thread reads live shapes or storage | M: H38 D6 `:54`; H21 P7 `:54` |
| C-8b | T1 needs: helper threads never read, write or run the code range, the registry or the dispatch table | D |

## What T1 gives for the gate read (C-9)

1. `--force-tier=baseline` prints the refusal list by cause; a `tier-stats` report build of the same commit prints the T1 share of executed bytecodes by template class (design section 10). The gate legs run the plain build; the T1 share of a gate leg comes from a `tier-stats` report build of the same commit and input. A gate run with a T1 share near 0 is not a read. The S4b share-report ticket sets the floor number.
2. One test-only control: `CompileRequest.drop_barrier` names one emitted store kind whose barrier call is left out. V2 must fail with it. It is data in the request, built only in tests. [2026-12-17, T1 S6 head 3b:] It exists: `TestControls::drop_barrier`, for the named store, the 1 store kind with a barrier. With it the heap verifier stops a run that passes without it (`head_3b_the_verifier_finds_a_dropped_barrier`: "heap verifier failed before a minor GC (V1)", in a child process).
3. A second control at the allocator PR: inline allocation without the VO bit. V2 or V3 must fail with it.
4. The gate read waits for T1 S6 and the first inline allocator (AR A3). T1 S4b alone has no emitted heap store and no inline allocation, so a read there proves nothing. [2026-12-17, T1 S6 head 2:] The same holds for head 2: its 1 emitted store has no barrier to leave out (E1). [2026-12-17, T1 S6 head 3b:] T1 has a barriered store now; the read still waits for the first inline allocator.

## What T1 asks of S2b

| Ask | Why |
|---|---|
| The T1 poll entries (C-1a) and the allocation entry stay the only GC points that T1 code can reach by itself. Each poll entry runs the one GC-poll seat `slow::gc_poll`; builtin polls stay out of it | C-1a, C-1c, C-2 |
| `barrier_slow` and `barrier_slow_shape` stay non-GC-points and keep their signatures (`BARRIER_VERSION`). T1 reaches them only through the 2 leaf entries of C-3c, with the table ABI [2026-12-17, T1 S6 head 3b:] T1 code calls neither now, and the 2 entries are not built: the T0 body behind entry 19 calls them (the note in C-3c) | C-3b, C-3c |
| The hot block offsets 0, 8, 16 do not move without a `BARRIER_VERSION` step | C-3, C-4a |
| No FEEDBACK cell moves (S3 is the first risk) | C-7b |
| No read barrier and no stack map are asked of T1 | H38 D4 |

# T1 x S2b contract: the S2b side

From the S2B-D design (`s2b-design.md`). Read at head b4224644. Paths are repo-relative.
Marks: **M** = read, **D** = derived, **G** = guess. P03 = `docs/plan/03-gc.md`. H38 = `docs/adr/H38-baseline-tier-t1.md`.
"Emitted code" = T1 code and, later, unit code. "GC point" = a place where the heap may mark, scan roots or change the threshold.

```
 emitted code                          heap (S2b)
 ------------                          ----------
 poll (budget)  ------------------->   the seat slow::gc_poll at GC-point polls (1)
 store: check, then store or call -->  barrier_slow / barrier_slow_shape, S2    (2)
 bump allocate, or call the entry -->  tick, WHITE cell, TLAB retire in pauses  (3)
 transition: storage, then shape --->  each store is safe alone (P1)            (4)
 publish code   - no heap store -      helpers never read code                  (5)
```

One line for all 5: **S2b asks emitted code for nothing that H11, H21 and H38 do not already ask.** The rows below say which existing rules S2b depends on, so that a T1 change to one of them is seen as a contract change.

## 1. GC poll form (`Cx::budget` as built, else the change rides the T1 hook car)

**Answer: `Cx::budget` as built. Nothing rides the T1 hook car.** (D)

| The heap gives | The heap needs from emitted code |
|---|---|
| One named GC-poll seat: `slow::gc_poll(cx, fp)` (new, cold) = the interrupt poll, then `Heap::safepoint()`. One flag load when no cycle is open. Its 4 Rust callers are the polls where the live top frame holds the Values: the T0 `JumpLoop` poll (`interrupt_at`), the T0 call poll (`slow::call`), `RuntimeTable::poll` (`rt_poll`) and the call poll of `RuntimeTable::call_any` (M: `crates/ep9_vm/src/interp/slow/mod.rs:162`, `interp/slow/call.rs:59`, `native.rs:353`, `:367`) | The poll form as built: one budget unit per back edge taken and per call, and a call of a table poll entry when the budget runs out (M: `crates/ep9_vm/src/interp/mod.rs:134-168`; H23 "Budget units and polls") |
| Each T1 poll entry runs the same seat at budget <= 0. The set is the list of the T1 side (C-1a): `poll` and `call_any` as built, and the entries that T1 adds | A new T1 poll entry is a contract change: it is added to the C-1a list and it calls the seat |
| 16 Rust polls keep plain `slow::interrupt` and run no GC work. 12 pass a null frame pointer: `Cx::poll_interrupt` ("Allocates nothing", M: `crates/ep9_vm/src/abi/index.rs:88-95`) and 11 more call sites. 4 are the poll of a function entry from Rust (`call::poll` and 3 sites in `native.rs`): they come before the argument copy, and the code allows no GC point there (M: `crates/ep9_vm/src/call.rs:474-476`, `:723`; `native.rs:837-838`, `:884`, `:1159`, `:1832`; S2b design section 6; fix D-1) | Nothing new: emitted code polls only through table entries |
| No write of `Cx::budget` by the heap. No new `Cx` field. No new interrupt bit. No handler byte change (R-C reads 0) | A poll is a GC point: no Value lives only in a caller-saved register across it (M: H38 R2, `:114`), and the frame is the shared VM frame (M: H38 D1 `:49`, D4 `:52`) |
| The allocation slow path is the main tick. So a loop that allocates needs no poll for the GC | No value read from heap state is kept across a poll: not the threshold, not a gc_state byte, not the TLAB cursor or limit |
| The worst wait for a fixpoint in a JS loop that does not allocate: one budget period (10,000 units, tuning), when each poll of the loop is a seat poll. A poll that is not a seat also resets the budget, so a loop that mixes the two kinds can wait longer; this only delays the sweep | A back-edge poll is never removed without a DL row (a loop with no poll and no allocation holds a cycle open) |
| | An E2 region (stores with no barrier into a new cell) does not span a poll |

Not asked: a second poll form, a GC bit test in the poll, a stack map.

## 2. Barrier emitter rule

**Answer: `BARRIER_VERSION` 2 as frozen is enough. S2b adds no emitter rule.** (D; M: P03:140-141, `crates/ep9_heap/src/barrier.rs:50`)

| The heap gives | The heap needs from emitted code |
|---|---|
| The threshold changes only inside a GC point, on the isolate thread (M: `barrier.rs:97-100`). In a cycle it is MARKING (0xFF), so every store of a cell value takes the slow call | The check as frozen: `if is_cell(v) && host.gc_state <= threshold { call slow } else { store }` (M: P03:76-81, `barrier.rs:135`). The slow call does the store (M: P03:105) |
| The slow functions in the S2 form: Release store, SeqCst fence, re-grey a BLACK marked host, card for a large array (M: P03:114). As built both are `extern "C"` heap functions and not a GC point (M: `barrier.rs:189`, `:200`) | No GC point between the check and the store. The threshold and gc_state are read again after each GC point (M: P03:106). Simplest form: read both at each store |
| Helper threads write only mark words, gc_state bytes, the LOS mark byte and card state. They never write a slot | One check per stored cell value. Elisions E1 to E3 only (M: P03:136-138). No clustering of checks |
| A plain store of a non-cell value is safe against a running marker (slots are atomics; the marker sees the old or the new word) | RuntimeTable entries for `barrier_slow` and `barrier_slow_shape`: an H13 append in the ledger, a T1 row (M: `crates/ep9_vm/src/layout.rs:82-148` has none today). T1 calls the table entries with the table ABI, not the heap functions with the C ABI; the two differ on Windows x64 (contract check C-3, a T1 row). The entries stay non-GC-points [2026-12-17, T1 S6 head 3b, the T1 side:] not built: the named store of T1 goes to entry 19 when its test fires (the note in C-3c). While S2 marks, that is 1 table step for each named store of a cell. If S2b measures that this is too slow, it asks for the entries |
| | A copy of more than one slot goes through a runtime entry until a bulk barrier entry exists (M: no bulk entry in `barrier.rs`) |

A change that would break this side: an inline form of the fence and re-check (H11-Q5). It would be a barrier-version bump and is not planned; the first build stays out of line.

## 3. WHITE allocation + TLAB retire for inline allocation

| The heap gives | The heap needs from emitted code |
|---|---|
| Every new cell is WHITE in every stage, also while a cycle is open (M: P03:121; `crates/ep9_heap/src/heap.rs:924`). Inline TLAB allocation stays on during a cycle | Read cursor and limit from the heap offsets 8 and 16 at each allocation (M: `heap.rs:542-549`), never from a register kept across a GC point |
| Every pause retires the TLABs: cursor = limit = 0 (M: `heap.rs:1016-1030`; P03:119). So the first allocation after a pause takes the slow entry | Bump up to the limit. Past the limit, call the allocation entry. That call is a GC point and the scheduler tick (M: P03:245) |
| `[cursor, limit)` is filled with `undefined` ahead of the cursor; the limit is never past the filled part (M: P03:244-245) | Write order for a new cell: word0 first (shape id, gc_state WHITE = 2, kind, flags), then the VO bit (load, or, store on the TLAB page; the mutator is the only writer, M: `crates/ep9_heap/src/layout.rs:206-212`), then the E2 field stores |
| No sweep job touches a TLAB page (M: P03:224), and no sweep runs while a cycle is open (D) | A new cell becomes reachable only by a barriered store or by a root (frame slot, register that CSS sees). Then the Release store in the slow path publishes all earlier writes to a helper |
| The fixpoint scans the stack again, so a new cell held only in a frame is marked there | The VO offset and the TLAB offsets come from `ep9_vm::layout` with an owner version, and the TLAB limit rule joins the `BARRIER_VERSION` list (route MC-w33-9, P03:224). These are rows of the first inline allocator, a T1 duty |
| | No allocation of a BLACK cell, no write of a mark bit, no write of a line mark |

S2b builds and reads on T0 before any inline allocator exists. The first inline allocator must pass V2 and V3 under forced baseline with the control "inline allocation without the VO bit" failing.

## 4. H21 P3 order for emitted shape transitions

| The heap gives | The heap needs from emitted code |
|---|---|
| A marker that sees the old shape with the new storage, or the reverse, is safe: it traces each cell from its own kind and size (M: H21 P1, P3, `docs/adr/H21-shape-transitions.md:48-50`) | Storage first, shape last (M: H21:50, :54, :74). The storage pointer store goes through the slot barrier. The shape store goes through the shape form: `if host.gc_state <= threshold { barrier_slow_shape(host, id) } else { store the shape id }` (M: `barrier.rs:167`) |
| The two stores need not be atomic as a pair. A GC point between them is safe for the GC | No in-place layout change in emitted code: no kind change, no size change, no `set_kind`. H21-Q2 stays "No" (M: H21:99). A path that needs one calls the runtime, which calls `notify_layout_change` |
| `barrier_slow_shape` in the S2 form stores the shape id with Release and re-greys the host. The marker loads the shape id with Acquire. So the new shape cell is traced, and the marker sees its kind and VO bit | A new storage cell is filled under E2 (copy of the old fields with no GC point), then published by the barriered store |
| `notify_layout_change` ends the open cycle before it returns (first form of H21-Q1) | A value store that goes with an add-property transition comes before the shape store |

## 5. Publish order vs a running marker

| The heap gives | The heap needs from emitted code |
|---|---|
| Helper threads never read, write or run the code range, the registry or the dispatch table. So the W^X window of a publish is the mutator's alone | A T1 publish makes no heap store. The dispatch slot and the registry are Rust memory; the body holds no heap reference and no absolute address (M: H38 R3 `:115`, D6 `:54`) |
| No heap call is needed in the publish order (write, close RX, unwind, registry, jitdump, dispatch slot last) | Compile on the isolate thread; no compile thread reads live shapes or storage (M: H21 P7 `:54`) |
| A marker class for cells with side data (design 5.4): while the mutator runs, a helper that pops a function cell moves it to the bailout list, and the heap's thread traces it. So a publish that changes Rust side data of a function is not seen by a helper | T1 stores nothing into the FEEDBACK cell (M: H38 R15 `:127`). If T1 code is ever freed, or holds a heap constant, a new contract row is needed first: today code lives as long as the isolate (M: H38-Q4) [2026-12-27: not any more: see the note at C-6d] |
| | A later strong constant pool is a WHITE, fully filled cell made reachable by a barriered store, never a raw address in the body |

## What S2b asks of the T1 lane for the gate read

1. The T1 share of executed code for each forced-baseline gate leg (AR B4.6). The gate legs run the plain build; the T1 share of a gate leg comes from a `tier-stats` report build of the same commit and input (T1 design section 10). A run with a T1 share near 0 is not a read. The number is the floor that the T1 share-report ticket sets; the S2b design (section 11) and `s2b-v-tests.md` (E5) use these words and that number, not "above 0".
2. One test-only T1 switch: drop the barrier call of one emitted store kind. V2 must fail with it.
3. The gate read waits for T1 S6 and the first inline allocator (AR A3).
