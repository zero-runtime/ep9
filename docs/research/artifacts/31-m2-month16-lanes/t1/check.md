# T1 ADR draft (H38): adversarial check, MODES-CHECK w62 form

Lane L3 checker, 2026-11-30. Read only. 0 builds, 0 runs, 0 git writes. I did not edit the draft.

Short names. T = `S/m2/wt/m16-prereg` (HEAD `99fe4ec749be653c7a8249d29ade510f99facfb8`, M: `git rev-parse HEAD`).
Code paths are under `T/crates/`. Hnn:L = `T/docs/adr/Hnn-*.md`. P13 = `T/docs/plan/13-execution-modes.md`. DL = `T/docs/decisions-log.md`.
E = the local engine clone root (not in the repo). draft:L = `lanes/t1/adr-draft.md` line L. RD = `m2/m16/redesign`. KS = `lanes/kset/design.md`.
Marks: M = read in a file. D = derived from M facts. G = a guess.

## Verdict

**FIX B1 B2 B3 B4 B5 B6 B7 A1 A2 A3 A4 A5 A6 A7.** The core design holds: shared frame, no stack maps, the load counts, S1 off the switch path, 09:36. The fixes are text fixes. None of them changes D1, D3 or D4.

## 1. The 7 checks

| # | Check | Result | Evidence |
|---|---|---|---|
| 1 | Mode branches only in B1 facts, B2 guards, B3 finalizer | **T1 body: PASS. ep9_vm wiring: FAIL (B1). Records: gap (A4)** | T1 body: no facts, no guards, `finalize_jit` / `finalize_unit` only (draft:76-78; P13:44, :246-247) (M). But draft:135 puts the ep9_vm wiring "behind `jit`", and draft:136 calls the OSR hook "a jit-build handler change". P13:348 says the tier manager, the native entry and the deoptimizer build without `jit`, and `jit` adds producers only. P13:196 says the jitless tier manager still runs, with no TierHooks (M) |
| 2 | No Frozen line or Accepted text changes without its name and kind | **Partial (A1)** | Table in §2. The draft names H14 frames core and G8 +1 (draft:69). It does not name H14:22, :86, :89, :104 or H23:31 (M) |
| 3 | The NL-2 address form is real | **PASS on the load counts. The car scope is wrong (B3). The "never stale" proof is incomplete (B2)** | §3 chain. Today 4 loads (M: `ep9_vm/src/interp/mod.rs:456-459`, `ep9_vm/src/feedback.rs:98-103`, `ep9_vm/src/ic.rs:385-392`). Form F: T0 2 loads, T1 1 load (D). Engine claims match the clones (§5) |
| 4 | Stack maps and OSR are sound for the GC | **PASS** | VM stack precise, native stack conservative with pin (M: `T/docs/plan/03-gc.md:40-44`, H10:23, :40). "No stack maps while the heap does not move" (M: 03-gc.md:53, H35:35). S3 skips CSS-pinned objects (M: 03-gc.md:152), so a cell in x27/r14 is pinned (D). OSR enters at a poll that is a GC point with every Value in the frame (M: `ep9_vm/src/interp/slow/mod.rs:155-157`). Gap: the FI cache word (A5) |
| 5 | 09:36 holds | **PASS for S0-S4. S5 merge text is wrong (B6)** | S0-S3 run no JS; S4 waits for the unlock (draft:131-135) (M). S5 is T1 code that runs JS, but draft:136 gives it a car path. RD-6 holds T1 JS code on lane branches until `m2-exit` (M: DL:6956) |
| 6 | The first PR is off the switch path list | **PASS** | The list is `crates/ep9_vm crates/ep9_bytecode crates/ep9_frontend/src/bytecodegen crates/ep9_heap crates/ep9_platform Cargo.lock .cargo rust-toolchain.toml third_party/oxc.commit third_party/patches/oxc` (M: DL:6928, M16-PRE-SWITCH). `ep9_masm` is not on it. No `Cargo.toml` in T names `ep9_masm` but its own (M: grep). `ep9_masm` has 0 deps and no lock edges (M: `T/Cargo.lock:246-247`). CI uses it only in its own test step (M: `T/.github/workflows/ci.yml:340-342`). `crates/ep9_platform` is on the list too (A2) |
| 7 | Every cite resolves | **PASS, with 2 wrong claims behind good cites (B2, B7)** | §5: I opened each path:line. All resolve |

