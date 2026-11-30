# H38: Baseline tier T1: frame form, IC address form (NL-2), code memory

<!--
Lane L3 (T1-DESIGN), architect draft, 2026-11-30, with the fix round of the same day (checks CK and CX). Read only: 0 builds, 0 runs, 0 git writes.
Filed 2026-12-01 by the records lane (DL M16-ADR-FILE) with the re-check fixes T1-R1 (the K-set cites, by the re-check map), T1-R2 (T12 is a dated note;
no line of P13 moves) and T1-R3 (no linked heading changes). S = the orchestrator scratch root (not in the repo). The cites below are true at T;
the "Done 2026-12-01" cells of the S0 list name lines after the filing, which moved no cited line.
Number: H38 = this ADR; H39 = the x86 TS root cause (orchestrator decision M6-ORCH-1972 (3), M: OD). M: `ls T/docs/adr` ends at H37-hint-side-table.md.
Doc 13 uses the label "H38" for a row that was never written (P13:711, :758); the S0 list moves that label.
Marks: M = read in a file. D = derived from M facts. G = a guess.
Short names: T = the tree S/m2/wt/m16-base at f6acf74d06727699a3b9a90eda1cb0361914aca2 (M: git rev-parse HEAD).
T = 99fe4ec749be653c7a8249d29ade510f99facfb8 + the base merges A1H-JOIN and TEST-SPLIT. The 2 merges change 14 files (M: `git diff --stat`); this draft cites none of them by line.
They add the crate `ep9_hints`; no `Cargo.toml` but its own names `ep9_masm` (M: grep in T).
Hnn:L = T/docs/adr/Hnn-*.md line L. P02, P03, P04, P08, P09, P13 = T/docs/plan/02-architecture.md, 03-gc.md, 04-execution.md, 08-repo.md, 09-milestones.md,
13-execution-modes.md. AR = T/docs/adr/README.md. DL = T/docs/decisions-log.md. Code paths are under T/crates/.
Length: the template asks for 60 to 150 lines (TEMPLATE.md:9); the accepted ADRs have 123 to 940 lines (M: wc -l).
E = the local clones of V8, WebKit and Firefox (heads: RA:9-15; not in the repo). RD = S/m2/m16/redesign (copy: docs/research/artifacts/30-m2-redesign/).
RA, RB = t1/research-engines.md, t1/research-ep9.md of this lane (copies: docs/research/artifacts/31-m2-month16-lanes/t1/).
KS = lanes/kset/design.md (the K set design; NL-1 is its §4). CK = lanes/t1/check.md. CX = lanes/check-rt-kset.md. The copies of KS, CK and CX
are in docs/research/artifacts/31-m2-month16-lanes/ (kset/design.md, t1/check.md, check-rt-kset.md); the KS line numbers are those of the copy.
OD = S/m1m6/decisions.md:2376 (the orchestrator log, row M6-ORCH-1972; its items (1) to (3); the public row is DL M16-ADR-FILE). OD2 = the same file,
:2373 (row M6-ORCH-1969, the xtask PR `m2m16/l0-adr-max`).
-->

| Field | Value |
|---|---|
| Status | Draft (2026-11-30). "Draft" is the README §2 word (M: AR:21-34), and the exit tool reads only Draft, Not started, Accepted and Frozen (M: `T/tools/xtask/src/exit/records.rs:690`). Orchestrator decision (2) (M: OD) |
| Fix by | Accept 2026-12-03 (M: RD/redesign.md:377). Built in M5 (M: P09:138-140) |
| Freeze point | By part; see "Freeze table" (the README §3.4 form, M: AR:84) |
| Origin | New (plan status N). RD D-7 and §7 action 7 (M: RD/redesign.md:148, :342); DL RD-7 (M: DL:6957). 02 §6 has no table row for it: its row is a dated note on P02:154 (2026-12-01), and AR:3 and the 2 linked headings keep "H1-H37" (S0 list row 3). P13 §7.3 decided "no new H row" (M: P13:702); its dated note of 2026-12-01 on that line names H38 (S0 list rows 1, 2). So the accept is a plan change: see "S0 list" |
| Crates | `ep9_baseline` (new), `ep9_masm`. This row restates no value of H14, H16, H29 or H34 (the rule of P13:707); each change there is a Change-log row in that ADR |
| Owner (plan role) | JIT/platform lead (M: AR:118) |
| Validated by | The stage tests under "Validation"; MODES-CHECK w62 (M: RD/redesign.md:363); the M5 gates (M: P09:142-149) |
| Plan sources | P04 §1, §4, §5, §11; P13 §2.2, §3.3, §3.4, §11A; P09:36-37, :138-149; P03:38-54 |

## Context

- T1 is the next tier (M5). It is also the A3 baseline-AOT emitter and the M5c generator (D13; M: T/docs/plan/11-decisions.md:99; P04:57, :325). So its body form must work in JIT code and in unit text.
- No tier may run JS before the M2 gate (M: P09:36). Tier-agnostic JIT infra behind `jit` may start now (M: P09:37; DL:6957). `ep9_baseline` does not exist; `ep9_masm` has 2 finalizers and no encoder (M: `ls T/crates`; `ep9_masm/src/stream.rs:7-8`).
- The named load is 34.3% of TS cycles (M: RD/r3-engine.md:99). T0 walks 4 dependent loads to the IC key at each site (M: `ep9_vm/src/interp/mod.rs:456-459`, `feedback.rs:98-103`, `ic.rs:386-392`). The receiver side is 2 loads (M: `ep9_vm/src/ic.rs:370-373`).
- The text "4 loads vs 1" (M: RD/r3-engine.md:115, :265) counts 2 different points. Like for like, V8 has 2 loads to the key and JSC Baseline has 1 (D on M: RA:230-237; `E/v8/src/execution/frame-constants.h:793-794`; `E/webkit/Source/JavaScriptCore/jit/JITInlines.h:557-560`).
- V8, JSC and SpiderMonkey walk the long chain once per frame and keep a short handle: a frame slot (V8, SM) or a pinned register (JSC) (M: `E/v8/src/builtins/x64/builtins-x64.cc:1985-1991`; `E/webkit/Source/JavaScriptCore/jit/JIT.cpp:653-658`; RA:243-248).
- Depends on: H14 (frame, placement (b)), H15 (handler ABI), H16 (vector, K2, K6), H29 (records), H34 (kinds, finalizers), H24 and H35 (the offset <-> pc table format), H10 (roots), H28 (W^X), H27 (features), D13, D21. Depended on by: A3 (H33-Q3, H35), T2 (M7), M5c.

