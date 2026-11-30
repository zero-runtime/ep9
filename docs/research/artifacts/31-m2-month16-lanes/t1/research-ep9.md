# T1 research B: ep9 now (the facts a T1 ADR must fix)

Lane L3, T1-DESIGN, researcher B (ep9 side). Written 2026-11-30. Read only. 0 builds, 0 runs, 0 network.

**Marks.** M = read in a file (path:line). D = derived from M facts (the steps are shown). G = a guess.

**Short names.**
- `T` = the ep9 tree `S/m2/wt/m16-prereg`. HEAD = `99fe4ec7` = `origin/m2/m16` at read time (M: `git rev-parse --short=8 HEAD` and `origin/m2/m16` both printed `99fe4ec7`).
- `RD` = `S/m2/m16/redesign`. `E` = the local engine clone root (not in the repo).
- Hnn:L = `T/docs/adr/Hnn-*.md` line L. P04:L, P09:L, P13:L = `T/docs/plan/04-execution.md`, `09-milestones.md`, `13-execution-modes.md` line L. AR:L = `T/docs/adr/README.md`. DL:L = `T/docs/decisions-log.md`.
- All code paths are under `T/crates/`.

---

## 0. The result on one screen

```
 WHAT EXISTS (M)                                   WHAT DOES NOT EXIST (M)
 ep9_masm: stream + 8 reloc kinds + 2 finalizers   ep9_baseline crate; an instruction encoder; jitdump; the
   (no encoder; tests write bytes by hand)           JIT veneer (H34-Q3); a hot T0->native arm in production;
 ep9_platform: code range, W^X (3 modes), icache,    a per-function hotness counter; the x86-64 shared deopt
   unwind (CFI, Win64), unit text, spill             entry (H29-Q3); an OSR-into-Baseline form
 ep9_vm: native entry (nested), RuntimeTable (14),
   layout exports, deopt format 1, select(),
   unit loader, dispatch kinds 0-4

 FROZEN LINES THE T1 ADR MEETS FIRST (M)           OPEN ITEMS THE T1 ADR MUST DECIDE (D)
 H14 frames core: (b) frame, register roles,        F1 ADR home and status word       F10 hotness + trigger
   fp-4 path to the vector, no call-site patch      F2 frame placement words          F11 encoder
 H15 dispatch core: 4 handler args, ABI             F3 T0 -> T1 entry form            F12 code memory + compile thread
 H16 feedback core: vector home (K6), K2-K18        F4 T1 call and return form        F13 unwind, positions, registry
 H29 Contract: poll + call = lazy-deopt points      F5 IC / feedback address (NL-2)   F14 barrier + transitions
 H34 Backend contract: one stream, IcCell meaning   F6 T1 feedback writes             F15 code alignment
 H10: no stack maps (conservative native scan)      F7 what "stack maps" means        F16 mode rules
 09:36: no tier that runs JS (RD-7 keeps it)        F8 lazy-deopt points              F17 construct + Star ops
                                                    F9 OSR entry                      F18 gates and tests
```

Three findings that change the redesign's framing (D, each in §2 or §3):

1. **"4 loads vs 1" compares two different things.** ep9 needs 4 dependent loads to reach the IC **key**. V8 needs 1 load to reach the **vector** and 1 more to reach the key: 2. The like-for-like gap is 2 loads, not 3 (§2.3).
2. **The T1 half of NL-2 fits inside the frozen lines; the T0 half does not.** `ep9_masm` already resolves `IcCell` in JIT code to an absolute address of the vector slot (1 load to the key). Any T0 form that removes loads changes H14 "frames core", H15 "dispatch core" or H16 "feedback core" (§3 F5).
3. **"Stack maps" are empty in v1 by four texts.** The GC scans JIT and AOT native frames conservatively; no GC stack map exists or is planned while the heap does not move. The T1 ADR must say what the infra item "stack maps" means (§3 F7).

---

## 1. What exists today (inventory)

