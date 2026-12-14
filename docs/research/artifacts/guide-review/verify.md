# R36 verify: adversarial check of review A (G3-G12) and review B (G1, G2, G13-G21)

- Role: adversarial verifier (Fable). I wrote none of the inputs. Read only, except this file. No build, no run, no VM.
- Inputs read in full: `guide.md` (sha256 7ab201de9c9d717c, M: shasum), `map-core.md`, `map-exec.md`, `map-gc.md`, `facts.md`, `review-a.md`, `review-b.md` (this folder).
- ep9 ref: `origin/m2/m16` = ba6461f5 (M: git rev-parse). Every ep9 cite is `<path>:<line>` at that ref.
- Engines: v8@13.8.258.54 (c6ef3038bf), webkit@f30433b25dd, node@v26.14.0 (M: git in each clone). JetStream driver: the local checkout `third_party/bench-jetstream` at 06785cf (M: `third_party/bench-jetstream.commit`).
- Marks: **M** = I read it in the named line or file in this session. **D** = derived (the way is given). **G** = guess.
- Short names: Hnn = `docs/adr/Hnn-*.md`; Pnn = `docs/plan/nn-*.md`; Rnn = `docs/research/nn-*.md`; DL = `docs/decisions-log.md`; TSC = `docs/plan/notes/t1-s2b-contract.md`.

## 0. Result

```text
 item  review        final                    changed  built today (code, M)                     main correction
 ----  ------------  -----------------------  -------  ----------------------------------------  ------------------------------------------
 G1    ALREADY       ALREADY                  no       JIT + JITLESS presets; hybrid = no const  both builds run T0 only
 G2    ALREADY       ALREADY                  no       n/a (a table of lessons)                  none
 G3    EP9-BETTER    EP9-BETTER               no       frame + slot built                        no ep9 A/B of register args (design fit)
 G4    ALREADY       ALREADY                  no       built                                     1 reason is wrong (reference pin, see 3.2)
 G5    ALREADY       ALREADY                  no       built                                     V8 cite line moves at 13.8 (:247)
 G6    ADAPT         ADAPT (C1)               no       fuse 6 built; C1 not built                gain is larger after the w8 levers (D)
 G7    ALREADY       ALREADY (design)         no       1 of 11 static fuses wired                none
 G8    ALREADY       ALREADY + 1 gap (P1)     YES      T0 only; private names have no IC         a missed gap: R34 cause 7
 G9    EP9-BETTER    ALREADY (1 part REJECT)  YES      T0 handlers; ops_of in tests only         "better" has no measurement
 G10   ALREADY       ALREADY                  no       bytecode, T0, units; D19 is a rule only   R34 shares are from before the levers
 G11   NOT-NOW       NOT-NOW                  no       no IR, no ep9_opt crate                   none
 G12   EP9-BETTER    EP9-BETTER               no       ep9_masm + 2 finalizers; T1 not merged    none
 G13   ALREADY       ALREADY (design)         no       slot + select(); no tier above T0         lazy deopt is a rule, not code
 G14   ALREADY       ALREADY (design)         no       deopt core + tests; 1 caller (spike glue) "built in every build" is the core only
 G15   ALREADY       ALREADY; nursery NOT-NOW no       Rust bump path; no emitted bump           the 1.11x bound is out of date
 G16   ALREADY       ALREADY; S3 NOT-NOW      no       mark-region heap; no evacuation           none (caps hold at m17-p7 too)
 G17   EP9-BETTER    EP9-BETTER               no       Riptide barrier built                     "no JS engine uses cards" is too wide
 G18   ALREADY       ALREADY                  no       CSS built for Rust frames                 AOT-frame root proof is PARTIAL
 G19   ALREADY       ALREADY                  no       5 of 5 in T0                              none
 G20   REJECT        REJECT                   no       n/a                                       none
 G21   ALREADY       ALREADY                  no       n/a                                       none
```

