# Check: RT design, K-set design, M4-CORE scout (2026-11-30)

Role: adversarial checker (lane designs of redesign §7 action 7). Read only. No cargo, no build, no test, no git write, no network.
Marks: **M** = read in a file (cite follows). **D** = derived from M facts. **G** = guess.

Short names:

| name | path |
|---|---|
| T | `S/m2/wt/m16-prereg` (HEAD `99fe4ec7`, from `git rev-parse HEAD`; `origin/m2/m16` reads the same sha) |
| E | the local engine clone root, not in the repo |
| L | `S/m2/m16/lanes` |
| RT, RTA | `L/rt/design.md`, `L/rt/adr-draft.md` |
| KS | `L/kset/design.md` |
| SC | `L/m4core/scout.md` |
| T1A | `L/t1/adr-draft.md` |
| RD, D2, R3 | `m2/m16/redesign/redesign.md`, `d2-engine.md`, `r3-engine.md` |

A path with no prefix is in T. `DL` = `docs/decisions-log.md`.

---

## 0. One screen

```
 design          verdict                       must fix (kind)                         nits
 ─────────────── ───────────────────────────── ─────────────────────────────────────── ──────────────────
 RT  (L5)        FIX RT-1 RT-2                 RT-1 (b) profile, RT-2 (b) text hook     RT-3 .. RT-6
 K set (car 3)   FIX K-1 K-2 K-3 K-5           K-1 (b) seam in base _cold handlers     K-4 K-6 K-7 K-9
                                               K-2 (b) outcome C has no V=N copy
                                               K-3 (b) car-3 gain misread
                                               K-5 (b) TD-5c drop lines vs RD:219/:359
 M4-CORE scout   FIX M-1 M-2 M-3               M-1 (b) date, M-2 (b) H24-Q3 exists,     M-4 .. M-7
                                               M-3 (b) opcode appends are allowed
 cross-lane      X-1, X-2 for the T1 lane (T1A): the empty value of the FI word; the VM_LAYOUT answer

 the 6 questions          RT                    K set                         scout
 cites resolve            yes, 4 small misses   yes, 6 misses (2 wrong line)  3 wrong, 1 false claim
 stage-1 off the list     YES (D)               n/a: a car (on the list)      YES for C1-a, C2-a, C3-a (D)
 0 changed handlers       YES (S1-S4)           NO as written (K-1)           YES (no ep9_vm path)
 gains G or D, match RD   no gain claims        yes, except K-3               no gain claims
 frozen lines named       yes                   yes                           1 false (M-2), 1 wrong reason (M-3)
 K set blocks NL-2        -                     NO (D); see K-9, X-1          -
 dates fit RD §5.1        yes (G)               yes, tight (G)                no (M-1)
```

---

## 1. RT design (RT, RTA)

### 1.1 What holds (checked)

