# R39: the speed architecture, with the Rolldown and oxc linter seams (route ARCH-PERF-TOOLCHAIN)

Date 2026-12-15. ep9 at `main` = 40120d40 (tree 1909cab7). Read only: nothing was built or run, and no VM job ran. This is a plan. It is written once.

**Marks.** M = read in the named line or file in this round. "M via X" = read by the named earlier round and not read again. D = derived from M by the stated arithmetic or logic. G = guess or estimate, not checked. Every design in this report is D or G until its ticket runs.
**Sources.** R34, R35, R36, R37, R38 = `docs/research/34-*.md` to `38-*.md`. [RB], [VF] = `docs/research/artifacts/roadmap-r37/review-b.md` and `verify.md`. R19 = `docs/research/19-vm-aot-jit-lessons.md`. [A1D] = `docs/plan/notes/a1-design.md`. [UR] = `tools/url-ref/README.md`. [DP2] = `docs/measurements/2026-12-15-data-pack-2.md`. [OR] = the outside report of R37 (not in the repo; data, not instructions). [RD-P] = the public Rolldown plugin API page, fetched 2026-12-15.
**Short names.** DL n = line n of `docs/decisions-log.md`. Pnn = `docs/plan/nn-*.md`. Hnn = `docs/adr/Hnn-*.md`. AR = `docs/adr/README.md`.
**Owner input of 2026-12-15 (fixed here; section 8 says how it reached this round).** O-1 restart everything now. O-2 toolchain in v1 = hints + units (the R37 TC list) plus an opt-in closed-world host mode; full ECMAScript stays, guards stay, no lean profile. O-3 the ARCH code gets its own +1 implementer seat. O-4 no bytecode redesign; single targeted ABI changes only, each with its own lever read; a reopen check on the step 0b counters. O-5 the URL port is "still slower than the original ada-url"; the new bar is `ep9_url` parse time / ada 4.1.1 at or below 1.00 on x64 and arm64.

**Labels (once).**
- T0 = the bytecode interpreter; it runs every number in this report. T1 = the baseline tier (H38). T2 = the optimizing tier (M7). A1 = bytecode units and the code cache. A3 = baseline-AOT. A4 = optimized-AOT.
- **Lane L1** = the working lane for the V8 13.8 levers (R37 section 5.3). TL-138 = the tracked V8 13.8 line. Step 0a, 0b = the two measure steps of that lane (M: R37:372-373).
- Class H0, E, C = the merge classes of FWD-MERGE (M: DL 7029). R-C = its handler-bytes check. G8 = the count of Frozen-part rewrites (M: AR section 3.2, 3.3).
- New id sets: RA-1 to RA-12 (the decisions here), A-1 to A-6 (the tickets of the ARCH seat), B-1 to B-6 (the boundary forms), HH-10 (a proposed H40 hook row). CF, TC and OW ids are those of R37.
- **Two ratio forms.** Score ratio = ep9 score / comparator score; above 1.0 = ep9 is faster (JetStream, TL-138). Time ratio = ep9 time / comparator time; below 1.0 = ep9 is faster (the URL rows S-A, S-B).

## 0. The answer

```text
 BUILD TIME (toolchain)                           RUN TIME (engine)                                  lands (aim, G)
 -----------------------------------------------  -------------------------------------------------  --------------------
 source .ts / .js
   | oxc parser, pin =0.160.0
   v
 Rolldown build --> chunks                         T0 interpreter <- runs every number today          now
   |                                                 ^  lane L1 levers, steps 0a .. 7 (R37 5.3)       12-17 .. M4 exit
   | TC-5 plugin (writeBundle hook)                  |  host boundary: B-1..B-3, HH-10, E8 (sec. 2)   A-1 now; A-3 after
   v                                                 |                                                the M3 exit read
 ep9c build --bytecode --> .ep9u (A1 unit) --------> unit open (PR-C, PR-C2) --> T0                   M4 exit 8
   |                                                 |
   | TC-7 --profile (trained on BUILT output)        T1 baseline (H38; producer OFF today)            M5a 01-23 .. 02-20
   v                                                 |
 ep9c build --baseline --> native unit (A3) -------> unit loader: CF-1 slot rule, CF-4 IC cells       A3 gate = M8 exit
   |                                                 |   TC-8 closed-world host mode (opt-in)         seat with A3
   | CF-3 join form (a): hints from sources          v
   v                                                 T2 and optimized-AOT; HINTED facts if K-A4H      M7 .. M8
 ep9c build --opt --> native unit (A4) ------------> passes
 the oxc linter: TC-9 perf patterns (plain diagnostics; no engine contract)                           after R36 S1 and C1
 Contract under all of it: the bytecode (H02). It does not change shape (RA-1).
```

| ID | Decision | Mark |
|---|---|---|
| RA-1 | **Bytecode: no redesign.** Only single targeted ABI changes, each with its own lever read. A reopen check (REOPEN-BC) reads 3 counters of step 0b; numbers in section 1.4. | D on O-4 |
| RA-2 | **The boundary lever has 3 layers, in this order.** (1) Split the cost (ticket A-1). (2) Remove work with 0 changed handlers: the JS shape of the URL class (B-3) and 2 new `Cx` methods (B-1, B-2 = HH-10). (3) E8 PRIVATE-NAME-IC stays step 5 of lane L1 and gets S-B as a second read cell. No new T0 call seam comes first. | D |
| RA-3 | **Two URL bars, two routes.** Parse bar: S-A against ada 4.1.1 at or below 1.00 = route URL-PARSE-SPEED, lane L5. Loop bar: S-B at or below 1.00 = this round. A parse at ada 4.1.1 speed removes only 3.2% (x64) and 4.5% (arm64) of the S-B gap. | D on DL 7118 |
| RA-4 | **JetStream: lane L1 keeps its levers and its order.** The ARCH round adds 3 designs only: the host boundary (section 2), the unit lifetime rule (section 3.3), the reopen check (section 1.4). No work for the 11 workloads with no cause starts before the 0b note. | D |
| RA-5 | **TC-5: one A1 unit for each Rolldown chunk.** A plugin on the `writeBundle` hook runs `ep9c build --bytecode`. The run side is `ep9 --unit-dir`, which needs PR-C and PR-C2 of A1. A bytecode unit claims no unit-data slot, so A1 has no cap of 64. | D |
| RA-6 | **CF-1: two entry forms.** A fixed slot (build time, slots 1-63) and a map-time slot word (slot 64 and up). No unit unload in v1: a unit lives as long as its isolate. The decision row comes with a test of 64, 65 and 200 native units, before the A3 gate. | D |
| RA-7 | **CF-3: the v1 join form is (a), `ep9c` from original sources.** Built chunks get PROFILED facts (no join) and no HINTED facts. Form (b) is after v1. Form (c) is cross-project. | D |
| RA-8 | **TC-7: a profile is trained on built output only.** | M via R37:122 |
| RA-9 | **TC-8: the closed-world host mode is an opt-in `ExecOptions` setter, a unit-set manifest and a host load policy.** It changes no PROVEN rule, no fuse start state and no object-model decision. Its gain is in jitless native code, so its value read is at the A3 gate. test262 is equal with the mode on. | D on O-2 |
| RA-10 | **TC-10 waits for the CF-4 count. TC-9 waits for R36 S1 and C1.** A lint pattern is never a cover for an engine gap. | D |
| RA-11 | **The ARCH seat has 6 tickets, A-1 to A-6.** A-1, A-2 and the plugin half of A-4 touch no `ep9_vm` file. A-3 is the first class E merge of the seat; it merges after the M3 exit read. | D |
| RA-12 | **Not done:** no-text lowering, key reorder, a linter certificate, PGO from dev text, a lean profile, a custom Rolldown output format, a new facts crate (one line each in section 4.8). | M via R37 |