## Decision

| # | Item | Choice | Why (mark) |
|---|---|---|---|
| D1 | Frame form | **Shared.** A T1 frame is the canonical VM frame that the caller pushed, on the VM register stack (placement (b)). T1 adds no frame kind and no header word of its own. **Boundary rule:** at each bytecode instruction boundary each register is in its frame slot; only the accumulator is outside (x0 / rax) | Frozen: H14:22, :66, :137 (M). All 3 engines share the frame with their interpreter (M: RA:46; `E/firefox/js/src/jit/BaselineCodeGen.cpp:2038-2041`). Then OSR in, exit to T0 and a lazy deopt are jumps, and no stack map is needed (D) |
| D2 | Native control form | T1 uses the forms that exist. Entry: the production slot entry `NativeEntry (cx, fp) -> acc`, called by the T0 cold arm `enter_native`. Calls out: `RuntimeTable::call_any`. Registers: `Cx` x28 / r15, VM fp x26 / r13, acc x0 / rax. The hot handler-ABI arm is route T0-NATIVE-ARM, a car (H38-Q1) | M: `ep9_vm/src/layout.rs:54-57`; `ep9_vm/src/native.rs:5-13`; H14:58, :66; P13:835. So the first T1 JS stage changes 0 T0 handlers (D) |
| D3 | IC and feedback address (NL-2), one form for T0 and T1 | **The IC base of a frame is the FEEDBACK cell of its function. It is at most 1 load away from the frame: header slot `feedback` at fp-9 (FRAME 3).** Key of slot i = `[base + 24 + 16*i]`. T0 reads the slot at each IC site. T1 reads it 1 time per entry into its data register x27 / r14, then each IC is 1 load. The form is built in 2 steps: step 1 = NL-1 (car 3), the FunctionInfo word; step 2 = the NL-2 car, the frame slot. See "NL-2" below | M: K2 entry and cell layout `ep9_vm/src/feedback.rs:48-60`; step 1 KS:416, :453. V8 form for T0 (M: `E/v8/src/execution/frame-constants.h:793-794`), JSC form for T1 (M: `E/webkit/Source/JavaScriptCore/jit/JITInlineCacheGenerator.cpp:156-157`) |
| D4 | Stack maps and GC safepoints | **No GC stack map in v1.** T1 safepoints are RuntimeTable calls and polls only. At a safepoint each frame slot holds a valid Value (D1). A Value that lives across a runtime call is in a frame slot or in a callee-saved register. The infra item "stack maps" means **site tables**: (1) the one offset <-> pc table of P13:842 note (11): per code object, one list of (bytecode offset, pc offset) pairs with no absolute address; offset -> pc gives each `JumpLoop` target and each handler entry, and pc -> offset serves a sampler and the jitdump lines; (2) the H29 poll and call records; (3) unwind info. **H38 owns no table format.** The format of (1) is a fill of H24 "AOT parts" and of H35 at the A3 gate; T1 builds its table in that form, so A3 adds no second form. `CodeDesc` stack maps stay empty | M: H10:23, :40; P03:40-44, :53; P13:237; P13:842 note (11); H24:84; H35:35; H14:94. V8 and SM trace every frame slot, JSC scans conservatively (M: `E/v8/src/execution/frames.cc:4337-4348`; `E/webkit/Source/JavaScriptCore/heap/Heap.cpp:816-819`; RA:197-203) |
| D5 | OSR entry from T0 | **The T1 loop entry is the one that P13:842 note (10) decides (route T1-LOOP-ENTRY).** P13 §3.3 gets **T12 "OSR into Baseline"** as a dated note in the cell of its T7 row (P13:336), not as a new row, so that no line of P13 moves (T1-R2). T12 points to that note and adds no rule: T0 to Baseline at a `JumpLoop` budget poll; **no frame copy**; no slot write. The cold arm of `JumpLoop` calls `TierHooks.on_osr`; the call is in every build, and a missing hook is a no-op (R14). The pc of the `JumpLoop` target comes from the note (11) table (D4), and control continues there with (cx, fp, acc). Fix-up: load the data register; under FRAME 3 repair fp-9 if it is undefined. The entry needs no H29 `osr-entry` record; if the KIND row reads H29:97 as a rule for T1 too, the record is an append with an empty value list. G8 is 0 in both readings. An exit to T0 at a boundary needs no frame rebuild; in the hot-arm form it is a tail jump to `cx.table[*pc]`, as the `unwind` and `deopt` table entries do (M: `ep9_vm/src/layout.rs:103-108`, `:120-124`) | M: P13:842 notes (10), (11); P13:330-340 has no such row (T7 is T0 to Opt with a frame copy, P13:336); H29:60, :97, :113; the hooks P13:193, :196. The same 3-step form in 3 engines (M: `E/v8/src/builtins/x64/builtins-x64.cc:5973-5982`; `E/firefox/js/src/jit/BaselineCodeGen.cpp:1683-1692`; RA:257-264) |
| D6 | Code memory and W^X | As built in `ep9_platform`: one process code range, a chunk per isolate, `WxMode::DEFAULT` (MapJit on macOS arm64, Protect elsewhere). **Write once:** published bytes never change. **Publish order:** write, close (RX + icache flush), register unwind info, add the registry entry (kind Baseline), write jitdump, then write the dispatch slot last. v1 compiles and writes on the isolate's own thread. No veneer in T1 v1: each call out of a code object is register-indirect through the isolate table (x28 / r15). T1 v1 has no direct (pc-relative) call out of its code object, so the text of 2 isolates is the same bytes (R3). `bti c` at each indirect entry; tail jumps through x16 / x17. `ep9_masm` keeps `forbid(unsafe_code)`; code memory stays in `ep9_platform` | M: `ep9_platform/src/jit/mod.rs:1-34`, `:58-76`; H28:39; H16:23, :105; P13:838, :839; H14:65; H34:91; P04:149; H21:54; `ep9_masm/src/lib.rs:25`. Other engines also write JIT code under a W^X window (M: `E/firefox/js/src/jit/JitOptions.cpp:312-319`; `E/webkit/Source/JavaScriptCore/jit/ExecutableAllocator.h:277-315`). In contrast to ep9, V8 and SM patch baseline code after the publish (M: P13:838) |
| D7 | Mode rules | T1 adds **no** mode branch, also not in its `ep9_vm` wiring (R14). See "Mode rules" below | M: P13:44, :246-247, :348 |
| D8 | Hotness and trigger (v1) | A function that has a vector and is the running function at a T0 budget poll is hot (a sample, in the cold poll; the sample calls `TierHooks.on_hot`, P13:193). T1 call sites count their callee in the planned `hotness` word. An exact T0 counter is a later car (H38-Q5) | M: P13:264, :820, :836-837; `ep9_vm/src/interp/slow/mod.rs:160`; budget 10,000 units `ep9_vm/src/interp/mod.rs:71`. G: the time to T1 with a sample |
| D9 | Encoder | An own encoder inside `ep9_masm` for the T1 instruction subset (aarch64 and x86-64). 0 dependencies | M: dep-guards check 21, `T/.github/scripts/dep-guards.sh:454-456`. P04:144 names dynasmrt: a plan fix (D). G: an own subset costs less than a second relocation model |