| Claim | Result | Mark |
|---|---|---|
| The switch path list is DL:6928 | the line holds the `git diff --stat 0b710261 <tag> -- crates/ep9_vm crates/ep9_bytecode crates/ep9_frontend/src/bytecodegen crates/ep9_heap crates/ep9_platform Cargo.lock .cargo rust-toolchain.toml third_party/oxc.commit third_party/patches/oxc` form | M: `docs/decisions-log.md:6928` |
| Stage 1 is off the list | the pathspec `Cargo.lock` matches the root file only, so `crates/ep9_rt/Cargo.lock` is off; root `Cargo.toml`, `.github/`, `tools/bench/` are not on the list; 0 paths under `crates/ep9_vm` | D on M (DL:6928) |
| The `exclude` entry is needed | members glob `crates/*` (`Cargo.toml:3`); 6 own workspaces are excluded now (`Cargo.toml:15`) | M |
| Own-workspace precedent | `spikes/spike-c/Cargo.toml:10-13`; `tools/calprobe/Cargo.toml:1-5`, `:34` | M |
| The public VM API is enough for S1-S4 | `with_cx` (`crates/ep9_vm/src/isolate.rs:397`), checkpoint legal inside `with_cx` with no JS frame (`abi/jobs.rs:216-219`), closures with data (`abi/jobs.rs:123-140`), module hooks are `&mut dyn FnMut` closures (`isolate.rs:499-500`), `ExecOptions` public (`lib.rs:163`) | M for the items; D for "enough" (as RT §13 row 1 says) |
| No `Global` export | `crates/ep9_vm/src/lib.rs:145-171`; the heap has it (`crates/ep9_heap/src/heap.rs:1293-1309`) | M |
| `import.meta` has no host hook | `crates/ep9_vm/src/module.rs:322-323`; plan says HostGetImportMetaProperties not built (`docs/plan/07-runtime.md:39`) | M |
| `with_module_host` is H20 core | `docs/adr/H20-builtin-abi.md:88` | M |
| Cold start = report now; gate at M4 exit | `docs/plan/09-milestones.md:129`; `docs/plan/07-runtime.md:165`; floor 4.74 ms, 24,439,664 instr on a loaded Mac (`tools/bench/startup/README.md:31`, `:41-42`) | M |
| Dates | S1 merged 12-05 = RD:379; 3-module graph by 12-14 = RD:386, D2:455; cold report after 12-08 = RD:204 | M (RD), G (dates) |
| Modes | `ep9_rt` reads no mode name (M-R1, `docs/plan/13-execution-modes.md:73`) | M |
| Engine cites | all 22 resolve (QuickJS `js_std_loop` `E/quickjs/quickjs-libc.c:4395`, V8 `MicrotasksPolicy` `E/v8/include/v8-microtask.h:28`, `Global` `E/v8/include/v8-persistent-handle.h:353`, `CompileFunction` `E/v8/include/v8-script.h:983`, JSC `drainMicrotasks` `E/webkit/Source/JavaScriptCore/runtime/VM.cpp:1480`, SM `RunJobs` `E/firefox/js/src/vm/JSContext.cpp:838`, ...) | M |

### 1.2 Findings

