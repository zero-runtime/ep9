# S2b design: concurrent marking on helper threads

Status: a plan note (a design, not an ADR), copied from the design round of 2026-12-08 (round 4). DL row S2B-DESIGN. In the copy only the cites of round files changed: the files that are not in the repo keep their scratch short form `S/...`. [2026-12-27: not built; it stays an M5 item. Two things under it changed since: a GC of the budget runs at the next poll (PR #208), and T1 code can end (PR #284). The notes s2b-adr-fill.md and s2b-v-tests.md have the same state.]

Lane L8, stage S2B-D (plan row `S/m2/m16/fwd/plan.md:193`). Design only: no code, no build.
Read at head b4224644 of the worktree `S/m2/wt/m16-lm6` ("R"). Paths below are repo-relative.
Marks: **M** = read in a file, **D** = derived, **G** = guess. P03 = `docs/plan/03-gc.md`.
AR = `S/m2/m16/fwd/arch-review.md`. DL = `docs/decisions-log.md`.

## 0. Summary (10 lines)

1. S2b puts a cycle around the S2a marker: start pause, concurrent mark on the helper pool, fixpoint pause, then the weak step and the concurrent sweep as built.
2. The barrier contract (H11, `BARRIER_VERSION` 2) does not move. Only the two slow functions get the S2 form. Emitted code gets no new rule.
3. Poll form: `Cx::budget` as built. No handler byte, no `Cx` field, no interrupt bit. Nothing rides the T1 hook car. GC work runs only at the 4 polls that are GC points as built and at the T1 poll entries, through one seat (`slow::gc_poll`).
4. Two finds in the code come first: the chunk table is a growing `Vec` (a data race for a helper), and some trace functions read Rust side data.
5. The fix for the second find is a marker class per cell kind (`Any` or `HeapThread`). A helper that pops a `HeapThread` cell does not trace it: it hands it to the heap's thread. This is the H21 bailout list in a static form.
6. H21-Q1, first form: `notify_layout_change` ends the open cycle, then returns. It has 0 callers today.
7. Heap switch: `HeapConfig::concurrent_mark`, env `EP9_GC_CONCURRENT`, CLI `--gc-concurrent`. Default OFF. OFF is S2a as built.
8. Tests: V2 (closure) and V3 (independent re-mark) after each cycle, 13 negative controls, 9 loom models, one TSan job, 2 concurrent GC-stress modes.
9. Merges: 3 class E merges with the switch OFF, then the ON flip as its own act. Append ledger: 0 rows. G8: 0 expected, +2 as the high reading.
10. The "before M7" gate read needs T1 S6 and the first inline allocator. Until then the same read runs on T0.

## 1. What S2b must give

| # | Need | Source | Mark |
|---|---|---|---|
| 1 | Concurrent retreating-wavefront marking on helper threads, white allocation, a stop-the-world fixpoint that scans all roots again, a space-time scheduler, cooperative polls, the H21 protocol | P03:151 | M |
| 2 | Built in M5, functional before M7. Gate before M7: V2 and V3 after each cycle, 0 failures on test262 and v8-v7 under `--force-tier=baseline` | P03:151, P03:197, `docs/plan/09-milestones.md:147` | M |
| 3 | Pause (p99 on Splay at most 5 ms), TSan 1,000 CPU-hours and the forced AOT modes are M8 exit gates, not M5 gates | P03:151, `09-milestones.md:172-177` | M |
| 4 | A heap switch, default OFF. ON needs its own A/B and its own GR-n, after the M5a read and the M3 exit read | AR B6; DL FWD-MERGE (DL:7029); plan sec 3.2 row L8 | M |
| 5 | One shared contract with T1: poll form, barrier emitter rule, WHITE allocation and TLAB retire, P3 order, publish order | AR B5 | M |
| 6 | Appends go through the one ledger (RuntimeTable, FunctionInfo, ExecOptions, slot kinds, H13 indices, the 7 version numbers) | AR B10; DL FWD-MERGE | M |
| 7 | The S2b gate read comes after T1 S6 and the first inline allocator | AR A3 | M |
| 8 | A mutator that is parked reaches no safepoint, so an idle hook is named | AR C5 | M |

## 2. What exists and what is missing

| Part | As built (M) | S2b needs (D) |
|---|---|---|
| Barrier fast path | `if is_cell(v) && host.gc_state <= threshold` then slow, else plain store (`crates/ep9_heap/src/barrier.rs:135`). Thresholds OFF 0, GEN 1, MARKING 0xFF (P03:91-101) | No change. Threshold MARKING is set in the start pause |
| Slow path | `barrier_slow`: Release store, then the S1 log (`barrier.rs:189`). `barrier_slow_shape`: a Relaxed shape store, then the S1 log (`barrier.rs:200`) | The S2 form of P03:114 when a cycle is open |
| Marker | Parallel mark with `fetch_or` mark bits in the shared mode (`crates/ep9_heap/src/trace.rs:1181`); BLACK at push time, no fence (`trace.rs:577-583`) | BLACK and a SeqCst fence at visit time; Acquire loads of slots and of the word0 shape id |
| Helper pool | One per process, N = min(cores - 1, 4), `EP9_GC_HELPERS` (`crates/ep9_heap/src/parallel.rs:93-120`); used only inside a pause | A job kind that runs while the mutator runs, and that gives way to a pause job |
| Chunk table | `Memory.chunks: Vec<Chunk>`, pushed and changed in place by the heap's thread (`crates/ep9_heap/src/memory.rs:40`, `:100`, `:357-386`) | A fixed-length table of atomics (find 1, section 5.3) |
| Trace functions | Run on any marker thread in a pause. Some read Rust side data: `trace_function` reads the INFO word, then `FunctionInfo` and loaded-unit data (`crates/ep9_vm/src/object.rs:404-545`) | A marker class per kind (find 2, section 5.4) |
| Mark clear | `clear_marks` loops over every page (`crates/ep9_heap/src/heap.rs:2301`). P03:118 says "by epoch" | Keep the loop in the start pause; measure it (section 13) |
| Poll | `cx.budget -= 1; if cx.budget <= 0 { slow::interrupt }`, BUDGET 10,000 (`crates/ep9_vm/src/interp/mod.rs:71`, `:134-168`) | No change to the form. One new cold seat for GC work (section 6) |
| Allocation | WHITE cells; TLAB fast path writes word0 and the VO bit; the slow path fills 4 KiB steps (`heap.rs:696-718`, `:824`, `:924`; P03:244-245) | The slow path is the scheduler tick |
| Verifiers | V1 only. V2 and V3 are names in P03:197 and H11:108, with no definition | Definitions and code (section 10, `s2b-v-tests.md`) |
| Stage table | "S2b-S3: Not built" (`crates/ep9_heap/src/lib.rs:31`) | - |

## 3. Threads and what each one owns

```
 isolate thread (mutator = the heap's thread)       helper pool (one per process, N <= 4)
 --------------------------------------------       -------------------------------------
 runs JS; allocates WHITE; barrier slow path        marker 1..K: pop, class test, BLACK,
 owns: Heap (!Send), roots, CSS, handles,                   fence, trace
       weak slots, ephemerons, S1 logs,             owns: one local mark stack each
       mutator mark stack, TLAB, line marks,        reads: cells of class Any, the chunk
       VO bits                                             table, the kind table copy,
 at a safepoint: tax slice, bailout list,                  mark words, VO words
       fixpoint, cycle start, cycle end             writes: mark words (fetch_or), gc_state,
                                                            the LOS mark byte, card state
                        \                                 /
                         +------ CycleShared (Arc) ------+
                           phase, shared queue, bailout list,
                           active-marker count, counters, stop flag
```

Rules (D, from P03:58, H10:42 and the S2a rules in `parallel.rs`, module doc):

- A helper never scans a stack, never touches `Heap::inner`, never allocates on the GC heap, never runs a weak callback.
- A helper writes only the 4 things in the box. It never writes a slot, a VO bit, a line mark or a flags byte (H21 P2).
- K, the marker count while the mutator runs, is min(helpers, 2) (G). A pause uses all helpers, as S2a does.
- A concurrent job works in slices of about 1 ms (G). Between slices it gives the pool to a pause job of any heap. Two isolates with open cycles take turns. Without this rule a second isolate would lose its parallel pause mark (D: `parallel.rs` module doc, "the pool free").
- `Drop for Heap`, a test unwind and `register_kind*` first stop the cycle: set the stop flag, wait until every helper has left the heap.

## 4. The cycle

```
 IDLE
  | major trigger at the allocation slow path, switch ON, old bytes >= floor
  v
 START pause   finish the sweep; retire the TLABs; V1; clear marks; empty the S1 logs;
  |            scan every root (CSS, VM stack, handles, scratch, embedder);
  |            threshold = MARKING; split the mark stack by class: `Any` cells to the
  |            helpers, `HeapThread` cells to the bailout list
  v
 MARK          the mutator runs. Helpers drain. Allocation is WHITE; inline TLAB stays on.
  |  ^         Each tick: mutator mark stack -> shared queue (split by class, as above);
  |  |         trace the bailout list; pay the tax slice (section 7)
  v  | work left, headroom not full
 FIXPOINT pause   (helpers dry, or headroom full, or a caller asks)
  |            retire the TLABs; run every root source again; mutator mark stack;
  |            dirty LOS cards; bailout list; ephemerons; drain with all helpers (the
  |            mutator is stopped, so the class is not tested: as S2a)
  | no source adds work
  v
 END (same pause)  V2; weak visitors; clear weak slots; V3; threshold = GEN;
               sweep_large; start the concurrent sweep; after_gc  -> IDLE
```

- The start pause and the end pause reuse the steps of `collect_scanning` in the same order (M: `heap.rs:1016-1210`). The work is to split that function into start, fixpoint and end parts. (D)
- No minor GC runs while a cycle is open (M: P03:119). The headroom rule of section 7 bounds the young space instead. (D)
- At END every live cell is marked and BLACK, and the S1 logs are empty. So the next minor GC starts from a clean state, and V1 before it is one more check of the cycle. (D)
- An explicit `collect` (an embedder call, `$262.gc()`, plain `--gc-stress`) first ends the open cycle, then runs the stop-the-world major GC as built. Reason: a concurrent cycle keeps a value that was overwritten after it was marked, and a WeakRef test must not see that. (D)
- A heap near its limit ends the cycle in one pause, then follows the near-limit path as built (`heap.rs:885-896`). (D)
- The floor: a cycle is concurrent only when the old space is at least 8 MiB (G; the number is tuning). Below it the stop-the-world major GC is short. Concurrent GC-stress sets the floor to 0.

## 5. The sound core

### 5.1 Marker rule (fill of P03:117)

```
 pop(cell):    a helper, while the mutator runs: if class(cell.kind) = HeapThread
                   move the cell to the bailout list; no BLACK, no trace; take the next
 visit(cell):  cell.gc_state = BLACK        (also when it was GREY: a revisit)
               fence(SeqCst)
               read kind, size, slots and the word0 shape id (slots and shape id with Acquire)
               mark each child and the shape cell (fetch_or); push them
```

- BLACK at push time, as built, is not enough: a revisit must set BLACK again before it reads, or a later store finds GREY and does nothing. (D) The push-time store may stay; the visit-time store and fence are the rule. Large arrays: clear a card, fence, scan its range (M: P03:117).
- The class test is at pop, not at push. A helper also pops cells that were never its own child: root targets from the START hand-off, and re-greyed hosts from a tick. The split by class at each hand-off keeps most `HeapThread` cells out of the shared queue; the pop test is the rule. (D; fix B-3)
- The shape id is the one reference in word0. As built it is loaded with Relaxed (M: `crates/ep9_value/src/header.rs:84-86`), and the marker then reads the shape cell's VO bit and kind (M: `crates/ep9_heap/src/trace.rs:715-719`, `:746-766`). With Relaxed, a helper can read a new id and not yet see the new shape cell: `shape_at` gives None, which is a debug assert or a verifier error (`trace.rs:751-754`). So the concurrent marker loads the shape id with Acquire, against the Release store of the slow path. `Word0` gets 2 accessors for this pair; the word0 layout does not change. (D; fix B-2)

### 5.2 Slow path, S2 form (as P03:114; no new semantics)

```
 barrier_slow(host, slot, v):          slot.store(v, Release); fence(SeqCst)
 barrier_slow_shape(host, id):         host.shape_id.store(id, Release); fence(SeqCst)
 then, both:
   LOS host:                dirty the card; if BLACK and marked: GREY, push once
   BLACK and marked:        GREY; push host on the mutator mark stack
   BLACK and not marked:    CAS BLACK -> WHITE; if it is marked now: BLACK again
   WHITE or GREY:           done
```

- The slow function finds "a cycle is open" through the thread-local cage list that `log_store` already reads (M: `crates/ep9_heap/src/remembered.rs:201-240`). The cage entry gains one pointer to the cycle state. Cost with the switch OFF: one load and one branch in the slow path (G; the merge read measures it).
- The fast path does not change, so `BARRIER_VERSION` stays 2 (M: P03:140-141 says slow-path semantics need no new version).
- Why a helper can read a new cell safely (D): the mutator writes word0, then the VO bit, then the E2 fields, and only then publishes the cell with a Release store in the slow path. The helper reads the slot with Acquire. All earlier writes of the mutator are visible to it. A store of a non-cell value is a plain atomic store; the helper sees the old or the new word, and both are valid.
- The mutator's own marking in a cycle (tax slice, bailout list) uses the `fetch_or` form, never the load-and-store form of `layout.rs:220`. (D)

### 5.3 Find 1: the chunk table

A helper calls `mark_start`, which reads `mem.chunk_index` and `mem.chunk(idx)` (M: `trace.rs:533`, `memory.rs:272-277`). The mutator pushes to that `Vec` and changes entries when it takes a page or a large object. That is a data race, and a `Vec` growth moves the buffer under the reader.

Fix (D): a table of fixed length (one `AtomicU32` per 256 KiB chunk of the cage, committed on demand). 0 means "not in use". The mutator publishes an entry with Release before it publishes any cell of that chunk. While a cycle is open the table only gains entries: no page and no large object is freed, because the sweep ends before START and starts again after END. The change is switch-neutral and comes first.

### 5.4 Find 2: marker class per kind

P1 says a marker traces a cell from its own word0 kind and size (M: H21:48). As built, some trace functions also read Rust side data that the mutator changes with no atomics.

Fix (D): each kind in the kind table gets a class.

| Class | Meaning | Who traces it |
|---|---|---|
| `Any` | The trace reads only: word0 kind and flags, size words that never change after allocation, and the cell's own slots over their full size (P8) | Any marker thread |
| `HeapThread` (default) | Anything else | The heap's thread only, while the mutator runs. A helper that pops such a cell moves it to the bailout list (section 5.1) |

- The heap's thread traces the bailout list at each tick and in the fixpoint. (D)
- A kind moves to `Any` by an audit row: who checked, which words the trace reads. First audit set (G): plain objects, elements, contexts, strings, shapes and their tables, PROPS_INDEXED. Left on `HeapThread` first: functions (INFO side data), feedback vectors (weak keys), ordered tables (ephemerons), WeakRef cells.
- A `set_kind` on a live cell must keep size, trace function and class. THIN atomize does (M: H21:51, H21:98), and it is the only `set_kind` call outside tests (M: `crates/ep9_vm/src/string.rs:1001`; H21:100). A debug assert in `set_kind` holds the rule. The same assert goes into each in-place size change of a live cell while a cycle is open (M: H21:70); no such site is known today (G: the audit of step 3 lists them).
- The gate read prints the share of cells that helpers traced and the bailout count by kind. A read with a helper share of 0 is not a pass (the idea of AR B4.6, used for the GC). (D)

## 6. Polls and safepoints

The poll form stays `Cx::budget` as built. S2b work runs only in code that is cold today.

As built, every poll ends in one cold function, `slow::interrupt` (M: `crates/ep9_vm/src/interp/slow/mod.rs:130`). It has 20 call sites, in 3 groups. 4 pass the live top frame and are GC points. 4 are the entry from Rust: they pass the caller's frame, which is null at the outermost entry, and the code rules out a GC point there. 12 pass a null frame pointer; they are Rust loops and builtins. So the GC work cannot sit inside `interrupt`. (M; fix B-1, fix D-1, contract check C-1)

```
 slow::gc_poll(cx, fp)   NEW, cold: r = interrupt(cx, fp); if r != 0 { heap.safepoint() }; r
   <- interrupt_at            T0 JumpLoop                 interp/slow/mod.rs:162
   <- slow::call              T0 call                     interp/slow/call.rs:59
   <- rt_poll, rt_call_any    RuntimeTable poll entries   native.rs:353, :367
   <- each T1 poll entry that the T1 side of the contract lists (C-1a)

 slow::interrupt(cx, fp)   unchanged: no GC work (16 sites)
   <- entry from Rust, before the argument copy; fp = the caller's frame, or null (4):
      call::poll (call.rs:723; its 2 callers :470, :572), native.rs:884, :1159, :1832
   <- Cx::poll_interrupt, fp = null (abi/index.rs:95; 131 call lines in .rs files)
   <- 11 more with fp = null:
      abi/iter.rs:127, abi/typed.rs:562, bound.rs:165, interp/slow/eval.rs:80,
      interp/slow/iter.rs:184, :253, :274, interp/slow/lookup.rs:140,
      property.rs:1279, proxy.rs:1039, regexp.rs:863
```

| Site | GC point today | S2b work |
|---|---|---|
| Allocation slow path, each 4 KiB TLAB step and each new hole (M: `heap.rs:824`; P03:244) | Yes for callers (any allocation can collect) | The main tick: tax slice, cycle start, fixpoint |
| The 4 seat polls above (live top frame) | Yes. The 2 T0 polls can allocate a feedback vector, and their comments say "GC point" (M: `interp/slow/mod.rs:155-165`, `interp/slow/call.rs:58-66`). The 2 table entries get the caller's own frame and publish it (M: `crates/ep9_vm/src/layout.rs:72-77`, `native.rs:343-353`, `:366-368`), and no Value stays in a caller-saved register across a runtime call (M: H38 R2, `:114`) (D for these 2) | `slow::gc_poll` |
| The 4 entry-from-Rust polls (the caller's frame, or null) | No. Each comes before the argument copy: "No GC point before the push: `arg` may read memory that the GC does not scan" (M: `call.rs:474-476`, `:337-338`; `native.rs:837-838`, `:918`). The frame pointer is the caller's, "or null at the outermost entry" (M: `native.rs:891`, `:1839-1840`) | None: plain `interrupt` |
| The 12 Rust polls with a null frame pointer | Not used as one: `Cx::poll_interrupt` has the doc line "Allocates nothing" (M: `abi/index.rs:88-95`); the 11 others pass no frame (D) | None in the first build |
| Before the isolate thread blocks | no hook today (AR C5) | Idle hook: end the open cycle |

- `Heap::safepoint()` is one load of a heap-owned flag when no cycle is open. `gc_poll` runs once per 10,000 budget units. `interrupt` itself never calls the heap. `gc_poll` asserts in debug builds that the frame pointer is not null; its 4 Rust callers always pass the live top frame. No handler byte changes: `interrupt_at` and `slow::call` keep their signatures, so the R-C job reads 0 changed handlers. (D)
- The 4 entry-from-Rust sites (`call.rs:723`, `native.rs:884`, `:1159`, `:1832`) are not in the seat. At these polls the arguments can still be in an embedder slice, which is no root source (M: P03:119) and which CSS does not see when it is heap memory. A fixpoint and END there would start the sweep, and the argument copy would then read a freed cell. An outermost `call_from_rust` also passes a null frame pointer, which the seat's assert does not allow. So these 4 keep plain `interrupt`, as the 12 null-frame polls do. (M for the code rule, D for the result; fix D-1)
- Cost of this rule (D): the entry poll resets the budget, so a Rust-driven loop of short callees (a builtin that calls a small function for each element) can run through many budget periods and reach no seat. If it allocates, it ticks at its allocations. If it does not, memory does not grow and only the sweep is late, as for a long builtin; `GcStats` "max delay of a wanted fixpoint" shows it. A later form, if that number is high: a seat call after the frame push, where the frame holds the arguments (G).
- The build step gives each of the 4 seat sites one audit line (what holds the Values at the poll). (D)
- A test holds the split: with a cycle open, a builtin loop that polls through a budget period runs 0 GC steps (a debug counter), a `call_from_rust` with `budget <= 0` runs 0 before the frame push, and a `JumpLoop` poll runs 1 (`s2b-v-tests.md` U22).
- S2b never writes `Cx::budget`. The sampled windows and the T1 fact snapshot rule (H38 R11, R15: `docs/adr/H38-baseline-tier-t1.md:123`, `:127`) keep their inputs. (D)
- No interrupt bit: a bit cannot bring a poll forward, because the word is read only in the slow path (M: `interp/slow/mod.rs:130-150`). The worst wait for a fixpoint in a JS loop that does not allocate is one budget period, when each poll of the loop is a seat poll. A poll that is not a seat (an entry from Rust, a builtin poll) also resets the budget, so a loop that mixes the two kinds can wait longer. Memory does not grow in such a loop, so the wait only delays the sweep. (D)
- Null-frame polls: P03:151 lists "long builtins". The first build runs no GC work there. Reason: the builtin poll is documented as "Allocates nothing", so builtin code may hold state across it that a GC point would break (for example an open E2 region). The 11 other null-frame sites get the same rule until each has an audit line. A long builtin that allocates still ticks at its allocations. `GcStats` gets "max delay of a wanted fixpoint". If a builtin shows up there, it gets a GC poll by a new `Cx` method (an H20 part-2 append). (D)
- A seat poll is a GC point, and P03:136 already says that a poll ends an E2 region. The E2 check gets the S2 form: an `init` store into a marked host while a cycle is open is an error (M for the S1 form: `crates/ep9_vm/src/object.rs:374-385`, `crates/ep9_heap/src/verify.rs:627-700`). (D)
- Idle hook: `Isolate::before_block()` (name G). The event loop and `Atomics.wait` call it before a block. It ends the open cycle. It is not needed for soundness: without it garbage stays until the thread wakes. It is an H40 hook-list append (M: H40:27-28, :49; H40 is Draft).

## 7. Scheduler

A space-driven form with a time cap (D). It is deterministic, so the STEP stress mode can replay it.

```
 H  = headroom = max(4 MiB, 0.5 x live bytes after the last major GC)      (G, tuning)
 f  = bytes allocated since START / H                                     (0 .. 1)
 at each tick (4 KiB allocated):
     f < 0.25          no tax: the helpers work alone
     0.25 <= f < 1     tax = 4 KiB x 8 x f bytes of marking by the mutator, at most 0.5 ms
     f >= 1            end the cycle now, with the world stopped (the S2a parallel mark)
 fixpoint is tried when: helpers dry and queue empty, or f >= 1, or an explicit collect
 a fixpoint that finds more than 256 KiB of new mark work and f < 1 goes back to MARK
```

- The start point is the major trigger as built (`heap.rs:874-883`). So with the switch ON the heap can grow by H more than today before the sweep. This is a memory cost, read in the ON flip A/B. (D)
- All numbers are tuning. They live in one `const` block and in an H11 note "S2b tuning", outside any frozen part. (D)
- Prior art for the form (headroom fullness sets the mutator share; a short period): a production engine's concurrent collector. The numbers there are 1.5 x for headroom and 2 ms for the period; see `S/m2/m16/fwd/w8/s2bd/notes.md`. (M in the clone, G as a fit for ep9)
- `GcStats` (append): concurrent cycles, cycles ended by full headroom, cells traced by helpers and by the mutator, bailout cells by kind, re-grey count, fixpoint rounds, start and fixpoint pause times, max delay of a wanted fixpoint.

## 8. The H21 protocol as S2b builds it

| Rule (M: H21:46-55) | S2b build (D) | Check |
|---|---|---|
| P1 self-describing cells | Class `Any` is exactly "P1 holds for this kind". Other kinds go to the heap's thread | Audit rows; V2; TSan |
| P2 word0 is four atomics | Mutator: shape id with Release in the slow path, flags. Marker: writes gc_state only; loads the shape id with Acquire (section 5.1). All accessors are Relaxed today (`crates/ep9_value/src/header.rs:83-121`); the pair gets a Release store and an Acquire load | loom L5: the marker sees the new shape cell's kind |
| P3 storage first, shape last, each through the barrier | `set_shape` already tests `host.gc_state <= threshold` (`barrier.rs:167`). The install site `crates/ep9_vm/src/shape.rs:1458` calls it; `:2288` calls its keep-call wrapper (`interp/keepcall.rs:415`), which ends in the same barrier | loom L7 (both store orders, H21:69); control "shape store without the barrier" makes V2 fail |
| P4 `notify_layout_change` (H21-Q1) | First form: with no cycle open, one flag test. With a cycle open, it ends the cycle (fixpoint and END in one pause), then returns. This is the fallback that P4 allows. 0 callers today | Unit test U13; loom L8 (H21:70); the debug assert in `set_kind` and in each size change |
| P5 size never shrinks | No S2b code. The full-size trace relies on it | V2 |
| P6 weak transition children | Weak slots are cleared only in END, after the last fixpoint | Control "weak slots cleared before the fixpoint" makes V3 fail |
| P7 compile threads read snapshots; emitted code makes only P3 transitions | T1 compiles on the isolate thread (H38 D6, `:54`). Helpers never read code. See the contract file | Forced-baseline gate |
| P8 full-size trace of shapes and tables | Part of the `Any` audit of the shape kinds. An append writes the entry, then the count with Release | loom L9 (H21:72); V2; TSan |

H21-Q2 (does a tier emit an in-place layout change) stays "No". H21-Q4: 9 small loom models (2 or 3 threads each), listed in `s2b-v-tests.md`. L7, L8 and L9 are the 3 models that the H21 Rules rows name (M: H21:69, :70, :72). The TSan hours are spread over nightly runs.

A handshake or a per-visit state in gc_state is the later form of P4, if a hot in-place change appears (M: H21:98, :107). The first form costs a pause per call, so it is right only while the call count is 0. In the first form no visit can come after the call returns, because the cycle has ended; so "a later visit skips the cell" (H21:70) holds with no skip code.

Finalization needs no new rule (D; fix B-4). The TARGET and TOKEN slots of a WEAK_CELL are weak slots, and the weak source sets `pending` after marking (M: `crates/ep9_vm/src/weakref.rs:23-28`, `:33-37`, `:136-155`). In S2b both run only in END, after the last fixpoint. WEAK_CELL stays class `HeapThread`. The cleanup hook runs outside any GC (M: `weakref.rs:37-40`), so it can run while a cycle is open; its stores are barriered. Test U21 proves it.

## 9. The heap switch

```
 HeapConfig::concurrent_mark: Option<bool>      None = the process default
 process default = env EP9_GC_CONCURRENT ("1" = ON; unset or other = OFF), read once
 CLI: ep9 --gc-concurrent[=on|off], ep9rt the same; the test262 runner and REPRL pass the env
 effective ON only if: generational heap, and (helpers() > 0, or the STEP stress mode)
```

- `HeapConfig` is not part of the frozen H20 core (M: `docs/adr/H20-builtin-abi.md:88-89`), and its users build it with `..Default::default()` (M: for example `crates/ep9_cli/src/run.rs:144-156`). A new field is an append.
- `EP9_GC_HELPERS=0` forces OFF, except under the STEP stress mode, which no speed job sets. So the instruction floors of the speed jobs keep their meaning. (D)
- Miri and loom: `helpers()` is 0 there (M: `crates/ep9_heap/src/parallel.rs:114`), so the default is OFF and FREE does not run. The STEP stress mode needs no helper thread: the heap's thread plays the helper steps. So STEP opens cycles under Miri too, on heap tests that give their roots as words (CSS is not built under Miri, M: `crates/ep9_heap/src/css.rs:16`). A FREE test in the heap crate sets the helper count with the tests-only control, as the S2a tests do (M: `parallel.rs:109-113`). (D; fix B-6)
- The switch is a test and tuning control, as `EP9_GC_HELPERS` is. It is not a public API promise (owner call OC-3).

| State | What runs | What is tested |
|---|---|---|
| OFF (default) | S2a as built. New cost: the atomic chunk table, one branch in the slow path, one flag load in the cold poll | All CI as today. R-C: 0 changed handlers. Instruction floors. GC count equal to the base on BENCH-SET. V2 and V3 run after stop-the-world major GCs under `verify_after_gc` |
| ON | The cycle of section 4 | Unit tests, loom, TSan job, V2 and V3 after each cycle, concurrent GC-stress (STEP and FREE), the 13 controls, V1 before each minor GC. Later: the same under `--force-tier=baseline` |

The default flip to ON is not part of this design. It is the class E act of DL FWD-MERGE.

## 10. Verifiers and negative controls (detail in `s2b-v-tests.md`)

- **V2, closure**, in the END pause before the weak step. For each marked cell: every strong edge and the word0 shape point to a marked, live cell. Every root points to a marked cell. No cell is GREY. The mutator mark stack, the shared queue and the bailout list are empty. No marked large array has a dirty card. For each ephemeron: key marked means value marked. No helper traced a `HeapThread` cell while the mutator ran.
- **V3, independent re-mark**, in the same pause. One thread marks from the roots into a shadow set. It reads no mark bit, no gc_state, no card, no log and no stack of the cycle. Check: shadow is a subset of marked. Check: no weak slot was cleared whose target is in the shadow set. Report: marked minus shadow, as a count of floating garbage.
- **Controls.** The 5 of P03:200 in their S2 forms, plus 8 for S2b. "Old-only filter" is the filter that reads the OLD value of the slot, as the S1 control does (M: `crates/ep9_heap/src/tests/v1.rs:16`, `:90-95`; H11:118). Each one must make V2, V3 or a loom model fail in a named test. They run on every PR that touches the barrier, the cycle or a verifier.
- **Concurrent GC-stress.** STEP: helpers run only inside a mutator tick, on a seeded schedule; one thread at a time, so a failure replays from its seed. FREE: real threads with seeded yields, for TSan and for the nightly test262 and v8-v7 runs.

## 11. Gates, merge classes, ledger

```
 E-1  V2/V3 on the STW major GC + chunk table + marker class     switch-neutral   1 gate read
 E-2  cycle + S2 slow form + safepoint + switch (OFF) + stats     default OFF      1 gate read
 E-3  scheduler tuning + idle hook + stress fixes                default OFF      1 gate read
 ---- T0 read: test262 + v8-v7, concurrent GC-stress, V2/V3 = 0 failures (switch ON in the job)
 ---- after T1 S6 + first inline allocator: the same under --force-tier=baseline = the P03:151 gate
 ON   the flip: own A/B (off / on) + own GR-n, after the M5a read and the M3 exit read
```

- Each `ep9_heap` merge is class E: one merge, one gate read, never in a batch (M: DL:7029). So the build is cut into 3 merges, not many small ones. (D)
- Append ledger of AR B10: S2b adds 0 rows. No RuntimeTable entry, no FunctionInfo field, no ExecOptions field, no slot kind, no H13 index, no version number. The barrier and allocation entries that T1 needs are T1's rows. (D)
- Later appends, each with its own row when it comes: the idle hook (H40 list), a builtin GC poll (`Cx` method), `GcStats` fields, the CLI flag.
- The forced-baseline read prints the helper share of traced cells and records the T1 share of executed code (AR B4.6). The gate legs run the plain build; the T1 share of a gate leg comes from a `tier-stats` report build of the same commit and input. One floor for the T1 share, in the words of the contract: a run with a T1 share near 0 is not a read. The number is the floor that the T1 share-report ticket sets (T1 design section 10); the gate row names it, and a gate row without it is not a read. "Above 0" is not the test: it passes a run with very little T1 code. The helper share must be above 0 in each program. (fix C-4; T1 check 2 N-6)

## 12. What code changes first

| Step | Change | Files | Tests | Merge |
|---|---|---|---|---|
| 1 | V2 and V3 as code, run after the stop-the-world major GC under `verify_after_gc`. Control scaffold (`cycle_controls`, tests only), with the 2 controls that have a stop-the-world form: skip one root source, drop 1 in N child pushes | `crates/ep9_heap/src/verify.rs`, `heap.rs`, `trace.rs` (a shadow-set mode), new `src/tests/v2v3.rs` | V2 and V3 clean on the heap tests and on the GC-stress prefixes; each control fails its verifier | E-1 |
| 2 | Atomic chunk table | `crates/ep9_heap/src/memory.rs`, `trace.rs` (`mark_start`, `find_cell`), `heap.rs` | Heap tests; CSS tests; loom "chunk publish"; instruction floors with `EP9_GC_HELPERS=0` | E-1 |
| 3 | Marker class in the kind table, default `HeapThread`; the audit rows for the first `Any` set; the debug assert in `set_kind` and in each in-place size change (H21:70) | `crates/ep9_heap/src/trace.rs`, kind registration in `crates/ep9_vm/src` (`object.rs`, `shape.rs`, `string.rs`, `feedback.rs`, `ordered_table.rs`, `weakref.rs`) | Unit test per class; the pause marker ignores the class, so no behaviour change yet | E-1 |
| 4 | The cycle: `CycleShared`, phases, the pool job that gives way, `collect_scanning` split in 3 parts, `Heap::safepoint`, the seat `slow::gc_poll`, the tick in `alloc_slow`, the S2 slow forms, visit-time BLACK and fence, the class test at pop, the Acquire load of the shape id, the switch | new `crates/ep9_heap/src/concurrent.rs`; `heap.rs`, `barrier.rs`, `remembered.rs`, `trace.rs`, `parallel.rs`; `crates/ep9_value/src/header.rs` (2 accessors); `crates/ep9_vm/src/interp/slow/mod.rs` (`gc_poll`, and its caller `interrupt_at`) and its 3 other callers in `interp/slow/call.rs` and `native.rs` (`rt_poll`, `rt_call_any`); `crates/ep9_cli/src/args.rs`, `run.rs`, `reprl.rs`; `tools/test262` | Unit tests of each phase; the 9 loom models; STEP stress with V2 and V3; all 13 controls; U22 (no GC step at a null-frame poll or at an entry-from-Rust poll); OFF: R-C 0 handlers, GC counts equal | E-2 |
| 5 | Scheduler, `GcStats` fields, explicit-collect rule, near-limit rule | `concurrent.rs`, `heap.rs` | Seeded scheduler tests; a WeakRef test and the finalization test U21 with an open cycle; pause print on Splay | E-2 |
| 6 | CI: a TSan job (FREE stress, heap tests and a test262 subset); nightly test262 and v8-v7 under concurrent GC-stress on T0; the controls per PR | `.github/workflows/ci.yml`, `tools/xtask`, `scripts` | The jobs themselves; a watcher self-test | E-2 or E-3 |
| 7 | Idle hook and tuning from the first reads | `crates/ep9_vm/src/isolate.rs`, the runtime loop, `Atomics.wait` | A test with a parked isolate and an open cycle | E-3 |
| 8 | After T1 S6 and the inline allocator: the forced-baseline read, with the T1 control "drop the barrier call of one emitted store" | T1 lane files; the gate job | V2 fails with the control; 0 failures without it | gate read |

Order reason (D): step 1 gives the judge before the thing it judges. Steps 2 and 3 remove the two data races with no behaviour change, so their read is a pure cost read. Step 4 is then the only step that adds a new interleaving.

## 13. ADR fills and the G8 count (list in `s2b-adr-fill.md`)

- All S2b text lands as fills in parts that are not frozen yet: H11 "slow paths" (freezes at the S2b gate, M: H11:130), H21 "Build" (freezes at M7 start, M: H21:62), P03 section 4 and 7 notes, H40 (Draft).
- The marker class text goes into the H21-Q1 fill (Build part), not into the P1-P8 table: that table is the Design part and is Frozen (M: H21:61). The chunk-table rule goes into the H11 "slow paths" fill and a P03 note, so H09 (Frozen) gets no row. The H10 as-built note is a docs-only clarify in its own PR after E-2, because a clarify PR changes no code (M: `docs/adr/README.md:74`). (fix B-5)
- Two fills touch a frozen ADR through an open question, which is the normal fill path: H21-Q1 and H21-Q4 (Build part), and H23-Q7 "Are polls GC safepoints?" (M: `docs/adr/H23-limits-and-failure-policy.md:108`).
- One doc and code difference becomes a note: P03:118 "marks cleared by epoch" against the loop as built.
- **G8 count: 0 expected.** With the 3 placements above, the high reading is +2: a reviewer reads the marker class as a change of P1 or P4 (H21 Design, Frozen), or reads the H23-Q7 fill as a change of a frozen rule. A kind in dispute counts as a rewrite (M: DL:7032, reason cell). So the cycle that lands the ADR rows needs a cap row with an S2B line of 0 / +2 before the first spend.

## 14. Owner calls

These are not decided here. The design follows the current call in each row.

| ID | Question | Current call (design follows it) | Options and costs |
|---|---|---|---|
| OC-1 | Does "S2b functional before M7" need the default ON, or only the verifier gate with the switch ON in the job? | Default OFF; the M5b read runs with S2b ON (plan sec 3.2 L8; DL:7029) | (a) Keep: no speed or memory risk on the main line; the default path stays S2a until the flip. (b) ON at M5 exit: one more A/B and GR-n before M5 closes; G (est.) 1 to 2 weeks of tuning on the L8 lane. (c) OFF until M8: lowest risk, but the pause gate of M8 is then read on code with little field time |
| OC-2 | How much extra memory may a concurrent cycle use? | No call yet. Design default H = 0.5 x live, floor 4 MiB (G) | 0.25 x: less memory, more cycles end with the world stopped (longer pauses). 0.5 x: middle. 1.0 x: shortest pauses, up to 2 x live before the sweep. Read in the ON flip A/B (RSS columns) |
| OC-3 | Is the switch a public embedder option? | No: a `HeapConfig` field, an env and a CLI test flag | Public (an `IsolateConfig` field or a documented flag): H20 core is frozen, so it costs an ADR row with a G8 count, and a promise to keep it |
| OC-4 | If T1 S6 or the inline allocator slips, does the S2b gate wait? | Wait (AR A3) | (a) Wait: M5 exit moves with T1. (b) Read the gate on T1 S5 code: a weaker read (no inline allocation, few emitted stores); it needs a row that changes the gate line of P03:151 |
| OC-5 | How many cores may the GC use while JS runs? | No call yet. Design default 2 markers (G) | 1: least CPU, longest cycles, more full-headroom pauses. 2: middle. up to 4: shortest cycles; a visible CPU cost for embedders that count cores |

## 15. Risks and open points

| # | Risk or open point | Mark | Held by |
|---|---|---|---|
| 1 | The `Any` audit is wrong for a kind: a helper reads a word that the mutator changes | D | TSan FREE stress; default class `HeapThread`; one audit row per kind |
| 2 | Too many cells on the bailout list: marking is mostly on the mutator, pauses grow | G | The gate print by kind; move kinds to `Any` in order of count; functions first |
| 3 | The start pause is long on a large heap (mark clear loop, wait for the sweep) | G | Pause print from step 5; the epoch form of P03:118 as the fix |
| 4 | loom may not model a SeqCst fence as the code needs | G | The existing barrier model test (`crates/ep9_heap/src/tests/model.rs`) as the second form |
| 5 | TSan cannot see emitted code (M: P03:155) | M | V2 and V3 under forced baseline; the T1 control of step 8 |
| 6 | L8 is the long pole (AR B11) and the gate waits for T1 S6 | M | Steps 1 to 7 need no T1 code; the T0 read comes first |
| 7 | A class E merge slot is taken by another lane (2 slots a week, DL:7029) | M | Only 3 merges; E-1 is ready first |
| 8 | Open: is a test-only PR (step 1 alone) class H0? | D | The lane that keeps the ledger (L2) decides; this design does not depend on it |
| 9 | Open: the exact tuning numbers (floor, H, tax, slice) | G | The ON flip A/B; they are outside the frozen parts |
| 10 | Open: which builtins need a GC poll | G | The `GcStats` delay reading after the T0 read |
