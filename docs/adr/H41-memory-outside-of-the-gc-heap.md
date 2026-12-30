# H41: Engine memory outside of the GC heap

<!-- Draft of 2026-12-27 by the lane mem-pool, from the plan of the lane family "mem" (6 lanes). All numbers are measured. -->

| Field | Value |
|---|---|
| Status | Accepted (2026-12-28; lane mem-units, M6-ORCH-3576: the tables of a unit are in `Kept`; the review record is below). Was: Draft (2026-12-27; lane mem-pool: the crate, the pool, the parser arenas. 2026-12-28; lane mem-regexp: the compile of a RegExp; lane mem-text: a long JSON text) |
| Fix by | Met on 2026-12-28: the tables of a unit live in `Kept` blocks (lane mem-units) |
| Freeze point | Decision 1 and the Rules, but for the last row: M4 exit. The sizes, the limits and the ways back are tuning and have none |
| Origin | The owner's order of 2026-12-27: an allocator of our own around the allocator API of Rust, not tuning for glibc or Windows |
| Crates | `ep9_mem` (new); users: `ep9_bytecode`, `ep9_frontend`, `ep9_heap`, `ep9_vm`, `ep9_rx1`. `ep9_platform` keeps reserve and commit (H28) |
| Owner (plan role) | GC lead, with the front end lead for the arenas of a compile |
| Validated by | The table under Evidence; the model test and Miri of `ep9_mem`; dep-guards 38 |
| Plan sources | [02 §6 H28](../plan/02-architecture.md), [08 §2](../plan/08-repo.md), [H40](H40-runtime-host-contract.md) HH-15 |

## Context

- A compile, a RegExp compile, a JSON text and the tables of a unit take memory outside of the GC heap (H7 has the heap). They took it
  from malloc. For blocks of megabytes each system does something else: glibc maps and unmaps them, so each compile pays for each page
  again; Windows frees them slowly. The answer so far was one special case per place (`mallopt`, kept buffers, own ranges).
- Rust 1.100 has `core::alloc::Allocator` on stable for `Vec` and `Box`. So the type of a `Vec` can say where its memory comes from.
- Depends on H28 (the calls to the system) and H22 (isolates). H23 (limits) does not change.

## Decision

1. **One crate, `ep9_mem`.** It has the only `unsafe` code of this decision. A call site picks one of six kinds by the type of its
   `Vec`, `Box` or `Pages` mapping; everything else stays on the global allocator of the process.

   | Type | For | Bytes | `Send` / `Sync` |
   |---|---|---|---|
   | `Blocks`, `HugeBlocks` | one large table, the chunks of a parser arena; below 64 KiB: the global allocator | 0 | yes / yes |
   | `ParseBlocks`, `HugeParseBlocks` | as above without `Limits::max_bytes` (exempt pool blocks via `take_if_unbounded`; host below 64 KiB / 256 KiB) | 0 | yes / yes |
   | `&Arena` | all memory of one job, freed as one | 8 | no / no |
   | `Kept` | data that dies with its unit or its isolate, never scratch data | 0 | yes / yes |
   | `Room` | one buffer that grows to an unknown size with no copy | 48 | yes / no |
   | `Text` | a text of unknown length: up to 64 KiB the global allocator, then a `Room` of its own (row 8) | 0 | yes / yes |
   | `Pages` | fixed-size zeroed VM mappings (`VmStack`, `StubCache`) recycled across isolates | <= 64 | yes / no |

2. **One pool of blocks for the process**, over `ep9_platform::Reservation`, with one lock:

   ```text
    small side   64 KiB x 2^k, below 2 MiB; never huge pages
    big side     2 MiB x 2^k, up to 64 MiB; huge pages only for a caller that asks (HugeBlocks)
    larger       a range of its own; room to grow in place to 4 times its size; goes back at the free

         take                      free                     (1) above the keep limit
      cold ------> in use ------------------> warm ------>  (2) a request above the keep limit
       ^             ^                         |            (3) idle time   (4) not used between two GCs in a row
       |             +------------ take -------+            (5) a host calls trim
       +---------------------------------------------------------+
   ```

   Regions are 1 GiB of addresses, at most 64; when none is left the global allocator answers. Where Linux has huge pages "always", each
   block of the big side can have them, so the last one goes back as a whole. If the pool has no memory for a shrink, the block stays.
3. **The keep limit is 32 MiB** of free blocks with their pages, for the whole process. A block above the limit never stays. A request
   above the limit first sends all warm blocks back: none of them can serve it, so beside it they would only raise the peak. With 16 MiB
   the blocks for many texts of 256 to 510 KB, each of another size, do not all stay: a program that compiles them took 7 to 13% more
   time than with malloc. With 8 MiB the same holds for a text of 200 to 600 KB again and again. After 5 s with no work a process holds
   what it holds with malloc (at most 5 MB more, macOS; Evidence).
4. **The parser arenas of the front end take their chunks from the pool** (`buffers.rs`, `arena`). A text of 64 KiB or more has an
   arena of its own, so the small arena that a thread keeps stays small. From 512 KiB on that arena asks for huge pages. A parse has no
   error for "no memory": the parser ends the process then, and JS picks the size of its text. So `Limits::max_bytes` does not hold for
   these chunks: above it they are blocks of the global allocator, `Stats::in_use` shows them, and they do not count for the limit.
5. **Who gives memory back:** `Isolate::trim_idle` (the event loop calls it after 1 s with no work) empties the pool; the end of each GC, minor
   or major, gives back what nobody took since the GC before (of any isolate). So free blocks do not lie beside a heap that grows. When
   nothing is free this only takes the lock once. There is no thread for it. `Isolate::idle_trim_due` says yes for the pool only if
   the isolate worked since its last trim, so an idle isolate does not wake up for the blocks that other isolates free. After such
   an answer the next `trim_idle` leaves the heap alone, unless the heap is due by then (H20:113: else the call is a full GC).
6. **What a host sees and sets** (H40, HH-15): `ep9_mem::{stats, limits, set_limits, trim}` and `Isolate::off_heap_bytes`. A host with a good
   allocator of its own sets `Source::Host`: each block is then one block of its allocator and nothing is kept here (but a room is no block:
   row 8 does not ask for the source).
7. **The parse and the compile of a RegExp take one `Arena` per thread** (`ep9_rx1`, `memory.rs`). It is empty after each job, and its first
   64 KiB stay with the thread. A `Regex` keeps its source and its program in blocks of their exact size, not its tree: the first exec of
   each subject form parses the source again, as V8 does. A new chunk of an arena has a quarter of the bytes in use, 64 KiB to 1 MiB, and a
   block above 4 KiB is a block of its own, so a list that grows leaves no old copies behind. The arena uses `Arena::no_host_limit`: its
   kept first 64 KiB chunk and any block allocated while `max_bytes` is set (or if lowered mid-compile) come from the global allocator
   (`Outside::NoLimit`: `Stats::in_use` shows them, and they do not count for `max_bytes`), because JS picks the size of a pattern and a
   compile has no error for "no memory".
8. **A long text of unknown length has the type `Text`** (`room.rs`; the texts of `JSON.stringify` and the results of `replace`). It moves
   once, at 64 KiB, from the global allocator into a room, and grows there with no copy. A one-byte text becomes a two-byte one at its place.

   ```text
    range  | room, 1 page | text ...                      | addresses only, up to 2 GiB
           |<-- 512 KiB of small pages -->|<-- huge pages, where the system has them
   ```

   - **No room** for a host that has set `Limits::max_bytes`, when 128 rooms are in use, and without addresses or memory. Then a long text too is a
     block of the global allocator, which does not count for the limit. So the length of a text, and the number of texts that a script opens inside
     of each other (25,000 fit on the stack), end the process in no new place. A room is up to 4 mappings, and Linux allows a process 65,530.
   - **What stays:** an isolate keeps the buffer of its last text up to 16 MiB, a thread one room with at most 16 MiB of its pages (plus the
     512 KiB small-page prefix where Linux rounds to whole 2 MiB huge pages). A GC of any kind drops each of the two when no text since the GC
     before needed a quarter of it.
   - **A text starts with nothing but such a buffer.** The size of the last two texts as a first size (the plan had it, from JSC) gave no time once a
     long text was copied only once. And each of the open texts took it: 2,500 of them inside of each other ended the process on Windows.
   - **A large buffer that long strings are copied into and out of starts 16 bytes into a page** (4 KiB, or 16 KiB on macOS arm64), as a large
     block of glibc does. 64 bytes made one string of 100 KB 10 to 19% slower on two Xeons, and 100 KB of objects 4 to 7% on four x86-64
     processors; 4,112 bytes on macOS arm64 made one string of 100 KB 1.86 to 2.05 times as long (fixed with 16,400).