| ID | Kind | Finding | Evidence | Fix (one line) |
|---|---|---|---|---|
| **RT-1** | (b) | The own workspace does not take the root `[profile.release]` (fat LTO, 1 codegen unit, `panic = "abort"`). So `ep9rt` builds with the default release profile. Then (1) the cold report B vs A compares 2 profiles, and the line "B - A ≤ 3.0 M instructions" reads the profile, not the runtime; (2) RT §5.3 "release aborts: `Cargo.toml:97`" and rule G-7 are false for `ep9rt` | M: root profile `Cargo.toml:87-104`; M: calprobe copies it (`tools/calprobe/Cargo.toml:30-31`); M: RT has no profile text (grep "profile" in RT: only `:479`, the release-profile test rule). D: a `[profile]` applies only at its workspace root (cargo rule, same as `[patch]`, `Cargo.toml:109-110`). M: `.cargo/config.toml` (the align-64 flags) applies to every cargo run below the repo root, so that part holds (`.cargo/config.toml:1`) | Copy `[profile.release]` and `[profile.dev-opt]` (`Cargo.toml:87-104`) into `crates/ep9_rt/Cargo.toml` and add a "profile equal to root" line to `rt-lock-eq.sh` |
| **RT-2** | (b) | The TURN of RT §5.1 sets `Isolate::with_module_host(resolve, load, ..)`. That call sets `text: None`. So `import("./x.json", { with: { type: "json" } })` in a timer callback or a job fails in every turn after turn 0 | M: `crates/ep9_vm/src/isolate.rs:497-509` (`text: None` at `:507`); M: no text hook gives the not-implemented Error or a TypeError (`isolate.rs:1011-1012`); M: the 3-hook form exists (`Cx::with_module_text_host`, `isolate.rs:1039`); M: the CLI uses it for this reason (`crates/ep9_cli/src/run.rs:272-275`) | Use `Cx::with_module_text_host` (3 hooks) in every turn; add test T1.3 (e): a JSON `import()` in a timer callback |
| RT-3 | (b) nit | 4 cite or mark slips | (1) "CI builds own-workspace crates with `--manifest-path` (`ci.yml:710-816`)": those lines build `crates/ep9_vm` (root workspace); the own-workspace steps are `.github/workflows/ci.yml:333`, `:829`, `:840`, `:1075-1076` (M). (2) gc-lint default is 3 crates, not 2 (`tools/xtask/src/gc_lint.rs:116-120`, M). (3) "5 warm-up runs" is not in `tools/bench/startup/README.md:33-35` (M): mark it G. (4) RT §13 row 9 "pauses second": the order is L7, L4, L5 (RD:247), so L5 is third (M) | Fix the 4 cites and marks |
| RT-4 | (b) nit | RT-D5 says "07:18 names tokio for the poll phase". The plan row says the event loop is "tokio 1.54.0, one current-thread runtime per isolate thread" | M: `docs/plan/07-runtime.md:18` | Mark RT-D5 as a plan reading (own loop, tokio as the reactor from S4, inside M4) in its DL row, not as M |
| RT-5 | (a) nit | ADR draft: (1) README maps each ADR to an H row of 02 §6 (H1-H37); a new Hnn needs a 02 §6 row and a README §5 row (a plan change for the orchestrator). The T1 lane draft already names itself H38. (2) Hnn-Q2 is answered by H20:88: "the types that the entry points name, to the end, with their public fields" are core, so `IsolateConfig` fields are frozen and a hook is a setter | M: `docs/adr/README.md:3`; M: `T1A:1`; M: `docs/adr/H20-builtin-abi.md:88`; M: TEMPLATE statuses are Draft / Accepted / Frozen (`docs/adr/TEMPLATE.md:15`) | Name the 02 §6 row in RTA; close Hnn-Q2 with the H20:88 text; the orchestrator gives the number after H38 |
| RT-6 | (a) nit | KEEP-SYM: user code can write `K.ticks`, `K.cb` (only the global property is locked). A Rust read of a bad `K` entry must throw, never panic (G-7; release aborts once RT-1 is fixed) | D on RT §6.4 | Add a rule "every `K` read is untrusted" and a test that overwrites `K.ticks` and `K.cb` |

Not a finding (checked): S3 `ep9_frontend::detect` is off the list by path (DL:6928) and RT §11 marks its LTO effect G (M: RT:457). HH hooks are H20 part-2 appends (`H20:89`, `:141`) and RT says each needs a window and R-C 0 (M: RT:454, RD:148).

---

## 2. K-set design (KS)

### 2.1 What holds (checked)