Counts (final): ALREADY 15, EP9-BETTER 3 (G3, G12, G17), ADAPT 1 (G6), NOT-NOW 1 (G11), REJECT 1 (G20), ADOPT 0. Changed: 2 of 21 (G8, G9). No verdict changes its direction; 9 reasons get a correction (section 3.2).

I could not refute the main result of the 2 reviews: the guide gives ep9 no new mechanism (D from the 21 rows). I found one gap that both reviews missed (P1 under G8) and 9 wrong or weak claims inside the reviews and maps.

## 1. Ranked work list (ADOPT / ADAPT by value for ep9 now)

Order rule: the JetStream 3.0 gap and the V8 13.8 line first, then safety and test262.

```text
 rank  id   from          what                                             evidence                                cost (G)
 ----  ---  ------------  -----------------------------------------------  --------------------------------------  ------------
 1     C1   G6  ADAPT     step 0: the no-Proxy run on all 34 workloads;    R34:146-150 (M); code unchanged at      1 VM job,
                          then append static fuse 11 "no-elements          ba6461f5 (M); V8 13.8 keeps the fast    then 3-5
                          initial prototypes", keep fuse 6                 path under the same harness (M)         agent-days
 2     P1   G8  ADAPT     an IC case for private names (`o.#x`)            R34:114 (M): 0.590 against 0.995 for    not sized
          (verifier's)                                                     the same algorithm with public fields
 3     S1   G5  measure   count SLOW IC hits on dictionary receivers by    code only (M); no time data (G)         1 counter
          (review A's)    cause; decide after the data                                                             run
 --    notes (no ADOPT / ADAPT): F1 (1-load arm in the S6 measure), F3 (effect rule row in the T2 ADR),
       MC-w40-7-ROOT (the AOT-frame root proof, an open route, safety), T2 ADR inputs (G11), docs drift (P06:44, P04:53)
```

### 1.1 C1 (G6): keep, with 4 refinements

What I checked at the source:
- The driver sets a Proxy as `__proto__` of `globalThis.JetStream`, `preload` and `resources` (M: `third_party/bench-jetstream/JetStreamDriver.js:689-706`). Review A did not re-read these lines; they are as R34 says.
- A proxy is a routed kind (M: `crates/ep9_vm/src/exotic.rs:275-282`). A routed kind that becomes a prototype pops fuse 6 in every realm (M: `crates/ep9_vm/src/shape.rs:1513-1530`, `:1559-1562`; `crates/ep9_vm/src/fuse.rs:1134-1147`).
- The 5 readers still read fuse 6: `natives.rs:1637` (push), `keyed_ic.rs:232` (grow case), `property.rs:518`, `:532`, `:2083` (M: git grep of `proto_index_keys`).
- With the fuse popped, `push` goes to `push_with_set`: one number key and one `[[Set]]` per item (M: `crates/ep9_vm/src/natives.rs:1637-1646`, `:1683-1700`).
- V8 13.8 pops only for the initial Object, Array or String prototype, and its reader tests the receiver's prototype (M: v8@13.8.258.54 src/execution/isolate.cc:6336-6349; src/ic/ic.cc:1245-1262).
- The static fuse list is append-only with freeze point "None"; an append is a fill and G8 never counts it; the count 11 and size 56 pins change as part of the fill (M: H31:130, :135). 8 + 4 x 12 = 56, so the block size stays 56 B (D).

Refinements:
1. **The gain is larger now than review A says (D).** No w8 lever touched `push` or the keyed grow case: `natives.rs`, `keyed_ic.rs`, `property.rs` and `fuse.rs` have no diff between b4224644 (the base of the levers, M: DL:7099) and the ref, and `shape.rs` changed by 13 lines, the inline attributes of DL:7095 (M: git diff --stat), and the new dense paths cover only `shift`, `indexOf`, `lastIndexOf`, `includes` and skip the fuse on purpose (M: `crates/ep9_vm/src/abi/dense.rs:1-10`, `:51-54`). ARRAY-DENSE-FAST made ai-astar 2.68x faster on the Mac (M: DL:7091). `push` was 10.3% of ai-astar CPU before (M: R34:113). So `push` is now about 10.3 / (100 / 2.68) = 28% of ai-astar CPU (D; G that nothing else moved). Upper bound of C1 on ai-astar: about 1.3x (D), against the 10% that R34 measured before the levers. From ai-astar alone that is about 1.008x on the 34-workload geomean (D: 1.3^(1/34)). The 26 workloads with no measure use `push` and `a[i] = v` too (G).
2. **Pop sites.** Pop fuse 11 in the raw `object::set_proto` (M: `crates/ep9_vm/src/object.rs:827`) for an initial Array.prototype **and** an initial Object.prototype. V8 tests all its known prototypes at a prototype change (M: v8@13.8.258.54 src/execution/isolate.h:1697-1699; isolate.cc:6351-6353). ep9's immutable-prototype check for %Object.prototype% is in `property.rs` (M: `crates/ep9_vm/src/property.rs:1573`), above the raw store, so the raw store must not rely on it (D).
3. **No handler change.** `grow_in_place` is `#[inline(always)]` in a hot handler (M: `keyed_ic.rs:229-234`). Keep its test as it is (fuse 6 popped = `None`). Put the fuse 11 read and the prototype compare in the cold body and in `property::array_store` / `plain_store`. Then the R-C read stays at 0 changed handlers (D), and a JetStream realm gets the cold-body store, not the in-line one (D: less than the full gain of an intact fuse 6).
4. **Stop rule.** If step 0 shows no workload above the noise at the current head, record it and stop. R34's measure is from ad5fc8af, before the levers (M: R34:3).

Soundness (D): an index `[[Set]]` or a hole read walks only the receiver's chain. If the receiver's prototype is this realm's initial Array.prototype (or Object.prototype), fuse 11 is intact, and a prototype change of either pops it, the chain is Array.prototype -> Object.prototype -> null with no index key. A receiver of another realm fails the compare and walks. The spec text was not re-read (G).

ADR effect: an H31 fill row + a note on H17:75. No frozen part is rewritten (M: H31:135). C1 says so; I agree.

### 1.2 P1 (G8): a gap both reviews missed

- The guide asks for a feedback slot for every property load and store (M: guide.md:117). Review A gave G8 ALREADY.
- ep9: `#x` uses the keyed opcodes with a private symbol key and has "no IC" (M: `crates/ep9_vm/src/interp/slow/private.rs:1-17`). `ic.rs` asserts that IC code never sees a private key (M: the same lines say so; the assert itself was not read).
- Cost today: raytrace-private-class-fields is 0.590 against node --jitless; the same algorithm with public fields is 0.995 (M: R34:114; `docs/research/artifacts/34/per-workload.md:60`). It was 2.2% of the log gap at 12-07 (M: R34:114). None of the 7 w8 levers names it (M: DL:7091).
- Upper bound: (0.995 / 0.590)^(1/34) = 1.016x on the geomean (D).
- Form (G): a handler case keyed on the receiver shape for a private-symbol key at the keyed site, an append to the handler kinds (an append is a fill, M: H16:146). The site already has a feedback slot operand (M: H02:22 "feedback-slot operands"). The design needs its own check: brand checks use the same path (M: private.rs:18-21).
- Route: I found no row for it in DL:6950-7102 (M: grep). The orchestrator's scratch routes were not read (G that none exists). R34 lists it as lever 7 with state "None" (M: R34:138).
- This is my finding, with no second reviewer. Rank 2 for that reason, not for size.

### 1.3 S1 (G5): keep as measure only

- Confirmed in code: an object goes to dictionary mode on SetPrototypeOf with own properties (M: `crates/ep9_vm/src/object.rs:843-848`) and on PreventExtensions, and "a non-extensible object has a dictionary shape" (M: `crates/ep9_vm/src/ic.rs:83-85`); a dictionary receiver takes the `SLOW` case (M: `ic.rs:52`). Derived class constructors go there (M: H17:124).
- V8 13.8 keeps a fast map through a transition for preventExtensions, seal, freeze and a prototype change (M: v8@13.8.258.54 src/objects/js-objects.cc:4479-4486, :4526-4533, :5329-5335).
- No time data exists (G). A fix would change the H17 dictionary row, so it needs its own ADR change. Review A does not propose it; I agree.

## 2. Per item

Each row: the cites I re-read at the source, then the result.

### Set A

| Item | Re-read (M) | Result |
|---|---|---|
| G3 | H14:16, :22, :29, :69, :102, :105, :129; P13:794; H38:49, :50, :54; `dispatch.rs:75-80`, `:115-119`; `function_info.rs:54-58`; v8@13.8.258.54 src/compiler/linkage.cc:533-538; P06:44; P04:53 | **Keep EP9-BETTER.** Built. The measured part is the frame placement (19.069 failed, 14.618 passed). Limit: no ep9 run compares register arguments with frame slots (M: map-core.md:55), so that sub-point rests on design fit and on V8's own form, not on an ep9 measure (D). P13:794 rejects "a second word or a list" for room in the slot; that a second entry is such a word is D. Both docs-drift lines are real |
| G4 | H06:18, :23, :27-30, :37, :52-56; H07:24, :48, :50; P02:25, :39; webkit PureNaN.h:79-80; node features.gypi:160; v8@13.8.258.54 gni/v8.gni:248-251 | **Keep ALREADY.** Built. One reason is wrong: see 3.2 (1). The decision does not need that reason: N6 is a recorded non-goal and the G7 caps are measured against a compressed d8 (max 1.2299 against 1.8 at m17-p7, M: DL:7097) |
| G5 | H08:17, :23, :27-30, :101-103; H17:72, :124; `shape.rs:231-233`; webkit Structure.h:206; v8@13.8.258.54 src/objects/property-details.h:247 | **Keep ALREADY.** Built. The V8 1020 cite is at V8 main in the review; at 13.8.258.54 the line is :247, same value (M). S1: section 1.3 |
| G6 | section 1.1 | **Keep ADAPT.** No accepted ADR is broken; the append rule is in H31:135 |
| G7 | H31:24-29, :122, :130, :134, :135, :138; `fuse.rs:82-86`, `:199-212`; `promise.rs:1090-1098` | **Keep ALREADY as a design.** Code: 1 of 11 static fuses is wired, and no compiled reader exists (M). Lazy deopt for an InvalidatingFuse is not built (M: H31:134 "No check yet: the lazy swap of dependent frames") |
| G8 | H16:23, :30, :65, :105; H38:40, :51, :184; `ep9_baseline/src/lib.rs:1-16`; private.rs:1-17 | **ALREADY + gap P1** (changed). T0 runs data ICs; T1 and unit forms are decided, not built. Private names have no IC: section 1.2 |
| G9 | H16:143-146, :194; H30:24, :34-39, :64; guide.md:130 | **Change to ALREADY (1 part REJECT).** The guide gives the pre-compiled handler table as one of its 2 ways (M: guide.md:130), and that is what ep9 built. Review A's own sub-points are ALREADY, REJECT, ALREADY. No ep9 measure compares derived lists with recorded stubs (M: map-exec.md:77), and the cost of a list interpreter is D. So "better" has no recorded evidence. `ops_of` is called only by tests today (M: H16:194). No work changes |
| G10 | H02:16, :22, :33; H05:22, :44; H30:64; P11:110; P05:116, :302; R34:108, :131-137; DL:7092 | **Keep ALREADY.** Bytecode, T0 and units are built. D19 is a decided rule; no A3 code exists (D: no `ep9_opt`, no `--baseline` path). The 28.6% share is at ad5fc8af, before the eval cache merged (3.2 (8)) |
| G11 | P04:55; R06:40; H30:53; `spikes/spike-c/src/ir/mod.rs:54`, `:58`, `:485-487`, `:535-537`; v8@13.8.258.54 src/maglev/maglev-ir.h; flag-definitions.h:1597-1599; crate list | **Keep NOT-NOW.** No IR and no `ep9_opt` crate (M: git ls-tree `crates/`). My count of `void GenerateCode(` in maglev-ir.h is 265, the review says 262: no effect. The trigger (the start of the T2 design ADR) is clear |
| G12 | H34:16, :17, :23, :60, :62, :66, :67; H38:57; R06:131, :137-139, :163, :176; P04:53-57, :327-331; P11:95, :99; P13:791 | **Keep EP9-BETTER.** This one has an ep9 measure: [Rust-codegen] 11-21 us per bytecode against 4.2 ns for raw emission (M: R06:139, ep9's own compile-speed run). `ep9_masm` and both finalizers are built; the T1 translator is not merged (M: `ep9_baseline/src/lib.rs:1-16`) |

### Set B

| Item | Re-read (M) | Result |
|---|---|---|
| G1 | P13:14, :21, :74-78, :107-110; `exec.rs:5-12`, `:40-52`, `:70-76`; P05:4-5, :302; P11:106; P09:198; H33:16, :23 | **Keep ALREADY.** Built: the JIT and JITLESS presets. Hybrid is "a new associated const" later (M: `exec.rs:42-43`). No tier above T0 runs JS (M: `ep9_baseline/src/lib.rs:1-16`) |
| G2 | P04:55; R06:40, :123-124; H06:52; R20:56; P09:322; v8@13.8.258.54 flag-definitions.h:738-740, :844, :848-854, :1597-1599 | **Keep ALREADY**, with the 2 REJECT parts (mutable heap numbers, [Rust-engine-1] arenas). All 4 flag cites hold |
| G13 | P13:21, :107-119, :300, :750, :794; H33:23, :80; H38:54; `tier.rs:30-35`; P04:116-118 | **Keep ALREADY as a design.** Built: the slot, `select()`, `TierHooks`. Point 3 of the review ("ep9 has that rule: lazy deopt") is a rule only: the lazy-deopt mechanism is a gated part that is not proven (M: H29:113) |
| G14 | H29:23-31, :113; H32:16, :35-46; `deopt.rs:1-8`; `docs/measurements/2026-11-05-spike-c.md:12-17`; P13:342, :396, :401, :804; H38:49, :53; webkit OptionsList.h:401-402 | **Keep ALREADY as a design.** Correction: the deopt core is in every build and has tests, but "its only caller is the RuntimeTable glue behind `spike-native`" (M: `deopt.rs:1-2`). No production tier exits through it, and lazy deopt is not built (M: H29:113). The 2 EP9-BETTER sub-points are plan rules with no measure (D) |
| G15 | `ep9_heap/src/lib.rs:28-31`; `heap.rs:542-549`, `:709-719`; TSC:57-71; P03:19, :57, :129; H10:60; H11:140; R05:32; R34:111, :124; v8 flag-definitions.h:485-488; `ep9_vm/src/layout.rs:514-517`; v8 src/execution/isolate-data.h:139-141, :489-490 | **Keep ALREADY; moving nursery NOT-NOW.** The Rust bump path is built; no emitted code bumps (TSC:61). The "at most 1.11x" bound is out of date: see 3.2 (4). The reason for NOT-NOW does not need it: a moving nursery reopens H10 and H11 (M: H10:60; H11:140). F1 holds |
| G16 | `ep9_heap/src/layout.rs:30`, `:36`, `:41`; P03:148, :152; P09:172; DL:7097 | **Keep ALREADY; S3 NOT-NOW.** The caps hold at m17-p7 too: max 0.7486 against 1.2 and 1.2299 against 1.8 (M: DL:7097). The [Rust-GC-kit] 256 B line fact is from the web and was not re-read (G) |
| G17 | H11:23, :52-59, :75, :95, :129; P03:73-82, :113, :128, :135, :140; webkit HeapInlines.h:105-118; v8 src/heap/heap-write-barrier-inl.h:25-48; `jit-delta-handlers.tsv:1097-1105`; `jit-delta-read.md:26` | **Keep EP9-BETTER.** The strong reason is functional: a card mark alone does not serve S2 marking, and H11:56 rejects a second check (M). The sum 82,217,141 / 52,130,369,314 = 0.16% is right (D from M). 2 weak claims: 3.2 (3), (9) |
| G18 | H10:23, :50, :58, :60; H38:52; P13:931 (the full row) | **Keep ALREADY.** Correction, a safety point: the gate row "GC-stress clean with AOT frames" reads **PARTIAL** in its own cell: "the .o linked frame's roots are unproved", and for mapped text "no mutation run shows a test that fails when the root walk skips a mapped unit frame"; route MC-w40-7-ROOT, A3 (M: P13:931). So the scan of AOT frames is built and runs, but not proven by a failing test |
| G19 | `ep9_frontend/src/scope/mod.rs:242-246`; `ep9_vm/src/interp/ops.rs:145-156`; H19:22; `spikes/spike-c/src/ir/mod.rs:268-277`; DL:7086 | **Keep ALREADY.** 53,117 / 53,616 = 99.07% (M: DL:7086). F3 holds |
| G20 | P13:791; P11:99; P09:4, :7-8, :36, :39, :139, :198, :318, :322-327; tags `m0-exit`, `m1-exit`, `m2-exit` (M: git tag; `m2-exit` is an ancestor of the ref); DL:7099 | **Keep REJECT.** The premise is false and the order needs a separate AOT compiler, a recorded reject (M: P13:791) |
| G21 | 9 greps of `docs/research`, `docs/plan`, `docs/adr` | **Keep ALREADY.** Counts: the author of the JSC speculation post 1 file, Land ahoy 1, Maglev 2, Warp 4, CacheIR post 1, the handle of the Static Hermes author 5, GC Handbook 0. The name of the first author of the 1992 deopt paper has 1 hit, R19:378, for another paper (on row displacement dispatch tables) (M). The Immix paper is not there by title (M) |

## 3. Facts

### 3.1 Guide facts that are FALSE (from `facts.md`; my re-read where marked)

1. guide.md:64: the JSC double offset is 2^48. It is 2^49 (M: webkit@f30433b25dd Source/JavaScriptCore/runtime/PureNaN.h:79-80). ep9 uses 2^49 (M: H06:23).
2. guide.md:63: NaN-boxing gives a full 64-bit address space. ep9 needs P < 2^47 (M: H06:27; H07:24, :48).
3. guide.md:269-297: the roadmap starts ep9 at phase 1. ep9 has the tags `m0-exit`, `m1-exit` and `m2-exit` (M: git tag).

No final verdict rests on a FALSE or UNSUPPORTED guide fact (D: each item above was checked against ep9 sources, not against the guide's numbers).

### 3.2 Wrong or weak claims inside the reviews and maps

| # | Where | Claim | What the source says |
|---|---|---|---|
| 1 | review A G4; facts.md:35 | "the node reference builds V8 without compression (node@v26.14.0 ...)", so option B gives nothing against the speed target | node@v26.14.0 ships V8 14.6 (build 202, patch 34) (M: node@v26.14.0 deps/v8/include/v8-version.h:11-14). It is not the reference: that is node 24.22 = V8 13.6 today (M: DL:7099 context; H06:55 "node 24, which has no pointer compression"). The V8 13.8 reference has no pin yet: "a d8 13.8 build, or a node release with 13.8" (M: the owner note on the V8 13.8 target (2026-12-13)). V8's own default turns compression on for x64 and arm64 (M: v8@13.8.258.54 gni/v8.gni:248-251). So a d8 13.8 reference would use compression (D). The G4 verdict does not change |
| 2 | review B G18; map-gc.md:195 | "GC-stress clean with AOT frames is an A2 gate with CI evidence" | The row's own status is PARTIAL (M: P13:931). See G18 |
| 3 | review B G17 point 3 | "No JS engine uses it" | True for the 3 engines that were read (JSC, V8, SpiderMonkey). ep9's own table lists Hermes with a card post barrier (M: H11:56). Whether Hermes marks with no branch was not read (G) |
| 4 | review B G15 | "at most 1.11x on doxbee-promise" (GC = 10.0% of wall time) | The profile is at ad5fc8af, 12-07 (M: R34:3, :111). The w8 levers then made doxbee-promise 1.48x faster on the Mac (M: DL:7091). If GC time did not move, its share is now about 15% and the bound is about 1.17x (D; G that GC time did not move). No profile exists at the current head (M: no file in `docs/measurements` after 12-08 has one) |
| 5 | review B G14 | the deopt byte form, reader and frame rebuild "are in every build" | True for the core. Its only caller is spike glue behind `spike-native` (M: `deopt.rs:1-2`). Lazy deopt is not built (M: H29:113) |
| 6 | review B G13 point 3 | "ep9 has that rule: lazy deopt by return-address swap" | A rule in H29:23. The mechanism is a gated part (M: H29:113) |
| 7 | review A G5 | V8 1020 at v8@932ddd7ca4 property-details.h:242, :249 | V8 main, not 13.8. At 13.8.258.54: `kMaxNumberOfDescriptors = (1 << 10) - 4` at :247 (M). Same value |
| 8 | both reviews | the R34 cause shares (28.6%, 20.1%, 15.0%, ...) as the gap today | They are at ratio 0.500, ad5fc8af (M: R34:3, :108). The line is 0.614 after the 7 levers and the eval cache (M: DL:7091, :7092, :7099). No cause table exists for 0.614 (M: none in the tree). The direction of the argument holds (the levers were all in built-ins and the eval path, M: DL:7091), the numbers do not (D) |
| 9 | review B G17 point 4 | "128 MiB of reserved cards per isolate" as a cost | It is 64 GiB / 512 of reserved address space, not of committed memory (D). A weak cost argument; the verdict does not need it |
| 10 | review A G11 | 262 `GenerateCode` declarations | 265 by `grep -c 'void GenerateCode('` (M). No effect |
| 11 | task brief | "Octane 1.17x" against node --jitless | 1.170 is the v8-v7 suite against node --jitless; Octane-7 is 1.967 against QuickJS (M: DL:7099). Review B's F5 is right |

Review B's F4 is right: the R36 inputs use 3 V8 pins. `13.8.258.54` (c6ef3038bf) and `13.8.500258` are both 13.8 tags; 932ddd7ca4 is the clone head, V8 main (M: git tag, `include/v8-version.h`). The owner's note names 13.8.258.54 (M: the owner note on the V8 13.8 target). I re-read every V8 cite that carries a verdict at 13.8.258.54: G3 linkage.cc:533, G5 js-objects.cc and property-details.h:247, G6 isolate.cc:6336-6349 and ic.cc:1245-1262, G2/G11/G15/G18 flags (M).

## 4. Why the main result holds (and where it can fail)

```text
 what the guide acts on           what moves the V8 --jitless line (M: R34:33-34; DL:7091)
 ------------------------------   ----------------------------------------------------------
 tiers, modes, entry swap    -->  nothing: --jitless turns off turbofan, sparkplug, maglev
                                  (M: v8@13.8.258.54 src/flags/flag-definitions.h:848-854)
 value form, shapes, GC form -->  already built in ep9's form
 fuses, ICs                  -->  2 gaps in coverage, not in design: C1 (fuse scope), P1 (private names)
```

- The 0.500 -> 0.614 step came from 7 built-in fast paths and an eval cache (M: DL:7091, :7092, :7099). None is a guide item (D).
- Where this can fail: 12 workloads below 1.0 had no profile at 12-07 (M: R34:115), and no profile exists at the current head. A cause in T0 or in the object model can be in there (G). C1, P1 and S1 are the 3 known probes into that set.

## 5. Limits

- Read only. No build, no run. Every gain number is D or G; every cost is G.
- R34 data is at ad5fc8af (12-07). Mac ratios of the levers (DL:7091) are not the VM ratios.
- Web sources of `facts.md` were not read again (the [Rust-GC-kit] line size, the blog quotes, the paper titles).
- ADR change logs and review records were not read in full; I read the cited lines and their rows.
- P1 is my own finding and has no second reader. Its form is G.
- The orchestrator's scratch routes were not read, so "no route" for P1 and for the no-Proxy run means "no DL row in DL:6950-7102".