| Item | State | Mark, cite |
|---|---|---|
| `ep9_baseline` | no crate | M: `ls T/crates` lists 18 crates, no `ep9_baseline` |
| `ep9_masm` | 15 files, 6,676 lines; 0 dependencies (dep-guards check 21); `#![forbid(unsafe_code)]`; features `jit`, `aot` | M: `wc -l` over the crate; `ep9_masm/Cargo.toml:9-11`; `ep9_masm/src/lib.rs:25`; `T/.github/scripts/dep-guards.sh:454-456` |
| ep9_masm encoder | none: "In month 7 the tests write the instructions by hand; an encoder comes with T1" | M: `ep9_masm/src/stream.rs:7-8` |
| ep9_masm relocation forms | A64 Branch26/19/14, Ldst64Imm12; X64 Rel32, Disp32; Abs64 (JIT only) | M: `ep9_masm/src/stream.rs:21-50` |
| `finalize_jit` | all 8 kinds; `IcCell` = Abs64 "the address of the FeedbackVector slot"; out-of-reach call refused (veneer open); "W^X code space, dispatch-slot write and jitdump come with T1 (M5)" | M: `ep9_masm/src/jit.rs:3-17`, `:35-36` |
| `finalize_unit` | zero text relocations, x86-64 length decoder, register-load check, BTI pad check | M: `ep9_masm/src/lib.rs:13-20` |
| Code memory | `CodeRange::process()` (one 128 MiB range per process); `CodeChunk::commit` -> `CodeMemory` -> `open_write` / `close` (icache flush); modes MapJit (macOS arm64 default), Protect (default elsewhere), DualMap (Linux, not default) | M: `ep9_platform/src/jit/mod.rs:1-34`, `:58-76`; `ep9_platform/src/lib.rs:8` |
| Cross-thread code sync | "Other threads that run code which a window changes need a context-synchronizing event ... That is ep9_masm's job" | M: `ep9_platform/src/jit/mod.rs:33-34` |
| Unwind | DWARF CFI `.eh_frame` (unix, self-test picks the register mode) and Win64 UNWIND_INFO + `RtlAddGrowableFunctionTable` | M: `ep9_platform/src/unwind/mod.rs:1-17` |
| Unit text | written once, then RX; shared per process; BTI pages when `has_pads` | M: `ep9_platform/src/unit_text.rs:1-40` |
| Native entry (production) | in every build since M7-P3: T0 call cold arm -> `enter_native` -> slot entry `(cx, fp) -> acc` (a nested native call) | M: `ep9_vm/src/native.rs:1-13`; `ep9_vm/src/layout.rs:54-57` (`NativeEntry`) |
| Hot (b) entry, stub 0xFD | `spike-native` only | M: `ep9_vm/src/interp/mod.rs:53-56` |
| T0 fast call of a native callee | goes cold: `callee_runs_here` needs slot kind Interp | M: `ep9_vm/src/interp/ops.rs:2230-2236` |
| RuntimeTable | `poll`, `call_any`, `add`, `inc`, `compare`, `stack_overflow`, `throw`, `unwind`, `get_keyed`, `set_keyed`, `deopt`, `load_global`, `alloc_site`, `clone_widen`; ABI `(cx, fp, offset, ..) -> acc or 0` | M: `ep9_vm/src/layout.rs:72-82`, `:82-150` (field list printed by grep) |
| Layout exports for native code | Cx, FunctionInfo, frame, cell, IC offsets, each owned by one version | M: `ep9_vm/src/layout.rs:1-18`, `:152-505` |
| Versions | FRAME 2, IC_LAYOUT 4, OBJECT_LAYOUT 9, DEOPT_META 1, VM_LAYOUT 1 | M: `ep9_vm/src/versions.rs:80`, `:101`, `:104`, `:108`, `:118` |
| Dispatch kinds | Interp 0, Baseline 1, Opt 2, AotBaseline 3, AotOpt 4; `NO_CODE` 0xFF; slot `{kind @0, entry @8}` | M: `ep9_vm/src/dispatch.rs:18-32`, `:71-80` |
| `CodeEntry` | `{kind, start, len, function}`; no code-object handle | M: `ep9_vm/src/dispatch.rs:129-138` |
| T0 interrupt budget | one counter per `Cx` (`BUDGET` 10,000); no per-function count after the vector exists | M: `ep9_vm/src/interp/mod.rs:71`; `ep9_vm/src/interp/ops.rs:476-478`, `:524-529` |
| Spike emitters | `spikes/spike-b` (placements (a), (b), unit) and `spikes/spike-c` (SSA, deopt) exist as throwaway code | M: `ls T/spikes`; P04:196 |

---

## 2. The named load today: the 4 loads in the code

### 2.1 The chain (M)

```
 handler GetNamedProperty / GetNamedPropertyStar           ops.rs:1125-1127, :2833-2836
   st.info()            load 1   [fp - 4*8]  -> native word -> FunctionInfo*      interp/mod.rs:456-459; frame.rs:59, :98-107
   feedback::vector(fi) load 2   FunctionInfo.feedback -> *const unit slot         feedback.rs:98-103; function_info.rs:74-77
                        load 3   *slot -> FEEDBACK cell bits                       feedback.rs:102
   feedback::key(v, i)  load 4   [cell + 24 + 16*i] -> key                         feedback.rs:197-203; feedback.rs:48-60 (fv layout)
   compare  key as u32 == shape_id(o)                                              ic.rs:2522-2527
 receiver side (parallel):  [fp + 8*o] -> header word0 -> ShapeId  (2 loads)        ic.rs:370-373
```

- M: the module doc draws the same path: "frame fp-4 -> FunctionInfo.feedback -> unit slot ... -> FEEDBACK cell" (`ep9_vm/src/feedback.rs:3-11`).
- M: R27 names the same 4: "frame -> FunctionInfo -> unit root slot -> cell" (`T/docs/research/27-m2-month14-plan-research.md:121`).
- M: a field hit of `GetNamedProperty` runs 41 instructions on x86-64 (`ep9_vm/src/interp/ops.rs:2897-2900`). x86-64 handlers have 5 free caller-saved registers beside the 4 pinned arguments (`ep9_vm/src/ic.rs:2324`, `:2481`).

### 2.2 Why the chain has this shape (M)

- H14 frames core: "T0 reaches a function's vector through the function info slot (fp-4) ... JIT and AOT frames reach the vector the same way, through fp-4 (H14-Q1)" (H14:42). fp-3 holds new.target, and "No tier keeps the feedback vector here" (H14:36).
- H16 K6: one FEEDBACK cell per function, "owned by a per-unit strong root range", made on the 8th call or at one of 4 T0 moments (H16:34).
- The vector is made once. `feedback::make` allocates it, puts it in the unit slot and sets `fi.feedback` (`ep9_vm/src/feedback.rs:144-184`). No other setter exists in that file (M: grep finds only `:183`).

### 2.3 The like-for-like count against V8 (D on M)

| Step | ep9 T0 | V8 Ignition | Mark |
|---|---|---|---|
| reach the vector | 3 loads (fp-4, `.feedback`, unit slot) | 1 load: `LoadFeedbackVector()` = `LoadRegister(Register::feedback_vector())` | M: `E/v8/src/interpreter/interpreter-assembler.cc:821-824` |
| the frame slot | FunctionInfo at fp-4 | `kFeedbackVectorFromFp` in every unoptimized frame | M: `E/v8/src/execution/frame-constants.h:793-794` |
| reach the key | +1 load | +1 load: `Load(vector, offset + header)`, then `TaggedEqual(feedback, map)` | M: `E/v8/src/ic/accessor-assembler.cc:86-93` |
| total before the compare | **4** | **2** | D |