| Claim | Result | Mark |
|---|---|---|
| Stub cache today | 8,192 x 24 B (`crates/ep9_vm/src/stub_cache.rs:80-92`); multiply hash (`:148-151`); flush at every GC (`:106-138`) | M |
| 24-B entries cross a line in 2 of 8 | holds for any 8-aligned base (3 line ends per 192 B; exactly 1 falls on an entry edge) | D |
| Census rows of KS §3.2 | equal to `S/m2/m14/counts/named/n1/census-x64.txt` rows `today`, `mul-2048x1`, `mh-2048x1`, `mul-1024x1`, `mh-1024x1`, `mul-1024x2-fifo`, `mul-1024x4-lru`, `mul-2048x8-lru`, `two-mh-1024+256`, `two-mh-2048+512` | M |
| Bound math of KS §3.6 | 40,514,317 probes; 17,811,230 D1 misses; 179,757 misses; x1.0039 / x1.0081 / x1.0026 on 20.985 G cycles | D (checked) |
| Gains | MEGA-LEAN x1.004/1.008/1.012 = D2:231; NL-1 x1.000/1.005/1.012 = D2:232; THP x1.00-1.03 = D2:236; K set x1.0146 = D2:238; all marked "M of a G" | M |
| NL-1 needs no VM_LAYOUT move | VM_LAYOUT owns "the FunctionInfo offsets (`layout::FI_*`)" that native code bakes in (`crates/ep9_vm/src/versions.rs:109-112`); FI exports end at `FI_FEEDBACK` (`layout.rs:209-222`); a new last field moves no `FI_*` (pins `src/tests/layout5.rs:377-385`) | D on M. **Settled: no move** until an `FI_VECTOR` export lands |
| One writer of `fi.feedback` | `crates/ep9_vm/src/feedback.rs:182-183` | M |
| Frozen lines | H16 "recording policy (gated)" not frozen until M8 exit (`docs/adr/H16-ics-and-feedback.md:235`), precedents G8 0 (`:310`, `:313`, `:319`, `:320`); H16 safety rule kept (`:233`); H14:42 named with "hand back if disputed" (`docs/adr/README.md:79`); H15 core 290 (`H15:50`) | M |
| Modes | no mode branch (`docs/plan/13-execution-modes.md:44`, `:81`) | M |
| Engine cites | all 20 resolve (V8 `kPrimaryTableBits` `E/v8/src/ic/stub-cache.h:90`, `PrimaryOffset` `stub-cache.cc:28`, SM `NumEntries` `E/firefox/js/src/vm/Caches.h:186`, `:343`, V8 `LoadFeedbackVector` `E/v8/src/interpreter/interpreter-assembler.cc:822`, `#if ENABLE_HUGEPAGE` `E/v8/src/base/platform/platform-posix.cc:197`) | M |
| THP facts | no `MADV_HUGEPAGE`; THP mode madvise (`S/m2/m16/pathb-port/tie/compare.txt:386`); G7 caps (`docs/PLAN.md:164`); worst MEMREAD 0.751 and 1.219 (`compare.txt:148-150`) | M |
| Dates | build 12-02..12-04, read 12-05, merge 12-06 = RD:195-198, RD §5.3 "1 slot from 12-02" (RD:232) | M (RD), G (fit: tight, the THP session is on the critical path) |

### 2.2 The seam: where the probe really lives (K-1)

```
 0x24 / 0x25 cold body                       0x21 / 0x9e cold body (one-byte)          Wide / ExtraWide 0x21
 ops.rs:1194, :1209                          ops.rs:1140, :2852                         dsl.rs:1324-1327 step_cold
   slow::set_named   inline(always)            get_named_cold_len  inline(always)          #[cold] #[inline(never)]
   property.rs:409-415 ("inlined into the        ic.rs:2626-2639: next == pc+LEN            NOT a handler symbol
   cold bodies of the 0x24 and 0x25            folds true ("each handler has one             └─ get_named_cold ─ handler_mega_load
   handlers")                                  scale", ic.rs:2624) ─► slow::get_named           ─ probe (inline)
     └─ ic::handler_mega_store inline(always)    #[cold] #[inline(never)] (property.rs:320-322)
        ic.rs:2181                               └─ ic::mega_load ─ probe   (out of line)
        └─ stub_cache::probe inline(always)
           stub_cache.rs:158
   ═► the probe is INSIDE ep9h__SetNamedProperty_cold and ep9h__DefineNamedOwnProperty_cold (both tables)
```

### 2.3 Findings