9. **`Kept`: slabs for the tables of a unit** (`kept.rs`). Each thread has one slab and moves a cursor in it: no lock, no size classes, no
   free lists. A freed block is used again only if it was the newest one, or with all of its slab. That fits data that dies together.

   ```text
    slab   |head| a | b | c |> free        <|  long l  |head| d | ...      a head at each 64 KiB names the slab
                              ^cursor       ^end
    allocate   move the cursor of the thread
    free       any thread: address rounded down to 64 KiB = head -> slab; live bytes -= size (1 atomic step)
    the slab   goes back to the pool when nothing in it is in use and its thread has left it (full, trim, end of the thread)
   ```

   - A slab has 64 KiB while the slabs of its thread have less than 1 MiB, then 2 MiB with huge pages. It counts the slabs that are there, not all
     that ever were: with that a loop of 1,000 isolates took 37 MB in place of 17.
   - A block above 512 KiB is a block of the pool of its own; with small slabs one above 16 KiB is.
   - In `Kept` are: the tables of a `CompiledUnit` (H02), and of the loaded unit the `FunctionInfo`s, the slots, the scope records and the
     feedback roots. The text of a unit, its records of modules, the line table and the atoms are not.
   - A unit has no error for "no memory", so `Limits::max_bytes` does not hold here either: slabs and standalone tables come from the pool
     as exempt and never count against `max_bytes`, also when a host lowers the limit while units are live or a table grows in place. The
     limit of the GC heap (H23) sees the tables no more than before. With `Source::Host`, `Kept` detaches held slabs, allocates individual
     host blocks and retains no slabs on live threads.
   - Dead slabs and standalone pool blocks left by thread teardown or lock contention go onto lock-free retired stacks guarded by a
     `retiring` quiescence counter (never blocking on the pool lock during Windows `ExitProcess`, and never recycling an address while a
     producer holds its pointer) and return to the pool on the next ordinary slab allocation, `stats`, `set_limits` or `trim`. Drop-only
     threads publish frees directly; `trim_bytes` includes the caller's empty slab and retired bytes; an empty 2 MiB slab drops back to
     64 KiB on rollover.