## 2. Frozen and Accepted text that the draft touches

| Text | Part, status | What changes | Kind, G8 (mark) | Named in draft? |
|---|---|---|---|---|
| H14:24, :27-28, :125, :127, :137 | frames core, Frozen (H14:5) | FRAME 3: 9 header slots, receiver fp-10, `o < 0` to fp+o-9 | rewrite, G8 +1 at MERGE (D; the DL:6110 one-row form) | yes (draft:60) |
| **H14:22** | frames core, Frozen | the header list "(caller FP, return pc, callee, argc, SFI, new.target, context, offset)" gets "feedback" | same rewrite (D) | **no** |
| **H14:86** | frames core, Frozen; a **Rules row** | "T0 finds the vector through fp-4" | same rewrite (D; AR:65 table, README §3.3: a Rules row changes) | **no** |
| **H14:89** | frames core, Frozen; Rules row Check | the check "reads `FRAME_VERSION` = 2" changes result | same rewrite (D) | **no** |
| **H14:104** | frames core, Frozen | "every tier reaches the vector through fp-4" | same rewrite (D) | **no** |
| H14:42 | frames core, Frozen | T1 v1 keeps a copy in x27/r14; FRAME 3 reads fp-9 | T1 v1: clarify (G); FRAME 3: inside the rewrite (D) | yes as clarify (draft:114) |
| H14:66, :16 | frames core, Frozen | x27/r14 used by T1; "frame copy" empty for T0 to T1 | clarify or fill (G) | yes (draft:114) |
| **H23:31** | rules, Frozen (H23:5); Facts row | depth of `function f() { f() }` 104,855 becomes about 95,300 under FRAME 3 | clarify, a re-measured fact (G). H14:128 says the number "is an H23 fact" (M) | **no** |
| `ep9_vm/tests/golden/h20-core.txt:458-468` | H20 part 2 ("embed (not core)") | a new `FP_FEEDBACK` line, if `layout.rs` exports it | part-2 append, G8 0 (G) | no |
| H15:24-28, :125 | dispatch core, Frozen | nothing: same handler type and 4 args | none (D) | yes |
| H16:34, :132 | feedback core, Frozen | nothing: K6 home stays; fp-9 is a cache | none (D; the reviewer confirms, G) | yes (H16:34) |
| H34:38, :91, :103 | "JIT finalize forms (gated)", freeze M7 exit | T1 `IcCell` = data register + 24 + 16i; no veneer | fill, G8 0 (D) | yes (draft:114) |
| H34:101 | Backend contract, Frozen | nothing; the R3 test form only | none | yes |
| H24:84 | "AOT parts" (gated, A3 gate) | owner of the pc/offset table format (P13:842 note (11)) | the draft gives the format a second owner (B4) | **no** |
| H29:97, :108, :113 | Contract Frozen; tags append-only; A4-built gated | not used: own entry table | none (D; P13:842 note (10): G8 0 in both readings) | yes |
| H33:82; H35:35-36 | H33 Frozen rule; H35 Accepted (H35:5) | nothing now; Q2 | none | yes |
| P13:700-711, :758, :808 | plan §7.3, "Decision: no new H row" | H38 is a new H row | plan change (A3) | only :711, :758 |

## 3. The NL-2 address form, counted from the code