| ID | Kind | Finding | Evidence | Fix (one line) |
|---|---|---|---|---|
| **K-1** | (b) | KS §3.4 M-V says "only the out-of-line `stub_cache::probe`" reads the victim table, and KS §2.1 puts the run-time seam in "cold code (not a handler)": `probe`, `insert`, `mega_load`, `mega_store`; KS §3.5 puts it in `handler_mega_load` and `handler_mega_store` too. But `probe` is `#[inline(always)]`, and it is inlined into the base `_cold` handlers of 0x24 and 0x25 (2 ops x 2 tables = 4 base handlers). A run-time seam there changes base handler bytes in arm 0, so KS R-C line 1 ("0 changed base handlers of 596") fails by construction | M: `stub_cache.rs:158`; `crates/ep9_vm/src/interp/slow/property.rs:409-415`, `:425`; `ic.rs:2181`; `interp/ops.rs:1194`, `:1209`; KS:123, :242, :268, :137. D: §2.2 diagram | Pass the const `V` through `slow::set_named`, `ic::handler_mega_store`, `get_named_cold_len`, `get_named_cold`, `handler_mega_load` into a `probe::<V>`, so base `_cold` bytes stay base; keep the run-time seam only in out-of-line code (`slow::get_named`, `slow::get_super` → `mega_load`; `set_named_miss` (`property.rs:436-439`) → `mega_store`; `record` → `insert`; the flush closure; `step_cold`); fix the text of KS §2.1, §3.4 M-V, §3.5 |
| **K-2** | (b) | Outcome C (MEGA-LEAN dropped: K = 0x0E, L = 0x0C) needs NL-1 without MEGA-LEAN, that is side copies with V = N. KS builds only V = M and V = MN ("`N` = 0x02 is not built"). The `cx_table` map has no column for "N without M", so arm K of outcome C runs no NL-1 code, or base code with no error | M: KS:88 (N not built), KS:98 (outcome C), KS:109-117 (3 columns) | Build the V = N side copies too, or mark outcome C "a new read head R_K' (new build, new R-C)"; and make `cx_table` panic at start on a bit set with no variant |
| **K-3** | (b) | KS §9: "Car 3 as a whole: x1.073 / x1.070 (RD:101)". That RD row is the gain of cars 1 + 2 + T' + 3 together (RD:95 "Merged", rows add up; CALC RD:436-437, :459-462). Car 3 alone is x1.0164 (jit) and x1.0146 (jitless) | M: RD:95-101, :436, :459-462. D: 1.0734 / 1.0561 = 1.0164; 1.0697 / 1.0543 = 1.0146 | Write "car 3 alone x1.016 / x1.015 (D on RD:459-462, G); x1.073 / x1.070 is the stack after car 3" |
| K-4 | (b) nit | Cite slips | `RD/r3-engine.md:109` is a blank line: the probe block (2.61%, 0.548 G, 18.8 cycles) is R3:102 and 20.985 G is R3:112 (M). `RD/r3-engine.md:312` is E7 JUMP-INVERT: the TD-5c line is R3:336 (M; used at KS:412, :473, :606). "cells never move" is `interp/mod.rs:141`, not `:142` (M). MEMREAD 1.219 is `compare.txt:150` (M). The quote "the merge head has no such module" is not on `set_arm_init.rs:2` at `82d5acb8` (that line: "The set branch only. SET-16 car 1: ...", M). `xs` is not the census `mh` fold: `mh` has `op << 29` in `h` and one xor step (`S/m2/m14/counts/named/census.py:28`, `:55`, `:64`); `xs` has no op and 2 serial steps (D) | Fix the 6 cites; say "`xs` is close to `mh`; step A measures `xs` itself" |
| **K-5** | (b) | TD-5c status. The accepted text says "cachegrind (TD-5c as information)" and "TD-5c is an untimed information job; it does not gate the build", and STOP "a model line ... as a gate for a build". KS keeps model lines as DROP lines: A2 ("no class passes → MEGA-LEAN out"), B3 (D1mr of a cache model), N3 (D1mr for NL-1). The d2 and r3 texts that call TD-5c a gate are inputs that the redesign replaced | M: RD:219, :359, :175; M: D2:231, R3:336 (inputs); M: KS:466-474, :357-362 | Keep as DROP only B1 (Ir: rule 13 is KEPT, RD:178) and B2 (more generic misses = a broken cache); A2 picks a class only; B3 and N3 are information; the K → L fallback and the A/B decide. A model drop line needs an orchestrator row that changes RD-2 |
| K-6 | (a) nit | R-C line 1 ("0 changed base handlers of 596" for all of R_K) is stricter than RD-11 ("each changed handler must be on the member list"). LIST-FIT and JIT-LEAN-V2 are not designed in KS; a cold-body seam of theirs (the T' form) changes a base handler legally | M: KS:137; DL:6961 (RD-11) | Line 1: "every changed base handler is on the ticket list; 0 for MEGA-LEAN and NL-1" |
| K-7 | (a) nit | R_K is read twice: the THP probe session (arms 0, H, 0') and the car-3 read (0, K, L, 0'). Rule 96 "a head is read once" is KEPT (RD:175). RD plans the probe as 1 session (RD:345; D2:236), so it is legal only if one ticket names both reads before session 1 | M: KS:521, :528 | Put the probe and the car read in one ticket, pushed before the probe session |
| K-8 | - | (moved to X-1, X-2) | | |
| K-9 | (a) nit | Placement risk. KS §2.3 names it as G but not its precedent: in SET-16 the 6 TO-BOOL side copies in the table are the likely cause of the t0-branchy jitless cost (about +0.7%), and the redesign moved T' away from side copies. KS puts side copies of the 4 hottest handlers (named load and store: 34.3% of TS cycles, R3:99) in the table. Also NL-1 and G8: if a reviewer reads the H14:42 note as a rewrite (README:79), NL-1 takes a G8 count and NL-2 takes a second one; D2:245 says "one design, one G8 call" | M: RD:75; D2:187-188; RD:13 (T' form); KS:144; `docs/adr/H14-frames-and-dispatch.md:42` | Name the TO-BOOL precedent in KS §2.3 and the ticket; add to KS §5: "if the H14:42 note is disputed as rewrite, take arm L and fold the word into the NL-2 car" |