## 1. The bytecode decision: no redesign

### 1.1 What the bytecode is today (M)

- "the bytecode is an ABI between BytecodeGen, T0, T1, T2, the deoptimizer and both AOT kinds" (H02:16). H02 is Frozen in its ABI core since M1 exit (H02:5, :7).
- 161 opcodes, 0x00-0xa0, since ABI 7 (H02:28). `ABI_VERSION` is 7 (`crates/ep9_bytecode/src/unit.rs:39`). Operands have 3 scales, 1, 2 and 4 bytes (H02:30).
- "Bytecode offset = the only deopt/OSR id" (H02:22).

### 1.2 Contracts keyed on the bytecode (why a redesign costs more than its handlers)

| Contract | Key | Cite | A new format means |
|---|---|---|---|
| Deopt and OSR | the bytecode offset | H02:22; H29 (Frozen Contract) | every deopt record form is read again |
| Feedback | (function id, feedback slot); 21 slot kinds | H02:34; H16 (Frozen feedback core) | every IC site is numbered again |
| FactSnapshot | (unit hash, function, slot) | P13:412 | every snapshot is refused (F-R2, P13:454) |
| Profile REBASE | digest = bytecode body + source-text hash | P13:438-439 | every `.ep9prof` is void |
| A1 code cache | the key text holds `abi <ABI_VERSION>` | `crates/ep9_unit/src/cache.rs:33-40` | every cache entry is a miss |
| Units | the unit ships the bytecode of every function | H02:22; H35:111 | every `.ep9u` falls to SOURCE |
| T1 | a baseline tier in the Sparkplug style: one bytecode at a time | H38 (Accepted 12-09); P09:139 | the S4 work is done again |

- The price is known from one change. STAR-DST (ABI 6 to 7) took 3 Frozen rewrites: H02 core, H16 feedback core, H15 dispatch core (M: DL 6139).
- T1 and A3 code has no dispatch and no operand decode (D: T1 is a Sparkplug-style tier and A3 is built on T1, P09:139-140). So a format gain stays only in code that runs in T0. In v1 the jitless speed comes from A3 if K-A3 passes (M: P05:372, :378).

### 1.3 Which planned levers need an ABI core change

| Lever | ABI core change | Cite | State |
|---|---|---|---|
| A1 EVAL-LAZY (step 1) | no; H04 0 / +4, H02 0 / +1 only if the unit gets a "not compiled yet" function form | R37:533-540 | planned, slot 8 |
| RX1 step 5, RX switch (step 2) | no | R37:370-382 | planned |
| E8 PRIVATE-NAME-IC (step 5) | no; the site already has a feedback-slot operand; H16 fill 0 / +1 | R36:147-157; R37:533-540 | planned, slot 10 |
| LDAR-ELIDE (dead binding loads) | no; "H02 does not change"; an H24 rewrite, G8 +1 at its merge | DL 6110 | decided in month 11 |
| NL-2 (FRAME 3) | none taken: step 2 "is not built"; H14 "frames core" does not change | DL 7059 | KILL |
| W-2 per-scale wide table | no H02 change; an H15 dispatch-core rewrite, G8 +1 | DL 6351 | not merged |
| **W-1 JUMP-FAR** | **yes**: H02 ABI core +1, operand kind JumpFwd16, 11 opcodes 0xa1-0xab, ABI 7 to 8 | DL 6351 | GUARD-FAIL, not merged (DL 6370) |
| **Slot width** (the feedback-slot operand is 85.9% of prefixed operands) | **yes**: "only a profile order or a format change moves the slot class" | DL 5694 | not designed |

- The W set was read once. TS jitless 0.9775 [0.9712-0.9895], but t0-loop jit 1.0155 was above its guard of 1.010, so it did not merge (M: DL 6370).
- The size of the prize on TS (M: DL 5694): 5,786 of 125,281 instructions have a prefix (4.62%); 32.3 M of 1,621 M executed instructions have one (1.99%).
- Rule (RA-1): W-1 and a slot-width change stay the only 2 named ABI core changes. Each one is a class C head in GUARD form with its own lever read (M: DL 7109 for the form). At most 1 class C head is in flight, and lane L3 is first (M: DL 7029).
- The room is small today. GR-10 read line R at 23 of 24: R-TS s1 1.0382 [1.0322-1.0423] (M: DL 7124).

### 1.4 The reopen check REOPEN-BC

Step 0b profiles the workloads with no profile and reads the megamorphic counters (M: R37:373). This report adds 3 counters to that round, for the 11 workloads with no cause found (hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner, ML, Sunspider, Basic, mobx-startup, cdjs, Babylon; M: R35:83).

| Counter | How | TS reference |
|---|---|---|
| c1 = prefixed dispatches / all dispatches | the count form of DL 5694 | 1.99% (M: DL 5694) |
| c2 = register-move dispatches (the Ldar and Star families) / all dispatches | the same count; the T0 total is `tier-stats` (M: `crates/ep9_vm/Cargo.toml:43-46`) | Ldar alone: 63.06 M after dead-Ldar (M: DL 6110), about 3.9% of 1,621 M (D; the 2 counts are from 2 heads) |
| c3 = the share of the workload gap that the 0b note gives to a named handler or runtime cause | the 0b note | none yet |

```text
 REOPEN-BC fires when, in at least 4 of the 11 workloads:
      ( c1 >= 5.0%   OR   c2 >= 25% )   AND   c3 < 50%
 fire  -> ONE bounded study in the DL 5694 form (static count, executed count, cachegrind bound) on the
          workloads that fired. Output: a bound in % of the TL-138 list geomean.
          A redesign is put to the owner only if the bound is >= +5.0%. Below that: close.
 no    -> closed until the M5a read. T1 code has no dispatch, so the question gets smaller, not larger.
```

- Why +5.0% (D): a redesign costs at least the 3 rewrites of STAR-DST and voids every unit, cache entry and profile (section 1.2). It must beat lever rank 2, PREPARSE, at +3.63% (M: R35:370), with room for the read noise.
- Why 5.0% and 25% (G): 2.5 times the TS prefix share, and about 6 times the TS Ldar share after dead-Ldar. They are set before the data. The row writer does not move them after the 0b note.
- The whole no-cause group is bound at +13.5% of the list (M: R35:55-61; D in DL 7109), and "likely handler code" is a guess (M: DL 7109).