- D: r3 and d2 say "4 vs 1" (RD/r3-engine.md:115, :265; RD/d2-engine.md:244). The 1 counts the vector load only. The gap that NL-2 can close is **2 dependent loads**. The NL-2 bound (x1.018-1.032, RD/r3-engine.md:265) was set on "4 vs 1"; the architect should read it against 2, not 3 (G: how much the bound moves).
- D: the receiver chain is 2 loads. At 2 loads on the vector side, the two chains are equal; a third removed load does not shorten the path to the compare (G: on an out-of-order core the critical path is the longer chain).

---

## 3. The facts a T1 ADR must fix

Each item: what the texts and the code say now, what is open, and the line it meets.

### F1. The home and the status word of a "T1 ADR"

- M: "Each hard decision H1-H37 in 02 §6 gets one ADR" (AR:3). The status cycle has Not started, Draft, Accepted, Frozen; no "Proposed" (AR:21-34).
- M: doc 13 decided "no new H row" for the mode design and named the reopen for H38 (P13:700-713). The T1 contract rules live as plan text, "not an ADR row" (P13:816-818).
- M: d2 risk 8: "The T1 ADR or NL-2 changes a Frozen H row (G8, G11) | an ADR amendment with review records; one G8 call, logged; the ADR names each H row that it touches before any code" (RD/d2-engine.md:428).
- **To fix (D):** (a) a new H38 row (a plan change in 02 §6 + AR §5, by AR:3), or (b) a design file outside the H set plus fills and clarifies on H14, H16, H29, H34 and doc 13 §11A rows. "Proposed" is not an AR status word: the file is Draft by AR:31, or the ADR states its own status rule.
- M: an amendment needs a reviewer, a Codex adversarial review and a verifier (AR:49-53); a rewrite of a Frozen part needs a benchmark and a second reviewer from another role, and G8 counts it (AR:65, AR:76).

### F2. Frame placement and register roles

- M: one canonical frame for T0-T3 and both AOT kinds (H14:22). Frame home: placement (b), JIT frames on the VM register stack (H14:22; H14-Q5 at H14:129). Every slot in `[stack base, top)` is a valid Value and the GC scans it precisely (H14:40).
- M: (b) register roles: `Cx` in x28/r15, VM fp in x26/r13, accumulator x0/rax; x27/r14 free in (b) code and used by unit code as the unit-data register (H14:65-67). Entry ABI = the T0 handler ABI: Rust ABI x0-x3 on AArch64, `extern "sysv64"` (rdi, rsi, rdx, rcx) on x86-64 on every OS (H14:66). Exits by tail jump (`br x16`; x86-64 `jmp [rdi + rax*8]`), no `ret` (H14:66).
- M: frame pointers in every tier: JIT and AOT code keep x29 / rbp in every function with a frame (H24:28).
- **Conflict (M):** the tier table says T1a frames are "Native stack, canonical layout" (P04:53) and T2 "Native stack" (P04:55). H14 frames core (Frozen, H14:137) holds placement (b). The T1 ADR must name the placement and file a plan fix for P04:53 (D).
- M: the frozen part "frames core" holds "the JIT frame rules of placement (b) and the unit frames (register roles, entry ABI, exits by tail jump)" (H14:137). A new register role in T1 code (for example a vector register) is a reviewer call: fill or rewrite (G).

### F3. The T0 -> T1 entry form

- M: production entry today is nested: `slow::call` -> `enter_native` -> slot entry `(cx, fp)` through `extern "C"` / `extern "sysv64"` -> acc or 0 (`ep9_vm/src/native.rs:6-13`). The hot stub 0xFD entry is `spike-native` only (`ep9_vm/src/interp/mod.rs:53-56`).
- M: "The production JIT (M1, Spike C) must keep such an entry [hot, decode-free], or measure its own round trip again with the protocol" (H14:105). Spike B numbers: (b) hot RT 14.618, (a) cold 18.604-19.069, A-hot 21.110 dispatches (H14:105).
- M: "Every call into native code reads the one dispatch slot. One T0 native arm serves Baseline and AotBaseline (kinds 1 and 3), built once", route T0-NATIVE-ARM (A3) (P13:835). T0 `call_fast` sends any non-Interp callee cold today (P13:347; `ep9_vm/src/interp/ops.rs:2232-2236`).
- **To fix (D):** the entry form (hot stub byte with the 4 handler args, or the nested `NativeEntry`); who builds the T0 native arm; its speed proof. A change of a T0 call handler is a hot handler change, so by RD-7 it merges only as a car or in the post-gate window with 0 changed handlers (DL:6957).

### F4. The T1 call form and the return form