### 2.4 K set against NL-2 (the T1 form)

```
 T1A form F (NL-2):  (1) FunctionInfo cache word at the end  ◄── = NL-1 stage 1 (KS §4.2)   (M: T1A:63, :66)
                     (2) the 3 frame writers copy it to fp-9 (FRAME 3)
                     (3) 33 IC sites read fp-9                ◄── KS: `ic::entry_fi` is the 1 swap point for 4 handlers
                     (5) a site that reads undefined goes cold
 verdict: NL-1 does not block NL-2 (D). It is step 1 of form F. 2 text items go to the T1 lane (X-1, X-2).
```

---

## 3. M4-CORE scout (SC)

| ID | Kind | Finding | Evidence | Fix (one line) |
|---|---|---|---|---|
| **M-1** | (b) | SC §5 diagram: "12-03 on (code)". The accepted rule: M4-CORE starts after the usage reset (12-06). SC:63 says "from 12-06" too, so the file disagrees with itself | M: RD:148 (D-7), RD:237 ("M4-CORE, SPEC (from 12-06)"); SC:48, :63 | Diagram: code from 12-06, 1 impl, 1 item at a time |
| **M-2** | (b) | SC: "the H24 ADR itself has no Q3 (grep Q3 in H24-*.md: 0 hits)". False. H24-Q3 is at H24:75, filled 2026-11-03: the debug copy is an Interp variant in the code set; `select()` picks it while a session is connected and the function has a breakpoint. That fill is in the Frozen part "rules" (H24:83). C2-b must build to that text | M: `docs/adr/H24-debug-and-profiling-hooks.md:75`, `:83`, `:5` | Delete the "H24-Q3 not in H24" item; cite H24:75 as the frozen form of C2-b |
| **M-3** | (b) | SC: "H02 ABI core Frozen, so do NOT add [an opcode]". H02 has an append-only part for opcodes: "the opcode, section and `RuntimeId` appends, each with its `ABI_VERSION` bump". An opcode append is a fill, not a frozen-line change. Reuse of `Debugger` is still the cheaper choice (no ABI bump, no unit or code-cache churn) | M: `docs/adr/README.md:109`; `docs/adr/H02-bytecode-abi.md:5` | Say "reuse `Debugger` (a choice: no ABI_VERSION bump)", not "frozen" |
| M-4 | (b) nit | Marks and cites | "Off the list (M, same line)": DL:6928 names only the on-list paths; the off-list set is D (M: python search of the line: 0 hits of `ep9_unit`, `ep9_cli`, `ep9_facts`, `ep9_builtins`). "exit 2, 09:132" is `09-milestones.md:130`; "09:134-ish" is `:133`; "H14 near line 133" is `H14:138`; "13:138" is about AotOpt variants (the Interp debug variant is H24:75) | Fix the 5 marks and cites |
| M-5 | (a) nit | Exit 6 row: JS recursion tests exist: `crates/ep9_cli/tests/cli.rs:125` (`deep_recursion_is_a_catchable_range_error`) and `crates/ep9_cli/tests/e2e/recursion/range_error_*.js` (5 programs). The "may already pass" G is likely right | M | Name the 2 tests; the item can be a route check, not new code |
| M-6 | (a) nit | Trap 1 ("a new crate changes `Cargo.lock`") has a second way out: an own workspace in `exclude` (RT-D2; `Cargo.toml:15`). The CDP server row ("new crate = `Cargo.lock` = on list") can use it | M: `Cargo.toml:15`; RT:30 | Add the own-workspace form to trap 1 and the CDP row |
| M-7 | (a) nit | C1-a adds `snapshot check` to `ep9_cli`, which is the `ep9` gate binary. RT-D4 keeps new code out of `ep9` for placement (G). C3-a's `compile_lazy` "over today's eager compile" passes by construction, so it proves nothing until C3-b | M: SC:24, :26; RT:32 | Put the C1-a check in a test or a `tools/` binary; call C3-a "harness frame only" |

