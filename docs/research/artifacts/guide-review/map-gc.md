# R36 map: GC items G15, G16, G17, G18 and the roadmap G20

| Item | Value |
|---|---|
| Input | `guide.md` (307 lines; sha256 `7ab201de9c9d717c2edb6df72306851d2b5cf8c2c79336155ea3dbf63ee794c0`, M). Its author had no access to ep9 (guide.md:3, M). It is data to judge |
| ep9 tree | `origin/m2/m16` = `ba6461f5` (2026-12-13). Every ep9 cite is `<path>:<line>` at this commit |
| Engines | `v8@13.8.500258` (e5b4c78b54; the owner's new speed line V8 13.8); `webkit@f30433b25dd`; `SpiderMonkey@ec287ddb045c` |
| Marks | **M** = read in the named line or file. **D** = derived (the way is said). **G** = guess, not checked |
| Short names | P03 = `docs/plan/03-gc.md`; P09 = `docs/plan/09-milestones.md`; P02 = `docs/plan/02-architecture.md`; DL = `docs/decisions-log.md`; R05 = `docs/research/05-gc-design.md`; R26 = `docs/research/26-m2-month13-alloc-simd.md`; R34 = `docs/research/34-jetstream-why.md`; FD = `docs/research/artifacts/m2-month13-alloc-simd/f-design.md`; TSC = `docs/plan/notes/t1-s2b-contract.md` |

## 0. Verdict

```
 item  guide says                                ep9 today                                          status
 ----  ----------------------------------------  -------------------------------------------------  ---------
 G15   nursery 2-16 MB; cursor/limit in a        generations by sticky mark bits in place (no        PARTIAL
       pinned VMContext; JIT and AOT code         nursery space, nothing moves); TLAB bump inline
       bump-allocate inline                       in the Rust path (T0, builtins); offsets exported
                                                  to emitted code; no emitted code bumps yet
 G16   Immix mature space: 32 KB blocks,         mark-region heap built: 256 KiB pages, 256 B        PARTIAL
       128 B lines, bump into free lines,        lines, bump into free lines, recyclable pages;
       opportunistic evacuation                  evacuation (S3) planned for M8, not built
 G17   card table 1 B / 512 B, set               conditional Riptide barrier on the new value;       DIFFERENT
       unconditionally on every store            object-granularity remembered list; 512 B cards
                                                 only for large objects, set in the slow path
 G18   conservative stack scan + pinning;        CSS of all native stacks (Rust, JIT, AOT frames);   SAME
       no handles, no stack maps                 precise heap; Local = the value (no handle);
                                                 precise roots kept only for Rust heap memory
 G20   9 months: VM -> ICs -> AOT native ->      M0..M10; a hard interpreter speed gate before any   DIFFERENT
       speculative JIT + hybrid -> peak          JIT code; native AOT after T1 and kill-gated;
                                                 concurrent marking and OSR earlier (M5)
```

```
 ep9 GC stages (P03:146-153, M)                  built? (crates/ep9_heap/src/lib.rs:28-31, M)
 S0  STW non-moving mark-region, bump lines ---> built (M0)
 S1  sticky-mark generations, TLAB         ---> built, default on (M1; M5-P2)
 S2a parallel mark, concurrent sweep       ---> built (M2 window: M7-P1, M7-P2)
 S2b concurrent marking (Riptide)          ---> designed 2026-12-08, OFF switch (DL:7060); not built
 S3  opportunistic Immix evacuation        ---> planned M8 (P09:172); not built
```

---

## G15. Nursery and inline bump allocation (guide.md:230-239)

### (1) What the guide says
- A young generation of 2-16 MB. `nursery_cursor` and `nursery_limit` live in a `VMContext` pointed to by pinned register r14, so AOT and JIT code allocate inline "in 4 instructions" (guide.md:231-232, M).
- D: the listing at guide.md:234-238 has 5 instructions (`mov`, `lea`, `cmp`, `ja`, `mov`) and writes no object header (counted in the listing).
- G: the guide means a moving (copying) nursery, because guide.md:247 says unpinned objects "remain freely movable/evacuable".

### (2) What ep9 decided and built

**Decision: generations by sticky mark bits; no moving nursery.**
- "generations through sticky mark bits ... and no object moves at first" (P03:3, M).
- Young generation: "Sticky mark bits, non-moving (S1)". Reason: "Objects never move under live Rust pointers. In Rust that is the worst soundness risk" (P03:19, M).
- "Moving nursery (not planned). If one is ever added, JIT and AOT frames switch to precise maps ... from the H29 deopt metadata" (P03:57, M; also `docs/adr/H10-rooting.md:60`, M). "A moving nursery is added" is a reopen trigger of H11 (`docs/adr/H11-barrier-and-atomics.md:140`, M).
- R05: a copying nursery is "Only worth it if profiling shows sticky-nursery fragmentation or locality loss" (R05:32, M). Recorded risk: non-moving-first uses more memory and fragments more (R05:131, M).
- The month-13 allocation design does NOT take "Mementos, pretenuring, a moving nursery": "no effect in an interpreter ... Frozen H10 / H11 / H12" (FD:270, M; R26:148, M).

**Built (S1).**
- S1 is built and the default since M5-P2; "Non-moving" (`crates/ep9_heap/src/lib.rs:29`, M).
- A minor GC marks from the roots and the S1 logs and stops at old (marked) cells; the sweep keeps marks, so survivors become old (`crates/ep9_heap/src/heap.rs:35-51`, M).
- There is no nursery space of fixed size. The first allocation budget is 8 MiB (`crates/ep9_heap/src/heap.rs:159`, M). Later budgets come from `s1_budget`, up to 144 MiB of allocation (P03:248, M). The nursery policy: a minor GC that keeps at least 3/4 of the young bytes makes the next GC major (P03:225, M), with a probe back-off (`crates/ep9_heap/src/heap.rs:305-309`, M).

**Inline bump allocation.**
- Plan: "JIT and AOT inline allocation uses the TLAB `{cursor, limit}` at a fixed isolate offset (S1)" (P03:129, M).
- The heap hot block: barrier threshold at offset 0, TLAB cursor at 8, TLAB limit at 16, cage base at 24 (`crates/ep9_heap/src/heap.rs:542-549`, M), held by const asserts (`crates/ep9_heap/src/heap.rs:293-303`, M).
- Rust fast path: bump if the end is at or below the limit, else `alloc_slow` (`crates/ep9_heap/src/heap.rs:709-719`, M). T0 handlers and Rust builtins reach it through `Heap::alloc` (D: it is the one public entry for non-shape cells, `crates/ep9_heap/src/heap.rs:696`; G for each call site).
- Per cell it writes word0 `{shape 0, WHITE, kind, flags 0}` and sets the VO bit (`crates/ep9_heap/src/heap.rs:924-941`, M). The other words already hold `undefined`, because the TLAB fills its hole 4 KiB ahead of the cursor and the limit is the end of the filled part (`crates/ep9_heap/src/heap.rs:18-21`, `:311-314`, M; P03:244, M).
- For emitted code: VM_LAYOUT 2 exports `CX_HEAP` (the address of the heap hot block in `Cx`) and `HEAP_TLAB_CURSOR`, `HEAP_TLAB_LIMIT` (`crates/ep9_vm/src/layout.rs:514-517`, `:533-539`, M); a test pins them at 0, 8, 16 (`crates/ep9_vm/src/tests/tier.rs:332-337`, M).
- No code emitter reads these offsets today: `git grep HEAP_TLAB` finds only `layout.rs`, the tier test and the API goldens (M, grep at ba6461f5). `ep9_baseline` holds only code-space infra (`crates/ep9_baseline/src/lib.rs:1-15`, M).
- "T1 has no inline allocation before the allocator PR that follows S6. Until then every allocation is a table call" (TSC:61, M). Its rules: read cursor and limit at each allocation, never from a register kept across a GC point (C-4a); past the limit call the entry (C-4b); write word0, then the VO bit, then the field stores (C-4c) (TSC:65-71, M).
- Plan: M5 scope has "inline TLAB allocation" (P09:139, M). The first inline path must write word0 and the VO bit, go to the slow path at the limit, and write only in a TLAB page that the heap's thread took from its own lists (P03:224, :245, M).
- AOT: `BARRIER_VERSION` covers the TLAB offsets; a unit built with other offsets runs its bytecode (P03:140, M; `crates/ep9_heap/src/barrier.rs:45-50`, M). The guide has no such version rule (M: guide.md:230-239).

**Pinned register.** The isolate register is `Cx` in x28 (aarch64) / r15 (x86-64) (`docs/adr/H38-baseline-tier-t1.md:50`, M). `Cx` holds a pointer to the heap hot block (`crates/ep9_vm/src/layout.rs:514-517`, M), so a cursor read is 2 loads from the pinned register, not 1 as in the guide (D from those lines; TSC:57 says the same for the threshold: "2 loads per check (G: measure at S6)", M).

**Why ep9's inline path writes more than the guide's listing.**
- CSS finds the start of a cell through the VO bitmap (`docs/adr/H09-pages-and-side-metadata.md:46`, M), so each small-page cell must set its VO bit (`docs/adr/H09-pages-and-side-metadata.md:45`, M).
- The sweep and the verifier read the size and kind from the header (`docs/adr/H09-pages-and-side-metadata.md:38`, M).
- The allocator PR adds a control: inline allocation without the VO bit must make V2 or V3 fail (TSC:102, M).

### (3) Status: PARTIAL
- Generational heap: same purpose, other form. ep9 has sticky-mark generations in place, not a nursery space (reason P03:19, M).
- Inline bump: built in the Rust path; PLANNED for emitted code (P09:139; TSC:61, M).

### (4) ep9 measurements that bear on it
- Splay's minor GCs keep 96-99% of the young bytes (P03:225, M). D: a copying nursery would copy most young bytes on splay.
- Splay against node 24.22 `--jitless` (V8 13.6), ep9-x64: 1.219 (jit build) / 1.217 (jitless build), ep9 faster; splay RSS 174.3 MiB (DL:7099, M).
- GC share of splay (Mac, measure build): 29.3% with 0 helpers, 11.2% with N helpers (P03:233, M). R34: GC is 8.2% of splay wall time and 10.0% of doxbee-promise; elsewhere small (R34:124, M).
- The TLAB fill step: splay -7.5% instructions, splay wall -5.1% (P03:246, M).
- `alloc_slow` is 0.68% of the octane-typescript cycles on x86 (R26:70, :102, M).
- doxbee-promise: "allocation slow path 17.1%" inclusive inside the microtask checkpoint (R34:111, M). G: part of it is GC, because the slow path is the GC trigger (`crates/ep9_heap/src/heap.rs:8`, M).
- The Rust allocation entry costs about 30-40 instructions per object, 15-25 of them removable by a constant-size entry (FD:168; FD marks it I). The lever L5 ALLOC-ENTRY was KILLED for M2: 6.49 M cells, under its 8 M line (R26:62, :245, M). FD calls that entry "the door a JIT needs" (FD:172, M).
- The jit build allocates the same as the jitless build (-0.002% bytes) (R26:43, M).
- Engines:
  - V8 13.8 young generation is the Scavenger: `minor_ms` defaults to false (`v8@13.8.500258 src/flags/flag-definitions.h:3120`, M); sticky mark bits are off by build (`v8@13.8.500258 BUILD.gn:480`, M).
  - V8 13.8 builtins bump-allocate inline in new space (`v8@13.8.500258 src/codegen/code-stub-assembler.cc:1469`, `:1641`, M). D: in `--jitless` this builtin path is what ep9 meets, so ep9's match for it is the Rust `Heap::alloc` fast path, not T1 code.
  - JSC JIT inline allocation (`webkit@f30433b25dd Source/JavaScriptCore/jit/AssemblyHelpers.cpp:946`, M). SpiderMonkey nursery bump (`SpiderMonkey@ec287ddb045c js/src/gc/Nursery-inl.h:251`, M).

---

## G16. Immix mature space (guide.md:240-241)

### (1) What the guide says
- The mature space is an Immix mark-region collector: 32 KB blocks, 128 B lines, bump allocation into free line spans, opportunistic evacuation of fragmented blocks (guide.md:241, M).

### (2) What ep9 decided and built
- Decision: "256 KiB aligned pages. Side bitmaps for marks, object starts (VO) and Immix lines. Heap always parsable" (`docs/adr/H09-pages-and-side-metadata.md:23`, M).
- S0: "Stop-the-world non-moving mark-sweep in mark-region style. Lazy per-page sweep. Bump allocation into free lines. LOS above about 8 KiB" (P03:148, M).
- As built: 256 KiB pages (`crates/ep9_heap/src/layout.rs:30`, M); 256 B lines (`crates/ep9_heap/src/layout.rs:36`, M); the largest small cell 8 KiB (`crates/ep9_heap/src/layout.rs:41`, M); a medium cell (above 256 B) uses the overflow allocator when the hole is short (`crates/ep9_heap/src/layout.rs:42-43`, M).
- Allocation order for a small cell: next hole in the current page, then recyclable pages, then lazy sweep, then a fresh page (`crates/ep9_heap/src/heap.rs:9-10`, M). The sweep recomputes the line marks from the live cells (`crates/ep9_heap/src/heap.rs:1826`, M).
- With S1 the same pages hold young and old cells, so ep9 has no separate mature space (D from `crates/ep9_heap/src/heap.rs:35-48`: old = marked, in place).
- Geometry reasons:
  - 256 KiB pages come from the R05 S0 recommendation (`docs/adr/H09-pages-and-side-metadata.md:59`, M). One mask finds all the metadata of a small page (`docs/adr/H09-pages-and-side-metadata.md:74`, M). A page-size change touches every emitter that bakes the mask and every unit (`docs/adr/H09-pages-and-side-metadata.md:52`, M); the unit header carries `heap_page_log2` (`docs/adr/H09-pages-and-side-metadata.md:76`, M).
  - 256 B lines: filled "as built" (`docs/adr/H09-pages-and-side-metadata.md:73`, M). No reason for 256 B over 128 B is recorded (M: H09:73 and `crates/ep9_heap/src/layout.rs:17` give none).
- Built around the mark-region heap: the parallel mark (S2a part 1) and one concurrent sweeper thread (S2a part 2) (`crates/ep9_heap/src/lib.rs:30`, M; P03:206, :211, M).
- Evacuation (S3): "Opportunistic Immix evacuation of sparse blocks. Objects pinned by CSS, FFI or Node-API are skipped ... No concurrent compaction, ever (N9)". Milestone M8 (M5 if a G7 cap fails at M2). Gate: RSS on the JetStream 3 JS subset at least 15% below S2 (est.) (P03:152, M; P09:172, :176, M). Not built (`crates/ep9_heap/src/lib.rs:31`, M).
- Contracts already set for S3: unit text holds no heap address, so S3 never patches unit text (P03:26-27, M); the identity hash is never the address and must survive a move (`docs/adr/H12-no-address-identity.md:22`, `:44`, M); line marks are ready "with no layout change" (`docs/adr/H09-pages-and-side-metadata.md:51`, M).
- Why non-moving first: "the recommendation is JSC/Immix-like rather than V8-like" (R05:4, M); P03:19 (above).

### (3) Status: PARTIAL
- Mark-region allocation with line marks: SAME idea, other sizes: 256 KiB pages and 256 B lines against 32 KB blocks and 128 B lines (D: compared with guide.md:241).
- Evacuation: PLANNED (P03:152, M8).

### (4) ep9 measurements that bear on it
- The G7 memory caps: peak RSS on v8-v7 at most 1.2x node 24 `--jitless` and at most 1.8x a pointer-compressed d8 `--jitless`; a failed cap at M2 moves S3 into M5 (P02:25, M).
- XR1-READ (the M2 engine-line read of record): max 0.7470 and 0.7408 against 1.2; 1.2155 and 1.2176 against 1.8 (DL:6978, M). MEMREAD splay 170.4 MiB = 0.76x node `--jitless`, 1.21x d8 (P03:239, M). D: the cap trigger did not fire, so S3 stays at M8.
- GC-BUDGET: octane-typescript peak RSS ratio 1.0372 (jit) and 1.1297 (jitless) for arm B1 against arm 0 (P03:248, M).
- multi-inspector-code-load peaks at 1.9 GiB RSS because ep9 keeps every compiled eval unit (R34:125, M). D: that cause is retention, not fragmentation.
- RK10 "The non-moving heap fragments": mitigations S3, an A/B with [Rust-GC-kit], nightly memory CI (`docs/plan/10-quality.md:227`, M). No fragmentation measurement was found in the files read (M: P03, 10-quality and R26 name the risk only).
- Engines: JSC uses 16 KB non-moving `MarkedBlock`s (`webkit@f30433b25dd Source/JavaScriptCore/heap/MarkedBlock.h:80`, M); ep9 follows the JSC non-moving model (P03:23, M).

---

## G17. Card-table write barrier, unconditional (guide.md:242)

### (1) What the guide says
- A card table, 1 byte per 512 bytes of heap, for old-to-young pointers, set with no branch: `shr addr, 9; mov byte ptr [card_base + addr], 1` (guide.md:242, M).

### (2) What ep9 decided and built
- Decision (H11, 2026-10-20): the JSC Riptide barrier. "One object-granularity barrier serves S1 and S2. S2 is incremental update with a retreating wavefront. It is not SATB" (`docs/adr/H11-barrier-and-atomics.md:23`, M; P03:73, M).
- Fast path: `if is_cell(v) && host.gc_state <= threshold { barrier_slow(host, slot, v) } else { slot.store(v, Relaxed) }`; the slow path does the store (P03:76-82, M; `crates/ep9_heap/src/barrier.rs:3-9`, M).
- S1 log: a BLACK small-page host turns GREY and its offset goes on its page's remembered list; a large-object host dirties the 512 B card of the slot (P03:113, M; `docs/adr/H11-barrier-and-atomics.md:120`, M). The list sits at page header +16; the LOS card table at `LargeHeader` +32 (`docs/adr/H09-pages-and-side-metadata.md:77`, M); `CARD_SIZE` = 512 (`crates/ep9_heap/src/layout.rs:65`, M).
- D: so ep9 has cards of the guide's size, but only for cells above 8 KiB (`crates/ep9_heap/src/layout.rs:41`) and only inside the slow path (P03:128, M).
- Elision: E1 no barrier when the value is not a cell; E2 a fresh host with no GC point since its allocation that has not escaped; E3 stores into roots (P03:133-138, M).
- Reasons recorded:
  - Option A (Riptide) chosen: "Same architecture in production; one barrier for both; no weak read barriers; non-cell stores free; no floating garbage" (`docs/adr/H11-barrier-and-atomics.md:54`, M).
  - Riptide evidence [J1]: "object granularity, cards were slower" (`docs/adr/H11-barrier-and-atomics.md:95`, M).
  - Option C (slot SATB pre + card post; [2 JVM collectors], Hermes) rejected: "Two checks per store, plus the SATB weak-read burden" (`docs/adr/H11-barrier-and-atomics.md:56`, M).
  - The guide's form (card mark only) is not a row of the H11 options table (M: `docs/adr/H11-barrier-and-atomics.md:52-59`). D: a card mark alone serves generations only; ep9's S2 marking needs the host to be re-greyed while marking runs (P03:114, M), which a card byte does not do unless cards become a rescan source (ep9 does that only for LOS arrays, P03:120, M).
  - R05 first proposed "Large element arrays use card or field remembering" (R05:66, M): this is the built LOS form.
- Freeze: the H11 "barrier contract" (the fast-path shape, the threshold, `BARRIER_VERSION`) froze at M1 exit (`docs/adr/H11-barrier-and-atomics.md:129`, M). D: a card barrier changes the fast path, so it needs a new barrier version and a reopen; the H11 reopen list (`docs/adr/H11-barrier-and-atomics.md:132-140`) names no trigger for it.
- Memory, D: one byte per 512 B over the 64 GiB cage of each isolate (`docs/adr/H22-isolates-and-realms.md:40`, M) is 128 MiB of reserved card bytes per isolate (64 GiB / 512). ep9's per-page lists cost nothing for a page with no remembered host (D from `docs/adr/H09-pages-and-side-metadata.md:77`: a pointer and lengths in the header, the array made on use).

### (3) Status: DIFFERENT
- ep9 chose a conditional, object-remembering Riptide barrier with one shape for S1 and S2, and cards only for large arrays (`docs/adr/H11-barrier-and-atomics.md:23`, `:54`, `:95`, M).

### (4) ep9 measurements that bear on it
- Fast path: aarch64 = cell test (2 instructions with the mask in a pinned register, 3 without) + `ldrb, ldrb, cmp, b.ls` + `str`; x86-64 SysV and Win64 = 3 + 4 + `mov` (the Rust compiler 1.99 -O3) (P03:103, M; `docs/adr/H11-barrier-and-atomics.md:75`, `:115`, M). `crates/ep9_heap/disasm-barrier.sh` checks it (`docs/adr/H11-barrier-and-atomics.md:5`, M).
- D: the guide's card mark is 2 instructions plus the store (guide.md:242). It is shorter, but it runs on every reference store and gives no E1 skip for non-cell values unless a compiler proves the value type (G).
- Slow-path share, octane-typescript, linux-x64, jit build, cachegrind self Ir: `barrier_slow` 1,909,082; `barrier_slow_shape` 29,745; `log_store` 59,942,837; `new_cards` 96; `ep9_keep_barrier_slow` 20,178,613; `ep9_keep_barrier_slow_shape` 156,768 (M: `docs/research/artifacts/m2-month13-alloc-simd/jit-delta-handlers.tsv:1097-1105`). Sum 82,217,141 of 52,130,369,314 Ir = 0.16% (D; the total is at `docs/research/artifacts/m2-month13-alloc-simd/jit-delta-read.md:26`, M). The inlined fast path is not in these rows (G).
- Cost while marking (S2b, not built): every cell store calls the slow path and pays two fences; Riptide reports about 5% with the re-check inlined (`docs/adr/H11-barrier-and-atomics.md:83`, M).
- Engines:
  - JSC: one `cellState` compare against `barrierThreshold()` (`webkit@f30433b25dd Source/JavaScriptCore/heap/HeapInlines.h:105-117`, M).
  - V8 13.8: a page-flag test on the host and value chunks, then a slot-exact OLD_TO_NEW remembered set (`v8@13.8.500258 src/heap/heap-write-barrier-inl.h:25-48`; `src/heap/heap-write-barrier.cc:371-377`, M).
  - SpiderMonkey: a store buffer with a whole-cell buffer (`SpiderMonkey@ec287ddb045c js/src/gc/StoreBuffer.h:62`, `:138`, M).
  - D: none of these three JS barriers is an unconditional card mark (from the lines above; G for paths not read).

---

## G18. Conservative stack scanning + pinning (guide.md:244-248)

### (1) What the guide says
- Use conservative stack scanning (CSS) + pinning, not exact stack maps and `Handle<T>` / `Rooted<T>` (guide.md:245-246, M).
- A stack word that points into a nursery or Immix block pins that object or line for the cycle; the rest stays movable (guide.md:247, M).
- It claims this "cuts runtime C/Rust FFI friction by 70%" and "makes AOT-via-C/[C-backend] integration trivial" (guide.md:248, M). G: the guide gives no source for 70%.

### (2) What ep9 decided and built
- Decision: "Conservative scan of native stacks (Rust, JIT and AOT frames) after a callee-saved spill. Precise elsewhere: `Local<'s,T>`, `Global<T>`, `ScratchRoots`; lint bans `Vec`/`HashMap` of `Local`. Unit RW data visited precisely" (`docs/adr/H10-rooting.md:23`, M; diagram `:26-38`, M; P03:5, :40-51, M).
- Reasons recorded:
  - "the Rust compiler cannot emit stack maps" (`docs/adr/H10-rooting.md:16`, M); with handles or shadow stacks as the only other choice for Rust frames (R05:127, M).
  - Rooting APIs are the most expensive part of Rust engines: [Rust-engine-1] about 8k bind/unbind/scope calls, [Rust-engine-2] about 2.2k `Handle` uses, [Rust-engine-3] refcount rooting 10-18% of mutator time (`docs/adr/H10-rooting.md:17`, M).
  - Precedent: JSC, Oilpan, [browser-JS-engine] run CSS over a precise heap (`docs/adr/H10-rooting.md:68`, M; P03:23, M).
- `Local` is the value, not a handle: "a `Local` costs nothing: no handle scope, no rooting call" (`crates/ep9_vm/src/abi/local.rs:1-5`, M).
- Pinning: "pin for this GC" (`docs/adr/H10-rooting.md:30`, M). S0-S2 never move cells (`crates/ep9_heap/src/css.rs:9`, M). S3 will skip CSS-pinned objects (P03:152, M). Cost recorded: "CSS cannot be proven sound ... Objects found by CSS are pinned for that GC, so S3 skips them" (`docs/adr/H10-rooting.md:58`, M).
- The rules that make CSS hold in Rust (from the R05 probe, R05:119, M):
  - spill all callee-saved registers per ABI (`docs/adr/H10-rooting.md:48`, M);
  - interior and one-past-end pointers resolve through the VO bitmap or the LOS chunk table (`docs/adr/H10-rooting.md:49`, M; `crates/ep9_heap/src/css.rs:7-8`, M);
  - safepoints at calls only (`docs/adr/H10-rooting.md:51`, M);
  - no `Local` in Rust heap containers: types + `xtask gc-lint` + a debug on-stack check + GC-stress (`docs/adr/H10-rooting.md:50`, `:83`, M).
- The value encoding helps: a cell `Value` is the raw address and encoded doubles start at 2^49, above the cage, so the scan needs no untagging (`crates/ep9_heap/src/css.rs:12-13`, M; P03:66, M).
- JIT frames: T1 v1 has "No GC stack map in v1"; JSC scans conservatively (`docs/adr/H38-baseline-tier-t1.md:52`, M).
- AOT frames: the canonical frame and the same spill trampolines; "No stack maps are needed while the heap does not move" (`docs/adr/H10-rooting.md:40`, M; P03:53, M). A2 gate row "GC-stress clean with AOT frames" has CI evidence (`docs/plan/13-execution-modes.md:931`, M).
- Where ep9 does more than the guide:
  - Precise roots stay for Rust heap memory: handle table, scratch roots, root sources, root ranges, weak sources (`crates/ep9_heap/src/roots.rs:3-12`, M), because CSS cannot see a reference held only in a Rust `Vec` (probe S7: P03:67, M).
  - The VM register file is scanned precisely (P03:44, M).
  - Each isolate scans only its own thread's stack (`docs/adr/H10-rooting.md:42`, M); CSS finds only cells of its own cage (`docs/adr/H22-isolates-and-realms.md:41`, M).
- If moving is ever added: JIT and AOT frames switch to precise maps from the H29 deopt metadata (`docs/adr/H10-rooting.md:60`, M).
- "AOT via C/[C-backend] is trivial": ep9 emits AOT text with its own `ep9_masm`, so call-only safepoints hold there (P03:69, M). R05 records that [C-backend] code can hide pointers as derived or one-past-end values or in SIMD lanes; this is mitigated, not proven (R05:132, M). D: ep9's record does not support "trivial".

### (3) Status: SAME
- CSS of native stacks + pinning over a precise heap, no stack maps, no handle scopes (`docs/adr/H10-rooting.md:23`, M). ep9 adds precise root APIs and a lint for Rust heap memory (D: more than the guide asks).

### (4) ep9 measurements that bear on it
- SP-GC gate: 0 missed live objects in 10^6 random safepoints per ABI (P09:245, M; `docs/adr/H10-rooting.md:74`, M). G: its result sits in the M0 spike review, not read here.
- The CSS probe (macOS arm64, the Rust compiler 1.99, opt-level 3): without the spill, S1, S2, S3 and S7 were missed; with the spill every plain, interior and compressed case was found; S6 (high-tagged NaN-box) and S7 (Rust `Vec`) were missed (R05:119, M); ep9 covers S6 by the encoding and S7 by `Global<T>` / `ScratchRoots` (P03:66-67, M).
- test262 under generational GC-stress (a minor GC before every allocation): 0 new failures; the slowest shard 1.25x (`docs/adr/H11-barrier-and-atomics.md:121`, M).
- Engines:
  - JSC gathers conservative roots from machine threads (`webkit@f30433b25dd Source/JavaScriptCore/heap/Heap.cpp:819`, M).
  - V8 13.8: CSS is an experimental flag unless built with direct handles (`v8@13.8.500258 src/flags/flag-definitions.h:463-470`, M); direct handles are off by default (`v8@13.8.500258 gni/v8.gni:141`, M).
  - SpiderMonkey uses precise `Rooted` (`SpiderMonkey@ec287ddb045c js/public/RootingAPI.h:1157`, M).

---

## G20. The phased roadmap, months 1-9 (guide.md:269-297)

### (1) What the guide says
- Phase 1, months 1-2: value, shapes, `JSObject`, Latin-1/UTF-16 strings, a CSS nursery + mark-sweep/Immix GC; parser -> scope analyzer -> register bytecode + tail-call interpreter; test262 CI (guide.md:273-276, M).
- Phase 2, month 3: `FeedbackVector`, CacheIR ICs, fuses; "3x-5x" over an uncached interpreter (guide.md:278-281, M).
- Phase 3, months 4-5: AOT native: bytecode -> CFG-SSA HIR, static passes, a C backend or [Rust-codegen] object, pure AOT mode (guide.md:283-287, M).
- Phase 4, months 6-8: speculative JIT + hybrid: a CacheIR-to-HIR lifter on a background thread, FrameState + deopt to the interpreter, entry swap (guide.md:289-292, M).
- Phase 5, month 9+: escape analysis, mutable heap numbers, loop OSR, concurrent GC marking (guide.md:294-297, M).

### (2) What ep9 planned, and where it is

**ep9's plan rules (M).**
- The M2 gate is hard: no JIT tier that runs JS starts before T0 reaches the V8 `--jitless` speed line (P09:4, M; P09:36, M).
- The AOT lane never gates M2, M5 or M7 (P09:39, M). v1 (M8) ships JIT mode, A1 artifacts and AOT-jitless mode; baseline-AOT, optimized-AOT, hybrid and HINTED facts ship only if their kill rule passes (P09:7, :191-199, M).
- Calendar months do not apply; PM is a size of work (P09:8, M).

**Calendar, M (git tags at ba6461f5).** First commit 2026-10-21 (ea31dcb4); tag `m0-exit` 2026-10-26; tag `m1-exit` 2026-11-06; tag `m2-exit` 2026-12-03. "Month 16" is M2 month 10 (DL:6857, M). D: ep9 "months" are plan periods; M0 to the M2 exit took about 6 calendar weeks.

| Guide phase | ep9 milestone and plan cite (M) | ep9 state at ba6461f5 | Status |
|---|---|---|---|
| P1 bedrock VM (months 1-2) | M0: value, cage, header, GC S0, bytecode v1, VM stack, frames, test262 runner, shapes v0, IC v0, strings v0 (P09:69). M1: full shapes, elements kinds, strings v1 (ropes, slices, thin, atoms), GC S1 (P09:86) | M0 and M1 exit tags exist (M). GC S0 and S1 built (`crates/ep9_heap/src/lib.rs:28-29`, M). test262 53,117 / 53,616 = 99.07% (DL:7086, M) | SAME scope; ep9 adds the dual-mode contracts A0 (P09:5, :210, M) |
| P2 ICs, CacheIR, fuses (month 3) | M1: "CacheIR-like ICs ... Megamorphic stub cache"; fuse registry in M1-M2 (P09:86-87) | Built in M1 (M: P09:86 scope; G for the depth: other maps own G8, G9) | SAME place (inside M1) |
| (none) | M2: the hard interpreter speed gate: Octane-7 at least 1.33x QuickJS, v8-v7 at least 1.0x node `--jitless`, TS, G7 memory caps, Splay at least 1.0x (P09:101-113) | M2 exit read 2026-12-03, "ALL-4-COLUMNS-EXIT-0" (DL:7003, M); it took plan months 7-16 (DL:6857, M) | ABSENT in the guide |
| P3 AOT native (months 4-5) | A1 bytecode AOT (M4); A2 unit machinery (after M1); A3 baseline-AOT built on T1 (M5; gate at M8 exit, or M5 exit if D16); A4 optimized-AOT and hybrid on T2 (M7) (P09:208-216) | A2 built, gate rows with CI evidence on 2026-11-15 (`docs/plan/13-execution-modes.md:918-931`, M). A1 design 2026-12-08 (DL:7058, M). No A3 or A4 code: no `--baseline` build path (M, grep) and no `ep9_opt` crate (M, `git ls-tree crates/`) | DIFFERENT: native AOT code comes after T1 and is kill-gated |
| P4 speculative JIT + hybrid (months 6-8) | T1 baseline (M5); T2 = CFG SSA, off-thread compile, deopt, OSR, watchpoints (M7); hybrid only if K-A4P passes (P09:139, :160, :198) | T1 unlocked 2026-12-04 (DL:7023, M); `ep9_baseline` holds only infra (`crates/ep9_baseline/src/lib.rs:1-15`, M). T2 not started (M: no crate) | DIFFERENT: two JIT tiers; hybrid conditional |
| P5 peak (month 9+) | M9 top tier (LICM, load elimination, escape analysis), optional (P09:187). OSR in M5 (T1) and M7 (T2) (P09:139, :160). S2b concurrent marking in M5 (P09:139; P03:151) | S2b designed 2026-12-08 behind a switch that is OFF by default (DL:7060, M); not built (`crates/ep9_heap/src/lib.rs:31`, M) | DIFFERENT: concurrent marking and OSR come earlier in ep9 |

**The GC part of the roadmap.** The guide puts "Conservative-Stack Nursery + Mark-Sweep/Immix GC" in phase 1 (guide.md:274, M) and "Concurrent GC Marking" in phase 5 (guide.md:297, M). ep9: S0 (M0) -> S1 (M1) -> S2a (M2) -> S2b (M5) -> S3 (M8) (P03:146-153, M). S0, S1, S2a are built (`crates/ep9_heap/src/lib.rs:28-30`, M). The S2b gate read waits for T1 S6 and the first inline allocator (`docs/plan/notes/s2b-design.md:21`, M).

**Reasons recorded for ep9's order (M).**
- The hard gate and "no JIT code before M2" (P09:4, :36).
- AOT calibration: Static Hermes still has no speculative tier; [AOT-language-VM] keeps about 276 AOT branches; [JVM] removed [JVM-AOT]; "So the A-stages are estimates with kill paths" (P09:321-325).
- A3 gate level: baseline-class AOT gives 1.6-2.8x its interpreter; if baseline-AOT is under 1.3x T0, the M5c fallback applies (P09:220, :224-228).
- A4: "optimized AOT code gives no feedback for free, so hybrid needs an instrumented re-tier" (P09:221).
- Effort calibration: an interpreter at V8 `--jitless` speed 2-4 PY; a baseline JIT 1.5-3 PY; Maglev about 114 PM; total M0-M8 about 285-524 PM (est.) (P09:314-319, :327). D: the guide's 9 months for all 5 phases is far below this size.
- The 2026-11-30 redesign kept the order and opened the T1, RT and AOT lanes in parallel (DL:6957 RD-7, M).

### (3) Status: DIFFERENT
- The scope of phases 1-2 matches ep9's M0-M1. ep9 adds a hard interpreter gate, puts native AOT after T1 with kill rules, and puts concurrent marking and OSR in M5, not at the end (P09:4, :36, :139, :208-216, M).

### (4) ep9 measurements that bear on it
- Speed at tag m17-p7 against node 24.22 `--jitless` (V8 13.6), ep9-x64, jit / jitless build: v8-v7 1.170 / 1.192; TS 1.065 / 1.069; splay 1.219 / 1.217; Octane-7 against QuickJS 1.967 / 2.005; JetStream 0.614 / 0.620 (DL:7099, M).
- R34: the JetStream gap is code load and eval compile (28.6% of the log gap), RegExp (20.1%) and promises (15.0%) (R34:108-111, M). Both builds run T0 (R34:10, M). D: the guide's next phase (native AOT) does not act on these causes.
- No ep9 measurement of the guide's "3x-5x from ICs" was read (G; G8/G9 maps own it).
- Owner context: V8 13.8 keeps the same GC defaults read here (Scavenger, `minor_ms` false, CSS experimental, direct handles off) (`v8@13.8.500258 src/flags/flag-definitions.h:463-470`, `:3120`; `gni/v8.gni:141`, M). D: the move to V8 13.8 does not change the G15-G18 comparisons.

---

## 5. Notes for the judge (D unless marked)

```
 G15  keep: the T1 allocator (after S6) must also write word0 and the VO bit (TSC:65-71, M);
      the guide's 5-instruction form is not enough for ep9's CSS
 G16  open point: the 256 B line size has no recorded reason (H09:73, M); S3 design can read it
 G17  no change: the record (H11:54, :56, :95) rejects the form; the barrier contract is Frozen (H11:129, M)
 G18  no change: same model, already built and gated (SP-GC, A2 GC-stress with AOT frames)
 G20  no change: the order has written reasons (P09:4, :36, :208-228, :314-327); calendar months differ by design
```

R20 note: `docs/research/20-bestfit-data-structures.md` holds no decision on G15-G18; its GC lines are an arena that does not fit GC objects (`:56`), the unkeyed ephemeron hasher (`:118`, `:233`) and a page-list bitset (`:167`) (M).