- M: the Calls table: "JS -> JS: push frame, jump to the callee code; native stack: none" (H14:48); "JIT -> any callee: `RuntimeTable::call_any(cx, fp, offset)` ... one table call plus the callee's level, checked" (H14:58). (b) code "nests one native level through `RuntimeTable::call_any`"; 496 B per T0<->(b) level on mac a64 (H14:66).
- M: (b) `Return` "reads the caller fp (fp-8) and the return pc (fp-7), decodes the native words, pops the frame and tail-jumps to `cx.table[*pc]`" (H14:66). When T0 enters (b) code, the return pc is "the next bytecode pc, never a native address" (H14:57).
- M: the position rule: "The offset of a frame is the return pc of the frame above it minus one. If that return pc is a VM stub, the offset is in the frame's own offset slot" (H14:73).
- M: the default VM-stack depth gives 104,855 calls before RangeError, 8-37x deeper than node (H14-Q4, H14:128).
- **To fix (D):** (a) T1 calls through `call_any` (native nesting per JS level; recursion depth then set by the native stack, not by the VM stack), or (b) T1 pushes the callee frame and tail-jumps (no nesting, as T0). For (b), the return pc of a T1 caller must be a byte that `cx.table` can dispatch: a bytecode pc returns into T0, so a "resume in T1" stub byte and a bytecode-offset -> native-offset map are needed (G: the form). The same map serves OSR (F9) and makes a lazy deopt of a T1 frame a plain return into T0 (G).
- M: generator functions never get native code (H14:65; `ep9_vm/src/native.rs:33-35`).

### F5. The IC and feedback address form (the NL-2 item)

**What is frozen (M):**

| Text | Line |
|---|---|
| JIT and AOT frames reach the vector "the same way, through fp-4 (H14-Q1)" | H14:42 (frames core, H14:137) |
| Handler type `(cx, pc, fp, acc)`, at most 4 register-wide args, the x86-64 handler ABI, the pinned registers | H15:24-29; dispatch core H15:125 |
| Vector home: per-unit strong root range; K2 entry `[key | value]` 16 B; K3 states; K9 hit test | H16:30-34, :65; feedback core H16:232 |
| `IcCell(i)`: JIT finalize = "Address of the FeedbackVector slot"; AOT = load of RW IC cell i through x27/r14 | H34:38; Backend contract H34:101 |
| IC state only in RW data; no code patching in JIT or AOT | H16:23, :105; P13:838 |

**What the code already gives T1 (M):** `finalize_jit` writes `IcCell` as Abs64 = the address of the vector slot (`ep9_masm/src/jit.rs:9`, `:35-36`). So T1 JIT code can load the key with 1 load from an immediate (D).

**The option space, with the frozen line each one meets (D unless marked):**