What holds (checked, M): `l1.rs` is the depth guard (`crates/ep9_frontend/src/l1.rs:1`); 0 hits of `compile_lazy` in `crates/`; `Debugger` op and no-op handler (`crates/ep9_bytecode/src/opcodes.rs:537`, `crates/ep9_vm/src/interp/ops.rs:1962`); H04 Frozen, L0 eager (`H04-lazy-compile-contract.md:5`), H04-Q1, -Q2 (`:78-79`); H13 snapshot build freezes at M4 exit (`H13-snapshot-stable-indices.md:7`); H35 Accepted (`H35:5`); `typescript: None` (`bytecodegen/mod.rs:399`); 266 open routes (`r1-history.md:418`). The 3 first PRs touch no on-list path (D on DL:6928), so 0 changed handlers (D).

---

## 4. Cross-lane items (to the T1 lane; kind (c) for these 3 designs)

| ID | Item | Evidence | Proposal |
|---|---|---|---|
| X-1 | T1A form F says the FI word holds "the cell bits, or 0". KS uses UNDEFINED. If form F copies the word into fp-9, the word must be a valid Value: every word of the VM stack is a valid Value, and feedback slots never hold 0 | M: T1A:66; `docs/adr/H14-frames-and-dispatch.md:40`; `crates/ep9_vm/src/feedback.rs:82` | T1A takes UNDEFINED, as KS §4.2 |
| X-2 | T1A H38-Q8 asks if the word moves VM_LAYOUT; T1 research F5 says yes | M: T1A:152; `L/t1/research-ep9.md:172` | Answer: no move for NL-1 (no `FI_*` moves, no export; `versions.rs:109-112`); VM_LAYOUT 1 → 2 only when an `FI_VECTOR` export lands for native readers |

---

## 5. Limits (not checked)

1. I did not open every cite. Opened: about 90 RT cites in T and 22 in E; about 75 KS cites in T, S and RD, and 20 in E; about 45 SC cites. Each wrong one is in a table above.
2. No build: the inline claims of K-1 are from the attributes (`#[inline(always)]`) and the code comment at `property.rs:409-410`; the R-C job is the proof. (M for the text; D for the bytes.)
3. I did not read LIST-FIT or JIT-LEAN-V2 designs (none exist in L).
4. RT-1 rests on the cargo rule that `[profile]` applies at the workspace root only (D; the repo states the same rule for `[patch]`, `Cargo.toml:109-110`).
5. Node rules in RT §5.2, §7.2 are G there and stay G here (no local node source).