10. **The tables of a compile** (`buffers.rs`, `scope/**`, `bytecodegen/**`, `recognize/{skeleton,names,mod,ahead}.rs`,
   `ep9_bytecode/{builder,intern}.rs`).
   - **Compile arena (`COMPILE_ARENA`).** Each compile thread keeps one `Arena::no_host_limit` (`buffers::with_compile_arena`) for short-lived
     scratch of the scope pass and bytecode generation (`AVec`/`AMap`: `private_ids`, `private_skips`, `heritage_walks`, `eval_sites`,
     `heritage_of`, `Conflicts`, `FnGen::{jobs, control}`, `ObjectNames`, boilerplate and template scratch). After each job `Arena::reset`
     (inline fast path when only the first 64 KiB chunk is live) returns all extra chunks and large blocks to the pool; the kept 64 KiB
     first chunk lives on the host allocator (`ParseBlocks::free_host` frees it lock-free on drop).
   - **Megabyte compile tables (`HugeParseBlocks`, `MIN_BLOCK = 256 KiB`).** The large growable tables of recognition, scope analysis and
     bytecode building (`ScopeAnalysis` tables, `Names::Tables`, `Facts::functions`, `skeleton` buffer above 256 KiB and `Cuts`, `StringPool`,
     `IdMap`, `BuilderScratch` tables, `Record::{events, labels}`, `Work::{handler_top, ranges}`, `UnitTables::needs_hole`) use
     `Vec<T, HugeParseBlocks>`. Below 256 KiB they stay on the global allocator so TLS scratch stays warm without pinning pool blocks; from
     256 KiB to 1 MiB they use small pool pages; from 2 MiB on huge pages. Pool-backed buffers (`>= 256 KiB`) return to the pool via
     `release_pool` at unit end (`Scratch::give_back` releases per-function buffers before `UnitBuilder::finish` so `Kept` works in their
     warm pages), and oversized host-backed scratch (`>= 64 KiB`) drops via `release_host` / `Known::release_large`. Speculative
     pre-reservations are capped and fallible (`try_reserve` / `pvec_reserve`), and `Names::new` sizes the helper's name table by its slice
     instead of the whole file.
   - **Host limits.** A compile has no error for "no memory", so `ParseBlocks` and `HugeParseBlocks` admit blocks via
     `Pool::take_if_unbounded` (checking `Limits::max_bytes == usize::MAX` atomically under the pool lock) as lifetime-exempt
     (`no_limit = true`), matching `Kept`: lowering `max_bytes` mid-compile never blocks budgeted callers or aborts a compile, already-live
     pool slots grow in place, and new allocations or cross-class grows while `max_bytes` is finite fall back to the host
     (`Outside::NoLimit`). `Pool::free` and `Pool::owns` fast-path lock-free via `has_own()` for host pointers when no own ranges are live.
   - **Front-end heap helpers (`buffers.rs`).** `make_room` skips texts at or above 256 KiB (whose megabyte tables now live in `ep9_mem`,
     preventing glibc's mmap threshold from climbing and trapping peak/idle memory) and byte-budgets smaller jobs up to `STEP` (120 KiB),
     dropping `many small evals` `mprotect` calls from 442 to 166. `long_room` stays for 64 to 256 KiB eval texts: removing it regressed
     `evals of 100 KB` by 3.0 to 3.9% and `octane-code-load` First to 1.036 on arm64 (above the 1.02 Stop 1 line), because `< 256 KiB`
     compile scratch and VM/text allocations remain on glibc's heap.
11. **Zeroed VM mappings across sequential isolates (`Pages`, `crates/ep9_mem/src/pages.rs`, lane `isolates-in-turn` #354, M6-ORCH-3617).**
    Fixed-size zeroed mappings (`VmStack` 8 MiB with a 256 KiB `MADV_NOHUGEPAGE` prefix on Linux; `StubCache` `EntriesRef` and `LeanRef`
    192 KiB each) recycle through a small process-wide cache (`MAX_CACHED = 8`, inline fixed storage, nonblocking `try_lock` on drop so
    Windows `ExitProcess` TLS teardown never deadlocks).
    - **Accounting (H41 / H40 HH-15).** Warm cached `Pages` count toward `Stats::free_warm`, `trim_bytes()`, `Limits::keep_bytes`,
      `Limits::max_bytes` (budgeting `pool.warm + pages.warm <= keep_bytes.min(max_bytes)`), `trim(keep)`, and `trim_unused()`, and `Pages`
      virtual reservations count in `Stats::reserved`. **Live** `Pages` mappings (`VmStack` and `StubCache` of active isolates) stay outside
      `Stats::in_use` and `Limits::max_bytes` (matching prior `Reservation` / `alloc_zeroed`, since `Isolate::new` has no recoverable OOM
      path for stack/stub-cache memory).
    - **Safety and isolation.** Each mapping has a single owner at a time, only dirty pages are zeroed before returning to the cache
      (dropping `Pages` without `recycle_*` frees immediately, fail-closed); ordinary debug builds bypass recycling via `CACHE.checks`
      (`cfg!(debug_assertions)` in `pages.rs`, while still using OS reservations), Miri and `ep9_mem/check` set `ALONE = true` (`lib.rs`,
      bypassing recycling and using the global allocator), and `Source::Host` bypasses recycling so freed mappings unmap/deallocate immediately.

## Rules

| Rule | Check | From |
|---|---|---|
| No method of an allocator panics, unwinds or runs a GC. No memory is an `Err`; `Vec::push` then ends the process, as with malloc | `ep9_mem` tests (sizes of 2^26 to 2^62 against malloc, a system that gives nothing); reviews | the crate |
| A size that JS controls goes through `try_reserve` and gives the error of its caller | the test of each caller (the job queue) | each lane |
| A long text has no error for "no memory", as before: it takes a block of the global allocator where it gets no room | `the_process` in `crates/ep9_mem/tests/text.rs` (128 rooms, a limit of the host, no addresses) | mem-text |
| An open text has no memory that it did not need, but for the buffer that an isolate or a thread kept | `the_buffer_of_a_very_long_text_goes_to_the_thread` in `ep9_vm`; the program `json/texts_in_texts.js` | mem-text |
| No library crate sets a global allocator | dep-guards 38 | the crate |
| No library crate sets an option of malloc | review; the one call that is left (`mallopt` at the first Worker) goes with the lane mem-vm | mem-vm |
| `Kept` holds only what dies with its unit or its isolate | review; `crates/ep9_cli/tests/unit_memory.rs`: after 4 threads with isolates in turn nothing is in use | mem-units |
| The owner of memory reports it to the GC, never an allocator | review | the crate |
| `Limits::max_bytes` ends no parse: what is above it comes from the global allocator | `crates/ep9_frontend/tests/pool.rs` (limits of 0 and 3 MiB), `the_maximum` in `ep9_mem` | mem-pool |
| `Limits::max_bytes` ends no compile of a RegExp, even if lowered mid-compile, and idle RegExp arenas consume none of that budget | `crates/ep9_rx1/tests/limit.rs`, `crates/ep9_mem/tests/no_host_limit.rs` | mem-regexp |
| `Limits::max_bytes` ends no JS compile (`ParseBlocks`, `HugeParseBlocks`, `COMPILE_ARENA`), speculative pre-reservations are capped and fallible, and idle compiler threads pin no pool blocks or oversized scratch | `crates/ep9_mem/tests/no_host_limit.rs`, `crates/ep9_frontend/tests/pool.rs`, `bytecodegen::regopt::tests::a_thread_keeps_no_large_buffers`, `builder::tests::release_pool_drops_oversized_host_scratch` | mem-compile |
| A block has one owner at a time; no cell of the heap holds the address of a block but as an `ExternalRef` (H25) | review; the model test for the first half | the crate |
| The sizes, the keep limit and the ways back are tuning: a change needs a new table, no rewrite | the kit of the lane | mem-pool |

What finds a block that is used after it went back:

| Build | What it does |
|---|---|
| debug | a freed block has no access and waits in a line of 64; a unit with no access lies behind each block below 2 MiB; freed small bytes are 0xDD, but nothing shows the use of a block of 4 to 64 KiB of an arena, which malloc has |
| Miri, or the feature `check` (ASan, fuzzing) | each block of each type is one block of the global allocator |
| release | a free of something that is no block in use ends the process |

## Consequences

- **Gains.** Table under Evidence. A long compile takes about a third fewer page faults on Linux, where huge pages are on request
  (`madvise`). Where they are always on or off the time is as before: malloc gets the same pages then.
- **Costs.** Up to 32 MiB of free blocks between two jobs, until the loop is idle for 1 s or two GCs in a row find them unused. A program
  that loads one file of 300 KB and then makes 200,000 objects has a peak of 43 MB in place of 36 (Windows, commit: 57 in place of 41), with
  400,000 objects 69 in place of 62: there is no second GC before the peak. With 800,000 it is 110 in place of 116. The last huge page of a block is there as a whole, up to 6 MB for one text: a peak
  of 49 MB in place of 43 for one module of 700 KB, 77 in place of 72 for 1.2 MB, 3% for the eval of 3 MB. From 256 KiB on (not 512) a
  module of 300 KB would take 26 MB in place of 21. A process with a good allocator of its own holds two pools until it sets `Source::Host`.
- **RegExp.** Each thread that made one keeps 64 KiB. For a pattern that needs 1 MiB or more, a compile asks for 0.99 to 1.08 of the
  memory of before (medians) and for 9 of 10 patterns at most 1.26; 120 of 3,979 random patterns are above 1.3, the worst 1.68. Below 1 MiB the
  worst is 2.36. On top come the free blocks of the pool: 21 very large patterns, each in a process of its own, have a median peak of 1.20,
  and 9 are above 1.3 (one 16 to 37 MB, one 59 to 96 MB). With the arena always on malloc the median is 1.02, but the time is 1.4 to 1.5 of before
  in place of 1.05 to 1.08.
- **Costs of long texts.** The thread's kept room (up to 16 MiB, plus the 512 KiB small-page prefix on Linux with huge pages) stays until two GCs
  in a row do not need a quarter of it, or until the event loop is idle for 1 s. The peak of a program with `replace` and `split`
  rises by 2 MB. A host with `Limits::max_bytes` has no gain. Windows with an Intel processor writes arrays of objects with one short field
  2 to 9% slower (`{ok}`, `{name}`), with four fields level; half of it goes with another alignment of the code, for the rest no cause is known.
- **Gains and costs of the unit tables.** Evals of 100 KB take 0.91 to 0.97 on Linux and 0.94 on Windows of the time, many small evals
  0.89 to 0.93 on AMD and arm64 (1.01 wall / 0.97 cpu on Xeon 6973P-C, 0.98 on Windows), and about half of the page faults. After an eval of
  3 MB the process has 68 MB in place of 98. The costs:
  - The peak of the eval of 3 MB was 1.05 (176 in place of 168 MB on Linux; 1.00 on Windows) after lane mem-units; lane mem-compile brings
    it back down to 173 MB (`0.98` of lane 4, about `+3%` over pre-lane-1 malloc, inside the 5% gate under "Reopens if").
  - The first load of a program with much code (octane-code-load, First) is 1.02 to 1.05 on Linux (0.96 to 0.97 on Windows): its tables have
    pages of their own, about 130, each one a page fault. Before they lay in a huge page of the heap of malloc that the front end had made.
    Worst and Average of the same program are 0.95 to 1.00 and 0.95 to 0.98.
  - So `long_room` stays for 64 to 256 KiB eval texts (deleting it in mem-compile still regressed `evals of 100 KB` by 3 to 4% and
    `octane-code-load` First to 1.036 on arm64), while `make_room` skips texts >= 256 KiB and byte-budgets smaller jobs (decision 10).
- **Gains and costs of the compile tables.** Growth copies in the 2 MB eval drop from 96.25 MB to 8.63 MB (`0.09x`, 0.00 MB in `ep9_mem`;
  40.15 -> 3.40 MB on `big.js`). The 3 MB eval takes 0.910 to 0.920 on x64, 0.930 to 0.947 on arm64, 0.957 to 0.959 on Windows, and 0.936 to
  1.004 on macOS (about one third fewer page faults on Linux: 31.2k -> 21.2k), and `tsc -p` without code cache takes 0.987 to 0.988 on x64
  and 0.978 to 0.992 on arm64 with 25% fewer faults. Peaks drop on Linux (`eval of 3 MB` 175.8 -> 172.9 MB, `tsc -p` 225.7 -> 216.6 MB,
  idle `tsc` -3 to -13 MB), and `mprotect` in many small evals drops from 442 to 166. Costs: each compile thread keeps one 64 KiB host
  chunk for `COMPILE_ARENA`; Windows `eval of 3 MB` peak commit rises by 2.2% (248 -> 253.4 MB) and `many small evals` by 3.6%; EPYC 7763
  `many small evals` runs at 1.041 (EPYC 9V45 1.003, arm64 1.004 to 1.009); with THP `never`, `eval of 3 MB` takes 1.031 (x64) / 1.008
  (arm64) while cutting peak by 6% (-10 MB).
- `Rc`, `Arc`, `String`, `VecDeque` and the maps of std have no allocator on stable Rust 1.100. They stay on the global allocator.
- **Follow-ups.** mem-vm (tables of the GC and the last `mallopt` call).

## Evidence

The lane against its parent (the crate without a user), base and new in turn on the same machine, T0, 15 to 150 runs, 2026-12-27.
x64 = EPYC 7763 (3 machines), arm64 = Neoverse-N2 (2). Goal in brackets. This table is from the first form (keep limit 16 MiB, a trim at
a major GC only); the next one is from the form that is here.

| New / base | linux-x64 | linux-arm64 | windows-x64 | macos-arm64 |
|---|---|---|---|---|
| eval of 3 MB, time (0.90, 0.93, 1.01, 1.03) | **0.91, 0.89, 0.91** | **0.91, 0.91** | 0.99 | 1.04; 1.00, 1.01 |
| `tsc -p`, time (1.01, 0.98, 1.01, 1.03) | 0.99, 1.00, 0.99 | 0.99, 0.98 | 1.01 | 1.03 |
| page faults, eval / tsc (0.70 / 0.75) | 0.64 / 0.70 | 0.64 / 0.70 | 1.00 / 1.00 | 1.05 / 1.00 |
| instructions of the eval, kernel / user (0.70 / 1.00) | not counted there | 0.66 / 1.00 | | |
| evals of 100 KB, time | 1.01, 1.01, 1.02 | 1.00, 1.00 | 1.01 | 1.06; 1.05, 1.00 |
| peak, eval / tsc (1.03) | 1.03 / 1.00 | 1.03 / 1.00 | commit 1.00 / 1.00 | |
| peak, the other 4 programs | 0.99 to 1.01 | 0.99 to 1.01 | commit 1.00 | |
| memory 5 s after the end, 6 programs (+2 MB) | -0.6 to +2.5 MB | -0.6 to +3.4 MB | -0.6 to +0.3 MB | level, but the eval of 3 MB is not steady: 45 to 52 MB, new 47 to 57 |
| start of an empty program (1.01, mac 1.02) | 1.00, 1.01, 1.00 | 1.00, 1.01 | 1.00 | 0.97, 1.01 |
| T0 scores, 34 programs | -0.1% | +0.4% | +0.1% | +0.3% |

The form that is here (keep limit 32 MiB, a trim at each GC) against its parent, 2026-12-28, 15 to 30 runs. x64 = EPYC 9V74, and the rows
with (X) Xeon 6973P-C; arm64 = Neoverse-N2. Windows and macOS ran with the trim at a major GC only.

| New / base | linux-x64 | linux-arm64 | windows-x64 | macos-arm64 |
|---|---|---|---|---|
| 30 evals of texts of 256 to 510 KB, each of another size, time; with 16 MiB kept | 0.98; 1.12 | 0.99; 1.07 | 0.90; 1.00 | 0.90; 0.90 |
| one text of 300 KB / 600 KB again and again (`node:vm`), time | 0.98 / 0.94 | 0.99 / 0.97 | | |
| eval of 3 MB, time | 0.96 (X) | 0.90 | 1.00 | 0.95 |
| `tsc -p`, time | 0.98 | 0.99 | 1.00 | 0.97 |
| evals of 100 KB, time | 1.00 (X) | 0.99 | 1.02 | 1.03 |
| 40 workers, time / peak | 0.97 / 0.91 (X) | 0.95 / 1.02 | 0.96 / commit 0.96 | 0.98 / not read |
| 40 workers, memory after 5 s, base and new, MB | 467, 437 | 461, 433 | commit 834, 798 | 519, 465 |
| a file of 700 KB and then a growing heap, time / peak | 0.92 / 1.00 | 0.96 / 1.00 | | |
| T0 scores, 34 programs (with the trim at each GC on all 4 systems) | -0.1% | 0.0% | +0.3% | -0.8%, inside its noise |

- **The trim at each GC** against one at a major GC only: peak of the last row 1.00 in place of 1.05, a file of 300 KB with 800,000 objects 0.95 in
  place of 1.01, with 200,000 and 400,000 the same 1.18 and 1.11 (Costs). Programs that compile one text again and again have the same page
  faults with both forms, and the time differs by no more than from one machine to the next: a text of 600 KB 0.94 and 0.95 against 0.93 and 0.91 (x64), 0.97 with both (arm64). The eval of 3 MB with 1, 8 and 32 isolates: 0.85,
  0.86, 0.90 against 0.85, 0.86, 0.89 (x64) and 0.90, 0.91, 0.90 against 0.88, 0.90, 0.89 (arm64).
- **Eval of 3 MB on other processors**: EPYC 9V45 0.85 to 0.89, Neoverse-V3 0.91, Xeon 6973P-C 0.94 to 0.96. With 8 MiB kept: Xeon 8370C and 8573C
  0.92, 9V74 0.88.
- `Source::Host`: eval of 3 MB 0.99 to 1.01. **Huge pages always on / off**: eval of 3 MB 0.99 / 0.99, tsc 1.02 / 1.00, peaks at most 1.01 (EPYC 9V74).
- **1, 8 and 32 isolates in one process**: eval of 3 MB 0.92, 0.91, 0.90 (x64) and 0.90, 0.87, 0.91 (arm64), peaks 0.92 to 1.01. Other programs:
  time 0.96 to 1.04, peaks 0.96 to 1.03, but for two rows that are not steady. Evals of 100 KB, 32 isolates: peak 0.96 to 1.13 on five machines (the base
  alone: 943 to 1,218 MB). Many small evals on Neoverse-N2: time 1.02 to 1.13, and 1.01 to 1.03 with the arena on malloc.
- **First iteration** of octane-code-load, json-stringify, first-inspector-code-load and validatorjs: 0.97 to 1.02 on Linux and Windows (8 machines),
  but for one where validatorjs read 1.06; the other seven read 1.00 to 1.01.
- **Ordinary programs** (17: `Function`, `node:vm`, one module of 90 KB to 2.5 MB, many modules, workers): time 0.84 to 1.01. Peaks 0.86 to 1.02, but
  1.05 to 1.15 with a text above 512 KiB and 1.21 for the file with a growing heap (Costs).
- **The keep limit** 0, 2, 4, 8, 16, 32 MiB gives the same time for the first table, but for 0 (evals of 100 KB 1.01 to 1.03). Programs that compile
  texts of 200 to 600 KB again and again decide it: 1.06 to 1.15 with 8, 0.93 to 1.01 with 16, 0.94 to 1.00 with 32. The 30 evals of
  texts of another size each decide between 16 and 32: on EPYC 9V74, Xeon 8573C and Neoverse-N2 1.06 to 1.13 with 16, 1.01 to 1.02 with
  24, 0.98 to 0.99 with 32, and tsc 0.99 to 1.01 with each.

**Long texts** (row 8) against its parent (the pool and the parser arenas), base and new in turn on the same machine, T0, 2026-12-28; 31 to 41 runs of
json-stringify-inspector, 11 of the programs. V3, N2 = Neoverse. Goal in brackets. On macOS the base-to-base noise is 2 to 4% (Worst up to 10%).

| New / base | EPYC 7763 | EPYC 9V74 | arm64 V3 (3) | arm64 N2 | windows-x64, 9V74 (2) | macos-arm64 |
|---|---|---|---|---|---|---|
| json-stringify-inspector, First (0.97, 0.98, 0.93, 1.00) | 0.89 | 0.87 | 0.91 | 0.92 | 0.90, 0.91 | 0.94 |
| Worst (1.01, mac 1.03) | 0.99 | 0.99 | 0.99 | 1.00 | 1.02, 1.00 | 0.96 |
| Average (1.01, mac 1.03) | 0.98 | 1.00 | 0.99 | 1.00 | 1.01, 1.00 | 0.96 |
| JSON text of 7 MB, 12 times: time / peak (1.00, mac 1.03) | 0.98 / 0.98 | 1.00 / 0.98 | 1.00 / 0.98 | 1.00 / 0.98 | 0.99, 0.98 / commit 0.93 | 1.02 / 0.98 |
| texts of 17 to 24 MB, time | 0.95 | 0.99 | 1.00 | 0.99 | 0.92, 0.91 | 0.99 |
| two-byte texts after a long one, time | 0.98 | 1.01 | 0.99 | 0.99 | 0.81, 0.82 | 0.92 |
| 480 texts of 20 to 250 KB, time | 1.00 | | 0.98 | | 1.00, 1.01 | 0.98 |
| 300 texts of 15 MB, each written before the next one is open inside of the last, peak in MB | 4,862 to 94 | | 4,863 to 51 | | commit 4,871 to 67 | 3,046 to 55 |

### The tables of a unit

The lane mem-units against its parent, base and new in turn on the same machine, T0, 2026-12-28. Goal in brackets. x64 = Xeon 6973P-C,
EPYC 7763, EPYC 9V74 (3 machines; octane peak Xeon 8573C; THP and host EPYC 9V45); arm64 = Neoverse-N2 (2); Windows = AMD EPYC (2);
macOS = Apple M1 (2). 31 runs per program.

| New / base | linux-x64 | linux-arm64 | windows-x64 | macos-arm64 |
|---|---|---|---|---|
| evals of 100 KB, time (1.00, 1.00, 0.97, 1.03) | 0.968, 0.932, 0.914 | 0.938, 0.943 | 0.935, 0.937 | 1.033, 1.023 |
| many small evals, time (0.95, 0.96, 0.95, 1.00) | **1.014** (cpu 0.973), 0.928, 0.917 | 0.892, 0.932 | **0.979, 0.975** | 0.995, 0.969 |
| octane-code-load First (1.00, mac 1.03; rooms kept) | **1.023, 1.044, 1.049** | **1.024, 1.032** | 0.970, 0.963 | **1.094**, 0.904 |
| octane-code-load Worst (0.98, Win 0.99, mac 1.03) | **1.004**, 0.960, 0.959 | 0.959, 0.951 | 0.978, 0.974 | 0.948, 1.000 |
| octane-code-load Average (0.97, Win 0.98, mac 1.03) | **0.978**, 0.958, 0.950 | 0.954, 0.957 | 0.973, 0.961 | **1.032**, 0.968 |
| octane-code-load Average, node `--jitless` / ep9 | 1.200 to 1.283 (base 1.174 to 1.219) | 1.214, 1.217 (base 1.158, 1.164) | 1.336, 1.347 (base 1.300, 1.295) | 1.120, 1.170 (base 1.155, 1.133) |
| eval of 3 MB, time | 0.971, 0.978, 0.963 | 0.976, 0.975 | 0.976, 0.974 | 0.976, 0.998 |
| `tsc -p`, time | 0.983, 0.989, 0.982 | 0.974, 0.979 | 0.992, 0.979 | 1.023, 1.016 |
| page faults, evals / many small evals (small: 0.60, 0.60, 0.80, 1.00) | 0.54 / 0.48 | 0.54 / 0.48 | 1.00 / **0.95** | 1.00 / 0.96 |
| blocks of host malloc per loaded unit (27 to <= 6) | 28.1 to 6.0 | | | |
| `mprotect` calls, many small evals (3,640 to <= 300) | **4,195 to 1,146** | | | |
| peak, octane-code-load (1.02) | **1.022** (116.3 vs 113.7 MB) | **1.025** (113.7 vs 110.9 MB) | | 0.996 (109.0 vs 109.5 MB) |
| peak, evals of 100 KB / small evals (1.02) | 0.97 / 1.00 to 1.01 | 0.97 to 0.98 / 1.00 to 1.01 | commit 0.99 / 0.99 | rss 1.00 / 0.96 |
| peak, eval of 3 MB / `tsc -p` | **1.05** (176 vs 168 MB) / 1.01 | **1.05** (176 vs 168 MB) / 1.01 | commit 1.00 / 1.00 | rss 0.99 / 1.01 |
| peak, empty program (+0.3 MB) | 3.6 to 3.9 vs 3.6 MB | 3.9 vs 3.9 MB | commit 10.6 vs 10.4 MB | rss 5.1 vs 5.1 MB |
| idle after 5 s, eval of 3 MB (MB, base -> new) | 98 -> 68 | 98 -> 68 | commit 73.3 -> 72.9 | footprint 47, 64 -> 65, 64 |
| start, empty.js (ins <= 1.01; time 1.01, mac 1.02) | 1.009 to 1.014 | **1.024, 1.014** (ins:u 1.002) | 1.004, 1.006 | 0.908, 0.982 |
| T0 scores, 34 programs (104 machines; octane-code-load) | +0.4% (octane +2.0%) | +0.1% (octane +1.5%) | +0.0% (octane +3.2%*) | -0.1% (octane +0.1%) |

- **Live bytes in slabs** at the end of octane-code-load: 60,652 KiB in 66,624 KiB of slabs = 91.0% (gate >= 70%).
- **1,000 isolates on 4 threads** (Risk 3): resident size stays at the base (16 to 19 MB on x64, 16 to 17 on arm64), `kept_in_use` and
  `kept_slabs` end at 0; time 0.98 to 0.99 (x64), 0.99 and 1.03 (arm64), 1.00 (Windows), 0.94 and 1.03 (macOS).
- **Remaining `mprotect` calls** in many small evals (1,146; goal 300 missed): 640 from `oxc_semantic` on the worker (lane mem-compile)
  and 416 from `make_room` (stays until mem-compile). In `tsc -p` 1,702 -> 377; in eval of 3 MB 2,634 -> 360.
- **Huge pages always / never** (EPYC 9V45, Neoverse-N2): evals of 100 KB 0.92 and 0.94 (`always`), 0.98 (`never`); small evals 0.93 and
  0.89 (`always`), 0.96 and 0.93 (`never`); octane-code-load First 1.05 and 1.03 (`always`), 0.99 (`never`), Worst 0.96 and 0.94 (`always`),
  1.07 and 1.02 (`never`); peaks at most 1.03 (`always`) and 1.01 (`never`), except eval of 3 MB 1.05 to 1.07.
- **1, 8 and 32 isolates** (EPYC 9V45, Neoverse-N2): evals of 100 KB time 0.98, 0.96, 0.92 (x64) and 0.98, 0.95, 0.92 (arm64), peaks
  0.90 to 1.06; small evals time 0.97, 0.94, 0.92 and 1.00, 0.96, 0.94, peaks 1.13 to 1.14 for 1 isolate (35 -> 40 MB) and 0.96 to 1.00 for
  8 and 32. With `Source::Host` octane-code-load is 0.98 to 1.02.
- **Extra costs (ordinary programs):** one module of 300 KB peak 22.0 in place of 20.2 MB (1.09, time 0.96 to 0.99); many modules 33.2
  vs 31.6 MB (1.05, time 0.95 to 0.97); long texts of other sizes 255 vs 243 MB (1.05); idle program 25 to 26 vs 24 MB (1.04 to 1.11).

### The tables of a compile

The lane mem-compile against its base (`fe747eeb63`, `origin/m3/m18`, after lane 4 mem-units), base and new in turn on the same machine, T0,
2026-12-28. Goal in brackets. x64 = AMD EPYC 9V45, AMD EPYC 7763 (2 machines; THP on EPYC 9V45); arm64 = Neoverse-V3, Neoverse-N2 (2);
Windows = AMD EPYC (2; First/Worst/Average on 1); macOS = Apple M1 (2). 31 runs per program, 9 for `tsc -p`, 150 for `start`.

| New / base (`fe747eeb63`) | linux-x64 | linux-arm64 | windows-x64 | macos-arm64 |
|---|---|---|---|---|
| eval of 3 MB, time (0.95, 0.95, 0.97, 1.03) | 0.910, 0.920 | 0.947, 0.930 | 0.959, 0.957 | 1.004, 0.936 |
| bytes copied by growth, eval of 2 MB (92 to <= 30 MB) | 96.25 -> 8.63 MB (`big.js` 40.15 -> 3.40 MB) | | | |
| page faults, eval of 3 MB (base -> new) | 0.680 (31.2k -> 21.2k) | 0.673, 0.669 (31.6k -> 21.2k) | 0.857 (73.2k -> 62.7k) | 0.964, 0.975 |
| `tsc -p` nocache, time (0.99, 0.97, 1.00, 1.03) | 0.988, 0.987 (flt 0.744) | **0.992, 0.978** (flt 0.744) | 0.999, 0.998 (flt 0.982) | 0.972, 0.925 |
| `tsc -p` cached, time | 1.006, 1.001 | 1.008, 0.992 | 0.896, 0.918 | 0.948, **1.107** |
| evals of 100 KB, time (vs post-lane-4; cum. 0.97/0.97/0.95/1.03) | 1.006, 1.003 | 1.009, 1.014 | 1.014, 0.990 | 0.963, 0.983 |
| many small evals, time | 1.003, **1.041** | 1.009, 1.004 (cyc:u 0.997) | **1.036, 1.036** | 1.003, 0.972 |
| `mprotect` calls, many small evals (lane 4 goal <= 300) | 442 -> 166 | 428 -> 170 | | |
| mobx-startup First (1.00, 1.00, 1.00, 1.03) | 0.994, 1.000 | **1.003**, 1.000 | **1.012** | 1.006, 0.999 |
| octane-code-load First / Worst / Average | 1.000–1.006 / 0.994–1.011 / 1.004–1.008 | 1.010–1.019 / 1.002–1.011 / 1.010–1.016 | 1.003 / 1.019 / 1.004 | 0.995–1.012 / 1.058–1.088 / 1.006–1.021 |
| peak, eval of 3 MB / `tsc -p` (<= 1.05) | 0.98 (175.8 -> 172.9 MB) / 0.96 (225.7 -> 216.6 MB) | 0.98 (175.8 -> 172.8 MB) / 0.96 (225.6 -> 216.3 MB) | commit 1.022 / 1.014 | rss 0.966 / 0.997 |
| idle after 5 s, eval of 3 MB / `tsc` (MB, base -> new) | 67.4 -> 67.1 / 262.8 -> 257.4 | 67.5 -> 67.0 / 262.1 -> 258.7 | commit 72.5 -> 74.1 / 250.0 -> 251.9 | footprint 63, 67 -> 68, 69 / 244, 242 -> 250, 244 |
| start, empty.js (ins <= 1.01; time 1.01, mac 1.02) | 1.000, 1.003 | 1.002, 0.999 (ins:u 1.001) | 1.000, 1.000 | 1.006, 1.022 |
| T0 scores, 34 programs (108 machines; octane / mobx) | -0.2% (0/0*; +0.0% / +1.3%) | -0.2% (1/4*; -1.4% / -0.4%) | -0.1% (0/0*; +0.2% / -0.2%) | -0.9% (0/0*; -1.7% / -0.3%) |

- **All 34 JetStream programs >= 1.0 vs `node --jitless`** on all 4 systems (`fastscores.sh`, 108 machines): x64 geomean 1.575, arm64 1.687,
  macOS 1.595, Windows 1.553. The 4 worse* rows on arm64 (`Air` -0.6%, `json-stringify-inspector` -2.1%, `multi-inspector-code-load` -0.5%,
  `json-parse-inspector` -1.1%) do not repeat on any other system (`json-stringify-inspector` +1.9% on x64; `json-parse-inspector` +4.6% on
  macOS).
- **Huge pages `always` / `never`** (EPYC 9V45, Neoverse-N2): `eval of 3 MB` 0.969 / 0.957 (`always`, faults 0.78 / 0.73, peak 0.98), 1.031 /
  1.008 (`never`, peak 0.94 = -10 MB); `octane-code-load` Avg 0.995 / 0.997 (`always`), 0.987 / 1.023 (`never`); `mobx-startup` First 0.994 /
  0.992 (`always`), 1.005 / 0.998 (`never`).

### Isolates in turn (`Pages`, lane `isolates-in-turn` #354, paired vs `fe747eeb63`, T0)

- `fill_stack` (4..12 sequential isolates): 0.33–0.40x (`linux-x64`), 0.47x (`linux-arm64`, minor faults -87%), 0.35x (`windows-x64`),
  0.48x (`macos-arm64`).
- `empty_snap` (4..12 sequential isolates): 0.72–0.74x (`linux-x64`), 0.73x (`linux-arm64`), 0.54x (`windows-x64`), 1.07x noisy
  (`macos-arm64`).
- 60-layout glibc-trim sweep: 0.74–0.79x (`linux-x64`), 0.79x (`linux-arm64`); Linux cgroup `memory.peak` lower than base under both
  `madvise` and `THP=always`.
- Cold start (`ep9 -e 0`): 0.99–1.00x (`linux-x64`), 1.00–1.015x (`linux-arm64`, insns 0.999x), 1.003x (`windows-x64`), 1.068x within
  runner noise (`macos-arm64`).
- JetStream T0 (`fastscores.sh`, 55 Linux machines): `linux-x64` +0.2% (34/34 >= 1.0, 0 worse `*`), `linux-arm64` +0.1% (34/34 >= 1.0).

## Validation

- `ep9_mem`: 1 million random steps for each type against a map of the blocks in use, with little memory and with pages of 64 KiB; threads;
  child processes that must die at a freed block; the same steps under Miri (`scripts/miri.sh`, lane `mem`) and ASan. `tests/stress.rs`:
  threads that give their blocks to each other while the limits change and trims run, also under TSan.
- `Text`: random texts against a `Vec` of the global allocator, random steps against the map of the blocks in use, the rule of the kept room, the last
  doubling at 2 GiB, 228 texts at a time (`room/tests.rs`, `tests/text.rs`); random programs with long texts against node, also with a GC
  at each few allocations; the same tests with the feature `check`.
- `crates/ep9_frontend/tests/pool.rs`: the units are equal for each limit and each source, and each compile gives its blocks back.
- `Kept`: random steps against a map of the blocks in use with small and with big slabs, blocks that other threads free, threads that end
  before their blocks, a slab that goes back exactly once, concurrent retire/drain without ABA, empty big-slab rollover to 64 KiB,
  `Source::Host` transitions on live threads, thread teardown in every TLS drop order while the pool lock is held, drop-only threads and
  lowering `max_bytes` while tables are live (`kept/tests.rs`, `pool/tests.rs`, also under Miri strict-provenance and Tree Borrows);
  10 million blocks between 8 threads, drop-only TLS teardown and `trim_bytes` empty-slab checks (`tests/kept.rs`, also under TSan); live
  tables across `set_limits` and `Source::Host` (`tests/process.rs`); whole isolates on 4 threads, with a lowered limit and with
  `Source::Host` (`crates/ep9_cli/tests/unit_memory.rs`).
- `crates/ep9_heap/tests/pool_trim.rs`: the trim at a GC, for each order of minor and major. `crates/ep9_vm/tests/pool_trim.rs`: the idle trim.
- `mem-compile`: `ParseBlocks` / `HugeParseBlocks` under mid-job `max_bytes` drops, in-place grow after cap drop, alignment changes across
  `HUGE_PAGE`, `Source::Host`, and atomic `take_if_unbounded` (`crates/ep9_mem/tests/no_host_limit.rs`, `pool/tests.rs`,
  `blocks::tests::own_range_shrunk_below_max_block_frees_to_pool`, also under Miri strict-provenance/Tree Borrows, ASan and TSan);
  pool-buffer release before `UnitBuilder::finish`, host-scratch and `Known` release (`>= 64 KiB`), and empty/import-only speculative-reserve
  bounds (`bytecodegen::regopt::tests::{a_thread_keeps_no_large_buffers, large_buffers_are_freed_before_the_unit_is_finished}`,
  `builder::tests::release_pool_drops_oversized_host_scratch`); nested-in-cold body counting (`recognize::tests`); `long_room.rs` and
  `pool.rs`; 54,522-file `bytecodegen::corpus` bit-for-bit determinism digest (0 diff).
- `isolates-in-turn` (`Pages`): unit, concurrency, limit, trim, `Source::Host`, and TLS-teardown tests in `crates/ep9_mem/src/pages.rs`
  (debug and release across all 4 OSes plus `ep9_mem --features check`, standalone Linux x64 Miri default + Tree Borrows with
  `ALONE = true`, and standalone Linux x64 release TSan with cache enabled, 0 races), `t1_stack_end` `one_slot_less_is_a_fault` and
  `disasm-check --frames` on all 4 systems, and `dep-guards` 38.

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H41-Q1 | Do the tables of units and the memory of a compile count for the heap limit of an isolate (H23)? Today only `Isolate::off_heap_bytes` reports the units | when a unit can be freed | report only |
| H41-Q2 | `VecDeque`, `Rc` and `Arc` with an allocator, when Rust has them on stable | that release | move the job queue |
| H41-Q3 | A kernel with pages of 64 KiB: each size is a multiple of it, and a test runs the pool so, but no machine of ours has one | a user with one | none |

## Reopens if

- A program of the table under Evidence has a peak more than 5% above the one with malloc, or another one costs more than the bytes
  under Costs. (With lane mem-compile, `eval of 3 MB` peak dropped from 176 back to 173 MB, about 3% above pre-lane-1 malloc.)
- Rust changes the stable form of `core::alloc::Allocator`.

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2026-12-27 | fill (first text; was `draft`, kind proposed again at the Accept on 2026-12-28: README §3.3 lists no `draft` kind; H41 was Draft: G8 0) | First text, with the crate `ep9_mem` and the parser arenas on it | the builder of the lane mem-pool (Claude, Opus) |
| 2026-12-28 | rewrite (fix round of mem-pool; was `draft`, kind proposed again at the Accept on 2026-12-28: README §3.3 lists no `draft` kind; H41 was Draft: pre-freeze churn, G8 0) | After the second reading: keep limit 32 MiB (was 16), a trim at each GC (was: a major one), `max_bytes` ends no parse, 6 repairs with a test each. New numbers on the parent with oxc 0.164.0 | the fix step of the lane mem-pool (Claude, Opus) |
| 2026-12-28 | fill (mem-regexp; was `draft`, kind proposed again at the Accept on 2026-12-28: README §3.3 lists no `draft` kind; H41 was Draft: G8 0) | The compile of a RegExp takes one arena per thread (decision 7), with its price and one rule more for `max_bytes`; the row about `try_reserve` does not name RegExp any more: a compile never had an error for "no memory" | the fix step of the lane mem-regexp (Claude, Opus) |
| 2026-12-28 | fill (mem-text; was `draft`, kind proposed again at the Accept on 2026-12-28: README §3.3 lists no `draft` kind; H41 was Draft: G8 0) | Row 8 and the type `Text`: a long JSON text grows at its place. `Room`: 48 bytes (was 32), its first 512 KiB are small pages, huge ones only from there. Two rules, the costs and the table of long texts | the builder and the fix step of the lane mem-text (Claude, Opus) |
| 2026-12-28 | fill (proposed; the Accept, Draft -> Accepted; H41 was Draft: G8 0) | MEM-UNITS: Decision 9 (`Kept` and its slabs), who is in it, its gains and costs, its evidence; the point of the freeze. The two heap helpers of the front end stay until mem-compile: the first load of much code would be 3 to 10% slower without them | the builder of the lane mem-units (Claude, Opus) |
| 2026-12-28 | fill (proposed; Accepted path; G8 0) | MEM-COMPILE: Decision 10 (`COMPILE_ARENA`, megabyte compile tables on `HugeParseBlocks` `>= 256 KiB`, atomic `Pool::take_if_unbounded` exemption, `make_room` skipping `>= 256 KiB` with byte-budgeted `STEP`, `long_room` kept for 64–256 KiB texts), Decision 1 table, Rules, Consequences, Evidence and Validation | the builder of the lane mem-compile (Claude, Opus) |
| 2026-12-30 | rewrite (Accepted pre-freeze, G8 0: Decision 1 and Rules freeze at M4 exit. Why rewrite: Decision 1 previously named "five kinds" by `Vec` or `Box`; adding `ep9_mem::Pages` as the sixth kind for fixed-size zeroed VM mappings (`VmStack`, `StubCache`) changes Decision 1's wording) | ISOLATES-IN-TURN (#354, M6-ORCH-3617): Decision 1 updated to six kinds (`Pages`, `<= 64` B, `Send` / `!Sync`), Decision 11 (`Pages` warm cache and accounting), Evidence (`Isolates in turn`) and Validation | the builder of lane isolates-in-turn (PR #354); records filed in DOCS-SYNC (M6-ORCH-3642) |

## Review record

| Role | Who | Verdict | Evidence |
|---|---|---|---|
| 1 Reviewer (MEM-POOL: the 2026-12-27 fill row, first text) | the second reader of the lane mem-pool (Claude, Opus; README §3.1 (1); it wrote no part of the lane but the trial patch of its own findings) | **Fill (first text of H41 while Draft; G8 0).** Checked the crate `ep9_mem`, the block pool, the parser arenas and the 4 amendment notes (H07:38, H22:47, H28:27, H40:49/58); found 8 items repaired in the fix round below | the commit of the lane mem-pool (5f7507ec4) |
| 2 Codex (MEM-POOL: the 2026-12-27 fill row, first text) | in the place of Codex: the reviewer of row 1 (a Claude agent; README §3.1 (2)); row text by the agent of the fix step | **No Codex run and no Codex verdict:** code of the memory gets a Claude reviewer; its 8 findings are sorted in row 3 | row 1 |
| 3 Verifier (MEM-POOL: the 2026-12-27 fill row, first text) | the agent of the fix step of mem-pool (Claude, Opus; README §3.1 (3); it wrote no part of the first text) | **All findings verified and repaired in the 2026-12-28 fix round** (keep limit 32 MiB, trim at each GC, `max_bytes` parse exemption, `Source::Host` zero warm blocks, `Arena::shrink` OOM safety, `Reservation::decommit` count on Linux) | the 2026-12-28 Change-log row |
| 4 Data (MEM-POOL: the 2026-12-27 fill row, first text) | the builder of the lane mem-pool, its second reader and the agent of the fix step (Claude; README §3.1 (4); runs) | **Gate output:** `ep9_mem` model/thread/stress/fault tests (Miri, ASan, TSan), `ep9_frontend/tests/pool.rs`, `ep9_heap/tests/pool_trim.rs`, `ep9_vm/tests/pool_trim.rs`, `dep-guards` 38 and the 4-system tables under Evidence | "Evidence" above |
| Approval (MEM-POOL: the 2026-12-27 fill row, first text) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3573). First text of H41 (was Draft; G8 0); merged on 5f7507ec4 (#325) | M6-ORCH-3573 |
| 1 Reviewer (MEM-POOL: the 2026-12-28 rewrite row, fix round of mem-pool) | the second reader of the lane mem-pool (Claude, Opus; README §3.1 (1); it wrote no part of the fix commit) | **Rewrite (pre-freeze churn while Draft; G8 0).** Verified all 6 repairs, the 32 MiB keep limit, the trim at each GC, and the `max_bytes` parse exemption with their tests | 5f7507ec4 |
| 2 Codex (MEM-POOL: the 2026-12-28 rewrite row, fix round of mem-pool) | in the place of Codex: the reviewer of row 1 (a Claude agent; README §3.1 (2)); row text by the agent of the fix step | **No Codex run and no Codex verdict:** code of the memory gets a Claude reviewer; all 8 findings from row 1 of 2026-12-27 addressed | row 1 |
| 3 Verifier (MEM-POOL: the 2026-12-28 rewrite row, fix round of mem-pool) | the agent of the fix step of mem-pool (Claude, Opus; README §3.1 (3)) | **Verified:** all 6 repairs have regression tests (`a_host_with_its_own_allocator`, `the_maximum`, `crates/ep9_frontend/tests/pool.rs`, `crates/ep9_heap/tests/pool_trim.rs`, `crates/ep9_vm/tests/pool_trim.rs`) and updated 4-system Evidence numbers | 5f7507ec4 |
| 4 Data (MEM-POOL: the 2026-12-28 rewrite row, fix round of mem-pool) | the builder of the lane mem-pool, its second reader and the agent of the fix step (Claude; README §3.1 (4); runs) | **Gate output:** full suites on 4 systems, Miri, ASan, TSan, and the 2026-12-28 4-system Evidence table above (`keep_bytes = 32 MiB`, trim at each GC) | "Evidence" above |
| Approval (MEM-POOL: the 2026-12-28 rewrite row, fix round of mem-pool) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3573). Fix round of mem-pool while H41 was Draft (pre-freeze churn; G8 0); merged on 5f7507ec4 (#325) | M6-ORCH-3573 |
| 1 Reviewer (MEM-REGEXP: the 2026-12-28 fill row, decision 7) | the second reader of the lane mem-regexp (Claude, Opus; README §3.1 (1); it wrote no part of the lane) | **Fill (while Draft; G8 0).** Checked arena lifetimes, nested jobs, thread exit, `v`-mode sets, source re-parse and host limits; found the `max_bytes` compile exemption and large-compile peak items repaired in the fix round | 23380dac81 (#334) |
| 2 Codex (MEM-REGEXP: the 2026-12-28 fill row, decision 7) | in the place of Codex: the reviewer of row 1 (a Claude agent; README §3.1 (2)); row text by the builder of mem-units | **No Codex run and no Codex verdict:** arena/memory code reviewed by the second reader of row 1; all findings addressed in the fix round | row 1; DL MEM-REGEXP |
| 3 Verifier (MEM-REGEXP: the 2026-12-28 fill row, decision 7) | the agent of the fix step of mem-regexp (Claude, Opus; README §3.1 (3)) | **Verified:** `Arena::no_host_limit`, quarter-use chunk sizing, own blocks above 4 KiB and regression tests (`crates/ep9_rx1/tests/limit.rs`, `crates/ep9_mem/tests/no_host_limit.rs`) landed and merged in #334 | 23380dac81 (#334) |
| 4 Data (MEM-REGEXP: the 2026-12-28 fill row, decision 7) | the builder and fix step of mem-regexp (Claude; README §3.1 (4); runs) | **Gate output:** validatorjs First 0.87–0.92 across 4 systems (malloc calls 89,490 -> 20,754), 12 million random patterns equal bytecode, 34/34 programs >= 1.0, test262 0 new, Miri/ASan/TSan pass | DL MEM-REGEXP (`docs/decisions-log.md`) |
| Approval (MEM-REGEXP: the 2026-12-28 fill row, decision 7) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3575). Decision 7 of H41 (was Draft; G8 0); merged on 23380dac81 (#334) | M6-ORCH-3575 |
| 1 Reviewer (MEM-TEXT: the 2026-12-28 fill row, decision 8) | the second reader of the lane mem-text (Claude, Opus; README §3.1 (1); it wrote no part of the lane) | **Fill (while Draft; G8 0).** Checked `Text`, `Room` (48 B, 2 GiB, 512 KiB small-page prefix), 128-room cap, `max_bytes` fallback, TLS teardown lock-free `uncharge` and page-offset alignment; found 5 items repaired in the fix round | a24b57ab62 |
| 2 Codex (MEM-TEXT: the 2026-12-28 fill row, decision 8) | in the place of Codex: the reviewer of row 1 (a Claude agent; README §3.1 (2)); row text by the builder of mem-units | **No Codex run and no Codex verdict:** arena/room memory code reviewed by the second reader of row 1; all 5 items addressed in the fix round | row 1 |
| 3 Verifier (MEM-TEXT: the 2026-12-28 fill row, decision 8) | the agent of the fix step of mem-text (Claude, Opus; README §3.1 (3)) | **Verified:** all 5 repairs landed (`Text::MOST_ROOMS`, `max_bytes` host fallback, 16-byte page offset / 16,400 on macOS arm64, lock-free atomic `outside`, `Room::trim_kept`) with tests (`room/tests.rs`, `tests/text.rs`, `json/texts_in_texts.js`) | a24b57ab62 |
| 4 Data (MEM-TEXT: the 2026-12-28 fill row, decision 8) | the builder and fix step of mem-text (Claude; README §3.1 (4); runs) | **Gate output:** json-stringify-inspector First 0.87–0.94 across 4 systems, 300 nested 15 MB texts peak 4,862 -> 51–94 MB, 1,300 random programs against node (0 diff), test262 T0/T1 0 new, Miri/ASan/TSan pass | "Long texts" above |
| Approval (MEM-TEXT: the 2026-12-28 fill row, decision 8) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3574). Decision 8 of H41 (was Draft; G8 0); joined on a24b57ab62 | M6-ORCH-3574 |
| 1 Reviewer (MEM-UNITS: the 2026-12-28 fill row, the Accept) | the independent reviewer of the mem-units lane (Mem-Units Reviewer; README §3.1 (1); it wrote no code, test or ADR text of the lane) | **Fill, Draft -> Accepted (G8 0), with 4 defects fixed.** Cleared `#327 snapshot` compatibility, serialization parity, Tree Borrows, and H02/H41 accuracy; reported 4 real defects on 178371623 (drop-only accounting, empty big-slab rollover to 64 KiB, `trim_bytes` missing caller empty slab, TSan `fence(Acquire)` visibility) | the commit of the lane |
| 2 Codex (MEM-UNITS: the 2026-12-28 fill row, the Accept) | Codex gpt-6.2-sol (adversarial-review); row text by the builder of the lane mem-units (Claude, Opus; README §3.1 (2)) | Round 1 (178371623): **needs-attention**, 3 findings — [high] Windows `ExitProcess` deadlock releasing slab in `Last::drop`, [medium] lowering `max_bytes` while `Kept` tables live, [medium] drop-only threads losing `kept_in_use` updates. Round 2 (24fd730eb4): cleared pool `no_limit`, drop-only direct publish and lock-free `Last::drop`; **needs-attention**, 4 findings — [high] retired-list provenance ABA, [high] standalone `Kept` frees during Windows TLS teardown, [medium] `Source::Host` still allocating/retaining slabs, [medium] `trim_bytes` overlooking caller's empty 2 MiB slab. Round 3 (29980aa53e): cleared `SeqCst` ABA guard and `trim_bytes`; **needs-attention**, 5 findings — [high] `State::Over` alloc/resize touching `POOL`, [high] small (`< 24 B`) 2 MiB-aligned host block probing `POOL` while `has_own()`, [medium] idle-owner slab retention under `Source::Host` (rejected as (c) scope drift), [medium] retired slab keeping `held` elevated during rollover under busy pool, [medium] row 3 independent verifier sign-off | the Codex review records of the lane |
| 3 Verifier (MEM-UNITS: the 2026-12-28 fill row, the Accept) | the independent reviewer of the mem-units lane (Mem-Units Reviewer; README §3.1 (3); wrote none of the code, tests or fixes) | **All (b) findings from row 1 and row 2 rounds 1–3 verified and fixed with regression tests (r3 #3 cross-thread idle slab revocation rejected as (c) scope drift):** (1) `retiring` SeqCst quiescence counter in `retire`/`retire_own`/`drain` prevents ABA and stale provenance (`retire_and_drain_concurrent_no_aba`); (2) lock-free `retire`/`retire_own`, lock-free `State::Over` host alloc/resize, nonblocking `Pool::try_free` with `< UNIT` host fast path, and lock-free `Outside::NoLimit` prevent deadlock across all 6 TLS teardown cases (`thread_exit_does_not_block_on_pool_lock`); (3) `Record::no_limit`/`Own::no_limit` keep `Kept` outside `max_bytes` across `set_limits` and `resize` (`unbounded_blocks_do_not_count_for_max_bytes`, `kept_and_max_bytes`, `unit_memory.rs`); (4) `Source::Host` detaches/drops slabs and allocates individual host blocks (`host_source_retires_slabs_and_keeps_none`, `kept_with_source_host`); (5) `leave_empty` + immediate `held` decrement in `retire` ensure 64 KiB rollover even under busy pool (`empty_big_slab_returns_to_small_without_trim`, `empty_big_slab_rollover_under_busy_pool`); (6) `kept::empty_bytes()` in `trim_bytes()` (`trim_bytes_counts_empty_kept_slab`); (7) `State` enum for drop-only direct publish (`drop_only_hand_publishes_directly`, `drop_only_threads_and_tls_teardown`) and `(*live).load(Acquire)` for TSan | `crates/ep9_mem/src/kept.rs`, `crates/ep9_mem/src/pool.rs`, `crates/ep9_mem/src/stats.rs` |
| 4 Data (MEM-UNITS: the 2026-12-28 fill row, the Accept) | the builder of the lane mem-units (Claude, Opus); its own runs (README §3.1 (4)) | **Gate output**, runs of the builder on the code of this commit (joined on a24b57ab62; originally measured against 5f7507ec4): full suites in debug on 4 systems and release on 4 systems (`ep9_builtins` release on 3; macOS timed out at 90 min compiling, debug passed), noopt on linux-x64, Miri (`mem` lane + `-Zmiri-strict-provenance` + `-Zmiri-tree-borrows`), ASan, TSan (0 races), fuzz build, test262 T0/T1/eager/lazy/parse/GC-stress (0 new), tsc/prettier/rolldown T0/T1 (0 diff), full feature matrix, lint on 3 systems, clean merge and `EP9_SNAPSHOT=self` on `m3/m18` (5b778f3d6); full benchmark table on 4 systems and `fastscores.sh` (104 machines, 34/34 >= 1.0) | "The tables of a unit" under Evidence; the section "Tests" of the pull request text |
| Approval (MEM-UNITS: the 2026-12-28 fill row, the Accept) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3576). Kind: fill (Draft -> Accepted); G8 0. Row 1 and row 3 (Mem-Units Reviewer) and row 2 (Codex `gpt-6.2-sol` r1–r3) reviewed the code and records; every (b) finding is fixed and verified in rows 3 and 4 (r3 #3 rejected as (c) scope drift). Another agent wrote this row before the merge: it counts from the merge by the orchestrator on | M6-ORCH-3576 |
| 1 Reviewer (MEM-COMPILE: the 2026-12-28 fill row, decision 10) | the independent reviewer of the mem-compile lane (Mem-Compile Reviewer; README §3.1 (1); wrote no code, test or ADR text of the lane) | **APPROVE (fill of Accepted H41; G8 0; 0 `(a)`/`(b)` defects).** Audited `ep9_mem` (`ParseBlocks`/`HugeParseBlocks` `FROM` partition, `Pool::take_if_unbounded` lock/TOCTOU/accounting, `has_own()` Acquire/Relaxed ordering, `Arena::reset` & `Drop` TLS teardown), `ep9_bytecode`/`ep9_frontend` (`COMPILE_ARENA` re-entrancy & unwind safety, `PVec`/`POOL_UNIT` partition, `Scratch::function_released`, `make_room`/`long_room`, `expr.rs::array` equivalence), zero Frozen prose diffs in `H01`/`H02`/`H05`/`H24`/`H35`, raw logs matching reported tables, and `citecheck`/`leakscan`/`dep-guards` | the commit of the lane |
| 2 Codex (MEM-COMPILE: the 2026-12-28 fill row, decision 10) | Codex `gpt-6.2-sol` (`adversarial-review --base fe747eeb63`); row text by the builder of the lane mem-compile (Claude, Opus; README §3.1 (2)) | 8 rounds against `fe747eeb63`. Rounds 1–6 found 10 `(b)` defects (all fixed and verified in row 3): r1 #1 `Parse::free_slow` skipping `POOL.free` for shrunk own ranges, r1 #2 & r3 #1 speculative `reserve_large_fn` on empty/import statements, r1 #3 unbounded `Known` in TLS `Scratch`, r2 #1 oversized host scratch vectors retained in TLS, r4 #1 `tables.declared` reserve on small scopes, r4 #2 `grow_slow` skipping in-place `POOL.resize` for exempt blocks under cap, r5 #1 infallible speculative `params`/`nested_vars` reserves, r5 #2 `expr.rs::array` `computed` alignment gap in `Arena`, r6 #1 `Facts::bodies` over-reserving for nested functions inside cold bodies, r6 #2 `has_max()` race before `take_unbounded`. Round 7: #1 padded empty blocks (sorted `(c)`, synthetic adversarial input), #2 `ParseBlocks` in-place grow under lowered cap (direct conflict with Round 4; kept Round 4/6 atomic `take_if_unbounded` + lifetime-exempt in-place grow, matching `Kept`). Round 8 (after hot-path polish): 0 defects on v6 changes or `ep9_mem`; 2 `(c)` findings (4 MiB whitespace-padded uninitialized `var` statements; 128 MiB eval under <56 MiB commit headroom) | Codex rounds 1–8 of the lane |
| 3 Verifier (MEM-COMPILE: the 2026-12-28 fill row, decision 10) | the independent reviewer of the mem-compile lane (Mem-Compile Reviewer; README §3.1 (3); wrote none of the code, tests or fixes) | **All 10 `(b)` findings from Codex rounds 1–6 verified fixed with regression tests; Round 7 #1 & Round 8 #1/#2 verified `(c)`; Round 7 #2 resolved in favor of Round 4/6:** (1) `Parse::free_slow` always probes `POOL.free` + `ParseBlocks::free_host` for idle arena chunk (`blocks::tests::own_range_shrunk_below_max_block_frees_to_pool`); (2) `speculative_stmt_count` filters no-op decls, caps at `(span_len / 128).min(32_768)`, and uses fallible `pvec_reserve` / `try_reserve` (`regopt::tests::a_thread_keeps_no_large_buffers`); (3) `Known::release_large` (`>= 64 KiB`) + `release_host` (`>= 64 KiB`) + `BuilderScratch::capacity` (`builder::tests::release_pool_drops_oversized_host_scratch`, `regopt::tests::a_thread_keeps_no_large_buffers`); (4) `tables.declared` moved to `visit_program` when `body.len() > 64`, capped and fallible; (5) `params`/`nested_vars` capped at `65_536` and fallible; (6) `FunctionBuilder::computed_element` removes `computed` vec and drops `consts`/`seen`/`entries` right after `*_boilerplate`; (7) `Facts::bodies` counts exact top-level skipped bodies via `n.next` jump (`recognize::tests`); (8) `Admit::IfUnbounded` / `Pool::take_if_unbounded` atomically checks `max_bytes == usize::MAX` under pool lock and marks blocks `no_limit = true` (`pool::tests::unbounded_blocks_do_not_count_for_max_bytes`, `no_host_limit.rs`) | `crates/ep9_mem/src/{blocks,pool,arena}.rs`, `crates/ep9_bytecode/src/{builder,intern}.rs`, `crates/ep9_frontend/src/{buffers,recognize,scope,bytecodegen}/` |
| 4 Data (MEM-COMPILE: the 2026-12-28 fill row, decision 10) | the builder of the lane mem-compile (Claude, Opus); its own runs (README §3.1 (4)) | **Gate output** on the code of this commit (parent `fe747eeb63`): debug (`ci-debug-fast.toml`) and release suites for all touched crates (`ep9_mem` + `--features check`, `ep9_bytecode`, `ep9_frontend`, `ep9_vm`, `ep9_cli`, `ep9_rt`) on all 4 systems; no-opt on linux-x64; `feature-matrix --slow skip` (`default`, `jitless`, `aot`, `ep9c`); Miri (`scripts/miri.sh --only mem` + `-Zmiri-strict-provenance` + `-Zmiri-tree-borrows`), ASan (`--features check`), TSan (`kept`, `no_host_limit`, `stress`, `lib`, 0 races); test262 parse, T0, forced T1, and CI GC-stress major (+ `eval-code`/`Function`) (0 new); `bytecodegen::corpus` 54,522-file bit-for-bit determinism digest (0 diff); `tsc` (376/376), `prettier` (100/100), `rolldown-gate` & `rolldown-native` T0/T1 (0 diff); `fmt`, `clippy` on 3 systems, `rustdoc`, `gc-lint`, `gc-lint crates/ep9_rt/src` (0 findings), `dep-guards`, `adr-lint --base m0-exit`; 4-system benchmark table, growth copies (`96.25 -> 8.63 MB`), THP `always`/`never`, and `fastscores.sh` (108 machines, 34/34 >= 1.0) | "The tables of a compile" under Evidence; the section "Tests" of the pull request text |
| Approval (MEM-COMPILE: the 2026-12-28 fill row, decision 10) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-28; M6-ORCH-3577). Kind: fill (Accepted path; G8 0). Another agent wrote this row before the merge: it counts from the merge by the orchestrator on | M6-ORCH-3577 |
| 1 Reviewer (ISOLATES-IN-TURN: the 2026-12-30 rewrite row, Decision 1 `Pages` and Decision 11) | the independent reviewer of lane isolates-in-turn (PR #354; README §3.1 (1); wrote no code, test or ADR text of the lane) | **Kind: pre-freeze rewrite of Accepted H41 (G8 0).** Checked `crates/ep9_mem/src/pages.rs` (`Pages` cache, `MAX_CACHED = 8`, debug bypass via `CACHE.checks` vs Miri/`check` via `ALONE = true`, nonblocking `try_lock` lock order with `POOL`, warm-cache accounting in `Stats::free_warm`/`trim_bytes`/`keep_bytes`/`max_bytes` and `Stats::reserved`, live `Pages` excluded from `Stats::in_use`/`max_bytes`) and all H41 Rules; 0 H14/H16/H23/H40 conflicts | PR #354 (`isolates-in-turn`); `crates/ep9_mem/src/pages.rs` |
| 2 Codex (ISOLATES-IN-TURN: the 2026-12-30 rewrite row, Decision 1 `Pages` and Decision 11) | Codex gpt-6.2-sol (adversarial-review on PR #354 and DOCS-SYNC Round 5; README §3.1 (2)); row text by DOCS-SYNC records builder (M6-ORCH-3642) | Codex reviewed PR #354 (`isolates-in-turn`, 7 rounds, approve); all verified `(b)` defects in `Pages` recycling, accounting and `call_short::enter` fixed before merge; 0 remaining H41 violations. DOCS-SYNC Round 5 (`5d124a004`) caught overbroad sanitizer attribution (ASan was not run on #354; Miri runs with `ALONE = true` disabling caching); Validation and rows 3–4 aligned with `ISOLATES-IN-TURN` (`decisions-log.md`) | PR #354 (`isolates-in-turn`); DOCS-SYNC Codex R5 (`5d124a004`) |
| 3 Verifier (ISOLATES-IN-TURN: the 2026-12-30 rewrite row, Decision 1 `Pages` and Decision 11) | the fix-step verifier of lane isolates-in-turn (README §3.1 (3)) | **Verified:** `Pages` unit/stress tests (debug, release across all 4 OSes, `--features check`, standalone Linux x64 Miri default + Tree Borrows with `ALONE = true`, and standalone Linux x64 release TSan with cache enabled, 0 races), `t1_stack_end` `one_slot_less_is_a_fault`, `disasm-check --frames` on all 4 systems, `dep-guards` 38, and `H16:659`/`H16:661` history pins pass | `crates/ep9_mem/src/pages.rs`, `tools/xtask/src/exit/adrline-pins.tsv` |
| 4 Data (ISOLATES-IN-TURN: the 2026-12-30 rewrite row, Decision 1 `Pages` and Decision 11) | the builder and CI runs of lane isolates-in-turn (PR #354; README §3.1 (4)) | **Gate output:** paired numbers vs `fe747eeb63` (`fill_stack` 0.33–0.48x, `empty_snap` 0.54–0.74x / 1.07x macOS, glibc-trim 0.74–0.79x, cold start 0.99–1.015x, JetStream T0 x64 +0.2% / arm64 +0.1%, 34/34 >= 1.0); debug/release suites across all 4 OSes, `--features check`, standalone Linux x64 Miri (default + Tree Borrows, `ALONE = true`) and release TSan (0 races, cache-enabled; CI runs Miri on Linux x64 and has no TSan job; ASan was not run on #354); `0c1f097f1b` CI run 52673290553 156/156 green | "Isolates in turn" under Evidence; PR #354; CI run 52673290553 |
| Approval (ISOLATES-IN-TURN: the 2026-12-30 rewrite row, Decision 1 `Pages` and Decision 11) | orchestrator (README §3.2; it wrote none of rows 1-4 and none of the code) | **Approved** (2026-12-30; M6-ORCH-3617, filed in DOCS-SYNC M6-ORCH-3642). Kind: pre-freeze rewrite of Accepted H41, G8 0, with review record and gate output | M6-ORCH-3617; M6-ORCH-3642 |
