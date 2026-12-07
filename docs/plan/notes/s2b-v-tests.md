# S2b: the V2 / V3 verifier test list

Status: a plan note, the V2 / V3 test list of the S2B-D design (no code with this note). DL row S2B-DESIGN.

Part of the S2B-D design (`s2b-design.md`, sections 10 to 12). Paths are repo-relative. Marks: M / D / G.
P03 = `docs/plan/03-gc.md`. Today only the names V2 and V3 exist (M: P03:197, `docs/adr/H11-barrier-and-atomics.md:108`). The definitions below are a fill.

## 1. What each verifier checks

```
 END pause:   fixpoint done -> V2 -> weak visitors, clear weak slots -> V3 -> sweep
```

| ID | Check | Reads | Fails on |
|---|---|---|---|
| V2.1 | Each strong edge of a marked cell points to a marked, live cell (VO bit set, or a large head) | The cycle's mark bits, the collector's own trace functions | A lost edge: a store that no barrier logged, a host not visited again |
| V2.2 | The word0 shape of a marked cell is marked | same | A shape store without the barrier |
| V2.3 | Each root points to a marked cell (one more CSS and precise root scan) | roots | A root source not scanned again in the fixpoint |
| V2.4 | No cell is GREY; the mutator mark stack, the shared queue and the bailout list are empty | cycle state | A stack or list that was not drained |
| V2.5 | No marked large array has a dirty card | cards | No card scan at termination |
| V2.6 | Each ephemeron: key marked means value marked | weak tables | An ephemeron fixpoint cut short |
| V2.7 | No helper traced a `HeapThread` cell while the mutator ran (a debug count per kind, taken outside the pauses; it must be 0). In a pause the mutator is stopped and every marker may trace every kind, as in S2a | debug counters | A helper that traced a kind it must not |
| V3.1 | Re-mark from the roots, on one thread, into a shadow set. It uses no mark bit, no gc_state, no card, no log, no stack of the cycle. Shadow must be a subset of marked | roots, cells | Any missed live cell, also one that V2 misses because its host is unmarked too |
| V3.2 | No weak slot was cleared whose old target is in the shadow set (verify mode keeps the cleared pairs) | the pair log | Weak slots cleared before the last fixpoint |
| V3.3 | Report only: marked minus shadow = floating garbage (cells and bytes) | - | - (a number for the scheduler read) |
| V1 | As built, before each minor GC. After a concurrent cycle it also proves the S1 state is clean (no GREY, empty logs) | as built | A cycle that leaves S1 state behind |

Notes (D): V2 is cheap and trusts the collector's trace functions. V3 costs one more full mark and trusts nothing of the cycle. Both run under `verify_after_gc`; concurrent GC-stress turns it on. V3 is the form that a production engine ships as a GC verifier option (see `S/m2/m16/fwd/w8/s2bd/notes.md`).

## 2. Run modes

| Mode | What it does | Where it runs |
|---|---|---|
| STW | V2 and V3 after each stop-the-world major GC (switch OFF) | Step 1 of the design; every PR that touches `ep9_heap` |
| STEP | Concurrent GC-stress, one thread at a time. A cycle is always open. A seed picks: tick every n-th allocation, k helper steps per tick, the tick of the fixpoint (1 to 64). A failure prints the seed. STEP needs no helper thread: the heap's thread plays the helper steps | Every PR that touches the barrier, the cycle or a verifier; Miri on a small set of heap tests (STEP opens cycles with 0 helpers; roots are given as words, because CSS is not built under Miri) |
| FREE | Concurrent GC-stress with real helper threads and seeded yields in the marker loop and in the slow path. Not under Miri or loom: the helper count is 0 there (`s2b-design.md` section 9) | The TSan job; nightly test262 and v8-v7 |
| FORCED | FREE under `--force-tier=baseline` | The "before M7" gate (P03:151), after T1 S6 and the inline allocator |

## 3. Test list

### 3.1 Heap unit tests (`crates/ep9_heap/src/tests/`, new `v2v3.rs` and `concurrent.rs`)