```
 today, FRAME 2 (M)   [fp-4] ──► fi ──► [fi.feedback] ──► slot ──► [slot] ──► cell ──► [cell+24+16i] = key     4 loads
                      interp/mod.rs:456-459     feedback.rs:98-103            ic.rs:385-392
 form F, T0 (D)       [fp-9] ──► cell ──► [cell+24+16i] = key                                                   2 loads
                      undefined ──► the is_cell test that exists today (ic.rs:387) sends it cold ──► repair
 form F, T1 (D)       entry: x27 = [fp-9]          site: [x27+24+16i] = key                                     1 load
 FRAME 2, T1 (D)      entry: x27 = 3-load chain    site: [x27+24+16i] = key                                     1 load
 receiver side (M)    [fp+8o] ──► object ──► [word0] = ShapeId (ic.rs:370-373)                                   2 loads, not in the chain
```

- The counts are right (M/D). "4 vs 1" in RD/r3-engine.md:115, :265 is not like for like. V8 is 2 to the key (M: `E/v8/src/execution/frame-constants.h:793-794`; `E/v8/src/interpreter/interpreter-assembler.cc:820-823`). JSC Baseline is 1 (M: `E/webkit/Source/JavaScriptCore/jit/JITInlines.h:557-560`; `.../jit/JITInlineCacheGenerator.cpp:156-157`). SM is 3 (M: `E/firefox/js/src/jit/BaselineCodeGen.cpp:817-819`; `.../jit/x64/SharedICHelpers-x64.h:28-31`).
- Form F removes 2 of 4 loads in T0, not 3 (D). The bound x1.018-1.032 (RD/r3-engine.md:265) was set for 3. The draft says so (draft:70) (M).
- NL-1 = the FI cache word, 3 loads (M: KS:35, :302, :394). The draft's form N matches KS (M).

## 4. Findings

Sort: (a) needed for the ADR to be right; (b) a defect of the draft; (c) neither. Only (a) and (b) are in the FIX list.

### (b) defects of the draft