## 2. The host boundary

### 2.1 The facts (M: DL 7118; [UR]:497-511; [DP2]:84-97)

`new URL(s).href` over 99,999 URLs. Time ratio ep9rt / node `--jitless`: **1.4922** [1.4853-1.5090] on x64, **1.1999** [1.1966-1.2109] on arm64. Each number is provisional (no gate host).

| ns for each URL | x64 | arm64 |
|---|---|---|
| ep9rt | 981.3 | 1310.6 |
| node `--jitless` | 655.6 | 1090.4 |
| gap | 325.7 | 220.2 |
| `ep9_url` parse alone (S-A, ds1) | 68.0 | 106.6 |
| ada 4.1.1 parse alone | 57.6 | 96.8 |

| Step (ns) | x64 | share of href (D) | arm64 | share of href (D) | What runs in the step (M: code read) |
|---|---|---|---|---|---|
| loop | 8.8 | 0.9% | 17.4 | 1.3% | the loop and the array read |
| canparse - loop | 142.3 | 14.5% | 233.6 | 17.7% | `static canParse` (`crates/ep9_rt/src/web/lib/url.js:1811-1827`), one host call, flatten, view, ASCII scan, `ep9_url::can_parse` (`crates/ep9_rt/src/web/url.rs:364`) |
| new - canparse | 633.1 | 64.4% | 802.5 | 60.8% | the constructor (`url.js:1471-1515`), 9 `set_index` calls, the href string, `new URLContext`, 9 loads and 10 stores |
| href - new | 199.5 | 20.3% | 264.8 | 20.1% | the `href` getter (`url.js:1616-1621`), 1 private method call, the mix code of the bench (`tools/url-ref/url-new.js`) |

- "With a parse of 0 ns, ep9rt / node --jitless would still be 1.39 (x64) and 1.10 (arm64)" (M: [UR]:534). Parse is 7.0% and 8.2% of the loop (M: DL 7118).
- The split of the host call from the string view, and of the parse from the href string, "stays open": `ep9_rt` has no host function for steps 1 and 2 of R38 section 10.3 (M: [UR]:412-420).

### 2.2 Why it costs this much (D from code reads; each ns share is not measured)

```text
 new URL(s).href, one pass                                              count   cite (M)
 ---------------------------------------------------------------------  ------  -------------------------------------------
 JS   construct URL: 3 private fields + 1 class brand = private adds      4     url.js:1449-1452, :1552-1581
 JS   this.#context = ...                      private set                1     url.js:1471-1515
 VM   host call n.parse: stack check, host frame, realm enter and leave   1     crates/ep9_vm/src/call.rs:2167-2250
 RUST flatten x2, view, ASCII scan (ASCII Latin-1 = 0 copies)             1     url.rs:223, :325; R38 section 5.1
 RUST ep9_url::parse                                        68 / 107 ns   1     DL 7118
 RUST the 9 numbers: cx.set_index, one generic [[Set]] each               9     url.rs:283-300
 RUST href string: the input string if equal, else cx.new_string          1     url.rs:307
 JS   new URLContext + setURLContextFromBinding: 9 loads + 10 stores     19     url.js:795-807, :817-857
 JS   get href: brand check, #searchParamsModified, #context = gets       3     url.js:1616-1621
 ---------------------------------------------------------------------
 private-name operations: 4 + 1 + 3 = 8, each with NO inline cache
   "no prototype walk, no getter, no exotic hook, no IC"   (crates/ep9_vm/src/interp/slow/private.rs:1-30)
 allocations: 2 objects (URL, URLContext) + the href string when it differs from the input
```

- The same cause is in the JetStream list: raytrace-private reads 0.609 and its public twin 1.090 (M: R35:304, :373).
- node runs the same class shape: the ep9 URL class is a port of node's `lib/internal/url.js` (M: R38 section 8.2). So the gap is engine work on equal JS (D).
- The bare host call is not the first suspect on x64 (D on G): if `can_parse` costs about one parse (not measured apart), the rest of canparse - loop is at most about 74 ns of the 325.7 ns gap. On arm64 the same bound is about 127 ns of 220.2 ns. Ticket A-1 measures it.

### 2.3 The budget (D)

- For S-B = 1.00 with node as it is: remove 325.7 of 981.3 ns on x64 (33.2%) and 220.2 of 1310.6 ns on arm64 (16.8%).
- The parse bar gives little here: 68.0 to 57.6 ns saves 10.4 ns on x64 (3.2% of the gap); 106.6 to 96.8 ns saves 9.8 ns on arm64 (4.5%).
- 85% of the x64 time is in the last 2 steps (633.1 + 199.5 of 983.6 ns). That is where the forms below aim.

### 2.4 The forms

| Form | Removes | Where | Contract text | G8 | Merge class |
|---|---|---|---|---|---|
| B-1 bulk number write | 9 `set_index` calls become 1 call | a new `Cx` method beside the dense-Array paths (`crates/ep9_vm/src/abi/dense.rs`); user `url.rs:283-300` | H20 part-2 row (a new `Cx` method is a fill, H20:89); H40 row HH-10 | 0 | E (R-C 0 expected) |
| B-2 Latin-1 string from bytes (route URL-VM-LATIN1) | the UTF-8 passes of `new_string` (`crates/ep9_vm/src/abi/mod.rs:693`) when href is not the input | a new `Cx` method; "There is no public `new_string_latin1(&[u8])` on `Cx`" (R38:562) | the same 2 rows | 0 | E |
| B-3 the JS shape of the URL class | private adds and gets; loads and stores of the context copy | `crates/ep9_rt/src/web/lib/url.js` only | none | 0 | no `ep9_vm` path (D); the R-C job confirms |
| B-4 E8 PRIVATE-NAME-IC | the 8 private-name operations lose their slow path | `ic.rs`, `keyed_ic.rs`, `interp/slow/private.rs` (R36:147-157) | H16 fill, 0 / +1 (R37 section 7.3) | 0 / +1 | as lane L1 has it: step 5, slot 10 (aim 01-15) |
| B-5 host record | `new URLContext` + 19 loads and stores + the number array: the host call returns one object with its final shape | a new `Cx` method + `url.js` | H20 part-2 row; H40 row. The shape template lives in the VM: Rust keeps no `Local` in a static (H40 rule 3, :69) | 0 | E. Only if B-1 + B-3 + B-4 miss the budget |
| B-6 lean host call in T0 | the fixed cost of one host call for a same-realm leaf function | `call.rs:2167-2250`; the seam form of `is_char_code_at` (`crates/ep9_vm/src/interp/slow/call.rs:1520`) | H20 rule R5 (the realm switch) is core text: 0 / +1 | 0 / +1 | **C**. Only if A-1 step 1 shows it |

Rules for the forms.

