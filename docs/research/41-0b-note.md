# R41: the 0b note: where ep9 loses to V8 13.8 `--jitless`, the no-Proxy run, the IC counters, and the new lever order

Date 2026-12-17. ep9 at `origin/m3/m17` = fa31a818. This is the note of step 0b (R37 section 5.3, row 0b; RM-7), lane L1. It reads 2 untimed runs on ep9-x64 at that head. Nothing was built or run for this note.

**Marks.** M = read now in the named file, table or code line. D = derived; the text or `derive.mjs` says how. G = guess. A mark covers the claim or the numbers it follows; a mark in a table head covers the column. **Sample counts.** A number in round brackets after a share is its count of samples, or the count is share x samples of the profile (4.1). A star or the word "few" marks a share with under 50 samples: 1 standard error is then 14% or more of it (D).

**Sources.**
- [R1] run 1, `runs/20261216T230820Z` of the kit: parts 1-5. Valid: parts 2-5 and its 12 ep9 profiles of part 1. **Its 16 d8 profiles are invalid**: d8 stopped in 1-2 s at `JetStreamDriver.js:352` (`performance.measure` with a mark name; M: kit `d8-prelude-fix.md`). No d8 number of run 1 is used.
- [R2] run 2, `runs/20261217T003549Z`: parts 1 and 2 again, with the d8 prelude of row V8-138-2X2-KIT-1. 16 ep9 and 16 d8 profiles. Its parts 3-5 are empty by design.
- Both runs used the same ep9 jit build, sha256 `4b5b84f5...`, at fa31a818, clean tree (M: both `summary.txt`). d8 = 13.8.258.54 official-like (the 0a cell c4) with `--jitless` (M: [R1] `steps.txt`).
- [K] the kit, `m3/m17/l1-0b` in the scratch tree of the round (not in the repo): `README.md`, `fold-0b.mjs` (the area name groups), `sum-0b.mjs` (the part 5 rule), `vm-0b-job.sh`. Run 1 ran an older copy of `vm-0b-job.sh` (no d8 prelude); its line numbers differ.
- [A0] the step 0a read, row V8-138-2X2-READ: `read-0a.json`, field `jetstream["TL-138 jit"].per`. 0a ran at c907d14a, 184 commits before fa31a818 (M: `git rev-list --count`).
- [AF] [artifacts/0b-note/](artifacts/0b-note/README.md): copies of the tables used here, with `SHA256SUMS`, and `derive.mjs`, which makes `derived/*.tsv` from the copies only. Every D number of this note is printed by `derive.mjs` or is simple arithmetic on numbers in its tables, unless the text says otherwise.
- [SRC] `third_party/bench-jetstream` at 06785cf8. Code cites are at fa31a818.
- [R34] to [R40]: research 34 to 40. Rnn:L = line L of research nn. DL = `docs/decisions-log.md`.

**Labels (once).**
- r = the 0a per-workload ratio ep9 jit / d8 c4 `--jitless` (M: [A0], n = 3). The TL-138 list cell is 0.5861 (M: DL V8-138-2X2-READ); the geomean of the 34 per-workload medians is 0.5846 (D).
- An area = a name group of `fold-0b.mjs`, with 2 re-sorts by `derive.mjs`, one per engine ([AF] `derived/resort.tsv`, `resort-d8.tsv`). "property" = the named and keyed get and set paths: IC handlers, their cold bodies, shape and dictionary lookups, and the object allocation helpers. "promise-async" = the Promise built-ins, the promise job code of `abi/jobs.rs`, async functions and generators. "unresolved" = samples with no symbol; on ep9 it is kernel time (section 4.3). "t0-other" = T0 code in no other group (feedback records, `TypeOf_cold`). "libc-mem" = `memcmp`, `memmove`, `memset`. "vm-other" = the other ep9 code.
- The ep9 re-sort: the kit's rules name the files `abi/jobs.rs`, `strings.rs`, `collections.rs`, `regexp.rs` and `dense.rs`, but the symbol of a `Cx` method (`<ep9_vm::abi::Cx>::rec_get`) holds no file name, so the kit put these methods in vm-other. `derive.mjs` puts each one in the area of its file. It moves 21.17% (4,411 samples) of doxbee-promise and 9.17% (664) of doxbee-async to promise-async, and at most 0.8% anywhere else (D). The area shares in [AF] `p12-areas.tsv` are from before both re-sorts.
- The d8 re-sort: V8 runs Star0 to Star15 in one handler with the name `ShortStar` (M: V8 13.8.258.54 `src/builtins/generate-bytecodes-builtins-list.cc:24-28`, `src/interpreter/interpreter-generator.cc:152-159`). The kit's rule looks for `Star` and digits (M: [K] `fold-0b.mjs:69`, `:268`), so the kit put this handler in t0-other and left it out of d8's Ldar/Star/Mov share. `derive.mjs` puts it in move and adds it to that share: 0.35-1.58% of d8's samples on 15 of the 16 workloads, 0 on multi. It also moves 5 smaller kinds whose names the kit's rules miss: `Sta*ContextSlotNoCell` to move, `ExtraWide` to t0-prefix, `SwitchOnSmiNoFeedback` to branch, `InterpreterPushUndefinedAndArgsThenCall` to call, and the `v8::base::ieee754` math code to number. These 5 are 2.12% of d8's samples on ML (620, all math code) and at most 0.8% on any other workload (D). d8's object creation built-ins (`FastNewObject`, `FastNewClosure`, at most 1.5%) stay in builtin-other: in property they would take its g34 (4.2) from 1.054 to 1.053 and change no rank (D from the d8 self tables of [R2], which are not in [AF]).
- f(area) = ep9 share - d8 share x r. It is the part of ep9 time lost in that area against d8. The f of a workload add up to 1 - r (D).
- list = the 34 JetStream 3.0 workloads of the M2 list. A factor x on one workload moves the list geomean by x^(1/34) (D).
- The no-cause 11 = hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner, ML, Sunspider, Basic, mobx-startup, cdjs, Babylon (M: R35:83).
- New lever IDs N0B-1 to N0B-7 (0 hits in `docs/` before this note, M).

---

## 0. Summary