| Option | Loads to the key | Frozen line | Other cost |
|---|---|---|---|
| T1-a: `IcCell` Abs64 in T1 JIT code | 1 | H14:42 reading: does "reach the vector through fp-4" bind each IC site, or only the frame invariant? H34:38 already lets JIT code take the slot address. A clarify on H14 settles it (G: clarify vs rewrite is the reviewer's call) | per-isolate constant, so the T1 text cannot be shared (P13:831); the cell must not move under S3 evacuation (P03:152; S3 is M8, or M5 if a G7 cap failed, P09:172) or the code needs a dependency |
| T1-b: vector in a T1 register, loaded at entry by the fp-4 chain | 1 per IC + 3 per entry and per return | H14:137 register roles (a new role) | one more callee-saved register in T1 frames |
| T1-c: T1 reads through fp-4 as T0 does | 4 | none | no NL-2 gain in T1 |
| A3 (unit code): `[x27 + 8*i]` -> IC cell -> vector entry | 2 | H34:38 (as written); H33 Q3 cell map is gated to the A3 gate (H33:82, :93) | the vector may not exist yet when unit code runs (it is lazy, H16:34); the IC cell must cover "no vector" |
| T0-a: vector in a frame slot (V8 form) | 2 | H14 frames core (8 header slots, FRAME 2; H14:27-38, :137): a rewrite; FRAME_VERSION bump | every frame push writes one more word (G) |
| T0-b: vector as a 5th handler arg or a pinned register | 1-2 | H15 dispatch core ("A handler needs a 5th argument" is a reopen trigger, H15:135) | Win64 passes only 4 register args (H15:18) |
| T0-c: a FunctionInfo field that caches the cell (new field at the end) | 3 | H14:42 text names `FunctionInfo.feedback` -> unit slot -> cell; a second field keeps that text true (G) | VM_LAYOUT version move (`ep9_vm/src/layout.rs:13-17`) |
| T0-d: a `Cx` field "current vector", set at push and return | 1-2 | none named (G) | every call and return writes it; a return reads the 3-load chain (G) |

- M: DL row M11-PLAN-D8: "A handler-ABI merge needs a doc 13 §11A T1 contract row first" (DL:6039). r3 marks NL-2 "G8 product call: H15 core / handler ABI; a doc-13 T1 contract row first" (RD/r3-engine.md:265).
- **Conflict in the A3 cell map (M):** H33-Q3 fill: "the FeedbackVector is the store and unit IC cells point into it" (H33:82). H35 RW template text: "A unit IC cell is a cache of its FeedbackVector slot: the unit IC miss entry (T1) updates the slot first and the cell from it" (H35:36). A pointer and a cache give different load chains (D). The T1 ADR must pick one before A3 (the part freezes at the A3 gate, H33:93).
- **To fix (D):** the T1 address form (T1-a, T1-b or T1-c), its words against H14:42, its S3 rule, and whether the T0 half (NL-2 proper) is a T0 car with its own G8 row. d2 asks for "one design, one G8 call, no second rewrite at M5" (RD/d2-engine.md:245).

### F6. Feedback that T1 writes

- M: T0 and T1 write the full FeedbackVector (H33:27). "T1 ICs write the shared vector through the T0 IC paths" (P13:830). "A T1 run does not read a FactSnapshot in place of the vector" (H16:16).
- M: RuntimeTable entries are non-recording; native code records no feedback except `alloc_site` and `clone_widen`, which take the site in (`ep9_vm/src/native.rs:23`; P13:349). "A RuntimeTable entry that records is an append that takes the feedback site in" (P13:842).
- M: a RuntimeTable append moves no version (`ep9_vm/src/layout.rs:17`); the table index list is append-only (H13:41).
- M: under the `ics_only` preset (the jitless default) T0 writes IC state and no record kind (H33:82 (1)).
- M: IC hit paths do not allocate or call (H16:103). The stub cache is emptied at every GC, minor ones too (H16:233).
- **To fix (D):** the list of new recording entries (site in: function + slot); how the T1 IC miss reaches the T0 cold path (`ic::get_named_cold_at` takes a bytecode `pc`, `ep9_vm/src/ic.rs:2666`); no T1 code keeps a stub-cache answer across a GC point.

### F7. What "stack maps" means

- M: "AOT frames use the canonical frame (H14) and the same spill trampolines ... No stack maps are needed while the heap does not move" (`T/docs/plan/03-gc.md:53`; H10:40). Native stacks (Rust, JIT, AOT) are scanned conservatively after a callee-saved spill (H10:23).
- M: `CodeDesc` lists "stack maps (empty in v1, P03:53; reserved for a moving heap)" (P13:237). Unit rodata: "Safepoint maps are empty in container version 2" (H35:35).
- M: S3 evacuation skips objects pinned by CSS (`T/docs/plan/03-gc.md:152`), so a value held only in a JIT register stays put (D).
- **To fix (D):** the infra item "stack maps" (RD/redesign.md:202-203; RD/d2-engine.md:254) should name what it builds: (1) unwind info (exists, F13), (2) pc -> bytecode-offset tables (H24:29; unit rodata H35:35), (3) H29 poll and call records (F8). A GC stack map would be a second root form against H10 (Frozen).

### F8. Lazy-deopt points and the deopt entry

- M: "Every interrupt poll in T1, T2 and AOT code is a lazy-deopt point with full metadata" (H29:63; P04:299). "Every T1 poll and call is a lazy-deopt point with H29 records" (P13:833). The records need DEOPT_META 1 (P13:833), which exists (`ep9_vm/src/versions.rs:108`).
- M: lazy deopt swaps return addresses only; it never patches code (H29:62). JIT code passes a bytecode offset, never a native pc, to every runtime call and poll (H29:57).
- M: T1 has no speculation guards: Baseline "Guard failure: n/a (data ICs)" (P13:129). T1 reads a fuse as GuardFuse at each use; "no invalidation dependency until H29 A4 proves the lazy swap" (P13:832; H31:138).
- M: the shared deopt entry is filled for aapcs64 only; x86-64 is due "before the first x86-64 tier that deopts" (H29:94).
- M: debugger attach: "JIT code: InspectorSession is an InvalidatingFuse -> Invalidated; lazy deopt" (P13:339). "No T1 compile while a breakpoint or a call hook needs T0" (P13:828).
- **To fix (D):** whether T1 ever deopts before A4 (the attach path of P13:339 says yes for JIT code; P13:832 says no invalidation dependency). If it does on x86-64, H29-Q3 x86-64 must be filled first. If the T1 return form of F4 returns into T0 at a bytecode pc, a T1 frame needs no rebuild (G).

### F9. The OSR entry

- M: the state machine has "T7 OSR into optimized code: T0 -> Opt at a loop header ... yes + frame copy" (P13:336) and no row for OSR into Baseline (P13:330-340). M5 scope lists "OSR" (P09:139).
- M: H29-Q6 fill: OSR out of optimized code = lazy deopt at a `JumpLoop` poll; OSR into optimized code is not in the M1 contract; `osr-entry` is the next record tag; its format is in "A4-built (gated)" (H29:97, :108, :113). "The bytecode offset is the only deopt and OSR id" (H29:60).
- M: `CodeDesc` reserves "osr entries" (P13:235).
- **To fix (D):** OSR into T1. Under one frame layout (H14:22) a T0 frame is already a T1 frame, so the entry needs no frame copy if T1 keeps each bytecode register in its VM-stack slot at the loop header (D). It needs a loop-header map from bytecode offset to native offset, and the entry state (acc in x0/rax, `Cx`, fp). Decide whether this uses the H29 `osr-entry` tag (an append, a fill) or a T1-only table.

### F10. Hotness and the tier-up trigger

- M: T1 at about 500 warm-up units (P04:117; P13:312). The planned field is `hotness: Cell<u32>` at the end of FunctionInfo, "H23 budget units after the vector exists" (P13:264). "New fields go at the end" (`ep9_vm/src/function_info.rs:54-55`).
- M: the tier unit = one per call and one per `JumpLoop` back edge taken; "a compiled tier that counts hotness counts tier units, never library work" (H23:62). T0 keeps one counter for both kinds (H23:62).
- M: rules for T1: compiles only a function that has a vector and makes none; threshold 8 (P13:820, :824); a refusal is kept per function with its cause (P13:827); after a queue or a refusal the counter resets and the install fires it again (P13:836); hotness arithmetic saturates (P13:837).
- M: no T0 hotness counter in M2 was the V12-D14 rule (DL:4466); RD-7 retires V12-D14 (DL:6957); d2 still lists "a T0 hotness counter" under "NEEDS THE UNLOCK" (RD/d2-engine.md:253-258).
- **To fix (D):** where T0 counts (a hot handler change is a car by RD-7; a cold-path count at the budget poll changes no hot handler but sees one poll per 10,000 units, `ep9_vm/src/interp/mod.rs:71`).

### F11. The encoder

- M: plan: "`ep9_masm` on dynasmrt 5.1.0 for x64 and arm64. Own encoders come later" (P04:144).
- M: dep-guards check 21: `ep9_masm` has 0 dependencies; "an encoder crate, 04-execution section 5, joins this list when T1 needs one" (`T/.github/scripts/dep-guards.sh:454-456`).
- M: an x86-64 length decoder exists, with 1,419 llvm-mc lines as its golden file (H34:104; `ep9_masm/tests/golden/x64-lengths.txt`).
- **To fix (D):** dynasmrt (a pinned dependency, the check 21 list grows) or an own encoder in `ep9_masm`; the x86-64 forms must pass the existing length decoder.

### F12. Code memory, the compile thread, reach

- M: one process code range of 128 MiB; arm64 direct calls reach 128 MiB (P04:149; H07:18, :34-35).
- M: the veneer (JIT code-range part of H34-Q3) is open for M5 (H34:91; `ep9_masm/src/jit.rs:14-15`).
- M: MapJit is per thread; other threads need a context-synchronizing event (`ep9_platform/src/jit/mod.rs:18-34`).
- M: the T2 compile runs off-thread on a main-thread snapshot (P04:55); H21 P7: "Compile threads read a main-thread snapshot ... JIT and unit code run on the mutator thread" (H21:54).
- M: one BTI pad form for T1 pages and unit text; tail jumps through x16 or x17 (P13:839); `finalize_unit` checks pads (`ep9_masm/src/lib.rs:20`).
- **To fix (D):** T1 compile on the main thread or a helper; the W^X mode per target; the sync event before a slot write; the veneer form; BTI on JIT pages.

### F13. Unwind, positions, registry, profiler

- M: CFI or UNWIND_INFO is registered before the code runs (H14:65). R2: positions come from the offset slot fp-1; JIT code stores the offset and publishes fp before every runtime call and poll (H24:29).
- M: `CodeEntry` has no handle to a code object (`ep9_vm/src/dispatch.rs:129-138`; H14:71). The deopt entry finds code through the slot entry, not a pc walk (H29:94).
- M: jitdump is not built (`grep -rl jitdump T/crates` finds only `ep9_masm/src/jit.rs`).
- **To fix (D):** the T1 registry entry (kind Baseline), the code handle (H14:71 names `DEOPT_META_VERSION` 1 as its trigger), jitdump and perf map, and what happens to a live T1 frame when the slot moves to T2 (H29 A4-built item (5) names "the lazy exit names its own code ... not the function's dispatch slot", H29:113).

### F14. Store barrier and shape transitions in emitted code

- M: one barrier in T0, T1, T2, T3 and both AOT kinds (`T/docs/plan/02-architecture.md:168`). Emitter rule: no GC point between the check and the store; no threshold reuse across a GC point (H11:35, :67). Elision only E1-E3 (H11:47).
- M: H21 P7: JIT and unit code "emit P3 transitions only, through the barrier entries of the isolate table, from T1's first day" (H21:54); check "review of T1 and unit transition code; the S2b gate under `--force-tier=baseline`" (H21:74).

### F15. Code alignment of emitted code

- M: the x86-64 64-byte function alignment flag aligns only rustc output; "code that ep9 emits (JIT code through ep9_masm, AOT unit code, an AOT-emitted M5c interpreter) is a T1 / A3 alignment rule, not set here" (H15:39).
- M: "every `ep9h__` handler on a 64-byte line gave TS jitless wall 0.975 at flat instructions: a front-end effect" (RD/r3-engine.md:123).
- **To fix (D):** an alignment rule for T1 code and stubs (G: per function, per loop header, or none).

### F16. The mode rules T1 must keep (MODES-CHECK input)

- M: mode branches exist in 3 places only: B1 fact selection, B2 guard creation, B3 finalizer (P13:44). d2 makes this the w62 check of the T1 ADR (RD/d2-engine.md:264).
- M: P-R1: `ep9_baseline` has no `cfg(feature = "jit")` or `cfg(feature = "aot")` outside the finalizer call (P13:246). P-R2: HeapConst only inside `finalize_jit` (P13:247).
- M: M-R2: without `jit` the permit and `produce` are empty; a jitless binary never maps W^X memory (P13:74). The jitless ep9 links no `ep9_masm`, `ep9_baseline`, `ep9_opt` (dep-guards check 5, `T/.github/scripts/dep-guards.sh:144-149`). The jitless build keeps the native entry, the tier manager and the deoptimizer (H27:23).
- M: M-R9: no object-model decision reads the preset or the code set (P13:81).
- M: lowering class `jit` = 0 for T1 code, never stored in a unit (P13:151). Baseline kind 1: JIT yes (M5), jitless no, hybrid = the re-tier tier (P13:129).
- M: no codegen reads hints before A4 (H37:47).
- **D:** for T1, B1 = RUNTIME vector only; B2 = no speculation guard (GuardFuse reads only); B3 = `finalize_jit` vs `finalize_unit` (A3).

### F17. Construct and the two-output producers

- M: one code body serves call and construct; the caller makes the base receiver and puts new.target in fp-3; "T1 and unit code use the same construct entry" (P13:834).
- M: a producer with a destination register (`GetNamedPropertyStar`, `LdaCurrentContextSlotStar`, `LdaContextSlotStar`) is one instruction with one offset and two outputs; T1 lowers it as the producer, then one frame store, with no exit between the two writes (P13:840).
- M: (b) code refuses construct today (H14:66).

### F18. The gates and tests the ADR must name

- M: M5 exit: Octane-7 >= 2.0x / 3.5x QuickJS, TS <= 1.8 s / 1.1 s; test262 equal under `--force-tier=baseline`; tier-differential fuzz 1,000 CPU-h, 0 mismatches; all M2 parity debt cleared in the jitless build (P09:142-149).
- M: K-A3 pre-check at M5 exit: baseline-AOT vs T0 on JITLESS-SET, < 1.3x -> M5c (P09:141).
- M: d2 measure: "`ep9_baseline` runs a hand-written stub on x64 and arm64 in CI" by 2026-12-05 (RD/redesign.md:379).
- M: JIT finalize forms freeze at M7 exit (H34:103); baseline-AOT unit finalize forms at the A3 gate (H34:104).

---

## 4. The frozen lines a T1 ADR must not cross

"Cross" = a change that the AR §3.3 test calls a rewrite of a Frozen part (AR:76): G8 counts it, and it needs a benchmark and a second reviewer (AR:65).

| # | Line (part) | What T1 must not do | Cite |
|---|---|---|---|
| L1 | 09:36 "No JIT tier code runs JS before the M2 gate" (kept by RD-7; DEBT-5b is the only dated exception) | run JS in T1 code, in a test or a build, before the engine line or DEBT-5b | P09:36; DL:6957; DL row RD-5 (DL:6955) |
| L2 | H14 "frames core" | change the 8 header slots, FRAME 2, the register mapping, the native-word form; put the vector in a frame slot; patch a call site; change (b) register roles, entry ABI or the tail-jump exits; make generators native | H14:137 |
| L3 | H14 frames core, the vector sentence | read "JIT and AOT frames reach the vector the same way, through fp-4" as optional without a clarify row | H14:42 |
| L4 | H15 "dispatch core" | add a 5th handler arg; change the handler type, the x86-64 handler ABI or the pinned registers | H15:24-29, :125, :135 |
| L5 | H16 "feedback core", "safety rules" | move the vector home (K6); change K2 entries, K3 states, K9 hit test; make a vector in T1; patch code for IC state; keep a stub-cache answer across a GC | H16:34, :65, :232-233; P13:820 |
| L6 | H29 "Contract" | give a runtime call a native pc; skip a record at a T1 poll or call; patch code for lazy deopt; keep exit counters in code | H29:57-65, :107 |
| L7 | H34 "Backend contract" | use a second instruction stream or LLVM; change a kind's meaning; put HeapConst in shared (A3) code paths | H34:101; P13:247 |
| L8 | H10 rooting (Frozen whole) | add GC stack maps as a root source | H10:23, :40-41; AR index row H10 |
| L9 | H32 "Policy" | add a speculation guard to T1 (JIT column: DEOPT + exit counter is T2's) | H32:23; P13:129 |
| L10 | H33 "Rule" | let T1 write anything but the full vector; let the jitless build re-tier | H33:27, :92 |
| L11 | H11 barrier contract | add a GC point between the check and the store; reuse a threshold across a GC point | H11:35, :129 |
| L12 | H21 Design (P7) | emit an in-place layout change; read live shapes on a compile thread | H21:54, :74 |
| L13 | H27 / M-R2 | link a T1 producer into the jitless build | H27:23; P13:74; dep-guards check 5 |
| L14 | H37 S9 | read hints in T1 | H37:47 |
| L15 | RD-7 merge rule (process, not an ADR) | merge a lane PR that changes an `ep9h__` handler outside the post-gate window | DL:6957 |

Append-only parts that T1 may extend by a **fill** (no G8): dispatch kind bytes (H14:138), relocation kinds (H34:102), record tags (`osr-entry`, H29:108), IC lists (H16:236), RuntimeTable entries (H13:41). Gated parts still open for T1: JIT finalize forms (to M7 exit, H34:103), Baseline-AOT IC cells (to the A3 gate, H33:93), baseline-AOT unit finalize forms (to the A3 gate, H34:104).

---

## 5. The A3 reuse that d2 names

d2 asks the T1 ADR to fix "the A3 and M5c reuse (11D D13)" (RD/d2-engine.md:255) and lists A3 with T1 under the DEBT-5b door (RD/redesign.md:308).

### 5.1 What the plan says the reuse is (M)

| Fact | Cite |
|---|---|
| D13: "Build T1. It is also the A3 baseline-AOT emitter and the M5c generator" | `T/docs/plan/11-decisions.md:99` |
| baseline-AOT = "T1 emitter with the AOT finalizer (`ep9c build --baseline`)" | P04:57, :63 |
| "baseline-AOT reuses T1's IC and fast-path code, not generic runtime calls" | P04:68 |
| `ep9_baseline` is one crate: JIT emit (`jit`) and baseline-AOT emit (`aot`) | `T/docs/plan/08-repo.md:83` |
| "A3 is built with T1 in M5"; the A3 gate is at M8 exit (or M5 exit if D16 = yes) | P09:41 |
| A3 gate: JITLESS-SET >= 1.6x node --jitless and >= 1.6x T0; test262 equal; TS <= 1.8 s; unit text <= 8x the bytecode | P09:214 |
| M5c: "a generated interpreter from the T1 code generator, embedded at engine build time through A2" | P09:226; P04:329-331 |
| GenInterp is candidate kind 5 (not reserved) | H14:138; P13:133 |

### 5.2 What T1 code must keep so that A3 and M5c can reuse it (D on M)

| # | Constraint on T1 | Why (cite) |
|---|---|---|
| R1 | Emit through the H34 kinds only; `Runtime`, `RootIndex`, `IcCell`, `LinkSlot`, `Stub` for every external reference | P09:140; H34:101 |
| R2 | No HeapConst in any path that A3 shares; HeapConst only inside `finalize_jit` | P13:247; H34:41 (unit writer rejects it) |
| R3 | Keep the (b) and unit register roles: x27/r14 stays free for the unit-data register | H14:66-67; H35:155 |
| R4 | Never patch text after finalize; inline fast paths read RW state that only widens | P13:838; H35:36 |
| R5 | Runtime calls work through the isolate table register form, because unit text has no direct call out of a function | H34:91 (H34-Q3 unit part) |
| R6 | One construct entry for T1 and unit code | P13:834 |
| R7 | BTI pads on indirect entries; tail jumps through x16/x17 | P13:839 |
| R8 | The IC address form has two finalizer forms: JIT `IcCell` = slot address, unit `IcCell` = `[x27 + 8*i]`; the unit form must work before the vector exists | H34:38; H16:34 |
| R9 | The A3 cell map (pointer into the vector, or a cache of the slot) is decided once | H33:82 vs H35:36 (conflict, F5) |
| R10 | Baseline-AOT feedback follows the isolate's type feedback mode (`full` or `ics_only`) | H33:82 (1) |
| R11 | Template size per bytecode fits the A3 size gate (unit text <= 8x bytecode); plan text puts baseline native code at 6-19x | P09:214; `T/docs/plan/02-architecture.md:45` |
| R12 | Lowering class: `jit` (0) for T1; unit variants carry `jitless` or `hybrid`; `select()` filters by `accept` | P13:141-160 |
| R13 | An M5c interpreter needs the T1 generator to emit a whole dispatch loop on the native stack (H15 allows "an M5c generated interpreter may be AOT-emitted and embedded") | H15:24; P04:329 |

---

## 6. What T1-INFRA may build now, and how it merges

| Item | Allowed now? | Basis |
|---|---|---|
| T1 ADR text, doc 13 §11A rows | yes (docs only) | RD/redesign.md:342 (action 7); P09:37 |
| `ep9_masm` encoder, finalize forms, veneer | yes, behind `jit` / `aot`; dep-guards check 21 must list a new encoder crate | P09:37; `dep-guards.sh:454-456` |
| `ep9_platform` code memory, unwind, jitdump | yes, behind `jit` / `unwind` | P09:37; `ep9_platform/Cargo.toml` features |
| `ep9_baseline` crate with a hand-written stub runner (no JS) | yes by RD-7 (V12-D14 retired) | DL:6957; RD/d2-engine.md:253-258 |
| A translator of JS bytecode; T1 code that runs JS | no, until the engine line or DEBT-5b | P09:36; RD/d2-engine.md:253-258; DL row RD-5 |
| A T0 hotness counter; a T0 native arm; NL-2 T0 half | a car (hot handler bytes change) | DL:6957 (RD-7); RD/redesign.md:195 (NL-2 in L1 from 12-08) |

- D: a lane PR that adds new crates behind `jit` and changes no `ep9h__` handler byte reads "0 changed handlers" in the R-C job, so it is off the switch path by RD-7 (DL:6957). The switch path list itself is not in the tree (M: grep for "switch path" finds only DL rows); the R-C job is the proof RD-7 names.
- M: review form: T1 and code-memory code get 2 Claude reviewers and a verifier (RD/d2-engine.md:265; RD/redesign.md:234). ADR amendments keep the AR §3.1 record, which names a Codex review (AR:53) (D: the two rules differ for ADR text vs JIT code; the orchestrator decides).

---

## 7. Conflicts found in the texts (for the architect)

| # | Conflict | Cites | Mark |
|---|---|---|---|
| C1 | T1a frames "Native stack" vs placement (b) on the VM stack | P04:53 vs H14:22, :137 | M |
| C2 | "4 vs 1" vs the like-for-like 4 vs 2 | RD/r3-engine.md:115 vs `E/v8/src/ic/accessor-assembler.cc:86-93` | D |
| C3 | "reach the vector through fp-4" vs `IcCell` = slot address in JIT code | H14:42 vs H34:38; `ep9_masm/src/jit.rs:9` | M |
| C4 | A3 IC cell: pointer into the vector vs a cache of the slot | H33:82 vs H35:36 | M |
| C5 | T1 "no invalidation dependency until A4" vs debugger attach "InspectorSession is an InvalidatingFuse -> Invalidated; lazy deopt" for JIT code | P13:832 vs P13:339 | M |
| C6 | Infra item "stack maps" vs "stack maps empty in v1" | RD/redesign.md:202-203 vs P13:237, H10:40, `03-gc.md:53`, H35:35 | M |
| C7 | Encoder on dynasmrt vs 0 dependencies in `ep9_masm` | P04:144 vs `dep-guards.sh:454-456` | M |
| C8 | "a new ADR is Proposed" (the lane brief) vs no "Proposed" status and no H38 | AR:21-34; P13:700-713 | M |
| C9 | 08 puts code space and dispatch writes in `ep9_masm` ("unsafe: yes"); the crate forbids unsafe and code memory lives in `ep9_platform` | `08-repo.md:82` vs `ep9_masm/src/lib.rs:25`, `ep9_platform/src/jit/mod.rs:1-12` | M |

---

## 8. Not read, limits

- Not read in full: H17-H20, H22, H25, H26, H28, H31 (one row), H35 (rows 34-36, 155 only), `T/docs/plan/05-aot.md` (grep only), `07-runtime.md` (grep only: no T1 rule beyond frame pointers and the registry, `07-runtime.md:44`, `:51`), the spike sources, `ep9_vm/src/deopt.rs` and `select.rs` bodies.
- Other engines: I read only the 3 V8 spots of §2.3. The JSC and SpiderMonkey forms are researcher A's part.
- Not read by rule: any key, token, sealed, plain, triage, crash, `out-*` or `reads/` dir. The orchestrator log was not read (claims cite the tree only).
- G items: the effect of each F5 option on time; the S3 pin cost; the reviewer kind (fill or rewrite) of a T1 register role or an H14:42 clarify.