- **HH-10 "host fast forms"** is one new row of the H40 hook list. The list is append-only with no close point (M: H40:28). "A new hook is an append: a new entry point, never a changed signature" (M: H40:49). H40 is Draft (M: H40:26), so the row is an author change. "H20 gets one part-2 change-log row per hook" (M: H40:83).
- A hook PR adds lines only to `crates/ep9_vm/tests/golden/h20-core.txt` (H40 rule 7, :73). It changes 0 of the `ep9h__` handlers and merges only in a window after a gate read (H40 rule 8, :74).
- "Once added, an entry is held as the core is" (M: H20:89). So the 2 signatures are fixed only after A-1 gives the numbers. A wrong signature cannot be taken back.
- B-1 must equal 9 `[[Set]]` calls with throw = true. It takes the guard list and the FASTDIFF row form of the dense paths. On a guard miss it runs the `set_index` loop of today.
- B-2 takes bytes that the caller has checked as Latin-1. `ep9_url` output is ASCII (D: the href is the serialized URL).
- B-3 candidates (D; each one moves the port away from node's text, so each needs its twin number first): hold `#searchParams` and `#searchParamsModified` in one object made on first use (2 private adds less for each URL, 1 private get less for each `href`); let `URLContext` take its 10 values in one constructor call. The measured note in the file stays the guide: a plain array was the fastest of 3 forms (M: `url.js:780-786`).
- T1 and T2 see host functions only through the host-call stub of H20 (M: H40:81; H20:43). No form here adds a tier demand.

### 2.5 The measurement form

The form of R38 section 10.3 (M: R38:1208, :1217): paired rounds, `tools/bench/lib/stats.mjs`, hosts ep9-x64 and ep9-arm64 through the VM queue, never the Mac, never inside a gate window. Each number is provisional.

```text
 R38 steps (need a bench host function)        JS twins (no Rust; run in ep9rt AND node --jitless)
 --------------------------------------------  ---------------------------------------------------------
 1  a host function that returns its argument   J1  class with 3 private fields + 1 private method: construct
 2  + flatten, view, ASCII scan                 J2  the same class with public fields
 3  + ep9_url::parse                            J3  a getter that reads 2 private fields
 4  + the href string and the 9 numbers         J4  9 array loads + 10 named stores into a new object
                                                J5  an empty JS function call (the base for step 1)
 closure check: loop + steps + twins must sum to href within 5% on each host (G bound)
```

The read of each later form is one S-B cell (x64 and arm64) plus its step cell. The aim is S-B at or below 1.00 on both hosts. It is an aim, not a gate (M: R38 section 10.1).

## 3. The JetStream 3.0 gap

### 3.1 The facts (M)

- JetStream list geomean, ep9 / node `--jitless`: 0.614 (x64) and 0.620 (arm64) at m17-p7; it was 0.500 and 0.507 (DL 7099; [DP2]:73-80).
- R34 read 1.169 on the 7 kernels shared with the V8 suite and 0.401 on the other 27, at the head where the list read 0.500 (R34:22-28). The 0.401 has no read at the 0.614 head (section 8).
- "this part of the gap is not a JIT gap" (R34:22-28). "every V8 fast path in this report is code that ep9 can write in Rust, in T0, with no JIT" (R35:53).
- The R35 lever list sums to 0.69 / 0.73 / 0.84 and "does not reach 1.0" (R37:390-408).

### 3.2 The groups, and who owns what

| Group (M: R35:55-61) | Bound | Single levers: lane L1, as R37 section 5.3 has them | Architecture work: this round | Waits on |
|---|---|---|---|---|
| code load (3 workloads) | +19.7% | A1 EVAL-LAZY +8.94% (step 1); PREPARSE +3.63% (steps 4, 7); A8 +1.99% (CF-6, owner item OW-3) | the unit lifetime rule (section 3.3); A1 units and the code cache (TC-5, M4 exit 8) | the eval-lazy prototype line (R37:431-443) |
| 11 with no cause found | +13.5% | none named | REOPEN-BC (section 1.4). Nothing else | **the 0b note** |
| promise (2) | +8.3% | the area B levers of R35 | one question for the 0b note: is the cost in the 3 host-frame calls for each reaction, or in the 16 cells (M: R35:183)? If it is the calls, form B-6 gets a second user and a wider read | the new doxbee profiles (R35 Q6, in step 0b) |
| regexp (3) | +7.4% | RX1 step 5 +2.41% and the RX switch (step 2); RX2 in M5 (lane L9) | none. The RegExp literal boilerplate (`CreateRegExpLiteral` is 18.5% of OfflineAssembler, M: R35:227) is a lane L1 lever | step 2 |
| JSON (2) | +1.3% | the area D levers | none | - |

- "No lever in this report is for L6 AOT" (M: R35:363). So TC-5, TC-7 and TC-8 move no TL-138 cell. They serve start time and jitless native code.
- Order (D): step 0a, then 0b, then the levers of lane L1. The ARCH seat runs beside them. Its only shared input is the 0b note: it sets REOPEN-BC and the promise question.

### 3.3 The unit lifetime rule (one design for 3 open points)

| Open point | Fact (M) |
|---|---|
| Units and function infos are never freed | `crates/ep9_vm/src/runtime.rs:252`, `:257` |
| A cache hit gives a copy, because "the VM takes a unit by value and keeps it" | `crates/ep9_rt/src/module/units.rs:9-10` |
| No bytecode flushing; peak RSS on multi is 2.04 GB | R35:159 |
| UNIT-FREE is worth +0.01% on the time line (memory, not time) | R35:440 |
| The RW copy of a native unit "lives until the isolate drops" | `crates/ep9_vm/src/unit_loader.rs:286-290` |

Rule (D; it is the unload half of CF-1):

1. A unit lives as long as its isolate. v1 has no unit unload. A unit-data slot is never used again in the life of an isolate.
2. Memory relief is at function level: drop the bytecode body of a function that did not run for N GC cycles and compile it again from the kept source (the source is always kept, M: H05:22, :29). The function id, the feedback slots and the Call keys stay. This is lever A9 of R35 in a form that needs no unit unload. It is a lane L1 item after the 0b note, not a ticket here.
3. A unit is shared, not copied, between the cache and the VM (route VM-UNIT-SHARE, named in `units.rs:10`). Not a ticket here.

## 4. The toolchain seams

### 4.1 TC-5: A1 units from Rolldown chunks

Facts (M).

- `ep9c` stage 1 exists: `ep9c build --bytecode <file> [--module | --script] [--strict] -o <out.ep9u>`, and `ep9c build --bytecode <file>... --out-dir <dir>` (`crates/ep9c/src/lib.rs:1-24`). It makes "bytecode units of single files".
- A unit holds `bytecode` + `source` and no machine code; it loads in every process of the same engine build (`crates/ep9c/src/lib.rs:1-24`).
- A bytecode unit claims no unit-data slot: "a unit with no RW template claims no slot" (`crates/ep9_unit/src/blob.rs:90-113`).
- No binary opens a unit or a cache yet (`crates/ep9_unit/src/cache.rs:1-3`). `ep9 --unit u.ep9u f.js` is PR-C of A1; the isolate-first order is PR-C2, a class E merge ([A1D]:203-210, :352-353). `ep9_cli` owns both compile points ([A1D]:210).
- The unit is used only if the SHA-256 of the file text equals the unit's source hash and the flags fit; else one warning line and a compile ([A1D]:208).
- Rolldown lists `generateBundle` and `writeBundle` as output hooks ([RD-P]). Its `output.format` has 7 fixed values and no custom format (M via [RB]:116).
- The gain is the first cold run only: from the second run on, the A1 code cache gives the same hit (M via R37:129).

```text
 rolldown build
   | writeBundle(options, bundle)            plugin: tools/rolldown-plugin-ep9/ (new; its own package and lock)
   v
 for the emitted chunk files: one process
   ep9c build --bytecode <chunk files> --out-dir <outDir>/.ep9u      (--module when output.format is es)
   v
 <outDir>/.ep9u/<chunk path>.ep9u  +  units.json (path, source SHA-256, imports)     <- also the TC-8 manifest
 run:  ep9 --unit-dir <outDir>/.ep9u <outDir>/entry.js
   for each module file the loader reads: unit by path -> bunit::open -> text hash equal? -> run the unit
                                          else 1 warning line -> compile the text (today's path)
```

- One unit for each chunk, one `ep9c` process for each build (D). More than 64 chunks is not a limit in A1 (D from `blob.rs:90-113`).
- The directory + index form is the second form of owner call OC-5 ("a directory of units + index", 1-2 days, no format work; M: [A1D]:415). The `modules` extension section (kind 0x100, [A1D]:212-214) stays possible later; the plugin does not change.
- The plugin has no cross-project need: the hook is public (M via R37:546-565).
- Not known, for the implementer to read first: the file names that `--out-dir` writes and whether `--module` joins `--out-dir` (`crates/ep9c/src/build.rs`); the argument form of `writeBundle` in Rolldown ([RD-P] lists the hook and not its arguments).

### 4.2 CF-1: more than 64 native units in one isolate

Facts (M).

- `UNIT_DATA_SLOTS` is 64 (`crates/ep9_unit/src/header.rs:206`). A slot of 64 or more fails `check` (`crates/ep9_unit/src/check.rs:425`). A slot in use gives BYTECODE at load (`crates/ep9_vm/src/unit_loader.rs:364-365`).
- Entry: `x27 = [[x28 + CX_UNIT_DATA] + 8 * slot]`; the slot is fixed when the unit is built; `ep9c` gives slots 1-63 for each build; slot 0 is the engine's own unit (H35:155).
- The measure (mac a64, median of 7): fixed slot 0.241 ns (stream) and 0.335 ns (chain); slot word 0.317 and 0.402 ns; about +0.07 ns for each entry. "The slot word stays the path if many independent units must share one isolate" (H35:155; P13:697).
- H35 is Accepted, and the container core freezes at the A3 gate (H35:5, :7). So a change now is before the freeze: G8 0.
- No native unit writer exists before A3; a native unit today is a hand-made stub unit of the A2 tests (M: H31:138; P05:367).

```text
 form F  fixed slot (as built)     slot 1-63 in the header; an immediate in the entry code
         who: the units of ONE ep9c build, hot first (by the profile when there is one)
 form W  slot word (new)           one reserved header value means "map time"; the loader gives slot 64 and up,
         who: unit 64 and up of a build; every unit built alone (a dependency built ahead)
         the slot word is in the unit's RW page; +1 load for each entry (+0.07 ns, a64; x64 not measured)
 directory: 64 words today. With form W it grows on load. The entry code reads the directory pointer from Cx
            at each entry (D from the formula), so a move of the directory is seen at the next entry.
 collision of 2 form-F units: BYTECODE, as today. The code still runs.
 unload: none in v1 (section 3.3 rule 1).
```

- The test (the CF-1 "work before"; M: R37:504): load 64, 65 and 200 native stub units into one isolate, and the same set into 2 isolates of one process. Each unit loads native and its entry reads its own data. Then the `unit_data_entry` example of `ep9_unit` (H35:155) on ep9-x64 and ep9-arm64, both forms.
- Accept line: 200 of 200 load native; form W costs at most +0.15 ns for each entry on both hosts (G: 2 times the Mac number). Above it: form W stays, and the row says why BYTECODE is right for unit 64 and up.
- To check before the code (G): no code keeps the directory pointer across a unit load.

### 4.3 CF-3 and TC-6: the hint join for bundles (the H37-Q7 text)

H37 is Draft; Schema v0 freezes at A4 start (M: H37:5-7). Its open questions end at Q6 (M: H37:105-114). The row to add (a fill before the freeze, G8 0; 0.5 agent-day, G, M via R37:506):

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H37-Q7 | How does a hint reach code that a bundler made? | A4 start | **(a)** `ep9c` builds from the original sources, so the join key (start, end, kind) + text hash holds. Built; the A1h join gate read 100.000% (M: H37 change log 2026-12-03). The v1 form. **(b)** a source-map join for chunks made by other tools: after v1 (M: P01:236). **(c)** origin ids kept by the oxc passes and by Rolldown through link and scope hoisting: cross-project, months of work there (G, M via R37:546-565); no ep9 work waits on it. Decide (b) and (c) with the shipped-bundle variant of SP-RegionCoverage (M: P09:257) |

- The seam (D): a chunk from TC-5 gets no HINTED facts (form (a) reads sources, not chunks). It does get PROFILED facts: a profile is keyed by the unit hash and matched by the digest of the bytecode body, and it needs no join (M: P13:412, :438-439).
- The slot hint reached 0.154% of nodes on ts-compiler (M via R37:114). So the lack of hints on chunks costs little in v1 (D).

### 4.4 TC-7: PGO on built output

```text
 rolldown build -> chunks
 ep9 run --profile-out app.ep9prof <chunks> <training script>      the training run   (P05:289-290)
 ep9c build --baseline | --opt --profile app.ep9prof <chunks>      the native units   (P05:291-293)
 wrapper: one build plugin step that runs the 3 commands (a Vite build wrapper; small, cross-project)
```

- It works because the profile and the build read the same chunk text. A profile from dev text does not match: dev text is not build text (M via R37:122; the digest rule P13:438-439).
- "A function whose source hash differs from the profile ignores the profile" (M: P05:303). Runtime feedback overrides PROFILED facts (M: P05:304).
- When: `--profile-out` and `ep9c build --baseline` are A3 scope (M: P05:368). The A3 gate is at M8 exit while D16 = No (M: P11:107). No ticket now.

### 4.5 TC-8: the closed-world host mode (opt-in)

What the owner fixed (O-2): the mode is in v1, opt-in, with full ECMAScript and with guards. This answers owner item OW-5 of R37 in the guarded form. It does not take the other reading of P13:745 ("Changes what PROVEN may assume across modules"): that stays not taken.

| Part | Design | Cite and mark |
|---|---|---|
| Entry | One new setter on `ExecOptions` (proposed name `closed_world`). `ExecOptions` is opaque and "changed by setters, never by public fields" (`crates/ep9_vm/src/exec.rs:110-116`). Never a field of `IsolateConfig`, which is Frozen core (H20:88; H40:113). "A new mode later (sound regions, a closed-world bundle) is a new preset or a new guard-table row. It is not a new branch in a compiler" (P13:107) | M for the rules; D for the setter |
| Contract cost | One H20 part-2 row (the form of the `ExecOptions` row, H20:112): G8 0. `ep9_rt` reads no mode name; it passes the value (H40 rule 6, :72) | D |
| The host promise | "Every module of this run is in the unit-set manifest." The manifest is `units.json` of TC-5, or later an H35 extension section (an append) | D |
| Load policy | The runtime refuses a module file that is not in the manifest. It is a host rule in `ep9_rt`, not an engine rule | D |
| String code | `eval` and `Function()` work as today by default. A host may refuse them through `HostEnsureCanCompileStrings`, which already runs before each string compile (M via [RB]:218-240: `crates/ep9_vm/src/abi/script.rs:88`). The compiler is always linked (H05:22) | M via; D |
| Static fuses | **The start state does not change.** There are 11 (`crates/ep9_vm/src/fuse.rs:200-212`). 1 is wired, index 6 "no-elements prototypes" (`fuse.rs:84`, `:489`); a fuse that is not wired reads 0 and no reader may use it (`fuse.rs:1053`). A pop works as today: a GuardFuse reader takes the slow path, with no deopt (H31:28) | M |
| Facts | Whole-graph facts (class hierarchy over the unit set, export call targets) come from the `ep9c` module graph (P05:292). Rolldown graph and effect data are a second hint source only. Each such fact is HINTED or fused, with a guard or a fuse (H37 Rules; H30). Nothing is PROVEN that code outside the unit can break (P13:467) | M for the rules; D |
| What stays guarded | Everything that is guarded today. A site with 4 guard failures (est.) stops using its hint in every mode (P13:473) | M |
| Object model | No change. "No object-model decision reads `ExecPolicy`, `ExecOptions` or the code set" (M-R9, P13:81) | M |
| Slots | A closed-world build is one build, so its units take form F slots with no collision (section 4.2) | D |

- **Where the gain is (D).** In JIT mode, RUNTIME feedback finds the same facts, so the gain is zero. In jitless native code (A3, A4) nothing learns at run time, so whole-graph facts turn generic IC calls into guarded fast paths. The size is not known. Guard removal is worth 2-8% (M: P11:144), and this mode removes no guard, so its gain is below that study's form and above zero (G).
- **Before A3 it is a seat, not a speed-up (D).** No compiled reader of a static fuse exists (M: R36:76). Ticket A-6 builds the setter, the manifest and the load policy. The value read is at the A3 gate.
- **test262 stays full (D).** The test262 gate runs with the mode off. One more job runs test262 with the mode on and string code allowed; the pass set must be equal. A difference is a bug in the mode.
- **The two-bundle trap (M via R19:162, LRN-07).** Two closed-world builds in one isolate are not one closed world. The loader takes 1 manifest for each isolate in v1 (D).
- The cross-project ask, not needed for v1: an export of Rolldown's reachability and side-effect results; "it would be a hint source, never PROVEN" (M via [RB]:218-240).

### 4.6 TC-10: the unit shape section (after the CF-4 count)

- Today "Link cells resolve at load. IC cells fill at first execution" (M: H35:88), and a run-time shape is run-local: "the first execution fills the cell" (M: H08:36).
- CF-4 counts the IC-cell fills at unit start on STARTUP-SET. The section is built only if they cost (M: R37:507).
- Form (D): an H35 extension section (kind 0x100 and up; an engine that does not know it skips it, M: H35 Freeze table). It lists shape seeds: for each seed, the keys in source order and the slot count. `ep9c` takes them from the PROFILED FactSnapshot and the H37 classes table (M via R37:546-565). At load the engine makes the shapes by the usual transitions and may fill the cells.
- The key order is never changed: it is visible to the program (M via R37:117).
- Cost: H35 append, G8 0. The H08 words on cell fill: 0 / +1 (M: R37:507, section 7.3).

### 4.7 TC-9: perf patterns for the oxc linter

Plain diagnostics. No engine contract. Low value (M via R37:546-565). One rule (D): a pattern enters the list only when an ep9 counter shows its slow path **and** the cost is not an ep9 gap that a planned lever removes.

| Candidate | Engine fact | State |
|---|---|---|
| An index-keyed own property on a prototype object | it pops static fuse 6 for every realm (M: H31 "As built"; `fuse.rs:84`) | wait: R36 C1 makes the fuse narrow first (R36:133) |
| A Proxy as `__proto__` | "A proxy that becomes a prototype pops fuse 6 in every realm" (M: R36:137) | wait: the same |
| Objects that go to dictionary mode in hot code | R36 S1 measures it (R36:160) | wait: no number yet |
| `#private` fields in hot code | no IC today (`private.rs:1-30`) | **never a lint**: it is an ep9 gap, and E8 removes it |

### 4.8 Not done, and why (one line each; M via R37)

- No-text lowering from the bundler to bytecode: every unit keeps the source (H05:29), and no oxc type is in a public item of the front end (R37:113).
- Key reorder for shapes: the key order is visible (R37:117).
- A certificate from the oxc linter that the engine trusts: REJECT stays; a lint is not a proof (R37:119).
- PGO from dev or test text: the REBASE digest does not match build text (R37:122).
- A lean profile with no compiler: "There is no lean runtime in full-ECMAScript mode" (H05:22; R37:124; O-2).
- A custom Rolldown output format for units: no custom format exists; the plugin gives the same result (R37:129).
- A new symbol-keyed facts crate: no id survives the oxc passes, and it would double `ep9_facts` + `ep9_hints` (M via [RB]:301).

## 5. Contract items before each freeze

| Item | What | Freeze gate | When (aim, G) | G8 |
|---|---|---|---|---|
| HH-10 | H40 hook row "host fast forms" + 1 H20 part-2 row for each new `Cx` method (B-1, B-2) | none: both lists are append-only with no close point (H40:28; H20:89) | with ticket A-3, after the M3 exit read | 0 |
| H20 part-2 row for TC-8 | the `ExecOptions` setter | none (part 2) | with ticket A-6 | 0 |
| H40 Decision rows 1-4 | freeze at M4 exit (H40:28). No ticket here changes them | M4 exit | - | 0 |
| CF-1 | H35-Q9: forms F and W, the directory rule, no unload; the decision row with the test (section 4.2) | A3 gate = M8 exit | ticket A-5; last day: the K-A3 pre-check or the first baseline-AOT unit | 0 (H35 is Accepted) |
| CF-2 | the lazy-deopt form (H29, H31 "compiled fuse reads") | A3 gate; A4 gates | one measure in M5 (lane L3); the decision in the T2 design ADR at M7 start | +2 at the high reading, only if the check form wins (R37:505) |
| CF-3 | the H37-Q7 row (section 4.3) | A4 start = M7 start | text now (in ticket A-4); decide with the shipped-bundle variant | 0 |
| CF-4 | the count of IC-cell fills at unit start; then TC-10 | A3 gate | the K-A3 pre-check or the first baseline-AOT unit (lane L6) | 0 / +1 (H08) |
| CF-5 | H35 names and one reserved section kind (LRN-04, LRN-05) | A3 gate | on the A3 list (lane L6) | 0 |
| CF-6 | H01 and H23 depth layers, only if A8 is taken | none | a measure after step 1; then owner item OW-3 | +2 |
| CF-7 | the H03 lowering table, the H13 snapshot build, H19 external strings | M4 exit | the M4 exit read minus 2 weeks (lanes L4, L5) | 0 before the freeze |
| E8 | H16 fill for the private-name IC | none ("IC lists (append-only)", H16:7, :146) | cycle 7 (R37 section 7.3) | 0 / +1 |
| W-1, slot width | H02 ABI core | Frozen | only by its own lever read (section 1.3) | +1 each |

- The cap row comes before any spend of its cycle, and a fill whose kind a reviewer can dispute counts +1 (M: DL 7032). This round adds no line to cycle 3 or 4 (D). The HH-10 rows and the TC-8 row go into the cap row of their own cycle at 0 / +1.

## 6. The first code: the tickets of the ARCH seat

The seat is 1 implementer, apart from the M4 seat (O-3). Sizes are agent-days (G). The M4 seat is short already: the URL port took it first and lanes L4 and L6 moved about 5-7 weeks (M: P09:490). Read slots are short too: 13 reads for 10 slots to 01-15 (M: R37:483), and 12-22 is the last slot for a class E or C merge into the M3 exit head (M: R37 section 11).

```text
 A-1 split --> A-2 url.js shape --> A-3 HH-10 (B-1, B-2) --> [E8 by lane L1: + the S-B cell]
   \                                                      \
    +--> A-4 TC-5 plugin (build half now; run half after PR-C2) --> A-6 TC-8 seat (manifest = units.json)
    +--> A-5 CF-1 test (any time; due before the K-A3 pre-check)
```

| | A-1 BOUNDARY-SPLIT |
|---|---|
| Goal | Close the open split of [UR]:412-420: ns for each of the 4 R38 steps and the 5 JS twins (section 2.5) |
| Crates and files | `tools/url-ref/url-new.js` (new modes), `tools/url-ref/README.md` (the read), 2 bench host functions in `crates/ep9_rt` behind a cargo feature that no shipped build turns on |
| Contract text | none |
| Acceptance | One table on ep9-x64 and ep9-arm64, ep9rt and node `--jitless`, paired rounds; the closure check of section 2.5 holds within 5%; a DL row with the file sha256 |
| Size | 1-2 |
| Must not break | the default build: 0 new lines in `h20-core.txt`, 0 new host functions in the URL table (`crates/ep9_rt/src/web/url.rs:97`); no run inside a gate window |

| | A-2 BOUNDARY-JS (form B-3) |
|---|---|
| Goal | Remove private-name operations and context copies in the URL class, by the A-1 twins |
| Crates and files | `crates/ep9_rt/src/web/lib/url.js`; the URL tests of `ep9_rt` |
| Contract text | none |
| Acceptance | new - canparse and href - new fall by at least the J-twin bound of the change on both hosts; S-B falls; WPT `url` pass count is equal; the `node:url` tests keep their results |
| Size | 2-3 |
| Must not break | the visible behaviour of the URL class (`instanceof`, the brand checks of each method, the `URLSearchParams` link); the R-C job must read 0 changed handlers |

| | A-3 BOUNDARY-VM (forms B-1 and B-2 = HH-10) |
|---|---|
| Goal | One call for the 9 numbers; a Latin-1 string from bytes |
| Crates and files | `crates/ep9_vm/src/abi/dense.rs`, `abi/mod.rs`, `tests/golden/h20-core.txt` (added lines only); `crates/ep9_rt/src/web/url.rs:283-320`; `docs/adr/H20-builtin-abi.md` (2 part-2 rows), `docs/adr/H40-runtime-host-contract.md` (row HH-10) |
| Contract text | H20 part-2 fill rows; the H40 hook row; both G8 0 |
| Acceptance | R-C 0; FASTDIFF rows for B-1 (fast path = the `set_index` loop on every guard case); S-B falls by at least the A-1 share of the 9 `set_index` calls on both hosts; GR line A and line R hold at the gate read of the merge |
| Size | 3-4 |
| Must not break | H40 rules 7 and 8; the release-profile test run of the new VM tests; class E: 1 merge = 1 gate read, so it merges after the M3 exit read, in the first free class E slot |

| | A-4 TC-5 UNITS-FROM-CHUNKS (+ the H37-Q7 text) |
|---|---|
| Goal | A Rolldown build that ends with one `.ep9u` for each chunk; `ep9 --unit-dir` runs them |
| Crates and files | build half: `tools/rolldown-plugin-ep9/` (new). Run half: `crates/ep9_cli/src/args.rs`, `src/run.rs` (after PR-C and PR-C2 of lane L6). Text: the H37-Q7 row (section 4.3) |
| Contract text | none for the plugin; H37-Q7 is a Draft fill |
| Acceptance | build half: for a pinned app with at least 2 chunks, each chunk has a unit, and `ep9c inspect` reads each one. Run half: `--load-stats` prints `compiles 0` for the chunk files and each unit by outcome `load` ([A1D]:210); a changed chunk gives 1 warning line and equal program output; the cold start with units against without, in the G13 bench form, is reported (no line set here; the M4 exit 8 line is P09:136) |
| Size | 3-5 (M via [RB]:304 for the plugin; +2 for the run half, G) |
| Must not break | `ep9` with no flag: today's start order and output; KR-2 (no string compile reaches the disk, [A1D] section 8); the plugin sends no file outside the build directory |

| | A-5 CF-1 SLOT-TEST |
|---|---|
| Goal | The CF-1 decision row with its test and form W (section 4.2) |
| Crates and files | `crates/ep9_unit/src/header.rs`, `src/check.rs`, the `unit_data_entry` example; `crates/ep9_vm/src/unit_loader.rs` (:272, :364-365); `docs/adr/H35-aot-unit-format.md` (the Q9 fill) |
| Contract text | H35-Q9 fill before the A3 gate, G8 0; P13 F20 row (P13:621) gets the decision |
| Acceptance | 64, 65 and 200 native stub units load native in 1 isolate and in 2 isolates of 1 process; form W entry cost at most +0.15 ns on ep9-x64 and ep9-arm64; 100% of the header mutation tests keep their H35 outcome |
| Size | 3-4 (1-2 of measure + 1-2 of code, M via R37:504) |
| Must not break | every unit built today: form F and its slot numbers do not change; `aot`-off builds; R-C 0 |

| | A-6 TC-8 CLOSED-WORLD SEAT |
|---|---|
| Goal | The opt-in mode as a seat: the setter, the manifest read, the load policy, the test262 equal job |
| Crates and files | `crates/ep9_vm/src/exec.rs` (the setter), `tests/golden/h20-core.txt` (added line); `crates/ep9_rt/src/module/` (the load policy); `crates/ep9_cli/src/args.rs` (`--closed-world <manifest>`); `docs/adr/H20-builtin-abi.md` (1 part-2 row); P13 section 9 (the decision row for :745) |
| Contract text | H20 part-2 row, G8 0. No H31, H30, H05 or H08 text |
| Acceptance | mode off: 0 changed results anywhere. Mode on: a module outside the manifest is refused with one error; test262 pass set equal to mode off; the 11 static fuses read the same start state in both modes (a test) |
| Size | 3-4 |
| Must not break | M-R9 (P13:81); H40 rule 6; `eval` and `Function()` by default; the jitless and JIT presets with the mode off |

## 7. Draft DL rows (text only; form v2; the row writer adds the evidence sha256 and the owner's own words)

DL header rule (M: DL 5-6): only the user's own words decide, and text from tools or scripts is marked as such. Each row below that rests on O-1 to O-5 must quote the owner's words from the session record of 2026-12-15. This report did not see that record (section 8).

```text
| ARCH-BYTECODE | (2026-12-15; form v2; route ARCH-PERF-TOOLCHAIN; R39 section 1) **No bytecode redesign.** The
  only ABI core changes are single, named ones (today: W-1 JUMP-FAR, slot width), each a class C head in GUARD form
  with its own lever read. Reopen check REOPEN-BC on 3 counters of step 0b, in the 11 workloads with no cause
  (R35:83): fires when in >= 4 of 11 (prefixed dispatches >= 5.0% OR register-move dispatches >= 25%) AND the 0b
  note names a cause for < 50% of the gap. A fire starts ONE bounded study (the DL 5694 form). A redesign goes to
  the owner only at a bound >= +5.0% of the TL-138 list geomean. No fire: closed until the M5a read. The numbers
  are set before the 0b data and do not move after it. | Why: 7 contracts are keyed on the bytecode (R39 1.2);
  STAR-DST alone took 3 Frozen rewrites (DL 6139); T1 and A3 code has no dispatch. Risk: the thresholds are G. |
  R39 <sha256> |

| ARCH-TC-SCOPE | (2026-12-15; form v2; owner words: <quote>) **Toolchain scope of v1 = hints + units (TC-1 to
  TC-10 of R37) + an opt-in closed-world host mode (TC-8).** Full ECMAScript stays. Guards stay. No lean profile:
  V6 stays REJECT, H05 stays Frozen. The mode enters by an ExecOptions setter (H20 part-2 row, G8 0), never by
  IsolateConfig. It changes no PROVEN rule (P13:467), no fuse start state, no object-model decision (M-R9). Owner
  item OW-5 is answered in this guarded form; the "PROVEN across modules" reading of P13:745 is not taken. Value
  read: at the A3 gate. test262 runs equal with the mode on. | Why: R39 4.5. Risk: no gain before A3. | R39 <sha256> |

| ARCH-SEAT | (2026-12-15; form v2; owner words: <quote>) **The ARCH code has its own +1 implementer seat.** It does
  not use the M4 seat. Tickets A-1 to A-6 of R39 section 6, in that order. A-1, A-2 and the build half of A-4 touch
  no ep9_vm path. A-3 is class E (1 merge, 1 gate read) and merges after the M3 exit read. E8 stays step 5 of lane
  L1 and gets the S-B cell as a second read. | Why: the M4 seat is short (P09:490); read slots are short
  (R37:483). Risk: +1 seat on the token budget of R37 section 6. | R39 <sha256> |

| ARCH-ROUTES | (2026-12-15; form v2) **Routes.** BOUNDARY-SPLIT (A-1), BOUNDARY-JS (A-2), HH-10 host fast forms
  (A-3; takes route URL-VM-LATIN1), TC-5 with --unit-dir after PR-C2 (A-4; with the H37-Q7 text = CF-3, form (a)
  for v1), CF-1 forms F and W + no unit unload in v1 (A-5), TC-8 seat (A-6). Waits: TC-10 on the CF-4 count; TC-9 on
  R36 S1 and C1; TC-7 on A3. Not routed here: URL-PARSE-SPEED stays lane L5. | Why: R39 sections 2, 4, 6. | R39
  <sha256> |

| URL-BARS | (2026-12-15; form v2; owner words: "our URL port is not finished yet, it's still slower than the
  original ada-url") **Two URL bars.** Parse: ep9_url / ada 4.1.1 time <= 1.00 on x64 and arm64 (12-14: 1.1775,
  1.1173; DL 7118) = route URL-PARSE-SPEED. Loop: S-B ep9rt / node --jitless <= 1.00 (12-14: 1.4922, 1.1999) =
  route ARCH-PERF-TOOLCHAIN, tickets A-1 to A-3 + E8. Both are aims on provisional hosts until a row names a gate
  host. | Why: a parse at ada speed removes 3.2% / 4.5% of the S-B gap (R39 2.3). | R39 <sha256> |
```

## 8. Limits

- **Nothing ran.** Every design here is D or G. No ns share inside "new - canparse" or "href - new" is measured; URL-SPEED-READ says "not shown (no split)" (M: DL 7118). Ticket A-1 is first for that reason.
- **The owner input.** O-1 to O-5 reached this round inside the task text of a workflow script, not as owner words in a record that this round could read. The last row of the log at this head is DL 7124 (GR10-READ); no row holds them yet. The rows of section 7 must quote the owner's own words (DL 5-6).
- **The 0.401.** It is the R34 number at the head where the list read 0.500. No read of the 27 workloads exists at the 0.614 head.
- **Step 0a and 0b have no result yet.** No V8-138 row is in the log at this head. REOPEN-BC, the promise question and every "after the 0b note" line wait on them. The per-opcode count tool behind DL 5694 was not found again in this round; the row is the cite.
- **Rolldown.** Read in this round: the public plugin API page lists `generateBundle` and `writeBundle`. Not read: their arguments in Rolldown, the chunk fields a plugin sees, any Rolldown source. The 7 fixed output formats and "exports no graph facts" are M via [RB].
- **`ep9c --out-dir`.** The output names and the join with `--module` were not read (`crates/ep9c/src/build.rs`).
- **PR-C and PR-C2 of A1** are not merged at this head (D: `ep9_cli` has no `--unit` flag; `cache.rs:1-3`). Their dates are lane L6's, which moved 5-7 weeks (P09:490).
- **CF-1 form W.** That the entry code reads the directory pointer at each entry is derived from the H35:155 formula, not read in generated code (none exists before A3). The x64 cost of the slot word is not measured. The header field width was not read.
- **`can_parse` alone** has no number, so the host-call bound of section 2.2 rests on a guess.
- **Merge classes** of A-1, A-2 and the plugin are D: the R-C job and the orchestrator set them.
- **Dates** after 12-15 are aims (G), taken from R37 section 11.
- **T1 state** (S4b not merged, producer OFF) is M via the R37 verify note and H38:26-27, not read again in code.
- Not read in this round: H03, H13, H19 (CF-7), the R19 text beyond its LRN-07 rows, P07, any oxc source, any engine clone.