| ID | Sev | Finding | Fix (one line) |
|---|---|---|---|
| B1 | high | **MODES.** draft:135 "cold `ep9_vm` wiring behind `jit` (sample at the poll, install, the nested entry)" and draft:136 "a jit-build handler change". P13:348 (C-10): the native entry, the tier manager and the deoptimizer build without `jit`; `jit` adds producers only (M). P13:193 S-2 and P13:196: the tier manager calls `TierHooks`, a missing hook is a no-op, and a jitless build has no hooks (M). The nested entry already builds in every build (M: `ep9_vm/src/native.rs:1-13`). RA:104 flags the V8 `#ifndef V8_JITLESS` form as the one to avoid (M). A `cfg(feature = "jit")` in ep9_vm wiring is a 4th mode branch (D) | S4/S5: the sample, install and OSR hook build in every build and call `TierHooks.on_hot` / `on_osr`; only the producer (`ep9_baseline`) is behind `jit`; add R14 "ep9_vm adds no `cfg(feature = "jit")` for T1" with a grep row |
| B2 | high | **Frame writers.** draft:66 "The 3 frame writers ... `call.rs:70`, `:148`, `:1816`". The header writers are 3 other functions (M): `push_frame` (`ep9_vm/src/call.rs:94-110`); `write_call_header` (`call.rs:1059-1078`), used by the x86-64 call fast path (`ep9_vm/src/interp/ops.rs:2219`) and by `forward_frame` (`call.rs:1913`); `write_construct_frames` (`ep9_vm/src/construct_ic.rs:203-231`, 2 headers: stub and callee). `push_resume_frame` only calls `push_frame` (`call.rs:163`). A writer that does not write fp-9 leaves an old Value there. If it is another function's cell, it is not undefined, so the repair rule does not fire and an IC reads the wrong vector (D). So "a slot cannot be stale" (draft:67) needs a second premise. R12 (draft:107) checks only in cold bodies | Name the 3 header writers by function; add the rule "every header writer writes fp-9 (cell or undefined)"; check it with the `tests/calls.rs:776` and `:2299` frame-equality tests, extended to `write_construct_frames` |
| B3 | med | **NL-2 car scope.** draft:139 "it changes each IC handler and each call handler". FRAME 3 moves the receiver and parameters one slot down. `R::from_operand` uses `HEADER` (M: `ep9_vm/src/interp/dsl.rs:93-96`; `ep9_vm/src/frame.rs:46`, `:70-72`). So each handler that decodes a register operand changes bytes, and that is most of the 290 handlers (D). The R-C member list is then about all handlers, and code placement moves for the read (D) | Say: a FRAME 3 build changes every handler that decodes a register operand; the R-C list is that set; H38-Q3 reads the layout move as part of the car cost |
| B4 | med | **Site tables.** D4 (draft:42) splits an entry table and a pc-to-offset table. D5 (draft:43) calls the T1 loop entry new. The Freeze table (draft:159) freezes "the entry table and positions format" at M7 exit with H34. P13:842 note (10) (route T1-LOOP-ENTRY) already decides the T1 loop entry: no frame move, load register state at the entry pc, no H29 osr-entry record, G8 0 in both readings. Note (11) says one (offset, pc) table form for T1 and unit text, read in both directions, with its format a fill of H24 "AOT parts" (H24:84) and H35 at the A3 gate (M). The draft makes a second owner for one format, against P13:707 (M) | Cite P13:842 notes (10) and (11); use the one table form; remove the format from the H38 Freeze table (owner H24:84 + H35, A3 gate); the T12 row points to note (10) |
| B5 | med | **R3 against D6.** R3 (draft:98) tests "the same bytes in two isolates" (the H34:101 form). D6 (draft:44) lets a call out be "direct inside the one range". A pc-relative call from 2 isolate chunks to 1 shared stub has 2 displacements, so the bytes differ (D) | T1 v1 calls out only register-indirect through the isolate table (x28 / r15); or R3 masks the pc-relative call fields |
| B6 | low | **S5 merge path.** draft:136 gives S5 (OSR into T1) a car path "while the M2 cell is open". S5 is T1 code that runs JS. RD-6 keeps that code on lane branches until `m2-exit` (M: DL:6956). Only the T0 hook could ride a car (D) | Split S5: the T0 `JumpLoop` hook (every build, B1) is a car; the T1 OSR code stays on the lane branch until `m2-exit` or DEBT-5b |
| B7 | low | D6 (draft:44): "Other engines also write once per compile under a W^X window". The cites show a W^X write window only (M: `E/firefox/js/src/jit/JitOptions.cpp:312-319`; `E/webkit/Source/JavaScriptCore/jit/ExecutableAllocator.h:277-315`, which takes a `RepatchingInfo` at :276). P13:838 says V8 (Sparkplug+) and SM patch baseline code (M) | Drop "once"; say "under a W^X window"; cite P13:838 for the contrast |

### (a) needed for the ADR to be right