| # | Test | Mode | Pass line |
|---|---|---|---|
| U1 | V2 and V3 clean on every existing GC test (`gc.rs`, `minor.rs`, `s1.rs`, `parallel.rs`, `sweep.rs`, `ephemeron.rs`) | STW | 0 failures |
| U2 | Store a new cell into a host that a helper has visited; the cell lives | STEP | cell marked; V2, V3 clean |
| U3 | Store into a host that is on a mark stack but not visited | STEP | no double free, cell lives |
| U4 | Store into an old host with a stale BLACK byte and no mark (the CAS path) | STEP | V2 clean; the host ends BLACK and marked, or WHITE and unmarked |
| U5 | Store into a marked large array: card dirty, host pushed once for N stores | STEP | 1 push; V2.5 clean |
| U6 | A cell allocated in a cycle and held only on the native stack lives; one that is dropped is freed in the same cycle | STEP | P03:121 ("no floating garbage for new objects") |
| U7 | Shape install on a visited host; the new shape cell lives. One form reads the shape from a weak transition slot and installs it during MARK (the test that H21:73 names) | STEP | V2.2 clean; V3.2 clean |
| U8 | A transition that moves fields: new storage, then the shape, with a tick between | STEP | V2 clean |
| U9 | A `HeapThread` cell that a helper pops goes to the bailout list and is traced at the next tick. 3 forms: a child of a traced cell; a root target from the START hand-off; a re-greyed host handed over at a tick | STEP | V2.7 clean (count 0) |
| U10 | WeakRef and weak map entries: a target marked late in the cycle is not cleared | STEP | V3.2 clean |
| U11 | Ephemeron chain of length 3 where the key becomes reachable by a store in the cycle | STEP | V2.6 clean |
| U12 | Explicit `collect` with an open cycle: the cycle ends, then a full GC runs; an overwritten value is freed | STEP | the WeakRef target is cleared |
| U13 | `notify_layout_change` with an open cycle ends the cycle; with none it does nothing | STEP | phase is IDLE after the call |
| U14 | Heap drop, kind registration and a test unwind with an open cycle | FREE (native); STEP (the Miri run) | FREE: no helper left in the heap. STEP under Miri: no leak, no undefined behaviour |
| U15 | Two heaps on two threads with open cycles; a pause of one takes the pool at once | FREE | pause mark used the helpers |
| U16 | Headroom full: the cycle ends with the world stopped | STEP | counter "ended by full headroom" = 1 |
| U17 | Switch OFF: no cycle starts; GC count equals the base | - | counters 0 |
| U18 | `EP9_GC_HELPERS=0` with the switch ON: effective OFF | - | counters 0 |
| U19 | The first minor GC after a cycle: V1 clean | STEP | 0 failures |
| U20 | Chunk table: a page or a large object taken in a cycle is found by `mark_start` and by CSS | STEP | lookup equals the old `Vec` form on a random run |

VM tests (`crates/ep9_vm/src/tests/`):

| # | Test | Mode | Pass line |
|---|---|---|---|
| U9b | A FUNCTION cell gets a store in MARK, is re-greyed and handed over at a tick. It is traced on the heap's thread | STEP | V2.7 clean; the bailout count of FUNCTION is above 0 |
| U21 | Finalization: `register` during MARK. One target dies. One target is re-linked late through `WeakRef.deref` and a store. One cleanup hook run happens with a cycle open | STEP | the callback runs once, for the dead target only; V3.2 clean |
| U22 | The poll seat: with a cycle open, (1) a builtin loop that calls `Cx::poll_interrupt` through a budget period, and one other null-frame poll; (2) a `call_from_rust` at the outermost entry with `budget <= 0`, where one argument cell is held only by the embedder slice (fix D-1) | STEP | 0 GC steps at those polls (a debug counter); in (2) 0 GC steps before the frame push, and the callee reads the argument cell with its first content; 1 GC step at a `JumpLoop` poll in the same test |

### 3.2 loom models (`crates/ep9_heap/src/tests/loom.rs`; H21-Q4 fill)

| # | Model | Threads | Must hold |
|---|---|---|---|
| L1 | Visit (BLACK, fence, read) against the slow store (store, fence, read state) | 1 mutator, 1 marker | the store is traced or the host is pushed |
| L2 | The same with a revisit and a second marker that holds a duplicate entry | 1 mutator, 2 markers | as L1 |
| L3 | The CAS BLACK to WHITE against mark-and-visit | 1 mutator, 1 marker | no marked, visited host stays WHITE |
| L4 | Card clear, fence, scan against store, fence, dirty | 1 mutator, 1 marker | the store is scanned or the card is dirty |
| L5 | Shape store (Release, fence) against a visit that reads the shape id with Acquire | 1 mutator, 1 marker | the new shape is marked; the marker sees the new shape cell's kind and VO bit |
| L6 | Chunk entry publish, then cell publish, against `mark_start`; and the end test (helpers dry against a mutator push) | 1 mutator, 1 marker | no read of an entry that is 0; no early END |
| L7 | P1 to P3 (H21:69): a transition that moves fields. The storage store and the shape store run in both orders against one marker in the host | 1 mutator, 1 marker | in each order the new storage and the new shape are traced; the marker never reads past a cell's own size |
| L8 | P4, first form (H21:70): one marker is inside the cell when `notify_layout_change` starts | 1 mutator, 1 marker | the call returns only after that marker has left the cell; no visit of the cell starts after the return |
| L9 | P8 (H21:72): an append to a shape table (entry, then count with Release) against a marker that reads the count; and a move of an entry inside a table (the TRANSITIONS form, H21:55) | 1 mutator, 1 marker | every word the marker reads is a valid Value; the new entry is traced or the host is re-greyed |