**In plain words.**
1. **The harness Proxy makes ep9 slower in 12 of 34 workloads.** With the 3 `__proto__: throwOnAccess(...)` lines out of the JetStream driver, the ep9 list is 5.21% faster (a time cut of 4.95%, D); ML +40.1%, hash-map +39.4%, ai-astar +36.7%. node `--jitless`, the control, moved +0.01%. The cause is ep9's fuse 6, which a Proxy prototype pops in every realm (the link is D). The 12 movers give +4.89% of the list: the measured harness part that E1 NOELEM-SCOPED (= R36 C1) is there to get back, about 10 times R35's +0.47%. It is not a ceiling for C1: a program that pops fuse 6 itself stays popped in both variants, and fuse 11 can help it too (not counted). E1 leaves step 6 and becomes its own step, before E8.
2. **Against d8 13.8 `--jitless`, ep9 loses most in property access** (the get and set paths; on the doxbee pair, object creation is 43% and 32% of this area, D). On the 14 readable profiles, matching d8 in the property area alone gives x1.135 on those 14 and x1.054 on the list (D). Next come kernel time and GC (mostly the doxbee pair, OfflineAssembler and multi), then libc memory calls (FlightPlanner at load, multi). Then come 2 areas of the same size (x1.015 on the list each, D): T0 code in no other group (feedback records and `TypeOf`, on Air and hash-map), and strings, which are key hashing and interning, not the string built-ins. The promise and async area is 8th (x1.009 on the list, D). R35 guessed the call path, global loads, number paths and string built-ins (R35:471-476). ep9's call share is below d8's on 13 of 14, but the call f is still 4.2 on proxy-vue and 4.3 on Basic. Global loads have f 5.6 on Air and 1.9 or less elsewhere. Number paths have f 7.0 on Sunspider and 2.3 or less elsewhere.
3. **Three single causes.** FlightPlanner: 72.3% of ep9's samples (5,297 of 7,328) are `memcmp` under `slice_contains`, in the compile of an 84,000-key object literal; the likely call is the O(n^2) duplicate-key check (G). It runs at load, so it is outside the score (D). The doxbee pair: kernel time 21.8% and 26.2%, nearly all under heap page code (`Heap::alloc_slow`, `mmap` under `decommit`; page faults are G), plus GC, plus the promise job code of `abi/jobs.rs` (21.2% and 9.2%), where one small function, `Cx::rec_get`, holds 13.4% (2,800) and 4.5% (329). raytrace-private-class-fields: the slow keyed path of private fields, 32.1% self in 4 symbols (10,817 of 33,749; the E8 case).
4. **The IC counters.** A megamorphic "keep across GC" rule can save at most 70,233 refills in 35 runs. The set (store) cache hits 99.15-99.99% in 5 of the 6 workloads that probe it; Air hits 0 of 36,828. So T0 has no work in either; T1 stage S6 decides about them (R37:582). Dictionary receivers are 74.4% of all named miss-path visits (D); 40.0% of them come from `set-proto` (D), which here means derived class constructors (D).
5. **TL-138.** If C1 gets back the whole no-Proxy move of the 12, the geomean of the 0a per-workload cells goes from 0.5846 to 0.6132 (D; d8's move taken as 0, G). ML would pass d8 (0.840 to 1.178).
6. **The MVP line (beat node `--jitless` on every tracked benchmark).** Even with the whole move, ep9 / node goes only from 0.6092 to 0.6409, and 24 of 34 workloads stay below node (D).
7. **Limits.** The profiles are cpu-clock samples at 999 Hz (no hardware counters on the VM): time shares only, about 1 ms per sample. In some ep9 profiles the end of the run is lost, so the kept part leans to start-up (2.1): mobx-startup (125 samples) and cdjs (647) cannot be read, and Air (44% kept) and multi (38%) are weak. Every lever size here is D from a G cut. 18 of the 34 workloads have no profile, so R40's T1 table is answered for 13 rows (9.4).

```text
 THE NEW ORDER (lane L1 and the lanes it shares; gains = list geomean, D from G unless marked)
 step 1   A1  EVAL-LAZY                 +8.94% (R35)                 class E, own read          L1 seat A + B   unchanged
 NEW      E1  NOELEM-SCOPED (= R36 C1)  +4.89% measured harness      class E (0 changed         L1 seat B       out of step 6,
                                        part (D from M); R35 +0.47%   handlers, R36:138)                         before step 5
 step 2   C11 RX1-STEP5 + RX switch     +2.04..+2.15% (was +2.41%)   as R37                     L9              resized
 step 5   E8  PRIVATE-NAME-IC           +1.20% (R35); bound +1.57%   as R37                     L1 seat B       bound vs d8 c4
 step 6   class E sets                  F1 +0.33..+1.50%; the        1 amend row per set        L1-B / L8 / L9  new members, see 9.1
                                        others each <= +0.56%
 queue C  F7, F8, N0B-3, N0B-5, N0B-6, N0B-4: the T0 handler levers                GUARD form, 1 head, L3 first
 M-size   B6, N0B-1 S1, C5, B3, C10, E10 (weaker), R35 C1 RX-LIT-SITE (weaker)   after their design notes
 no slot  F6 (weakened; was on no R37 step list)
 no T0 work   megamorphic keep rule, set cache: the numbers go to T1 stage S6, which decides (R37:582)
 outside  N0B-7 OBJ-KEY-SET: FlightPlanner load time, 0 on the score
```

---

## 1. The question and the inputs

R37 section 5.3 row 0b asked for one untimed measure round: profiles of the 12 workloads with none (R35 Q5) and the share of the 4 V8 areas no R35 note covers; new profiles of the doxbee pair, OfflineAssembler and multi (R35 Q6); the megamorphic counters; R36 S1; and step 0 of R36 C1, the no-Proxy run (M: R37:373). Its output sizes the +13.5% bound of the no-cause 11 (M: R35:58) and ranks the small levers. Items wait on this note in R37 section 9 (M: R37:579-582), in R39 (REOPEN-BC and the promise question, M: R39:98-118, :228) and in R40 (item W1-2, M: R40:104). Section 9 answers each one. R37:373 names `docs/measurements/` for the note; it is filed here as a research round, like R34-R40.

| part | what | run | result (M: the run's `summary.txt`) |
|---|---|---|---|
| 1 | 12 workloads, ep9 and d8, `perf record` | R1 ep9, R2 ep9 + d8 | R1: 12 ep9 ok, 0 of 16 d8; R2: 12 + 16 |
| 2 | doxbee-promise, doxbee-async, OfflineAssembler, multi-inspector-code-load | R1, R2 | 4 of 4 in both |
| 3 | `ic-stats` counters: 34 workloads + octane-typescript, 1 run each | R1 | 35 of 35 |
| 4 | dictionary receivers by cause (`s1-probe.patch`) | R1 | 35 of 35 |
| 5 | the list without the Proxy prototypes: ep9 jit and node 24.22.0 `--jitless`, 3 reps, 2 variants | R1 | 204 of 204 calls, 0 failed, 3721 s |

## 2. How far the data can be trusted

### 2.1 The profiles

- **No hardware counters.** `perf stat -e cycles` gives no count on the VM, so the profiles sample cpu-clock, the software timer, at 999 Hz (M: [AF] `run1/pmu.txt`). One sample is about 1 ms of CPU. A share is a share of CPU time, not of cycles. Kernel samples have no symbol ("unresolved").
- **Call graphs.** ep9 has DWARF call graphs (`dwarf,8192`); d8 profiles are flat: its built-ins have no DWARF (M: [K] README "Open"). Stacks are often cut: on doxbee-promise only 10,897 of 20,841 samples have a stack (M: `fold.log`). So every inclusive share is a lower bound.
- **Lost samples: the end of the run is missing, not random samples.** A full ep9 profile holds 8.23-8.86 KB of perf data per sample (D: the profiles that kept over 90%); kept = samples x 8.4 KB / perf data size (D). Some profiles kept far fewer. A short copy holds nearly all the kernel and libc samples of the full copy, which are the process start, and loses the JS part (D: [AF] `derived/tail-loss.tsv`):

| workload | run | kept | samples | kernel + libc samples | all other samples |
|---|---|---|---|---|---|
| hash-map | R1 | 101% | 17,074 | 843 | 16,231 |
| hash-map | R2 | 5% | 903 | 899 | **4** |
| OfflineAssembler | R1 | 101% | 13,580 | 361 | 13,219 |
| OfflineAssembler | R2 | 11% | 1,479 | 325 | 1,154 |
| Basic | R1 | 101% | 3,584 | 97 | 3,487 |
| Basic | R2 | 19% | 713 | 68 | 645 |
| Air | R1 | 2% | 67 | 56 | 11 |
| Air | R2 | 44% | 1,561 | 49 | 1,512 |

  FlightPlanner agrees: its compile is first and its timed code last, and the isolate thread's samples plus the lost samples are 2,011 in R1 and 2,017 in R2 (D). Why the end is lost is G (`perf script` stops early; its error file is empty, M).
- **What the cut does.** In a cut profile the start-up shares (kernel, libc, compile) read too high and the JS shares too low, and a late phase is not seen at all. So the shares of Air and multi are shares of the first part of the run. Sunspider kept 85% and FlightPlanner 84% and 79%: a smaller cut of the same kind.
- **The run rule.** Take R2; take R1 when R2 kept under 80% and R1 has more samples (D, set before the tables were read). R1 is used for hash-map, FlightPlanner, Basic, OfflineAssembler, multi, mobx-startup and cdjs. Where both runs are full the shares agree: property 51.7 / 51.9% on ML, 59.2 / 59.4% on raytrace-private, 40.7 / 41.0% on proxy-mobx (M: both `p12-areas.tsv`). Sunspider's 26.0 / 26.0% proves less: both runs have the same 15% cut.
- **Not readable:** mobx-startup (125 samples, 3.7% kept) and cdjs (647, 6.1%). What is left is start-up work (D). They are out of every ranking. **Weak:** Air (1,561, 44% kept), multi (3,267, 38% kept), and FlightPlanner, where 92.2% of the samples are on the `ep9-frontend` compile thread (M: `threads.tsv`). Its isolate thread has 562 samples, 195 of them kernel time (D: [AF] `derived/gc-threads.tsv`), and most of its about 1,450 lost samples are timed code (D). So its timed part cannot be split by area.
- **Inlining.** With fat LTO a handler's share holds the helpers inlined into it (M: [K] README item 2). d8's kernel time cannot be split from its user time.

### 2.2 The gap split

f assumes that CPU time follows scored time (G). A check: the CPU ratio d8 / ep9 (equal sample period, so samples d8 / ep9) against r, for all 14 readable profiles (D: [AF] `derived/profiles.tsv`):

| | CPU ratio vs r |
|---|---|
| within 10% | hash-map 0.687 vs 0.676; ML 0.835 vs 0.840; raytrace-private 0.640 vs 0.645; Basic 0.548 vs 0.539; Babylon 0.771 vs 0.827 |
| 12% to 16% low | proxy-vue 0.619 vs 0.705; proxy-mobx 0.516 vs 0.614; OfflineAssembler 0.421 vs 0.496 |
| far, the ep9 profile is cut | Air 1.151 vs 0.604 (56% lost); multi 0.145 vs 0.0835 (62% lost); Sunspider 0.922 vs 0.634 (15% lost). With the lost samples counted back (ratio x kept): 0.51, 0.056 and 0.78 (D) |
| far, other work in the count | FlightPlanner 0.197 vs 0.595 (load-time compile); doxbee-promise 0.079 vs 0.126 and doxbee-async 0.246 vs 0.368 (GC helper threads are in the count) |

Where it is far, the split is weaker. Air is the worst case, and it leads 2 area rows of 4.2 (t0-other 15.2, global 5.6). The CPU ratio counts all process time (load, every iteration, GC threads); the score counts the timed iterations. For the 7 workloads that use R1, the ratio divides d8 samples of R2 by ep9 samples of R1.

### 2.3 The counters and part 5

- The counters are one run of the `ic-stats` build (sha256 `edab9c33...`, M). They give counts, not time. [AF] `p3-sites.tsv` keeps the top 10 sites per state per process, keyed by function name and slot, so 2 functions of one name can merge (M: [K] README; `ic.rs` stats). The S1 cause map is keyed by object address, so a reused address can carry an old cause (G, small).
- Part 5 has 3 reps per variant. ep9's spread inside a variant (range / median, the larger of the 2 variants): median 2.3%, max 7.9% (D). node's |move|: median 0.71%, max 4.4% (D). With no effect, 3 scores against 3 do not overlap by chance in 2 of 20 cases, so about 3.4 of 34 workloads would (D); 15 did not overlap (M: [AF] `run1/p5-noproxy.tsv`).

## 3. Part 5: the no-Proxy run (R36 C1 step 0)

### 3.1 What ran

The copy of `JetStreamDriver.js` has 3 lines out and none in: `__proto__: throwOnAccess(...)` at lines 697, 699 and 703 (M: [AF] `run1/noproxy.diff`). Engines: ep9 jit at fa31a818 and node 24.22.0 `--jitless` (V8 13.6.233.17) as the control. 34 workloads x 2 variants x 3 reps, the variants back to back, order alternating, alone on CPUs 2-3 after the lanes ended (M: the `job.sh` that R1 ran, `:483-484`; [R1] `steps.txt`). The kit's rule, written before the run (M: [K] `sum-0b.mjs`): a workload MOVED if (a) the 3 + 3 ep9 scores do not overlap, (b) the ep9 median moved at least 3%, (c) ep9's move and node's move differ by at least 3%.

### 3.2 Which 12 moved (verdict `C1 STEP0: MOVED 12`, M)

| workload | ep9 move (M) | node move (M) | ep9 / node, with -> without Proxy (D) | TL-138 r -> r x move (D) |
|---|---|---|---|---|
| ML | +40.1% | -0.2% | 0.805 -> 1.131 | 0.840 -> 1.178 |
| hash-map | +39.4% | -1.2% | 0.692 -> 0.976 | 0.676 -> 0.942 |
| ai-astar | +36.7% | -0.7% | 0.623 -> 0.858 | 0.567 -> 0.775 |
| Babylon | +12.6% | 0.0% | 0.848 -> 0.955 | 0.827 -> 0.931 |
| delta-blue | +10.1% | -2.1% | 1.006 -> 1.131 | 1.085 -> 1.194 |
| OfflineAssembler | +9.6% | +0.1% | 0.481 -> 0.527 | 0.496 -> 0.543 |
| Sunspider | +8.8% | -0.6% | 0.614 -> 0.672 | 0.634 -> 0.690 |
| doxbee-async | +7.0% | -0.2% | 0.403 -> 0.432 | 0.368 -> 0.394 |
| proxy-mobx | +5.6% | +0.6% | 0.653 -> 0.686 | 0.614 -> 0.649 |
| FlightPlanner | +4.8% | -0.1% | 0.661 -> 0.694 | 0.595 -> 0.623 |
| cdjs | +4.7% | +1.1% | 0.726 -> 0.752 | 0.726 -> 0.760 |
| UniPoker | +3.4% | -1.6% | 0.587 -> 0.618 | 0.669 -> 0.692 |

- All 12 moves are gains (M). The cause below can only make code faster (D).
- Near misses (M): Air +4.1%, but its ranges overlap (Proxy max 169.60, no-Proxy min 169.45); proxy-vue +2.9%, no overlap, under 3%. The weakest movers: UniPoker (+3.4%) and cdjs (+4.7%, 3.6 points beyond node).
- **The list** (D): ep9 86.63 -> 91.14 = **+5.21%**; node +0.01%. ep9 / node 0.6092 -> 0.6409; workloads below node 25 -> 24 (ML crosses). The 12 movers alone give **+4.89%**; the other 22 move x1.0047 as a group, inside the noise. ML, hash-map and ai-astar alone give x1.0293.

### 3.3 The cause (code read at fa31a818: M; the link: D)

- When a Proxy becomes a prototype, ep9 pops static fuse 6 "no-elements prototypes" in the isolate and in every realm: `may_have_index_keys` counts a routed kind, PROXY included (M: `shape.rs:1513-1530`; `fuse.rs:1042-1050`, `:1134-1148`).
- With fuse 6 popped, `[[Set]]` of a missing element and `Array.prototype.push` walk the prototype chain, and a hole read does not stop at the receiver (M: `fuse.rs:1042-1050`). The gated paths test `shape::proto_index_keys` (M: `crates/ep9_vm/src/keyed_ic.rs:232` in `grow_in_place`, `natives.rs:1637` in `array_push`, `property.rs:518`, `:532`, `:2083`).
- The ep9 host runs the driver's realm scripts, Proxy included, in every workload realm (M: `tools/bench/jetstream/ep9-host.mjs:9-13`; [SRC] `JetStreamDriver.js:689-706` per R36:137). No workload object has the Proxy on its own chain; the pop is the only realm-wide effect found (D; there is no fuse-pop counter).
- **The profiles do not show the whole move.** They were all taken with the Proxy. The fuse-gated slow symbols (`SetKeyedProperty_cold`, `array_store`, `push_with_set`, `find_index`, `set_with_receiver`) and the generic set walk (`property::set`, `define_on_receiver`, `own_attrs`) hold (M: `self.tsv`; the cut is 1 - 1/(1 + move), D):

| workload (samples) | gated symbols (samples) | + the set walk (samples) | measured time cut |
|---|---|---|---|
| ML (34,959) | 2.43% (851) | 9.13% (3,192) | 28.6% |
| hash-map (17,074, R1) | 2.71% (462) | 5.49% (938) | 28.3% |
| Sunspider (89,436) | 1.15% (1,030) | 3.74% (3,344) | 8.1% |
| Babylon (3,342) | 0.93% (31, few) | 2.81% (94) | 11.2% |

So part of each move is likely after the walk itself: elements kind, allocation, GC, and key work (G). The string area of section 4 (key hashing and interning) is large on hash-map, ML, Babylon and Sunspider, all movers; part of it may be this walk (G; read it again on a C1 build).

### 3.4 What it means for C1, TL-138 and the score

- R36 step 0: "Stop and record if no workload moves above the noise. Else append static fuse 11" (M: R36:138). 12 moved, so C1 goes ahead.
- R36 sized ai-astar at 1.3-1.38x and x1.008-1.010 on the list (M: R36:143). Measured: x1.367 and x1.0092 (D). R35 sized E1 at +0.47% (M: R35:377) from ai-astar x1.10 of a harness-renamed run (M: R35:377). The measured harness part, +4.89% (12 movers), is about 10 times that. It is not a C1 gain, as a C1 build can miss a part of it (next point). It is also not a ceiling for C1: a workload that pops fuse 6 itself (an index key on its own prototype) is popped in both variants of part 5, so part 5 does not show what fuse 11 gives there. There is no fuse-pop counter, so this is not counted (open).
- What fuse 11 cannot cover (D from R36:139): it helps receivers whose prototype is this realm's initial Array.prototype or Object.prototype. Class instances with elements and receivers from another realm still walk. How much of the move a C1 build gets back is G; read it per workload against the no-Proxy medians of [AF] `derived/p5-moves.tsv`.
- **The score we report.** d8, node and ep9 all run the stock JetStream 3 driver, Proxy included, so the stock score is the comparable one; a no-Proxy score is not a JetStream 3 score (D). V8 13.8.258.54 invalidates its NoElements protector only when an element is set on the initial Array, Object or String prototype (`src/execution/isolate.cc:6336-6350`, M: R35:301), so a Proxy prototype of a plain object does not touch it (D). d8 was not in part 5; its move is D from the V8 source and the 13.6 control, not M. The cost is an ep9 fuse defect; the fix belongs in ep9 (C1), not in the harness (D).
- **TL-138** (D): the geomean of the 0a medians, 0.5846, times the 12 moves = 0.6132; times all 34 = 0.6150. 0a ran 184 commits earlier (M), and d8's move is taken as 0 (G).
- **Path B** (ep9 / c4 jit 1.1094, M: DL V8-138-2X2-READ) does not run this driver: no `throwOnAccess` in `tools/` at fa31a818 (M: `git grep`). Path B is not affected (D).
- **Read form.** R36 plans 0 changed handlers (the cold body plus `array_store` and `plain_store`, M: R36:138), so C1 is class E with its own read (M: R37-LEVER-READ (a)). If `grow_in_place`'s handler bytes change (R36 risk (b), M: R36:144), it is class C in the GUARD form.

## 4. Parts 1-2: ep9 against d8 13.8 `--jitless`, by area

### 4.1 Per workload

Shares are self shares in % after both re-sorts (M: `p12-areas.tsv` of the run used; the moved part D); samples M; kept and f D ([AF] `derived/profiles.tsv`, `gap-f.tsv`). The count behind a share is the share x the samples of its engine; * = under 50 samples.

| workload | r (M) | ep9 samples, run, kept | d8 samples | largest areas, ep9 / d8 | largest f |
|---|---|---|---|---|---|
| hash-map | 0.676 | 17,074 R1 101% | 11,724 | property 36.4/36.9, call 14.9/31.1, t0-other 10.9/1.5, move 9.1/7.5, string 8.8/0.3* | property 11.5, t0-other 9.9, string 8.7, move 4.1 |
| proxy-vue | 0.705 | 2,037 R2 98% | 1,261 | property 27.2/22.0, call 24.8/29.2, move 9.5/8.6 | property 11.7, t0-other 6.0, call 4.2, move 3.5 |
| proxy-mobx | 0.614 | 3,471 R2 98% | 1,792 | property 41.0/34.0, call 18.3/29.4, move 8.2/7.0 | property 20.1, t0-other 4.6, move 4.0, gc 3.0 |
| Air | 0.604 | 1,561 R2 **44%** | 1,796 | property 34.4/24.6, t0-other 16.0/1.4*, global 7.0/2.3*, compare 4.4/26.2 | property 19.5, t0-other 15.2, global 5.6, t0-prefix 4.7 |
| FlightPlanner | 0.595 | 7,328 R1 83% | 1,442 | libc-mem 72.5/0.5*, compile 16.5/2.4*, property 1.4/33.5, call 0.5*/14.1, regexp 0.9/12.3 | libc-mem 72.2 (above 1 - r), compile 15.1 |
| ML | 0.840 | 34,959 R2 102% | 29,177 | property 51.9/46.2, call 14.7/23.6, string 6.9/0.2*, arith 3.8/11.9 | property 13.1, string 6.7, move 3.2 |
| Sunspider | 0.634 | 89,436 R2 85% | 82,503 | property 26.0/24.9, arith 22.1/32.3, number 7.4/0.6, regexp 0.9/10.4 | property 10.3, number 7.0, string 4.9, move 4.2 |
| Basic | 0.539 (VOID in 0a, IQR 6.06%) | 3,584 R1 101% | 1,963 | property 34.9/35.8, call 19.1/27.4, string 7.0/1.5*, collections 9.9/9.2 | property 15.6, string 6.2, collections 4.9, call 4.3 |
| Babylon | 0.827 | 3,342 R2 98% | 2,577 | property 44.5/47.6, call 20.5/26.2, string 6.1/1.1* | string 5.2, property 5.2, unresolved 2.4, gc 2.2 |
| raytrace-private-class-fields | 0.645 | 33,749 R2 102% | 21,598 | property 59.4/51.5, call 14.0/20.2, arith 8.4/12.2 | property 26.1, gc 3.5, t0-other 2.6 |
| doxbee-promise | 0.126 | 20,841 R2 97% | 1,653 | gc 25.8/9.0, promise-async 23.5/33.3, unresolved 21.8/3.1, property 15.0/14.0, call 3.6/25.5 | gc 24.6, unresolved 21.4, promise-async 19.3, property 13.2 |
| doxbee-async | 0.368 | 7,243 R2 96% | 1,779 | unresolved 26.2/2.8*, promise-async 20.0/34.2, gc 17.9/10.6, property 17.0/13.4, call 3.4/21.6 | unresolved 25.2, gc 14.0, property 12.1, promise-async 7.4 |
| OfflineAssembler | 0.496 | 13,580 R1 101% | 5,716 | regexp 32.0/21.2, property 16.5/25.3, gc 16.4/5.8 | regexp 21.5, gc 13.5, string 4.3, property 4.0 |
| multi-inspector-code-load | 0.0835 | 3,267 R1 **38%** | 473 | unresolved 38.9/30.9, alloc 23.2/0.2*, compile 16.3/44.0 | unresolved 36.3, alloc 23.2, compile 12.6, libc-mem 12.6 |
| mobx-startup | 0.579 | 125 R1 **4%: not readable** | 2,078 | d8 only: property 35.6, call 26.0, move 11.1 | - |
| cdjs | 0.726 | 647 R1 **6%: not readable** | 6,825 | d8 only: property 30.4, call 25.9, string 10.0 | - |

### 4.2 The areas that cost the most

The win if ep9 matched d8 in one area (D: [AF] `derived/area-rank.tsv`). Per workload f is kept between 0 and 1 - r. g14 = the geomean move over the 14 readable workloads; g34 = the move on the list with the other 20 unchanged.

```text
 #  area           mean share ep9/d8  g14    g34    largest f (workload)
 1  property       29.0 / 29.3        1.135  1.054  raytrace-private 26.1, proxy-mobx 20.1, Air 19.5, Basic 15.6
 2  unresolved      7.9 /  4.1        1.082  1.033  multi 36.3 (38% kept), doxbee-async 25.2, doxbee-promise 21.4
 3  gc              6.3 /  3.3        1.057  1.023  doxbee-promise 24.6, doxbee-async 14.0, OfflineAssembler 13.5
 4  libc-mem        6.8 /  0.3        1.055  1.022  FlightPlanner 40.5 (kept at 1 - r; raw 72.2; load), multi 12.6
 5  t0-other        3.9 /  0.9        1.037  1.015  Air 15.2 (44% kept), hash-map 9.9, proxy-vue 6.0
 6  string          4.3 /  2.2        1.037  1.015  hash-map 8.7, ML 6.7, Basic 6.2, Babylon 5.2 (rows 5 and 6 tie)
 7  compile         2.7 /  3.4        1.025  1.010  FlightPlanner 15.1 (load), multi 12.6
 8  promise-async   3.4 /  5.1        1.022  1.009  doxbee-promise 19.3, doxbee-async 7.4
 9  alloc           1.9 /  0.2        1.021  1.009  multi 23.2 (38% kept)
10  move            5.1 /  5.6        1.019  1.008  Sunspider 4.2, hash-map 4.1, proxy-mobx 4.0
    (11 regexp 1.018 / 1.007, OfflineAssembler 21.5; 12 number 1.012 / 1.005, Sunspider 7.0; 13 vm-other 1.011 / 1.004)
    all 14 gaps closed: g14 2.100, g34 1.357
```

- With Air and multi also out (12 workloads), the first 6 areas are the same 6 and property stays first; gc and unresolved change places, and so do string and t0-other. promise-async is 7th, move 8th, regexp 9th and number 11th. compile falls to 10th (its largest f is FlightPlanner's load-time compile, which stays in the 12) and alloc to 18th (it is mostly multi) (D).
- Rows 2 and 3 on the doxbee pair are mostly one cost, heap pages and GC, and row 8 is the promise and async area: the job code of `abi/jobs.rs` is 4,411 of its 4,890 samples on doxbee-promise, but only 664 of 1,446 on doxbee-async, where the rest is mostly async function and generator code (D; section 4.3). Rows 4 and 7 on FlightPlanner are its load-time compile, outside the score: with FlightPlanner out, the g34 of libc-mem is 1.007 and of compile 1.005 (D). Rows 2, 4, 7 and 9 on multi are compile, allocation and kernel time from a 38% profile.

### 4.3 The functions behind the largest gaps (M: `self.tsv`, `incl.tsv`, `threads.tsv` of the run used)

- **FlightPlanner (R1).** `slice_contains` of `UnitString` holds 84.5% including callees (6,190 of 7,328); `__memcmp_evex_movbe` 72.3% self (5,297). These are shares of the kept samples; against the full count (about 8,780) `memcmp` is about 60% (D). The stacks stop at `slice_contains`, so which call it is, is G. The likely place is the `seen: Vec<UnitString>` with `seen.contains(&key)` of object-literal codegen (M: `crates/ep9_frontend/src/bytecodegen/expr.rs:539`, `:549`, `:682`, `:695`), which is quadratic in the key count (D). `waypoints.js` holds `var _faaWaypoints = {` with one key per line, about 84,000 lines (M: [SRC] `RexBench/FlightPlanner/waypoints.js:26`, 84,037 lines). JetStream times only `runIteration` (M: [SRC] `JetStreamDriver.js:958-960`), so this compile is outside the score (D). ep9's process ran 9.3 s under perf in both runs, d8's 2.0 s in R2 (M: `run.json`).
- **The doxbee pair (R2), heap pages and GC.** The ep9 unresolved samples (4,549 and 1,899) are kernel time: 99.5% of them have a heap, `ep9_platform`, `mmap`, `munmap`, `mprotect` or `memset` frame as their first known frame (D: [AF] folded stacks). With `alloc_slow` anywhere in the stack: 15.2% (3,174) on promise and 18.6% (1,346) on async; under `__mmap`: 5.0% and 5.8% (D). `Reservation::decommit` holds 5.0% (1,040) and 5.9% (428) including callees, `alloc_slow` 17.8% (3,701) and 21.9% (1,589) (M). So the kernel time is heap page churn: decommit by `mmap`, then, when the page is used again, more kernel time under `alloc_slow`. That this second part is a first-touch page fault is G: the samples have no kernel symbol. gc is CPU time of all threads, not wall time. The isolate thread's own GC is 15.2% (2,761 of 18,199) and 11.2% (744 of 6,672) of that thread (D: [AF] `derived/gc-threads.tsv`); the helpers hold the rest (marker 7.2%, sweeper 5.4% of all doxbee-promise samples, M: `threads.tsv`). Object creation is 43% of the property area on doxbee-promise (1,343 of 3,122 samples) and 32% on doxbee-async (393 of 1,234): the self time of the creation symbols; no other property sample with a caller frame is under one (D). `alloc_with_shape` holds 10.0% (2,084) and `new_slot_object` 7.5% (1,566) including callees on doxbee-promise (M), but 1,509 of those 2,084 are kernel time and only 353 are in the property area (D). The largest property function on doxbee-promise is `slot_set`, 3.3% (692): of its 414 samples with a known caller, 314 are called by `add_reaction` or `settle`, which write promise records (D).
- **The doxbee pair (R2), the promise job code.** The `Cx` methods of `abi/jobs.rs` hold 21.17% self (4,411 of 20,841) on doxbee-promise and 9.17% (664 of 7,243) on doxbee-async (M: `self.tsv`; the sort D). On promise: `rec_get` 13.44% (2,800), `perform_microtask_checkpoint` 3.86% (804), `promise_reaction_job_in` 1.00% (208), `settle` 0.91% (190), `add_reaction` 0.55% (115), 6 more 1.4% (294). On async: `rec_get` 4.54% (329), the checkpoint 1.48% (107), `await_job` 0.95% (69). With the Promise built-ins, the promise-async area is 23.5% of doxbee-promise (d8: 33.3% of a run with 1/12.6 of the samples) and 20.0% of doxbee-async (d8: 34.2%). `rec_get` is one slot read (M: `jobs.rs:93`), and 99.2% of its promise samples have no caller frame (D), so why it is large is G: the walk of N0B-2 (section 8), or cache misses on the 2-cell records that B4 and B6 would remove.
- **raytrace-private-class-fields (R2).** `props::own_get` 9.74% (3,287), `slow::property::prop` 8.65% (2,919), `GetKeyedProperty_cold` 7.94% (2,681), `shape::lookup_with` 5.72% (1,930) (M): 32.05% (10,817 of 33,749) on the slow keyed read path. With the write side (`own_replace` 3.64, `own_add` 2.94, `DefineKeyedOwnPropertyInLiteral_cold` 2.93, `SetKeyedProperty_cold` 1.93) it is 43.5% (14,677) (M, D). This is the R35 E8 case (D).
- **Air (R2) and hash-map (R1).** `record_pair_next::<76>` is 9.22% (144 of 1,561) and 5.54% (946 of 17,074) self (M). Opcode 0x4c is TestEqualStrict (M: `crates/ep9_bytecode/src/opcodes.rs:284`): it is the compare feedback record, filed under t0-other. `TestEqual` has a no-change test that skips the store; `TestEqualStrict` does not ("gives pairs of any classes, too much code for a fast handler", M: `crates/ep9_vm/src/interp/dsl.rs:416-427`). Air also: `LdaGlobal` 6.98% (109), `Wide_cold` 4.23% (66), and with `Wide` and `interp::scaled` 7.69% (120) (M). hash-map also: `TypeOf_cold` 3.56% + `type_of` 0.80% (744 together) (M); `TypeOf` has no fast arm (M: `interp/ops.rs:1404`).
- **The string area is key work, not string built-ins (D).** Its top symbols are `sip13_word`, `atoms::intern_slow`, `string::array_index`, `string::equals` (M): hash-map `intern_slow` 3.10% (529) + `sip13_word` 1.79% (305); ML `sip13_word` 1.69% (591) + `intern_slow` 1.65% (576); Babylon `equals_text` 1.83% (61) + `equals` 1.41% (47, few).
- **Sunspider number.** `conv::numeric_op` 4.70% (4,205), `BitwiseAnd_cold` 2.93% (2,620), `ops_misc::binary` 1.91% (1,705) of 89,436 (M).
- **OfflineAssembler (R1).** The regexp area is 32.0% (4,346 of 13,580): `regexp::exec` 6.95% (944), the `regress` engine 7.30% (992; `try_at_pos` 6.77), `new_regexp` 2.96% self (402) and 4.55% inclusive (618), `match_` 2.40, `proto_value` 1.88, `builtin_match` 1.81, `regexp_exec` 1.75, `flags_of` 1.68, `ProgramTable` 1.63 (222 samples) (M). With LTO, part of `regexp::exec` may be the inlined engine (G), so the RX0 engine is 7.3-14.3% (D from G). `Sweeper::sweep_page_with` is 8.77% self (1,191) (M).

### 4.4 R35 Q5: the four V8 areas no note covers (D, the 14 readable workloads)

- **Call path.** ep9's share is below d8's on 13 of 14 (multi: 0 and 0); mean 11.9% against 21.3%. It is still a gap on 4 rows: f is 4.2 on proxy-vue (call 24.8%, 505 samples; its 3rd largest f), 4.3 on Basic (19.1%, 683; its 4th), 2.3 on OfflineAssembler and 1.7 on Sunspider.
- **Global loads.** `LdaGlobal` and the other global ops: Air 7.0% (109) against d8 2.3% (42, few), f 5.6; then Sunspider f 1.9 (`LdaGlobal` 2,833 samples), raytrace-private 1.3 (519) and proxy-vue 1.0 (28, few). So Air leads, on a 44% profile. Misses are at most 0.20% in all 23 workloads with over 1 M global loads (Basic 4,325 of 2,145,662, M: [AF] `derived/counters.tsv`), so the cost is the hit path (D).
- **Arithmetic and compare.** ep9's arithmetic share is at or below d8's on 14 of 14 (Sunspider 22.1 against 32.3; f 1.6). Compare: f 2.1 on Basic, 1.0 on OfflineAssembler, under 1 elsewhere. Part of ep9's compare cost sits in t0-other (`record_pair_next::<76>`, section 4.3).
- **Strings.** f is 4.3-8.7 on 7 workloads (hash-map 8.7, ML 6.7, Basic 6.2, Babylon 5.2, doxbee-async 5.0, Sunspider 4.9, OfflineAssembler 4.3), and it is key hashing and interning (4.3).
- So R35's guess (these 4 areas are the "likely cost centers" of the no-cause 11, G there, M: R35:476) holds for strings, and there as key work; for the call path on proxy-vue and Basic, and for global loads on Air, it holds in a small part (f 4.2 to 5.6). Property access has the largest f on 7 of the 9 readable no-cause workloads and ties with string on Babylon; the ninth, FlightPlanner, has a timed part that cannot be split (D).

### 4.5 R35 Q6 against R34

- The inclusive shares are lower limits: only 10,897 of 20,841 doxbee-promise samples have a stack (M). `perform_microtask_checkpoint` shows 3.88% including callees (809) (M). That cannot be compared with R34's 81.2% inside the checkpoint (M: R34:111).
- Self time can be read. On doxbee-promise: gc 25.8% (5,373), promise-async 23.5% (4,890; d8 33.3%, 550), kernel heap pages 21.8% (4,549), property 15.0% (3,122, of it 43% object creation). So about half of the time is GC and heap pages, and about a quarter is the promise code itself, more than half of that in `rec_get` (D).
- OfflineAssembler: R35's C11 base was 30% RX0 engine time from R34 (M: R35:348); at fa31a818 it is 7.3-14.3% (992 to 1,936 samples; 4.3). R35's C1 base, `CreateRegExpLiteral` 18.5% (M: R35:227), is now `new_regexp` 4.55% inclusive (618) (M).
- multi: 38% kept and 38.9% unresolved: no read beyond "compile, allocation and kernel time" (D).

## 5. Parts 3-4: the megamorphic counters and S1 (M: [AF] `run1/p3-ic.tsv`, `p3-sites.tsv`, `p4-s1.tsv`; sums D: `derived/counters.tsv`)

### 5.1 The keep rule (keep the stub cache across a GC)

- 23 of 35 workloads have 0 megamorphic load probes. Probes as a share of named loads: Air 13,927,845 (17.2%), validatorjs 3,002,860 (14.4%), proxy-vue 3,655,955 (14.1%), FlightPlanner 3,340,217 (9.3%), octane-typescript 29,161,021 (8.1%), Basic 6,355,604 (3.1%), Babylon 7,201,965 (2.6%).
- Stub hit rate: Air 69.88%, proxy-vue 85.84%, proxy-mobx 93.34%, octane-code-load 95.33%, validatorjs 96.38%; every other workload with probes is at 99.8% or more. octane-typescript hits 29,155,066 of 29,161,021.
- **Refills bound any keep rule:** 70,233 of 258,192 inserts, 0.0005% of 13.62 G named-load visits. Largest: validatorjs 23,902, Air 16,185, Babylon 11,932, octane-typescript 4,758 (5 GCs). A refill also counts conflict evictions, so it is an upper bound (M: [K] README). **No lever on T0's numbers (D); T1 stage S6 decides (R37:582).**
- **Air's misses are not flush misses.** Two counters are near each other: 4,194,950 stub-cache probe misses, and 4,196,945 megamorphic site misses (`ic.load.mega`, counted in the cold path, with the site). Only 66,437 loads were inserted, so 4,128,513 probe misses insert nothing. Dictionary receivers explain at most 272,194, so at least 3,856,319 are accessor, dictionary-holder or exotic cases that the counters do not split. The top site is `forEach@0`, 3,450,454 site misses (M); in Air, `forEach(thing, ...)` calls `thing.forEach(...)` with a class as `thing` (M: [SRC] `ARES-6/Air/arg.js:849-851`), a static method read on class constructors (G that these are the derived ones of 5.4).
- **proxy-vue.** 4 sites hold 910,420 of its 910,651 megamorphic load misses: `V@0`, `ne@0`, `Bt@0`, `Vt@1` (M). They read `__v_isRef`, `__v_raw`, `__v_isReadonly` (M via the round's read of [SRC] `proxy/vue-bundle.js`); the receivers are likely Vue Proxies (G). No dictionary visit (M).
- **Wide sites.** octane-typescript's 10 kept megamorphic sites (the top 10 loads and stores that the counters keep) are at slots 267-506 (M). A slot above 255 needs the Wide scale, and a Wide instruction misses to its cold path, which probes (M: `crates/ep9_vm/src/ic.rs` doc of `load_or_mega_len`). `ic.load.mega` 965,473 and `ic.store.mega` 1,803,044 on TS (M): about 0.96 M loads and 1.80 M stores take the cold-body probe (D). F8 does not list this case (M: R35:400).
- **R37 cites a stale rule.** R37:99 says H16 "already allows a keep across a minor GC" (H16:281). H16:282 reverses that row: the table is emptied at every collection, and a keep needs a minor-GC weak filter first (M: H16:134, :233, :282).

### 5.2 The accessor fast path

- A GETTER or PROTO_DICT_LOAD answer runs in the cold body after the fast path misses (M: `crates/ep9_vm/src/interp/slow/property.rs:347-353`); at megamorphic sites these cases do not enter the stub cache (M: `crates/ep9_vm/src/ic.rs:1620-1640`, `stub_insert` and `cold_case`).
- Cold-body answers, a lower bound = load misses - no-vector - miss-path visits (D): raytrace-private 153,773,236 (37.7% of its named loads; 20 getters in its source, the public twin has none, M: [SRC] grep), hash-map 32,399,463 (2.9%), OfflineAssembler 29,279,021 (14.7%), Air 7,206,897 (8.9%), mobx-startup 4,687,910 (7.6%), UniPoker 3,375,719 (1.65%). These 6 hold 230.7 M; all 35 workloads hold 236.6 M (D).
- **Their cost (M: `self.tsv`; the sum D).** Each answer also runs the handler's cold exit and `get_named` (M: `property.rs:332-353`). raytrace-private has only 222 miss-path visits, so nearly all of its `get_named` time is these answers:

| symbol | raytrace-private (33,749) | Air (1,561) | hash-map (17,074) | OfflineAssembler (13,580) |
|---|---|---|---|---|
| `slow::property::get_named` | 1.10% | 0.64% | 0.49% | 0.50% |
| `GetNamedProperty_cold`, `GetNamedPropertyStar_cold` | 0.71% | 0.96% | 0.30% | 0.52% |
| `ic::cold_load` | 0.47% | 0.45% | 0.30% | 0.32% |
| `accessor::call_getter` | 0.36% | 0.06% | 0.04% | 0.07% |
| **sum (samples)** | **2.63% (889)** | 2.11% (33, few) | 1.13% (193) | 1.41% (191) |

  On Air, hash-map and OfflineAssembler `get_named` also serves other misses, so the sum is an upper bound there. The getter's own JS call is not split out (G). A hot arm for these cases could give +0.22% on the list from the 4 workloads sized here if the whole sum goes, +0.11% halved (D from G). This is not a bound for the list: the same symbols on all 14 readable profiles give +0.32% (proxy-mobx 1.38%, 48 samples, few; proxy-vue 1.18%, 24, few; Basic 0.36%, 13, few), and mobx-startup (4.69 M answers) and UniPoker (3.38 M) have no readable profile, so they are open (D: [AF] `derived/levers.tsv`). No counter per kind (GETTER, SETTER, PROTO_DICT_LOAD) exists in this build (open).

### 5.3 The set cache

Store probes hit: FlightPlanner 23,041,349 at 99.99%, octane-typescript 11,353,077 at 99.93%, Sunspider 6,964,521 at 99.97%, Babylon 1,903,817 at 99.77%, OfflineAssembler 774,024 at 99.15%. The sixth workload that probes is Air: 0 of 36,828 hit, all at `LocalCalc@5` (M). **No T0 work on these numbers (D); T1 stage S6 decides.**

### 5.4 R36 S1: dictionary receivers by cause

Over 35 workloads, dictionary visits are 38,583,469 = 74.4% of 51,852,897 named miss-path visits (D).

| cause | visits | share | objects | main workloads (M) |
|---|---|---|---|---|
| set-proto | 15,424,943 | 40.0% | 57 | ML 10,626,818 (5 objects), FlightPlanner 2,460,526 (2), OfflineAssembler 1,939,787 (11), Air 272,194 (1) |
| add-limit | 11,845,187 | 30.7% | 932 | Box2D 6,391,098, mobx-startup, proxy-mobx, Babylon 202,435 (1) |
| attr | 6,763,140 | 17.5% | 90 | mobx-startup only |
| delete | 4,150,049 | 10.8% | 83,296 | proxy-mobx, mobx-startup |
| prevent-ext | 400,150 | 1.0% | 32 | proxy-mobx |
| elements, born, other | 0 | 0 | 0 | - |

- The dictionary share of each workload's miss path (D): Box2D 99.9%, OfflineAssembler 99.4%, FlightPlanner 99.1%, mobx-startup 97.6%, proxy-mobx 92.7%, Babylon 90.8%, ML 76.6%. 22 workloads have 0 (M), octane-typescript included.
- **set-proto here means derived class constructors (D).** ML, FlightPlanner, OfflineAssembler and Air have no `setPrototypeOf` or `__proto__` in their source and use `extends` 11, 10, 39 and 2 times (M: [SRC] grep). Class `extends` calls `object::set_proto(rt, ctor, ctor_parent)` (M: `crates/ep9_vm/src/interp/slow/runtime.rs:501`), and "Class constructors with `extends` go to dictionary mode (SetPrototypeOf with own properties)" (M: H17:124). Each process also makes 11 harness set-proto dictionary objects (M: 21 workloads show exactly 11 `to-dictionary set-proto`), and 22 workloads never visit one, so they do not matter for S1 (D).
- V8 keeps fast maps through a prototype change and through preventExtensions (M: R36:164). Those 2 causes are 41.0% of the dictionary visits (D).
- **Visible cost** (M: `self.tsv`): `own_get_with` + `dict_find` = ML 3.00% (1,049), proxy-mobx 2.25% (78), Babylon 0.90% (30, few), OfflineAssembler 0.55% (75), FlightPlanner 0.16% (12, few; R1). mobx-startup and Box2D: no usable profile. These symbols also serve non-dictionary lookups, and inlining hides part of the cost (G).

### 5.5 Seen here, not on R35's list

- **Store grow-adds** (a named store that must grow the object's out-of-line property cell): 8,017,714 in all (D). ML 3,275,203 = 30.8% of its 10,618,327 named stores; `set_named_miss` 2.82% (987) including callees, from cut stacks (M). The doxbee pair: 1.2 M each, 7.7% of 15.6 M stores. FlightPlanner: 350,837; its megamorphic store sites `Leg@9`, `@13`, `@19` miss 117,001 times each (M); the `Leg` constructor does 19 `this.` stores (M: [SRC] `RexBench/FlightPlanner/flight_planner.js:540-562`) and 10 classes derive from it (M: `:796-1133`); a derived constructor gets a fixed capacity of 8 (M: H17:145, "the capacity stays 8, for a derived constructor"), so derived-class slack is the likely cause (G). R26 L1 CTOR-FIT is the earlier work on this (M: R26).

## 6. The 11 workloads with no known cause, now

- **The bound.** Against d8 c4 (0a medians) the 11 hold **+14.35%** of the list; after the 12 no-Proxy moves, **+11.50%** (D). Against node in the part 5 run: +13.64% with the Proxy (R35 had +13.5% at m17-p7, M: R35:58), +10.35% without (D).
- 7 of the 11 moved without the Proxy: hash-map, proxy-mobx, FlightPlanner, ML, Sunspider, cdjs, Babylon. 4 did not: proxy-vue, Air, Basic, mobx-startup (M). 5 movers are outside the 11: ai-astar, delta-blue, OfflineAssembler, doxbee-async, UniPoker.

| workload | r (M) | no-Proxy move (M) | dictionary / miss-path visits (M) | cause now (shares of the samples in 4.1; counts in brackets) |
|---|---|---|---|---|
| hash-map | 0.676 | **+39.4%** | 0 / 1,956 | C1; then `record_pair_next::<76>` 5.54% (946), `TypeOf` 4.36% (744), key interning 4.88% (834) |
| ML | 0.840 | **+40.1%** | 10.63 M / 13.88 M, set-proto | C1, then S1 (set-proto; 3.00%, 1,049) and store grow-adds |
| Babylon | 0.827 | +12.6% | 0.20 M / 0.22 M, add-limit | C1, then spread (string f 5.2, property f 5.2) |
| Sunspider | 0.634 | +8.8% | 0 / 1.95 M | C1; number paths 9.54% (8,530: `numeric_op`, `BitwiseAnd_cold`, `binary`) |
| proxy-mobx | 0.614 | +5.6% | 5.92 M / 6.38 M (delete, add-limit) | property f 20.1: S1 (delete, add-limit) and generic get |
| FlightPlanner | 0.595 | +4.8% | 2.46 M / 2.48 M, set-proto | S1 (G); the timed part cannot be split (2.1) |
| cdjs | 0.726 | +4.7% | 0 / 594 | unknown: no usable profile; IC misses tiny |
| Air | 0.604 | +4.1% (not MOVED) | 0.27 M / 4.61 M | spread, from a 44% profile: `record_pair_next::<76>` 9.22% (144), `Wide` and scaled 7.69% (120), `LdaGlobal` 6.98% (109); 4.13 M stub-cache probe misses with no insert |
| proxy-vue | 0.705 | +2.9% (not MOVED) | 0 / 2.51 M | spread: property f 11.7 (`get_with_receiver` 4.91%, 100), Vue flag reads at 4 megamorphic sites, call f 4.2 |
| Basic | 0.539 VOID | +1.8% | 0 / 2,825 | spread: property f 15.6, string 6.2, collections 4.9, call 4.3 |
| mobx-startup | 0.579 | -0.1% | 10.74 M / 11.01 M (attr 6.76 M) | S1 (G): no usable profile |

If C1 gets back the whole move, Babylon goes from 0.827 to about 0.93 and ML to 1.18 against d8 (D).

**How much of each gap now has a named cause: c3 of R39 (M: R39:106; D: [AF] `derived/c3.tsv`).** gap = 1 - r, as a share of ep9's time. C1 part = the measured time cut of a MOVED workload. Named part = the self time of the named causes of sections 5 to 8: `own_get_with` and `dict_find` (S1), `record_pair_next::<76>`, `TypeOf`, `LdaGlobal`, the number ops, the Wide and scaled code, the Proxy symbols, `intern_slow`. c3 low counts half of the named part, c3 high all of it, each at most 100% (D from G).

| workload | gap | C1 part | named part (samples) | c3 | under 50%? |
|---|---|---|---|---|---|
| hash-map | 32.4% | 28.3% | 14.41% (2,460) | 100% | no |
| proxy-vue | 29.5% | 0.0% | 7.17% (146) | 12-24% | yes |
| proxy-mobx | 38.6% | 5.3% | 4.75% (165) | 20-26% | yes |
| Air | 39.6% | 0.0% | 24.34% (380) | 31-62% | open |
| FlightPlanner | 40.5% | 4.6% | 0.29% (21, few) | 12% | yes |
| ML | 16.0% | 28.6% | 5.19% (1,816) | 100% | no |
| Sunspider | 36.6% | 8.1% | 15.21% (13,600) | 43-64% | open |
| Basic | 46.1% | 0.0% | 0.75% (27, few) | 1-2% | yes |
| mobx-startup | 42.1% | 0.0% | - | - | not read |
| cdjs | 27.4% | 4.5% | - | 16% (C1 only) | not read |
| Babylon | 17.3% | 11.2% | 3.53% (118) | 75-85% | no |

- c3 is under 50% on 4 of the 9 readable workloads (proxy-vue, proxy-mobx, FlightPlanner, Basic), open on 2 (Air, Sunspider) and over it on 3 (hash-map, ML, Babylon). Basic has nearly no named cause: its gap is spread over property, string, collections and call (4.1).
- FlightPlanner's key check is left out, as it is load time. mobx-startup and cdjs have no readable profile, so only the C1 part is known. c3 high on Air rests on a 44% profile.

## 7. The R35 levers against the 0b data

S = the data supports the lever; W = it weakens it; N = 0b does not touch it. Sizes are the list gain (D from G cuts; [AF] `derived/levers.tsv`).

| R35 # | lever | 0b | evidence |
|---|---|---|---|
| 1, 2, 4, 7, 19, 40 | A1, A2, A8, A7, A4, A3 | N | The multi profile is weak (38% kept, 3,267 samples). 0a still has the lowest r here: multi 0.0835, first 0.088 (M) |
| 3 | C11 RX1-STEP5 | W | The RX0 engine on OfflineAssembler is 7.3-14.3% (992 to 1,936 samples; R35: about 30%). Halved (R35's G), the factor is x1.038-1.077, not x1.18: **+2.04% to +2.15%** (was +2.41%). regexp-octane and js-tokens were not profiled |
| 5 | E8 PRIVATE-NAME-IC | S | raytrace-private: the slow keyed path 32.1% (reads, 10,817) to 43.5% (with writes, 14,677) (M). Bound against c4: public twin / private = x1.699, **+1.57%** (D). R35 middle +1.20% stands |
| 6 | F14 COPYING-NURSERY | S | The isolate thread's own GC share: doxbee-promise 15.2% (2,761 of 18,199), doxbee-async 11.2% (744 of 6,672), OfflineAssembler 10.1% (1,274 of 12,601) (D: `gc-threads.tsv`). R35's "about 10%" is 10.0% and 8.4% of wall time on the pair (M: R34:111, R35:332), so this is the like-for-like number; the 25.8% / 17.9% / 16.4% of 4.1 also count the helper threads. Mark symbols are 16.6% of doxbee-promise (3,468, helpers included) (M). Its R37 trigger: 9.6 |
| 8, 17 | B1, B3 | N | The promise and async area is now visible: 23.5% (4,890) and 20.0% (1,446) on the pair (4.3), so area B has a target. But the stacks are cut, so the part of these 2 levers cannot be split: `promise_resolve_thenable_job_in` shows 0.19% inclusive (40, few) |
| 9 | **E1 NOELEM-SCOPED** | **S, strong** | MOVED 12: **+4.89%** on the list (the 12 movers: the measured harness part), +5.21% (all 34). R35 had +0.47% |
| 10 | C1 RX-LIT-SITE | W | `new_regexp` 4.55% inclusive (618) on OfflineAssembler (R35 base 18.5%): **at most +0.20%** |
| 11 | C10 RX-RESULT-INLINE | W / N | `result_array` 0.66% (89) on OfflineAssembler (M); js-tokens not profiled |
| 12, 20, 21, 28, 29, 34 | D levers | N | 0b has no JSON profile. TL-138 json-stringify-inspector is 0.406 (M: [A0]) |
| 13 | F7 STAR-LOOKAHEAD | S | Ldar/Star/Mov share ep9 / d8, d8 with `ShortStar` (Labels): ML 8.0/5.7, hash-map 7.3/5.0, Sunspider 6.5/4.2, proxy-vue 4.6/2.1 (27 d8 samples, few), and proxy-mobx, Babylon and OfflineAssembler (M; the d8 sum D). Halved where ep9 is above d8: **+0.53%** (7 workloads; the same with the weak profiles out, as none of them is above d8) |
| 14 | E10 PROXY-TRAP-FAST | W | The `ep9_vm::proxy` and `reflect` symbols are 0.88% (18, few) on proxy-vue and 0.12% (4, few) on proxy-mobx (M): too few samples to size the lever, but enough to say the cost is small (under 1.5% on both, D at 2 standard errors). With the generic get and the exotic symbols it is 6.6% (134) and 5.1% (176), the upper bound, so R35's x1.065 needs all of it. proxy-mobx's miss path is 92.7% dictionary, not Proxy |
| 15, 41 | C5, C6 | N | regexp-octane not profiled |
| 16, 25 | B6, B4 | S (indirect) | doxbee pair: `alloc_slow` 17.8% (3,701) / 21.9% (1,589) inclusive; `new_slot_object` 1.50% (313) self (M). `rec_get` reads the 2-cell records that B4 and B6 make 1 cell (4.3; G that this is its cost) |
| 18 | B2 PROMISE-RESOLVE-FAST | S, weak | `Cx::promise_resolve` is at least 3.16% (658) inclusive on doxbee-promise and 0.75% (54) on doxbee-async, from cut stacks (M). R35's x1.087 would need about 8% |
| 22, 30 | F2, F3 | S, weak | `sweep_page_with` self, all threads: doxbee pair 6.29% (1,310) / 6.38% (462), OfflineAssembler 8.77% (1,191), proxy-mobx 3.54% (123), Air 3.46% (54) (M). Most of it is on the sweeper thread, which the score does not wait for (G). On the isolate thread it is 1.0% (184 of 18,199), 0.9% (63 of 6,672) and, on OfflineAssembler, 2.2% (279 of 12,601) (D: `gc-threads.tsv`) |
| 23 | C2 RX-PROTO-FUSE | S | OfflineAssembler `flags_of` + `proto_value` 3.56% (483) (M) |
| 24 | F10 | S, weak | `new_function` 1.55% (324) on doxbee-promise (M) |
| 26 | **F1 PAGE-POOL-GROW** | **S, strong** | decommit 5.0% (1,040) / 5.9% (428) inclusive, kernel time under `alloc_slow` 15.2% (3,174) / 18.6% (1,346) (4.3): **+0.33%** (decommit only) to **+1.50%** (both, all of it) |
| 27 | F6 ALLOC-NO-PREFILL | W | `memset` 0.11% (22, few) / 0.18% (13, few) self, `fill_tlab` not seen (M). Few samples, but the bound is small: under 0.3% on both (D, 2 standard errors). The page must be touched anyway, so no prefill does not remove the kernel time of a first touch (D) |
| 31 | E11 HASH-IN-CELL | S, weak | `ordered_table` and string hash symbols 5.25% (107) on proxy-vue (M) |
| 32 | F8 SCALED-HANDLERS | S | `Wide`, `ExtraWide` and `interp::scaled` self: Air 7.69% (120, 44% profile), OfflineAssembler 2.56% (347), Babylon 1.44% (48, few), Sunspider 0.51% (456) (M): +0.19% halved (+0.08% with Air out). R35's +0.20% comes from crypto and js-tokens, not profiled here, so the 2 parts add to about +0.39% (D from G; R35's 2 unnamed rows may overlap by 0.03). octane-typescript has Wide megamorphic sites too (5.1) |
| 33 | E3 KEYED-HOLE-OOB | S (indirect) | hash-map hole reads sit under C1; size it again after E1 |
| 35 | B8 GENERATOR-OPS-HOT | S | `resume_generator` 2.95% + `run_resumed` 1.71% (338 together) on doxbee-async (M) |
| 36 | E4 ARRAY-ITER-FAST | W | the `array` area is at most 1.4% everywhere (M) |
| 37, 38 | F9, F15 | N / S, weak | the gc shares above |
| 39 | C3 RX-STRING-DIRECT | S | OfflineAssembler `match_` + `builtin_match` 4.21% (572) (M) |
| 42 | E9 KEYED-NAME-IC | S, weak | `intern_slow` hash-map 3.10% (529), doxbee-async 1.85% (134), ML 1.65% (576), Sunspider 0.94% (841): +0.13% halved. Part may be the C1 walk (G) |

## 8. New levers that no R35 row names

| ID | lever | evidence | gain (list) | size, class |
|---|---|---|---|---|
| N0B-1 | **S1 DICT-CAUSE**: keep a fast shape through set-proto on a constructor first, then add-limit, attr, delete | 15.4 M set-proto visits (ML, FlightPlanner, OfflineAssembler, Air); mobx-startup 10.74 M; proxy-mobx 5.92 M (M) | +0.10% (halved) to +0.20% (all) of the visible lookup self time (ML 1,049 samples, proxy-mobx 78, OfflineAssembler 75, Babylon 30, few) (D); mobx-startup and Box2D have no profile, so more is open (G) | M-L. It changes the H17 row "Dictionary mode (OM-10)" and the rule at `ic.rs:83`, so it needs its own ADR change (M: R36:166) |
| N0B-2 | **REJECTED-PRUNE**: `prune_rejected` walks the whole rejected list at the end of every checkpoint (M: `crates/ep9_vm/src/abi/jobs.rs:269`, `:696-709`); `Cx::rec_get` is defined in that file (M: `jobs.rs:93`) | `rec_get` self 13.44% (2,800) / 4.54% (329) on the doxbee pair (M), the largest part of the promise job code (4.3). G that this walk is the cause; the other candidate is cache misses on the 2-cell records (B4, B6). The CLI takes the list at the end of the run (M: `crates/ep9_cli/src/run.rs:187`); an earlier drain in the JetStream host was not read | at most +0.56% (D bound) | S, class E. First count the list length per checkpoint: a short list kills this lever and points to B4 and B6 |
| N0B-3 | **RECORD-PAIR-STRICT**: give `TestEqualStrict` a no-change test like `TestEqual`'s (M: `interp/dsl.rs:416-427`) | `record_pair_next::<76>`: Air 9.22% (144, 44% profile), hash-map 5.54% (946), proxy-vue 2.85% (58), Babylon 1.05% (35, few) (M) | +0.30% (halved); +0.16% with Air out (D from G); jit build (the profiled build, M) | S-M, class C (a fast handler changes) |
| N0B-4 | **TYPEOF-HOT**: a fast arm for `TypeOf` (it is always cold, M: `interp/ops.rs:1404`) | hash-map 4.36% (744), proxy-vue 1.03% (21, few) (M) | +0.08% (halved) | S, class C |
| N0B-5 | **GLOBAL-LOAD-HIT**: a cheaper `LdaGlobal` hit path | Air 6.98% (109, 44% profile), Sunspider 3.17% (2,833), raytrace-private 1.54% (519), proxy-vue 1.37% (28, few) (M); misses at most 0.20% (4.4) | +0.23% (halved); +0.13% with Air out | S-M, class C; first read why the hit costs (G) |
| N0B-6 | **NUMERIC-COLD**: hot arms for the number ops that reach `numeric_op` | Sunspider 9.54% (8,530) (M) | +0.15% (halved) | M, class C; first a census of which ops |
| N0B-7 | **OBJ-KEY-SET**: a hash set for the duplicate-key check of object literals (`expr.rs:549`, `:695`) | `slice_contains` 84.5% inclusive (6,190 of 7,328) on FlightPlanner (M); that the key check is the caller is G (4.3) | 0 on the score (D: load time); about 5.3 s of CPU per FlightPlanner process (D: 5,297 `memcmp` samples; the compile comes first, so the cut tail does not hold more of it, G) and any large literal at start-up | S, front end; no handler |

## 9. The new lever order, and what waited on the 0b note

### 9.1 The order (decided by the agent team; R37 RM-7 and R37-LEVER-READ hold)

- **Step 1** A1 EVAL-LAZY: unchanged (+8.94%, lane L1 seat A + B).
- **New step, before step 5: E1 NOELEM-SCOPED (= R36 C1).** The measured harness part is +4.89% (D from M), the largest lever after A1. Lane L1 seat B, class E with its own read (0 changed handlers, R36:138); class C in the GUARD form if `grow_in_place`'s handler bytes change. Its read prints each of the 12 movers against the no-Proxy medians. It answers the "harness effect" line of R36:143 too.
- **Step 2** C11 RX1-STEP5 and the RX switch: unchanged in place; resized to +2.04..+2.15% (D from G).
- **Step 5** E8 PRIVATE-NAME-IC: unchanged in place (R35 +1.20%; bound +1.57% against c4, D).
- **Step 6, class E sets** (each set with its own amend row, R37 5.5):
  - L1 seat B, batch 1: B1, B2, D2, and N0B-2 after its count (a walk count in `prune_rejected`). Batch 2: D1 (as the 0a JSON cells size it), E3 (after E1, sized again), A7 (after A1: R35 sizes it after A1, M: R35:375).
  - L8, after the RX switch: F1 first (+0.33..+1.50%, the strongest heap support), then F2, F3. F6 gets no slot (W; it was on no R37 step list).
  - L9, after the RX switch: C3, C6.
  - E1 is no longer in step 6 (R37:377).
- **The class C queue** (GUARD form; at most 1 class C head in flight, M: DL R37-LEVER-READ (c); the class C slot goes to lane L3 first, M: R37:579). Order by size; the second size leaves out the weak profiles (Air, multi, FlightPlanner) (D from G):

| # | lever | halved | without the weak profiles | note |
|---|---|---|---|---|
| 1 | F7 | +0.53% | +0.53% | 7 workloads |
| 2 | F8 | +0.39% | +0.28% | 0b part +0.19% / +0.08%, plus R35's +0.20% (crypto, js-tokens, not profiled) |
| 3 | N0B-3 | +0.30% | +0.16% | |
| 4 | N0B-5 | +0.23% | +0.13% | |
| 5 | N0B-6 | +0.15% | +0.15% | after its census |
| 6 | N0B-4 | +0.08% | +0.08% | |

  F7 then F8 is R37's order (R37:579). The places of N0B-3, N0B-5 and N0B-6 rest on Air's cut profile: take one full Air profile before the N0B-3 head starts; with Air out, N0B-6 goes before N0B-5.
- **M-size levers**, after this note (R37:580): supported first, then R35's order, then the weakened ones: B6 (S, indirect), N0B-1 S1 (needs its ADR row first), C5, B3, C10, E10 (W), R35 C1 RX-LIT-SITE (W, at most +0.20%). The others of R35 ranks 10-18 have a place already: D1 and B2 in step 6 (since R37:377), F7 in the class C queue.
- **Off the score:** N0B-7, at any slot of the front end; it changes no handler and no bytecode (G).

### 9.2 R37 section 9 (M: R37:579-582)

| trigger | the 0b answer |
|---|---|
| F7, F8 and "the handler work that the 0b note names" | Named: N0B-3, N0B-4, N0B-5, N0B-6. Order with F7 and F8: the class C queue of 9.1 |
| the M-size levers of R35 ranks 10-18 | Ranked in 9.1: B6, N0B-1, C5, B3, C10, E10, R35 C1 RX-LIT-SITE |
| copying nursery (F14): the GC share stays near 10% after F5, F1, F2, F3, F6, S2b | Not met yet: those levers have not run. Today the isolate thread's own GC share is 15.2% / 11.2% (doxbee pair) and 10.1% (OfflineAssembler) (D); splay was not profiled. The trigger text needs 2 changes: 9.6 rows 5 and 6 |
| megamorphic keep rule, accessor fast path, set cache: decide at T1 stage S6 | Unchanged: T1 stage S6 decides. This note gives it the numbers. Keep rule: at most 70,233 refills in 35 runs. Set cache: 99.15-99.99% hits on 5 workloads, 0 of 36,828 on Air. Accessor path: 236.6 M cold-body answers in 35 workloads; 2.63% self (889 samples) on raytrace-private, at most 1.13-2.11% on 3 more; +0.22% on the list from these 4 workloads, +0.32% from all 14 readable profiles; mobx-startup and UniPoker are open (5.2) |

### 9.3 R39 (M: R39:98-118, :228)

- **REOPEN-BC: NOT READ as written.** It asks for dispatch counts c1 (prefixed) and c2 (Ldar and Star); this round took time shares only (M: [K] README item 7). As time shares (D): prefixed is at least 5.0% in 1 of the 9 readable no-cause workloads (Air 5.1%, 80 samples, a 44% profile); Ldar/Star/Mov is at most 8.0% (ML), far under 25%. c3 is read (section 6): under 50% on 4 workloads, open on 2. The rule needs 4 workloads that meet both parts; with time shares in place of counts, only Air can. So it would not fire if counts were equal to time shares (G). A count run reads it as written.
- **The promise question** ("the 3 host-frame calls per reaction, or the 16 cells?"): on doxbee-promise, gc and kernel page work hold 47.6% of the self time (9,922), the job code of `abi/jobs.rs` 21.2% (4,411), of it `rec_get`, a read of a record cell, 13.4%, allocation helpers more, and the calls at most 4.1% (the call area 3.6%, 748, plus `Cx::call` 0.5%, 103) (M, D). This points to the cells, not the calls (G: stacks are cut).

### 9.4 R40 item W1-2 (M: R40:104)

For each of the 34 rows, by r from the worst: the share of ep9's CPU samples in % (D: [AF] `derived/t1-reach.tsv`; the count behind a share is share x samples). T1 can reach the first 3 columns at most.
- handlers = the bytecode handlers, their cold bodies and the handler tails of `interp::dsl`, `ops`, `scaled` and `run`. IC = the IC, get, set, shape and dictionary helpers behind them, object creation left out. An inline IC does not remove all of this (generic gets, the private-name path), so it is an upper bound. call = the call and frame helpers.
- built-ins = strings, numbers, arrays, collections, the promise code, Proxy, JSON and the other runtime code. memory = GC on all threads, allocation, object creation and kernel time.
- The 0b word, by handlers + IC + call: Y at 70% or more, P from 30% to 70%, N under 30% (limits G). R40's cell of the 9 faster rows is from its section 4.2.

| workload | samples (kept, if cut) | handlers | IC | call | built-ins | memory | compile / RegExp | libc + rest | R40 T1 cell | 0b word |
|---|---|---|---|---|---|---|---|---|---|---|
| multi-inspector-code-load | 3,267 (38%) | 0.0 | 0.0 | 0.0 | 1.7 | 62.1 | 16.3 / 0.0 | 19.9 | N | N (confirmed) |
| first-inspector-code-load | - | - | - | - | - | - | - | - | N | no 0b read |
| doxbee-promise | 20,841 | 8.0 | 6.0 | 0.8 | 30.3 | 54.0 | 0.0 / 0.0 | 0.9 | N | N (confirmed) |
| octane-code-load | - | - | - | - | - | - | - | - | N | no 0b read. R34, Mac: the eval compile 84.4% of the isolate wall time (M: R34:108) |
| regexp-octane | - | - | - | - | - | - | - | - | N | no 0b read. R34, Mac: RegExp 44.6% + match objects 12.3% (M: R34:109) |
| doxbee-async | 7,243 | 11.8 | 7.7 | 0.1 | 29.6 | 49.7 | 0.0 / 0.0 | 1.0 | only with W1-16 | N without W1-16 |
| json-stringify-inspector | - | - | - | - | - | - | - | - | N | no 0b read |
| OfflineAssembler | 13,580 | 25.2 | 6.7 | 4.4 | 11.7 | 18.1 | 0.2 / 32.0 | 1.7 | N | **P** (R40: N) |
| validatorjs | - | - | - | - | - | - | - | - | N | no 0b read |
| js-tokens | - | - | - | - | - | - | - | - | N | no 0b read |
| Basic | 3,584 | 42.9 | 12.8 | 6.4 | 26.9 | 8.8 | 0.2 / 0.3 | 1.8 | Y | **P** (R40: Y) |
| ai-astar | - | - | - | - | - | - | - | - | Y | no 0b read. R34, Mac: T0 handlers 22.4% (M: R34:37), before the levers that changed this row |
| mobx-startup | 125 | - | - | - | - | - | - | - | P | not readable |
| FlightPlanner | 7,328 | 1.4 | 0.6 | 0.1 | 1.5 | 6.0 | 16.5 / 0.9 | 72.9 | Y | open: the samples are load-time compile; the timed part cannot be split |
| Air | 1,561 (44%) | 51.6 | 17.6 | 7.1 | 8.3 | 12.4 | 2.7 / 0.0 | 0.3 | Y | Y (confirmed) |
| proxy-mobx | 3,471 | 47.2 | 20.5 | 5.5 | 15.5 | 10.2 | 0.4 / 0.0 | 0.6 | P | **Y** (R40: P) |
| Sunspider | 89,436 | 61.0 | 9.2 | 2.3 | 19.3 | 5.4 | 0.1 / 0.8 | 1.8 | Y | Y (confirmed) |
| raytrace-private-class-fields | 33,749 | 52.0 | 36.4 | 5.6 | 2.1 | 3.7 | 0.0 / 0.0 | 0.2 | Y | Y (confirmed) |
| UniPoker | - | - | - | - | - | - | - | - | Y | no 0b read |
| hash-map | 17,074 | 65.5 | 14.6 | 0.7 | 12.9 | 5.2 | 0.0 / 0.0 | 1.1 | Y | Y (confirmed) |
| proxy-vue | 2,037 | 50.7 | 16.6 | 8.0 | 17.4 | 5.7 | 0.9 / 0.0 | 0.7 | P | **Y** (R40: P) |
| cdjs | 647 | - | - | - | - | - | - | - | Y | not readable |
| json-parse-inspector | - | - | - | - | - | - | - | - | N | no 0b read |
| Babylon | 3,342 | 73.5 | 7.8 | 1.7 | 8.6 | 6.2 | 0.3 / 0.5 | 1.3 | Y | Y (confirmed) |
| ML | 34,959 | 62.1 | 17.8 | 2.7 | 12.2 | 3.4 | 0.4 / 0.0 | 1.4 | Y | Y (confirmed) |
| Box2D | - | - | - | - | - | - | - | - | Y | no 0b read |
| delta-blue | - | - | - | - | - | - | - | - | Y | no 0b read |
| splay | - | - | - | - | - | - | - | - | Y | no 0b read. R34, Mac, old head: 73% T0 (M: R34:36) |
| raytrace-public-class-fields | - | - | - | - | - | - | - | - | Y | no 0b read |
| earley-boyer | - | - | - | - | - | - | - | - | Y | no 0b read |
| raytrace | - | - | - | - | - | - | - | - | Y | no 0b read |
| crypto | - | - | - | - | - | - | - | - | Y | no 0b read. R34, Mac, old head: 99.6% T0 (M: R34:36) |
| richards | - | - | - | - | - | - | - | - | Y | no 0b read |
| navier-stokes | - | - | - | - | - | - | - | - | Y | no 0b read |

- **Coverage: 13 of 34 rows have a number, multi and Air from cut profiles; FlightPlanner is open, mobx-startup and cdjs are not readable, and 18 rows have no 0b profile.** So W1-2 is not complete. The rest needs one more untimed run of part 1 of the kit, with the 18 rows plus Air, mobx-startup, cdjs and FlightPlanner (run 2 took 4 minutes for 16 + 16 profiles, M), and a fix for the cut tail first. R40's T1 share report (item W1-10) can fill the same cells.
- The kept R40 cells: multi, doxbee-promise and doxbee-async (N), Air, Sunspider, raytrace-private, hash-map, Babylon and ML (Y). The words that differ: Basic P, not Y (built-ins 26.9%); proxy-mobx and proxy-vue Y, not P, but with generic Proxy gets in the IC column; OfflineAssembler P, not N (handlers 25.2%). On raytrace-private most of the 36.4% in the IC column is the slow private-field path (4.3): E8 removes it, not T1.
- The cells of R40 section 4.3 are not edited here.

### 9.5 Open questions answered

- R35 Q5 (profiles of the 12, the 4 V8 areas): answered for 10 of 12 (4.1, 4.4); mobx-startup and cdjs are not readable. Q6 (new profiles of the doxbee pair, OfflineAssembler, multi): answered in self time; the inclusive R34 compare is not possible (4.5). Q8 (page-fault zero fill against `fill_tlab`): kernel time under `alloc_slow` 15.2% and 18.6% on the doxbee pair, `fill_tlab` not seen (4.3); the GC split and promoted bytes wait for F5. Q3 (kAuto against kExplicit): not answered.
- R36 open question 1 (does the no-Proxy run move a workload?): yes, 12. Question 2 (a cause table at 0.614): section 4 gives one against d8 13.8. Question 5 (S1 by cause): section 5.4. Question 6 (does GC still matter on doxbee-promise?): yes: 25.8% of all samples with the helper threads (d8: 9.0%), 15.2% of the isolate thread.

### 9.6 What this note changes in R35, R36 and R37, and why

The change is in this note and row R41-0B-NOTE; the files of R35, R36 and R37 are not edited.

| # | old text (M) | now | why |
|---|---|---|---|
| 1 | R37:377: E1 is in step 6, +0.47% (R35:377) | its own step before step 5 | the no-Proxy run moved 12 workloads, +4.89% (3.4) |
| 2 | R36:143: C1 gives 1.008-1.010x, from ai-astar alone | +4.89% is the harness part over 12 workloads; ai-astar alone x1.0092 | measured (3.2). The R36:138 rule "stop if no workload moves" is met the other way: C1 goes ahead |
| 3 | R37:579: the order F7, F8, then what 0b names | kept; the named levers go behind F8 by size | 9.1 |
| 4 | R37:580: the M-size levers wait for a rank | ranked in 9.1 | sections 4, 5, 7 |
| 5 | R37:581 (F14): "after F5, F1, F2, F3, F6 and S2b"; R37:381: F5 "before F6, F9" | F6 is taken out of both: F14 waits for F5, F1, F2, F3 and S2b; F5 stays before F9 | F6 has no slot (section 7, rank 27), so with F6 in the text the trigger could never be met |
| 6 | R37:581: "the GC share stays near 10%" | read it as the GC share of the isolate thread | R35's 10% is wall time (R34:111); a share of all samples also counts the helper threads (25.8% against 15.2% on doxbee-promise) |
| 7 | R37:582: keep rule, accessor path, set cache "decide at T1 stage S6" | **not changed**: T1 stage S6 decides, with the numbers of 5.1 to 5.3 | this note is a T0 read |
| 8 | R37:99: H16 "already allows a keep across a minor GC" | stale: H16:282 reverses H16:281 | 5.1 |
| 9 | R35:348: RX0 holds 30% of OfflineAssembler; C11 +2.41% | 7.3-14.3%; C11 +2.04% to +2.15% | 4.5 |
| 10 | R35:476: the 4 V8 areas are the "likely cost centers" of the no-cause 11 | mostly not: property access is | 4.4 |
| 11 | R35 sizes of C1 RX-LIT-SITE (+0.47%, not R36 C1) and E10 (+0.40%) | C1 RX-LIT-SITE at most +0.20%; E10 weakened, no new size | section 7 |

Also: R40:114 lists E1 in its E-set. E1 now has its own step, so that list is stale; R40 is not edited here.

## 10. Limits

- One run of profiles per workload (two where both runs are full), 4 of the 14 readable ones with a cut tail (Air, multi, FlightPlanner, Sunspider; 2.1), one counter run, 3 reps in part 5. No timed result here; every lever gain is D from a G cut (half or all of a self share).
- cpu-clock at 999 Hz: shares are time, kernel time has no symbol, d8 kernel time is not split. Stacks are cut, so inclusive shares are lower bounds. The end of some ep9 profiles is lost; the cause was not found (2.1).
- The area groups are name rules, with one re-sort of the `Cx` methods by file and one of the d8 names that the rules miss (Labels); with LTO a handler holds its inlined helpers. Cross-engine area compares are rough.
- f assumes CPU time follows scored time (G); it is weaker on Air, multi, FlightPlanner, Sunspider and the doxbee pair (2.2).
- r is from 0a at c907d14a, 184 commits before the profiles. d8's no-Proxy move is taken as 0 (G).
- Not profiled in 0b: 18 of the 34 list workloads, among them regexp-octane, js-tokens, the JSON workloads and first-inspector-code-load.

## 11. Checks

- Every number of sections 2-8 was computed again from the copies in [AF] by `derive.mjs`, or read in the named copy. Code cites were read at fa31a818 in this round, except those marked "M via the round" (read by the 0b readers, not again).
- Corrections made against the round's working notes before the critic: the 12-workload area order is not the same as the 14-workload order (4.2); OfflineAssembler `sweep_page_with` is 8.77% self, not 6.8% (6.84% is the sweeper thread share); Air's misses with no insert are 4,128,513 against load inserts (not 4.09 M against all inserts); hash-map R1 (17,074 samples) gives a profile read where the R2 copy (903) did not.
- Not checked again: the claim marked "M via the round" (the Vue flag names of 5.1).
- A critic read the note against the run files (19 wrong or missing facts, 19 wording items, 6 others). Each was checked against the files before the fix. The large ones: the promise job code was filed as vm-other (now re-sorted); the lost samples are the tail, not random; +4.89% is the harness part, not a ceiling; the accessor answers cost 2.63% on raytrace-private, not under 1%; sample counts, c3 of R39, the 34-row table of R40 W1-2 and section 9.6 were added. The queue place of F8 changed from last to 2nd.
- A second reader checked the fixed note against the run files and found 5 more faults, each counted again before the fix: d8's `ShortStar` handler was not counted as a Star (F7 +0.65% is now +0.53%, and the t0-other, move and promise-async rows of 4.2 moved); object creation is 43% and 32% of the doxbee property area, not most of it; the promise and async area is not all job code; the accessor gain is not a bound; summary item 4 had no marks. While fixing the first one, the other d8 names that the kit's rules miss were moved too: the number f of ML is 1.5, not 3.3. No place in the lever order changed.