| ID | Sev | Finding | Fix (one line) |
|---|---|---|---|
| A1 | high | **Touched lines.** The FRAME 3 rewrite also changes H14:22, the Rules row H14:86, the Rules Check H14:89 and H14:104 (M). It changes the H23:31 Facts value (M: H23:31; H14:128). The draft names none of these (§2) | Add H14:22, :86, :89, :104 to the form-F row and H23:31 (clarify, G) and the h20-core part-2 line (G) to Follow-ups |
| A2 | med | **ep9_platform is on the switch list** (M: DL:6928). I2 (draft:87) puts the jitdump and perf map writer and unwind use in "`ep9_platform` (exists)". No jitdump writer exists (M: grep; only a comment at `ep9_masm/src/jit.rs:16`), and H24:9 names `ep9_platform` as the jitdump crate (M). S3 (draft:134) is "off the path" only if it changes no `ep9_platform` file. The S2 cite DL:6897 is good, but the list is at DL:6928 | Cite DL:6928; add "T1-INFRA changes no `crates/ep9_platform` file outside a post-gate-read window"; put the jitdump writer in `ep9_baseline` or in the S2 window |
| A3 | med | **H38.** P13:700 "New ADR or not: no H38" is a decision with 4 reasons (P13:705-709), not only a label (M). The lint and the exit tools hard-code H1-H37: `MAX_ADR = 37` (M: `T/tools/xtask/src/adr_lint.rs:55`; `T/tools/xtask/src/exit/records.rs:66`), the index check (M: `T/tools/xtask/src/exit/adr.rs:31`, `:53`), and the status words Draft, Not started, Accepted, Frozen only (M: `exit/records.rs:690`). "Proposed" fails that parse once H38 is counted (D). P13:818 says §11A is "Plan text, not an ADR row" (M) | S0 lists: the P13 §7.3 plan change (:700-711, :758, :808), the 02 §6 row, AR:3, the 4 tool lines, Status "Draft" in the merged file, and which §11A rows H38 owns after accept |
| A4 | med | **Records and modes.** T0 `full` fast bodies record (M: `ep9_vm/src/profile.rs:49-51`: Record, RecordPair, JumpRecordCall). A3 under `ics_only` writes no record (M: H33:82 (1)). A flag test in a hook is the rejected option C (M: P13:812). T1 body = A3 body (D13). The draft gives the entry rule (draft:80) but no rule for inline T1b fast paths (D) | Add R14b: "T1 code has no inline record store; each record goes through a recording RuntimeTable entry, which reads the mode in ep9_vm (the T0 cold-body form, `dsl.rs:816`); T1b inlines only paths on which T0 records nothing" |
| A5 | low | **Moving heap.** Form F copies the FI cache word (NL-1) into fp-9 at each push (draft:66). That word is an untraced copy (M: KS:46; `ep9_vm/src/interp/mod.rs:141` "cells never move"). "Reopens if" (draft:168) names registers only | Add: "S3 moves a FEEDBACK cell: the mover pins FEEDBACK cells or rewrites the FI word (KS:46)" |
| A6 | low | **G8 cap.** Rule 69 lists every row that may spend G8 before the data (M: DL:6927). DL section 27 has no G8 line (M: DL:6940-6964). Whether rule 69 still holds is not written (G) | The NL-2 KIND row names its G8 cap row, or the DL row that ends rule 69 |
| A7 | low | **R7 wording** (draft:102): "no dependency on `ep9_bytecode`". If an S2 stub calls the ep9_vm RuntimeTable, `ep9_baseline` depends on `ep9_vm`, which depends on `ep9_bytecode` (M: `ep9_vm/Cargo.toml:11`) | Say "no direct dependency and no `use ep9_bytecode`", or "no `ep9_vm` dependency until the unlock row" |

### (c) neither (no action in this ADR)

| ID | Note |
|---|---|
| N1 | 175 lines against 60-150 (M: `T/docs/adr/TEMPLATE.md:9`). The draft says so. Accepted ADRs are 123-940 lines (M: `wc -l`) |
| N2 | "33 call sites of `feedback::vector` in 10 files" is right (M: grep, 67 - 34 test sites). Some readers have no frame (`facts_export.rs`, `literal_site.rs`); they keep the chain (D) |
| N3 | RB conflict C5 (P13:832 against P13:339, debugger attach) stays open; a T1 frame on the stack runs past a new breakpoint (G). Put it in H38-Q6 |
| N4 | "a chunk per isolate" (draft:44) has no as-built source that I found (G) |
| N5 | A3 under `ics_only` pays calls to recording entries that do nothing: a K-A3 cost item (D) |
| N6 | `IcCell` gets 2 JIT forms: T1 data register, T2 Abs64 as built (M: `ep9_masm/src/jit.rs:9`). The choice is by `CodeDesc.kind`, data, not a mode (D). Name it in the H34 fill row |
| N7 | D8 (poll sample) still counts tier units (M: `ep9_vm/src/interp/mod.rs:70-71`), so P13:826 holds; it is coarser per function (D) |