### NL-2: the address chain, the options and the G8 status

```
 today, FRAME 2   T0 IC   [fp-4] -> FunctionInfo -> [.feedback] -> unit slot -> [slot] -> cell -> [cell+24+16i] = key              4 loads  (M)
 step 1, NL-1     T0 ring [fp-4] -> FunctionInfo -> [.vector] -> cell -> [cell+24+16i] = key                                       3 loads  (M: KS:416)
 step 2, FRAME 3  T0 IC   [fp-9] -> cell -> [cell+24+16i] = key                                                                    2 loads  (D)
                  T1 IC   entry: x27/r14 = [fp-9]           site: [x27+24+16i] = key                                               1 load   (D)
 receiver side    all     [fp+8*o] -> object -> [word0] = ShapeId                                                                  2 loads  (M)
```

| Form for T0 | Loads to key | Frozen part it changes | Verdict |
|---|---|---|---|
| **F: frame slot fp-9** (V8, SM) | 2 | H14 "frames core", 1 rewrite row: the header list (H14:22); 9 header slots, receiver at fp-10, mapping `o < 0` to fp + o - 9 (H14:24, :27-28, :125, :127, :137); the vector paragraph (H14:42); the Rules row "T0 finds the vector through fp-4" (H14:86); the Rules Check that reads `FRAME_VERSION` = 2 (H14:89); "every tier reaches the vector through fp-4" (H14:104); FRAME 2 to 3 (M: the H14 lines; `ep9_vm/src/frame.rs:46`; `ep9_vm/src/versions.rs:104`) | **Taken (step 2).** The slot lives and dies with the frame, so no frame switch can leave a wrong base (D) |
| R: pinned register, a 5th handler argument (JSC) | 1 | H15 "dispatch core": handler type, "a trait bound rejects a 5th", reopen trigger (M: H15:27, :125, :135) | Not taken. Each return must load the caller's base again, so it needs form F or the long chain too (D) |
| C: a `Cx` word "current vector" | 2 | H14:42 text only (G) | Not taken. Each frame switch (return, unwind, resume, deopt, OSR) must write it; one missed write lets an IC read the vector of another function (D) |
| N: a cache word in FunctionInfo | 3 | none: a private field at the end, with no export (M: KS:454, :460); one H14:42 clarify note (M: KS:484) | **Taken as step 1 of F: it is NL-1 (car 3).** In step 2 each header writer copies this word to fp-9 (M: KS:453-463; CX:135-139) |
| Abs64 in T1 code, as built | 1, T1 only | none (M: `ep9_masm/src/jit.rs:9`) | Not the T1 form: a per-isolate address in the text, no use in unit text, and it needs a no-move rule at S3 (M: P13:831; P03:152). It stays for T2 |