Each model has a rejected form that must fail (no fence, BLACK at push only, no re-check after the CAS, card dirty before the store, a Relaxed load of the shape id, a storage store without the barrier, a `notify_layout_change` that returns before the marker has left, a count stored before its entry with a trace that stops at the count). (M for the pattern: `crates/ep9_heap/src/tests/model.rs`.)

### 3.3 Negative controls (each must make the named check fail)

The first 5 are the row P03:200 in the S2 form. Controls live behind a tests-only setting, as the S1 controls do (M: `crates/ep9_heap/src/tests/v1.rs`, `minor_controls`).

| # | Control | Must fail |
|---|---|---|
| N1 | Drop 1 in N re-greys in the slow path (N = 1, 3, 17) | V2.1 or V3.1 |
| N2 | Old-only filter: the store site tests the OLD value of the slot, not the new one, as the S1 control `Control::OldOnlyFilter` does (M: `v1.rs:16`, `:90-95`; H11:118). A store of a cell over a non-cell is then a plain store, with a cycle open | V2.1 or V3.1 |
| N3 | No root scan in the fixpoint (one source at a time: CSS, VM stack, handles, scratch) | V2.3, V3.1 |
| N4 | Elide after escape: an E2 store into a published, marked host across a GC point | V2.1; the E2 check in the S2 form |
| N5 | No card scan at termination | V2.5 (H11:108 names this one) |
| N6 | Fast-path store with the GEN threshold while a cycle is open (a stale threshold) | V2.1 |
| N7 | Shape store without the barrier | V2.2 |
| N8 | Weak slots cleared before the last fixpoint | V3.2 |
| N9 | Mutator mark stack not drained in the fixpoint | V2.4 |
| N10 | Bailout list not drained | V2.4 |
| N11 | A new cell without the VO bit (the inline allocation error) | V2.1 (target not live), CSS test |
| N12 | Visit without the fence, or BLACK at push only | L1, L2 (loom); FREE stress as a second line |
| N13 | Old host only: the slow path re-greys only a host that was old at START; it ignores a host that was allocated and marked in this cycle | V2.1 |

Stop-the-world forms for step 1 (before the cycle exists): N3 as "skip one root source" and N1 as "drop 1 in N child pushes".

### 3.4 Engine runs

| # | Run | Mode | Pass line | When |
|---|---|---|---|---|
| E1 | The CI GC-stress prefixes (the S1 major step set plus `built-ins/Array/prototype`, M: P03:226) | STEP, T0 | 0 new failures; V1, V2, V3 clean | every PR on the L8 lane |
| E2 | test262 full | FREE, T0 | pass set equal to the switch-OFF set; 0 verifier failures | nightly from E-2 |
| E3 | v8-v7 | FREE, T0 | same results as OFF; 0 verifier failures; concurrent cycles > 0 and helper share > 0 in each program | nightly from E-2 |
| E4 | TSan: heap tests, `ep9_vm` GC tests, a test262 subset | FREE, T0 | 0 reports; hours counted toward the 1,000 CPU-hours of M8 | nightly |
| E5 | E2 and E3 under `--force-tier=baseline` | FORCED | 0 verifier failures in the plain build; the T1 share of each leg, from a `tier-stats` report build of the same commit and input, at or above the floor that the T1 share-report ticket sets. A run with a T1 share near 0 is not a read (the words of the contract) | the "before M7" gate |
| E6 | The T1 control: drop the barrier call of one emitted store kind | FORCED | V2 fails | with E5 |
| E7 | Switch OFF: R-C handler bytes, instruction floors, GC counts on BENCH-SET | - | 0 changed handlers; counts equal | each class E merge |
| E8 | Release profile: U1 to U22 and E1 also pass with the release profile | STEP | 0 failures | every PR on the L8 lane |

A run does not pass with 0 concurrent cycles: each engine run prints the cycle count, the helper share of traced cells and the bailout count by kind.

## 4. What is not in this list

- The pause gate (p99 on Splay), the 1,000 CPU-hours total, `--force-tier=opt` and the forced AOT modes: M8 exit (M: P03:151).
- Fuzzing with the switch ON: the month-end fuzz slot, after E-2.