## 5. Cites opened

ep9 (all at T, all resolve, M): H14:5, :16, :22, :24, :27-28, :42, :58, :65, :66, :73, :86, :89, :90, :93, :94, :104, :105, :125, :127, :128, :137, :138; H15:24-28, :125, :135; H16:23, :34, :103-105, :132; H10:5, :23, :40; H23:5, :31, :61; H24:9, :74, :84; H28:39; H21:54; H29:19, :28, :30, :60, :94, :97, :107, :108, :113; H33:27, :82, :93; H34:5, :7, :38, :41, :89, :91, :101, :103, :104; H35:5, :35, :36, :73; AR:3, :21-34, :49-55, :65, :67, :84, :118; TEMPLATE.md:9; P13:44, :73-75, :79, :81, :101-109, :128-131, :149-153, :193, :196, :225-237, :246-247, :264, :330-340, :347-348, :700-711, :758, :808, :812, :818-842; P09:36-37, :138-148, :214; P04:53, :55, :57, :144, :149, :152, :325; P08:82; 11-decisions.md:99; 03-gc.md:40-53, :152; DL:6110, :6139, :6897, :6927, :6928, :6951, :6955-6957, :6962; dep-guards.sh:144-146, :454-456; code: `frame.rs:46`, `:70-72`; `versions.rs:104`; `feedback.rs:47-61`, `:98-103`, `:111-128`, `:144-184`; `ic.rs:370-373`, `:385-392`; `interp/mod.rs:70-71`, `:141`, `:456-459`; `interp/ops.rs:523`, `:1790`, `:2219`; `interp/dsl.rs:93-96`, `:816`, `:825`; `interp/slow/mod.rs:155-167`; `call.rs:70`, `:94-110`, `:148`, `:163`, `:1059-1078`, `:1816`, `:1913`; `construct_ic.rs:203-231`; `native.rs:1-13`; `layout.rs:13-17`, `:54-57`, `:103-108`, `:120-124`, `:226-236`; `profile.rs:35-51`; `ep9_masm/src/lib.rs:25`, `stream.rs:7-8`, `jit.rs:9`, `:16`; `ep9_platform/src/jit/mod.rs:1-76`; `Cargo.lock:246-247`; `tools/xtask/src/adr_lint.rs:55`, `exit/records.rs:66`, `:690`, `exit/adr.rs:31`, `:53`.

Engines (M): `E/v8/src/execution/frame-constants.h:793-794`; `E/v8/src/builtins/x64/builtins-x64.cc:1985-1991`, `:5973-5982`; `E/v8/src/interpreter/interpreter-generator.cc:2479`, `:2484-2491`, `:2519`; `E/v8/src/interpreter/interpreter-assembler.cc:820-823`; `E/v8/src/execution/frames.cc:4337-4348`; `E/webkit/Source/JavaScriptCore/jit/JITInlines.h:557-560`; `.../jit/JIT.cpp:653-658`; `.../jit/JITInlineCacheGenerator.cpp:156-157`; `.../heap/Heap.cpp:816-819`; `.../jit/ExecutableAllocator.h:277-315`; `E/firefox/js/src/jit/BaselineCodeGen.cpp:817-819`, `:1683-1692`, `:2038-2041`; `.../jit/JitOptions.cpp:312-319`; `.../jit/x64/SharedICHelpers-x64.h:28-31`.

## 6. Limits

- Not read in full: H17-H20, H22, H25, H26, `05-aot.md`, `07-runtime.md`, `ep9_vm/src/deopt.rs`. The "most handlers" count in B3 is D, not a disasm count.
- Not checked: whether the R-C job diffs handler bytes with relocations masked (it decides if S4 keeps "0 changed handlers").
- `summary.md` is not my file. I did not write it.