- **Step 1 = NL-1 (car 3; KS §4.2).** `FunctionInfo` gets the word `vector: Cell<u64>` at its end (M: KS:453-454; the rule "New fields go at the end", `ep9_vm/src/function_info.rs:54-55`). It holds the FEEDBACK cell bits, or UNDEFINED while the function has no vector. **The empty value is UNDEFINED, not 0** (CX X-1): step 2 copies the word into a frame slot, every word of the VM stack is a valid Value (M: H14:40), and a feedback slot never holds 0 (M: `ep9_vm/src/feedback.rs:82`). One writer: `feedback::make`, after its `fi.feedback.set` (M: `feedback.rs:183`; KS:456); the 3 constructors set UNDEFINED (M: KS:456). One reader: `ic::entry_fi`, in the one-byte forms of the 4 ring handlers 0x21, 0x9e, 0x24 and 0x25 (M: KS:458): there 4 loads become 3. No `FI_VECTOR` export and no VM_LAYOUT move (H38-Q8). NL-1 has its own arms K and L and its own count lines, and it changes no frozen line (M: KS:91-92, :465-490). If NL-1 leaves car 3 (M: KS:515), step 2 is not stopped: the NL-2 car then adds the word itself (D).
- **Step 2 = the NL-2 car (FRAME 3).** (1) **Every header writer stores the word in fp-9** (the cell, or UNDEFINED). There are 3 header writers (M: grep of the `slot::CALLER_FP` stores in `ep9_vm/src`, 4 stores in 3 functions): `push_frame` (`ep9_vm/src/call.rs:70`, header stores `:94-106`); `write_call_header` (`call.rs:1059`, stores `:1071-1078`), which the x86-64 call fast path and `forward_frame` use (M: `ep9_vm/src/interp/ops.rs:2219`; `call.rs:1913`); `write_construct_frames` (`ep9_vm/src/construct_ic.rs:203`, 2 headers: the stub `:215-222` and the callee `:223-230`). `push_resume_frame` and `push_construct_stub` write through `push_frame` (M: `call.rs:163`, `:946`). A stub header gets UNDEFINED, because the FunctionInfo of a stub has no vector (D). The fast call path loads `fi.feedback` today for its count test (M: `ops.rs:523`), so a push costs about 1 load and 1 store more (D; G for the time: the word is on another cache line than `fi.feedback`, KS:461). (2) Each IC site that has a frame reads fp-9 in place of the chain: 33 call sites of `feedback::vector` in 10 files (M: grep); for the 4 ring handlers `ic::entry_fi` is the 1 swap point (M: KS:511). (3) `feedback::make` at a poll also writes fp-9 of the frame it runs for. (4) **Repair rule:** a site that reads undefined goes cold; the cold body walks the fp-4 chain and writes fp-9. V8 does the same (M: `E/v8/src/interpreter/interpreter-generator.cc:2484-2491`). So the 4 vector moments and the recorded feedback do not change (D on M: H14:42).
- **Why a slot cannot be stale: 2 premises.** (P1) A vector is made 1 time and never replaced: `make` runs only when `fi.feedback` is null (M: `ep9_vm/src/feedback.rs:112`, `:133`, `:144-184`). The unit lives as long as the isolate (M: `feedback.rs:79-82`). (P2) Every header writer stores fp-9 with the word of the frame's own function (step 2 (1)). A frame is pushed over old stack words. Without P2 the slot can keep the cell of another function; that word is not undefined, so the repair rule does not fire, and an IC reads the wrong vector (D; CK B2). R12 (a) holds P2. With P1 and P2 this closes RA open item 4 (D). New rule: no vector is replaced or freed while a frame of its function lives.
- **T1 does not wait for NL-2.** Before FRAME 3, the T1 entry loads x27 / r14 by the fp-4 chain (3 loads per entry), through the export `FI_FEEDBACK` that exists (M: `ep9_vm/src/layout.rs:222`). The T1 body is the same in both cases (D). T1 runs only for a function that has a vector (M: P13:820).
- **G8 status.** Step 2 (form F) is 1 **rewrite** of H14 "frames core": one Change-log row for all the lines of row F (H14:22, :24, :27-28, :42, :86, :89, :104, :125, :127, :137). One row is G8 +1, not more (the form of M: DL:6110, where 2 rules and 2 Rules rows are 1 row). It is spent at the merge only, after the MERGE word (M: DL:6110, DL:6139). It needs the README §3.2 set: review record, benchmark, a second reviewer from another plan role, a dated DL line (M: AR:65). **The G8 cap row:** the month-16 list of rule 69 has no NL-2 line (M: DL:6927: SET-16, LEVER-23, DEPS, SAFETY), and the redesign rows write no G8 line (M: DL:6951-6962). So the NL-2 KIND row, before the box, names its cap row: a SWAP row into a freed lever row of DL:6927, or the DL row that ends rule 69 for the train (G: the orchestrator picks). Step 1 (NL-1) spends 0; if a reviewer reads its H14:42 note as a rewrite, the word moves into the NL-2 car and its 1 row (M: CX:130; KS:484). **H15 "dispatch core" is not touched:** the handler type, the ABI and the 4 arguments stay (D on M: H15:24-28). So the label "H15 core / handler ABI" of RD/r3-engine.md:265 does not apply to form F. H16 "feedback core" is not touched: the vector home K6 stays, and the slot is a cache (D on M: H16:34). H02 is not touched: the register names stay (D on M: H14:127; the reviewer confirms). H23:31 is a Facts row that FRAME 3 makes stale: a clarify with a new measure (G). Units with `frame` = 2 fall back to bytecode by the built rule (M: H14:127).
- **The product call: decided.** Orchestrator decision (1): ACCEPT the default. NL-2 is a car after car 3, not before 2026-12-08; G8 +1 on the Frozen H14 "frames core" is spent only at a MERGE word; the car has a KILL line (M: OD). The gain is not measured. The bound x1.018 to x1.032 on TS was set on "4 vs 1" (M: RD/r3-engine.md:265); form F removes 2 of 4 loads and makes both chains 2 loads long (D). Step 1 takes 1 of the 2 loads at the ring sites first, so the NL-2 ticket says that its base has NL-1 (M: KS:514). Costs: 1 word and 1 store per frame; the depth of a function with no locals goes from 104,855 to about 95,300 calls (D on M: H14:128, 2^20 / 11). The G8 count goes into the next report to the owner (M: AR:67). A KILL spends 0 G8 and changes nothing in T1.

### Mode rules (doc 13: B1 fact selection, B2 guard creation, B3 finalizer)

| Branch | T1 in the JIT preset | hybrid | jitless |
|---|---|---|---|
| B1 facts | none: T1 code is feedback independent; its ICs read the RUNTIME vector at run time (M: P13:825, :830) | the same code; it is the re-tier tier (M: P13:129) | no T1 producer (M: P13:74, :109); baseline-AOT is the same emitter at build time (M: P04:57) |
| B2 guards | no speculation guard; a fuse read is a GuardFuse load and compare (M: P13:129, :832) | the same | unit lowering class comes as CompileRequest data (M: P13:149-153) |
| B3 finalizer | `finalize_jit`: data register = FEEDBACK cell; lowering `jit` (0) | the same | `finalize_unit`: data register = unit RW base, `IcCell(i)` = `[x27 + 8*i]` (M: H34:38, :89) |

`ep9_baseline` has no `cfg(feature)` outside the finalizer call and no HeapConst (M: P13:246-247). The frame slot fp-9 is written by `ep9_vm` under every preset; no object-model decision reads the mode (M: P13:81). What the recording entries write follows the isolate's type feedback mode inside `ep9_vm` (M: H33:82).

**The `ep9_vm` wiring (R14).** The T1 wiring in `ep9_vm` has no `cfg(feature = "jit")`. The sample at the poll, the install path and the loop-entry hook build in every build, and they call `TierHooks.on_hot` and `on_osr`. A missing hook is a no-op, and a jitless build installs no hooks (M: P13:193, :196). The native entry, the tier manager and the deoptimizer build without `jit`; `jit` adds producers only (M: P13:348; `ep9_vm/src/native.rs:1-2`). So only the producer `ep9_baseline` is behind `jit`. A `cfg` in the wiring would be a 4th mode branch (D; CK B1).

**Records (R15).** T1 code stores nothing into the FEEDBACK cell. T0 `full` fast bodies give a record flow (M: `ep9_vm/src/profile.rs:49-51`), baseline-AOT under `ics_only` writes no record (M: H33:82, half (1)), and a flag test in each hook is the rejected option C (M: P13:812). The T1 body is also the A3 body (D13). So each record and each IC miss goes through an `ep9_vm` entry: a recording RuntimeTable entry reads the mode inside `ep9_vm`, as the T0 cold bodies do (M: `ep9_vm/src/interp/dsl.rs:813-817`; P13:830; P13:842 note (1)). T1b inlines only the paths on which T0 records nothing (D; CK A4).

### Infra that starts before any tier runs JS (P09:36 stays)

| # | Item | Home | Runs JS? |
|---|---|---|---|
| I1 | Encoder for the T1 subset; golden tests | `ep9_masm` | no |
| I2 | Code space use: chunk, write window, the D6 publish order, unwind registration | `ep9_baseline`, over the `ep9_platform` API as built | no |
| I2b | The jitdump and perf map writer. No writer exists (M: grep in T; only a comment at `ep9_masm/src/jit.rs:16`). Its home is `ep9_platform` (M: H24:9), and `crates/ep9_platform` is on the switch path list (M: DL:6928). So it lands only in the S2 window (R16) | `ep9_platform` | no |
| I3 | Site tables (D4): builder and reader in the one note (11) form; the empty stack-map check | `ep9_baseline` | no |
| I4 | `ep9_baseline` stub runner: hand-written stubs through encoder, `finalize_jit`, code memory, registry; run on aarch64 and x86-64 | `ep9_baseline` | no: the crate cannot name an opcode (rule R7) |
| I5 | T0 against a second executor: the differential harness as a VM job script | test tools | no |

## Rules

| Rule | Check | From |
|---|---|---|
| R1 Boundary rule (D1) | A test mode leaves T1 for T0 after each instruction; the result equals T0, also under GC stress, the verifier and zapping (the H14:90 form) | stage S4 |
| R2 No Value lives across a runtime call in a caller-saved register | The same GC stress run; review by 2 Claude reviewers | S4 |
| R3 The T1 body holds no absolute address, no HeapConst and no pc-relative field that leaves its code object (D6) | "the same bytes in two isolates" (the H34:101 test form) | S2 |
| R4 Published text is never written; the slot write is the last publish step | A write to published code faults in a child process; a type-state API test | S2 |
| R5 `ep9_baseline` has no `cfg(feature)` outside the finalizer call and reads no mode name (P-R1) | A grep row in CI | S2 |
| R6 `ep9_masm` has 0 dependencies and no `unsafe`; the jitless `ep9` links no `ep9_masm` and no `ep9_baseline` | dep-guards checks 21 and 5 (exist) | now |
| R7 Until the unlock row (engine line, DL RD-6; or DEBT-5b, DL RD-5): `ep9_baseline` has no direct dependency on `ep9_bytecode` and no `ep9_bytecode` path in its source, no binary links it, and no Baseline slot is installed outside `cfg(test)`. A dependency on `ep9_vm` is allowed; `ep9_vm` depends on `ep9_bytecode` (M: `ep9_vm/Cargo.toml:11`) | A new dep-guards row (direct dependencies) and a grep row (`ep9_bytecode` in `crates/ep9_baseline`) | S2 |
| R8 Each encoder form equals the assembler golden; each x86-64 form passes the length decoder | Golden tests (the form of `ep9_masm/tests/golden/x64-lengths.txt`) | S1 |
| R9 `CodeDesc` stack maps are empty in v1; each T1 poll and call has an H29 record (P13:833) | A reader walk over all sites of each code object | S3, S4 |
| R10 T1 compiles only a function that has a vector and makes none (P13:820) | A unit test | S4 |
| R11 T1 writes the feedback that T0 writes | The FactSnapshot export of one run is equal under `--force-tier=baseline` and under T0 | S6 |
| R12 FRAME 3: (a) every header writer stores fp-9: the FEEDBACK cell of the frame's function, or UNDEFINED; (b) a slot fp-9 that is not undefined holds that cell | (a) The frame-equality tests fill the stack with a MARK word first, so a header slot that a writer skips fails the compare: `ep9_vm/src/tests/calls.rs:776`, `:2299` (`write_call_header` against `push_frame`) and `ep9_vm/src/tests/construct.rs:575` (`write_construct_frames`); plus 1 assert of fp-9 in a `push_frame` test. (b) A debug assert in each IC cold body; `tests::feedback` for the 4 moments plus a recursion case | NL-2 car |
| R13 NL-2 changes no IC count, no feedback and no test262 result | ic-stats counts equal; T262 and T262-EAGER sets equal (H16:104) | NL-2 car |
| R14 `ep9_vm` adds no `cfg(feature = "jit")` for T1: the sample, the install path and the loop-entry hook build in every build (P13:348) | A grep row in CI: `crates/ep9_vm/src` outside `src/tests` keeps its 3 lines with `feature = "jit"` and gets no new one (M today: `ep9_vm/src/exec.rs:76`, `:149`, `:231`: the preset test and the build-info list) | S4a |
| R15 T1 code stores nothing into the FEEDBACK cell: each record and each IC miss calls an `ep9_vm` entry; T1b inlines only paths on which T0 records nothing (CK names it R14b) | An emitter test: in the `finalize_jit` form (data register = FEEDBACK cell) no emitted store has x27 / r14 as its base; the FactSnapshot export under `ics_only` with T1 forced equals T0 (with R11 under `full`) | S6 |
| R16 T1-INFRA changes no `crates/ep9_platform` file outside the window after a gate read (the list DL:6928; the merge rule DL:6957) | The path list of each PR in review; 0 changed handlers in the R-C job for the window PR | S2 |

## Consequences

- **Gains.** One T1 body form for JIT code, unit text and M5c, whatever the NL-2 verdict: no rewrite at M5 (D). T0 to T1 OSR and T1 to T0 exit are jumps (D). No stack maps (M: P13:237). T1 ICs cost 1 load to the key, the JSC Baseline number (D on M: RA:220). The first T1 PR (S1) touches no gate binary (D).
- **Costs.** FRAME 3 is 1 counted rewrite of a Frozen part (G8 +1), and a FRAME 3 build changes about every handler (the NL-2 car row). T1a keeps each register in memory (the Sparkplug cost). With `call_any`, a T1 call nests 1 native level, so deep T1 recursion on a small native stack ends in the native RangeError before the VM-stack one (D on M: H14:58, :66; 496 B per level).
- **Follow-ups.** Clarify rows: H14:42 ("reach the vector through fp-4" names the frame's binding; a compiled site may read a cache of it; the NL-1 note of KS:484 is the same clarify), H14:66 (T1 uses the free register x27 / r14 as its data register; it is saved and restored as the unit frame does, H14:67; G: the reviewer may call it a fill), H14:16 (the T0 to T1 "frame copy" is empty). At the NL-2 MERGE: the 1 rewrite row of H14 (the lines of row F); H23:31, where the depth fact 104,855 becomes about 95,300 (a clarify with a new measure, G; M: H14:128 calls the number an H23 fact); `ep9_vm/tests/golden/h20-core.txt:458-466` gets an `FP_FEEDBACK` line if `layout.rs` exports the slot (an H20 part-2 append, G8 0; G). Fill rows: H34 "JIT finalize forms (gated)" (the T1 `IcCell` form; no veneer in T1 v1), H24 "AOT parts" and H35 (the note (11) table format, at S3), H13 RuntimeTable appends for recording entries that take the site (M: P13:842 note (1)). Plan fixes: P04:53 and :55 say "Native stack" against H14:22; P04:144 (encoder); P08:82 (code space is in `ep9_platform`); the P13, 02 §6 and AR rows of the "S0 list".

## Evidence

| Tag | Claim used here | Link |
|---|---|---|
| [RA] | Frame, IC chain, stack maps, OSR and W^X of V8 Sparkplug, JSC Baseline and SM Baseline; "4 vs 1" is 4 vs 2 | lanes/t1/research-engines.md; copy in R31: `docs/research/artifacts/31-m2-month16-lanes/t1/research-engines.md` |
| [RB] | The ep9 inventory, 18 facts, 15 frozen lines, 9 text conflicts | lanes/t1/research-ep9.md; copy in R31: `docs/research/artifacts/31-m2-month16-lanes/t1/research-ep9.md` |
| [R27] [R29] | Named load 34.32% of TS cycles; the 4-load chain | [../research/27-m2-month14-plan-research.md](../research/README.md) :121; 29 :254 |
| [RD] | Lanes, merge rule, NL-2 bound, DEBT-5b | RD/redesign.md §3.1, §5.1; RD/r3-engine.md:265; copies in R30: `docs/research/artifacts/30-m2-redesign/` |
| [KS] | NL-1 stage 1: the FunctionInfo word, its writer, its reader, its frozen lines; it is step 1 of form F | lanes/kset/design.md §4, §5; copy in R31: `docs/research/artifacts/31-m2-month16-lanes/kset/design.md` |
| [CK] [CX] | The adversarial checks of this draft: B1-B7, A1-A7; X-1, X-2 | lanes/t1/check.md; lanes/check-rt-kset.md §4; copies in R31: `docs/research/artifacts/31-m2-month16-lanes/` |

## Validation

Staged plan. Review: JIT-memory code gets 2 Claude reviewers and 1 verifier (M: RD/redesign.md:234); ADR text gets the README §3.1 record (M: AR:49-55). New VM tests pass in the release profile too.

| Stage | Content | Merge path | Test |
|---|---|---|---|
| S0, by 12-03 | This ADR as Draft; the doc rows of the "S0 list" below (H14 clarifies, P13 §7.3, T12 and the §11A pointers, plan fixes). Each P13 change is a dated note in an existing line: no line of P13 moves (S0 list row 7) | docs only; the file merges after the xtask PR `m2m16/l0-adr-max` (S0 list row 4; M: OD2) | adr-lint; the adversarial check; MODES-CHECK w62 |
| **S1, first PR** | I1: the encoder in `ep9_masm`. No new crate, no `Cargo.lock` line, no `ep9_vm` file | **Off the switch path:** no crate depends on `ep9_masm` (M: grep of every `Cargo.toml`), so no gate binary byte changes (D). Green CI + review | R8; both finalizers round-trip the new forms; R6 |
| S2, by 12-05 | I2 + I2b + I4: crate `ep9_baseline`, the stub runner on 4 CI targets; the jitdump and perf map writer in `ep9_platform` | **On the switch path list** by 2 entries: `Cargo.lock` (1 new package) and `crates/ep9_platform` (M: the list, DL:6928). So it merges in the window after a gate read, with 0 changed handlers in the R-C job; else it is a car (M: the merge rule, DL:6957) | A stub returns a value; a stub calls Rust through the table register; a native stack walk passes the stub; R3, R4, R5, R7, R16; the jitdump file parses |
| S3 | I3 + I5: site tables in the note (11) form, the differential harness. The table format lands as a fill row of H24 "AOT parts" and H35, not as H38 text (D4) | off the path: a leaf crate and tools, and no `crates/ep9_platform` file (R16) | R9 (tables); the reader refuses an unknown tag |
| S4a | The `ep9_vm` wiring **in every build**, with no `cfg(feature = "jit")` (R14): `TierHooks` in `ExecOptions`, the sample at the poll calls `on_hot`, the install path. The nested entry exists in every build (M: P13:193, :348; `ep9_vm/src/native.rs:1-13`). It runs no T1 code: with no hook each call is a no-op | On the list (`crates/ep9_vm`): the window after a gate read, with 0 changed `ep9h__` handlers in the R-C job; else a car (M: DL:6957). G: the sample is in the cold poll, not in a handler symbol | R14; a jitless build installs no hook (P13:196); T262 sets equal |
| S4b, at the unlock | T1a translator for a first opcode set, in `ep9_baseline` (the producer, behind `jit`) | It is T1 code that runs JS: lane branch until tag `m2-exit` (M: DL:6956), or the DEBT-5b rule (M: DL:6955) | R1, R2, R10; test262 dirs under `--force-tier=baseline` on the VM |
| S5a | The T0 loop-entry hook: the cold arm of `JumpLoop` calls `TierHooks.on_osr`, in every build (R14) | The `JumpLoop` cold block is an `ep9h__` symbol (M: `ep9_vm/src/interp/dsl.rs:825`; its body `ep9_vm/src/interp/ops.rs:1790-1798`): a handler change in every build, so **a car** | R-C member list = the `JumpLoop` cold handlers; T262 sets equal |
| S5b | The T1 OSR code: the entry at a `JumpLoop` target (T12, D5), the exit to T0, the after-call check, the debugger rules (P13:828) | It is T1 code that runs JS: lane branch until tag `m2-exit`, or the DEBT-5b rule (M: DL:6956, :6955). It is not a car | Loop OSR equals T0; termination stops a T1 loop (H14:93) |
| S6 | T1b inline ICs on the data register; T0-NATIVE-ARM (car) | car for the T0 arm | R11, R15; the round trip by the Spike B protocol (H14:105); M5a and M5b gates |
| S7 | A3: the same body through `finalize_unit` | AOT lane | the A3 gate (P09:214) |
| NL-2 car | Step 2 of form F on T0 (FRAME 3). After car 3 (step 1 = NL-1), not before 2026-12-08 (M: RD/redesign.md:195; OD) | **A car** (decided, M: OD). A FRAME 3 build changes the bytes of every handler that decodes a register operand: `R::from_operand` holds `HEADER` as an immediate, and the receiver and the parameters move 1 slot (M: `ep9_vm/src/interp/dsl.rs:94-97`; `ep9_vm/src/frame.rs:46`, `:70-72`). That is most of the 290 handlers of a table (D; no disasm count). So the R-C member list is that set, not only the IC and call handlers, and code placement moves in the read (D). KIND row before the box, with its G8 cap row; G8 +1 at MERGE only; a KILL line | AB-STD-1 read (H38-Q3); R12, R13; R-C member list = every handler that decodes a register operand (G: a compare by shape line, KS:224, can show fewer) |

### S0 list (what the accept changes; CK A3)

| # | Change | Where (M) | In |
|---|---|---|---|
| 1 | The decision "no new H row" gets a dated change: H38 = the T1 ADR. Its 4 reasons are met so: (1), (2) H38 restates no value of another row (the Crates row); (3) H38 has no embedder surface; (4) this list is the plan change | P13:700-709 | Done 2026-12-01 (the filing PR) as a dated note on P13:702; :700, :705 and :711 keep their text (dated DL rows cite them) |
| 2 | The label "H38" of the reopen text becomes "the next free H number" (H38 = T1, H39 = the x86 TS root cause; OD) | P13:711, :758, :808 | Done 2026-12-01 in the same note on P13:702; the 3 lines keep their text (DL rows cite :711 and :758) |
| 3 | A row 38 in 02 §6; "H1-H37" in the README; the README §5 row; the "Counts on" line. **No heading that links point to changes** (T1-R3): the 02 §6 heading (`#6-hard-to-change-decisions-h1-h37`, 41 links in 39 files, 37 of them ADR files) and the README §5 heading "Index of H1-H37" (`#5-index-of-h1-h37`, 2 links) keep their text. The new range goes in body text | `T/docs/plan/02-architecture.md:152`, :154; AR:3, AR:126, AR:170 | Done 2026-12-01: the 02 §6 row as a dated note on P02:154; a dated note on AR:3; the README rows H38-H40 below the Counts line (AR:170 stays in place); the Counts line |
| 4 | The 4 tool lines that hold 37 | `T/tools/xtask/src/adr_lint.rs:55`; `T/tools/xtask/src/exit/records.rs:66`; `T/tools/xtask/src/exit/adr.rs:31`, `:53` | **Not the accept PR:** the xtask PR `m2m16/l0-adr-max` (head ab1ea817): ADR ids come from the files `docs/adr/H<nn>-<slug>.md`; its diff covers the 4 lines and the real-index test of `m0_exit.rs` (M: the re-check of the drafts, answer 3). The H38 file merges after it |
| 5 | The status word "Draft" in the merged file | this file; `exit/records.rs:690` | done in this draft |
| 6 | §11A stays plan text and keeps every row (P13:818). After the accept, H38 is the ADR home of the rows that it turns into a Decision or a Rule with a check. Each such row gets "ADR home: H38" with the id in its "ep9 home" cell. H38 cites the row and restates no value of it (the rule of P13:707) | the map below | Accept PR ("after the accept"). P13:840 and :841 keep their text (dated DL rows cite them) |
| 7 | **No line of P13 moves** (T1-R2): dated decisions-log rows and the H35 review record cite P13 lines by number (P13:919-942), so each P13 change of this list is a dated note in an existing line (the rule of P13:842) | P13 | Done 2026-12-01: `git diff --numstat` of P13 gives equal added and removed lines; P13 keeps 943 lines |

The §11A map (row -> H38 home): P13:820, :824 -> R10. P13:825, :829 -> Mode rules B1. P13:826, :836, :837 -> D8. P13:827 -> H38-Q4. P13:828 -> S5b. P13:830 and note (1) -> R11, R15. P13:831 -> R3. P13:832 -> Mode rules B2. P13:833 -> R9. P13:835 -> D2, H38-Q1. P13:838 -> D6, R4. P13:839 -> D6. Notes (10), (11) of P13:842 -> D5, D4. With no H38 home (§11A only): P13:834, :840 and notes (5) to (8), (12) to (14).

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H38-Q1 | The hot T0 to T1 arm and the T1 call form. H14:66-67 describe the handler-ABI entry through stub 0xFD (`spike-native`); production enters nested (M: `native.rs:5-13`; P13:347) | S6 | Build T0-NATIVE-ARM 1 time for kinds 1 and 3 (P13:835). T1 to JS calls then push the frame and tail-jump, and return through a VM stub byte (H14:73 allows it), by an H14 Calls-table fill. Measure first |
| H38-Q2 | The A3 IC cell map: H33:82 says "point into" the vector, H35:36 says "a cache of" the slot | A3 gate (H33:93) | Decide at A3. FRAME 3 gives a third option: unit code reads fp-9 and needs no vector cell (G) |
| H38-Q3 | The read form of the NL-2 car. The frame layout is a build constant (`frame.rs:46`), so a 1-binary arm switch on it would add bytes to each handler, against R-B (D) | NL-2 ticket | Both arms use FRAME 3 (the layout and the fp-9 store); the arm switch selects the read path only. So the A/B reads the read path alone. The push cost and the layout move (about every handler changes, the NL-2 car row) are part of the car cost: they are read by Ir (rule 13) and by the gate read with its revert line (G) |
| H38-Q4 | When is T1 code freed? | M5 exit | Never in v1; a full code range is a compile refusal kept per function (P13:827) |
| H38-Q5 | Is the poll sample (D8) enough? | S6 | Measure the time to T1 on Octane-7 and TS; an exact T0 counter is a car |
| H38-Q6 | Does T1 need the x86-64 shared deopt entry (H29-Q3, H29:94)? P13:832 and P13:339 differ | S5 | No: a T1 frame leaves at a boundary with its frame complete, so it needs no frame rebuild (D) |
| H38-Q7 | Alignment of emitted code (H15:39 leaves it to T1) and x86-64 IBT pads | S4 | 16 bytes per function; no loop alignment; measure (G) |
| H38-Q8 | Does the FunctionInfo word of step 1 move VM_LAYOUT_VERSION? | NL-1 | **Answered (CX X-2): no move for NL-1.** VM_LAYOUT owns the `layout::FI_*` offsets that native code bakes in (M: `ep9_vm/src/versions.rs:109-112`). The exports end at `FI_FEEDBACK` (M: `ep9_vm/src/layout.rs:209-222`), and a new last field moves none of them (M: the pins `ep9_vm/src/tests/layout5.rs:377-385`). VM_LAYOUT goes 1 to 2 only when an `FI_VECTOR` export lands for a native reader. T1 as designed needs none: its entry reads fp-9 (FRAME 3) or the `FI_FEEDBACK` chain (FRAME 2). The first need is a native frame push under FRAME 3 (H38-Q1), which must store fp-9 (D). This replaces the "version move" note of RB:172 |

## Freeze table

| Part | What it holds | Freeze point |
|---|---|---|
| T1 body rules | D1, D4, D7, R1-R5, R9-R11, R14, R15 | M5 exit |
| T1 site tables | Not in this ADR. The offset <-> pc table format is a fill of H24 "AOT parts" and of H35 (M: H24:84; P13:842 note (11)); the records are H29. H38 holds only the D4 rule "T1 builds its table in that one form" (in "T1 body rules") | H24, H35: the A3 gate |
| NL-2 slot | Not in this row: after the MERGE it is H14 "frames core" (FRAME 3) | H14 |
| Tuning (gated) | D8 numbers, alignment, the opcode set order | A4 gate (M8 exit) |

## Reopens if

- The NL-2 car reads KILL: step 2 of form F is removed from this row, and T1 keeps the chain load at entry. Step 1 (NL-1) stays if car 3 merged it.
- The S2 stub runner fails on a target, or the round trip of S6 fails the Spike B protocol (H14:105).
- A vector flush or bytecode flush is built (P13:79): the "never stale" rule needs a frame walk.
- The heap starts to move a FEEDBACK cell (S3, P03:152). Then (1) a callee-saved register must be a pin; (2) the FunctionInfo word of step 1 is a copy that the GC does not trace (M: KS:462; "cells never move", `ep9_vm/src/interp/mod.rs:141`), so the mover pins FEEDBACK cells or writes the word again. The fp-9 slots are VM-stack Values, and the precise scan sees them (D on M: H14:40).
- D13, D21 or K-A3 changes; MODES-CHECK finds a 4th mode branch in `ep9_baseline` or in the T1 wiring of `ep9_vm` (R14).

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2026-11-30 | draft | First draft, from the lane research RA and RB and the redesign of 2026-11-30 | T1 architect (lane L3) |
| 2026-11-30 | draft | Fix round: CK B1-B7 and A1-A7, CX X-1 and X-2, the orchestrator decisions of OD. The status word is now "Draft" (the README §2 word). NL-1 is step 1 of form F; its empty value is UNDEFINED; no VM_LAYOUT move. The 3 header writers by name, premise P2 and R12 (a). The `ep9_vm` wiring in every build (R14); no store into the vector from T1 code (R15); `ep9_platform` only in a window (R16). The note (10) and (11) forms, with no table format in H38. S4 and S5 split. The NL-2 car scope and its G8 cap row. The S0 list. The base moved to f6acf74d | T1 architect (lane L3) |
| 2026-12-01 | draft | Filed in `docs/adr` by the records lane (DL M16-ADR-FILE), with the re-check fixes of 2026-11-30: T1-R1 (the KS cites now name the lines of the K-set design after its fix round), T1-R2 (D5: T12 is a dated note in the T7 row of P13 §3.3; S0 list row 7: no line of P13 moves), T1-R3 (S0 list row 3 names the README §5 heading and the 2 linked anchors, which stay). The S0 list says what the filing did (rows 1-3 and 7 done; row 4 done by ADR-MAX; row 6 at the accept). The header names S/ paths and the R30 and R31 copies. No Decision or Rules row changed | records lane |
