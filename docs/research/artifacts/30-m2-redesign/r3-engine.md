# r3-engine: the engine path to clear item 3 (TS against node --jitless, linux-x64)

## Run context

| Item | Value |
|---|---|
| Date | 2026-11-30 (project start 2026-10-20; M2 month 7 report 2026-11-11) |
| Role | Research file 3 of the M2 redesign round (OL M6-ORCH-1944). Read only. 0 builds, 0 boxes, 0 network |
| Trees | origin/m2/m16 = 7a1b72cc (DL rows by line at this head). Base code 7e29f284 (`m2m15/base`). CODE_HEAD 294e55eb (arm switch, arms 0 / P / S). MH_DRAFT 527728ad (the merge-head draft; never built on a box: read-1.txt:2) |
| Box data | Only `kit-r3/reads/read-1.txt` (R1 below) and `kit-r3/reads/null-ledger-read-1.tsv` |
| Compute | `python3 -I`, stdlib only (scripts in the session scratchpad: attr.py, proj.py) |
| Marks | **M** = measured (file:line or command). **D** = derived (the math is shown). **G** = guess. **E** = outside fact (source named) |

Short forms: R1 = read-1.txt of SET-16. DL:n = line n of docs/decisions-log.md at 7a1b72cc. R21..R29 = docs/research/21..29. TD-4 = the x86 cycle read on m13-p1 (one Cloudflare EPYC 9684X box). CF = the Cloudflare gate boxes of m13-p1. pt = 100 x a ratio difference. Ratio for the gate = node --jitless time / ep9 time (above 1.000 = ep9 faster). Ratio for the A/B = t(arm) / t(arm 0) (below 1.000 = the arm is faster).

---

## 0. Verdict

```
 THE NEED (4 low ends; pass >= 1.000; "margin" here = >= 1.010)
   on the CF boxes (M, m13-p1)          jit 0.983 / 0.985      jitless 0.993 / 0.996
   on ep9-x64 (est., D on G)            jit ~0.958 / 0.960     jitless ~0.967 / 0.970   <- the new gate host is a 9V45;
                                                                                          9V45 legs read ~2.5 pt under CF
 WHAT SET-16 HOLDS (M, R1)
   S / 0   TS jit 0.9391  jitless 0.9417      = x1.065 / x1.062
   P / 0   TS jit 0.9632  jitless 0.9651      = x1.038 / x1.036   (CTOR-FIT, SHAPE-CACHE, SRC-HASH)
   S / P   TS jit 0.9763  jitless 0.9759      = x1.024 / x1.025   (CHARCODE, TO-BOOL)

 THE 2 STRONG GUARD CELLS: BOTH COME FROM S / P (CHARCODE + TO-BOOL), NOT FROM P (D on M)
   t0-branchy jitless   S/0 1.0100 = P/0 1.0011 x S/P 1.0089    -> TO-BOOL only (D, by code: no call in the loop)
   raytrace jit         S/0 1.0127 = P/0 1.0017 x S/P 1.0110    -> CHARCODE or TO-BOOL (not split by the read)
   the SAME binaries in SET-15 read 2: t0-branchy jitless 1.0032, raytrace jit 0.9992 (M) -> the effect moves
   +0.68 and +1.35 pt from session to session

 THE CODE CAUSE (D, by code at 294e55eb)
   arm S runs code that the merge head does not ship: 6 "side" handler copies (TO-BOOL) and an
   out-of-line arm hop on every 1-argument host method call (CHARCODE). The fix: the seam goes after
   the member's own trigger test, and no hot handler gets new bytes on a path that the member does not take.

 RANK (engine lens; details in §4)
   E0  read HOST-TIE (running now)            0 days      sets the real need on ep9-x64       DO FIRST
   E1  S' = the 2 fixes, new set read          1.5-2.5 d   x1.055-1.065 A/B (G on M)           clears CF lows with margin
   E2  P-only set (no code change)             0.5 d       x1.036-1.038 A/B (M)                fallback; thin on jit
   E3  K set (MEGA-LEAN + NL-1 + LIST-FIT)     ~4 d        x1.015 center (G)                   needed only if ep9-x64 reads low
   E4  NL-2 named-load redesign                5-10 d      bound x1.018-1.032 (D on M)         product call (G8)
   E6  BOLT layout (a build step)              2-3 d       x1.00-1.03 (G)                      not an A/B code lever
   H   EPYC 7763 gate host (owner)             0 engine    7763 legs +5.5 pt over CF (D on M)  not engine
```

1. **The engine already holds a gain large enough for the CF lows (M, D on G).** SET-16 S read x1.062-1.065 (R1:43, :45). At the R27 planning transfer t (0.626 jit, 0.662 jitless) the 4 CF low ends go to 1.022-1.036 (D, §4.1). Even P alone gives 1.006-1.020 (D).
2. **The new gate host can eat that margin (D on G).** On GitHub legs, the EPYC 9V45 (the CPU of ep9-x64) read TS 2.1-3.0 pt under the CF boxes at m11-p3 and m12-p1 (M: month-11 report :131, month-12 report :148; D: factor 0.975 jit, 0.974 jitless). With that factor, S as read gives jit 0.997-1.020 on ep9-x64 (t 0.626-1.0). HOST-TIE (OL M6-ORCH-1941, session 2 running) gives the real value. It is the first input of the engine plan.
3. **Both STRONG cells sit in S / P (D on M).** P / 0 is at most 1.0031 on all 14 guard cells (R1:196-211). So CTOR-FIT, SHAPE-CACHE and SRC-HASH do not cause a guard fail in this read.
4. **The guard cells measured a harness form (D, by code).** Arm S swaps 6 dispatch-table entries for side copies (`ops.rs:3474-3500`, `dsl.rs:1692`) and takes `char_code_arm_out` on every cold 1-argument host call (`slow/call.rs:1292-1321`, `:1565`). MH_DRAFT deletes the side copies, but it keeps the extra hop for other host functions (`527728ad slow/call.rs:1297-1299`, `:1609-1610`).
5. **The fix is small (G).** TO-BOOL: run the cell test in the cold body, so the fast handler bytes stay the base bytes. CHARCODE: test "is this charCodeAt" after the host test, where the host pointer is already in a register. Est. 1.5-2.5 agent-days with tests, then one new set read (E1).
6. **The levers after S are small (G).** MEGA-LEAN x1.008, NL-1 x1.005, LIST-FIT x1.0015 at center (R29 §4.1). The one large area left is the named load (34.3% of TS cycles, TD-4), and the large form of that work needs a product call (E4).
7. **The gate host is the largest single factor (D on M).** TS on x86 spreads over about 9-10 pt by CPU model at the same code: 9V45 0.945-0.952, CF 0.968-0.988, EPYC 7763 1.020-1.041 (one-run GitHub legs; month-11 and month-12 reports). No interpreter lever left in the list is that large.

---

## 1. The TS gap against node --jitless on linux-x64: the profile facts

### 1.1 The need series (M; month reports; DL M13-END-PATHB at DL:6543)

```
 TS vs node --jitless, CF Path B, 2 boxes (median; low end where read)       need at the worst low end
 m9-p5   jit 0.902 / 0.914     jitless 0.888 / 0.893                          jit x1.11, jitless x1.15   (R21 §1)
 m10-p5  jit 0.882 / 0.885     jitless 0.942 / 0.942                                                    (R22 §1)
 m11-p3  jit 0.970 / 0.974     jitless 0.972 / 0.980                                                    (R23 §0)
 m12-p1  jit 0.968 / 0.980     jitless 0.985 / 0.988                          jit x1.042, jitless x1.022 (R27 §1.1)
 m13-p1  jit 0.986 / 0.993     jitless 1.003 / 1.000      <- the last gate read (11-26)
         lows 0.983 / 0.985          lows 0.993 / 0.996                       jit x1.0173, jitless x1.0070
 m14-m16 no merge, so no gate read (M: month-14, -15 reports; DL:6938)
```

- M: the levers that moved the cells: month 11 LDAR-ELIDE x1.043, STAR-DST x1.0126, the alignment rule (R23 §0); month 13 GC-BUDGET x1.0223 jitless / x1.0260 jit (R27 §1.2). Month 12: 0 merged (WIDE-SET x1.023 GUARD-FAIL on t0-loop jit 1.0155; R24 §0).
- D: transfer A/B to gate. LDAR-ELIDE 0.78 (R23 §0 item 3). GC-BUDGET 0.626 jit, 0.662 jitless (R27 §1.1). A planning number only (rule 101 NOT RESOLVED).

### 1.2 The host factor (M: one GitHub run per leg; D: factor = leg / CF median mean)

| Code | CF jit / jitless (2-box mean) | EPYC 9V45 (ep9-x64 CPU) | EPYC 7763 | Source |
|---|---|---|---|---|
| m10-p5 | 0.8835 / 0.942 | 0.865 / 0.876 (Linux l2) | 0.887 / 0.917 (Windows w1) | R22 §2.5 |
| m11-p3 | 0.972 / 0.976 | 0.952 / 0.952 (l3) | 1.020 / 1.037 (l1) | month-11 report :129, :131 |
| m12-p1 | 0.974 / 0.9865 | 0.945 / 0.959 (l2) | 1.033 / 1.041 (l3) | month-12 report :148, :149 |

```
 factor to CF (D, mean of m11 and m12)     9V45  jit 0.975  jitless 0.974      7763  jit 1.055  jitless 1.059
 est. ep9-x64 lows at m13-p1 (D on G)      jit 0.958 / 0.960   jitless 0.967 / 0.970
```

- G: GitHub runners are shared and read once per leg. ep9-x64 is a dedicated 32-vCPU VM. The factor can be smaller there. HOST-TIE (2 Path B sessions on `m15-p0` = the m13-p1 engine code + SIMD-DISPATCH) measures it. Session 1 ended VALID (OL M6-ORCH-1941, M); it is not read yet.
- M: ep9-x64 has no vPMU (R1:17, :21: "perf stat does not count cycles and instructions here"). So no cycle profile exists on the gate CPU (Zen 5). Every share below is from Zen 4 (TD-3, TD-4).

### 1.3 Where the TS cycles go (TD-4 on m13-p1, Zen 4, e-jitless; M unless marked)

```
 share of ep9 TS jitless cycles (20.985 G)        1 char = 1%
 named load (GetNamedPropertyStar + GetNamed..)  |██████████████████████████████████  34.32%  7.202 G  node 6.822 G -> gap +0.380 G
 calls (CallProperty0/1/2 + CallAnyReceiver)     |███████████▌                        11.51%  2.416 G  (ep9 was 0.83 G cheaper than node at m9-p5, R22)
 SetNamedProperty                                |███████▋                             7.67%  1.610 G
 stub-cache probe block (load)                   |██▌                                  2.61%  0.548 G  ~18.8 cycles per megamorphic probe (D)
 GC on the JS thread                             |██▌                                  2.59%            under the 4% GC-2 line
 call_property + char_code_at (CHARCODE target)  |██▋                                  1.39 + 0.63 + 0.68%  (R28 §4.4)
 slow::to_boolean (TO-BOOL target)               |█                                    1.06%            9,972,499 calls (R28 §4.4)
 lookup_with (SHAPE-CACHE target)                |▉                                    0.90%
 sha256 (SRC-HASH target)                        |▍                                    0.37%
```

| Fact | ep9 jitless | node --jitless | Source |
|---|---|---|---|
| cycles, instructions | 20.985 G, 51.222 G | 21.332 G, 57.281 G | month-13 report :144 (TD-4) |
| IPC | 2.441 | 2.685 | same |
| named-load backend-stall slots | 12.064 G | 8.088 G (gap +3.976 G slots = 0.663 G cycles = 3.2%, D) | R27 §1.4 (TD4:252) |
| named load: dependent loads before the shape compare | 4 (frame, FunctionInfo, unit root slot, cell) | 1 (feedback vector from a fixed frame register, E) | R27 §1.4; R29 §4.3 |
| stub-cache table | 8,192 x 24 B = 192 KiB; multiply hash | V8 4,096 + 1,024 entries; add / xor / shift hash (E) | R27 §1.4 |
| jit build minus jitless build | +0.579 G instructions, +0.282 G cycles (+1.34%) | - | R27 §1.5 |
| TS Ir, arm 0 -> arm S (cachegrind, SET-16) | 50.91 G -> 47.63 G (x0.9355) | - | R1:160-161 |
| TS allocated bytes, arm 0 -> arm S | 427.5 M -> 375.9 M (-12.1%); GC count 6 in every arm | - | R1:212-213 |

- D on G (R29 §4.3): after S the shares grow by 1 / 0.939: named load ~36.5%, calls ~12.3%, SetNamedProperty ~8.2%.
- M (R22 §2.1, m9-p5): at equal instructions ep9 ran 9.4% (jit) and 10.6% (jitless) more cycles than node; the slot gap was about half backend, about 40% front end. At m13-p1 ep9 runs 10.6% fewer instructions, and the cycles are about equal (D). So the gap is IPC, not work.
- M (R21 §3): every `ep9h__` handler on a 64-byte line gave TS jitless wall 0.975 at flat instructions: a front-end effect. This is the "aligned" form of every A/B read now (R1:27-33: 596 of 596 handlers on 64 B).
- M (R23 §0 item 2): unit prices on x86: a removed dispatch ~5.55 cycles; a fused dispatch ~1.04; fewer ALU instructions in a handler ~0. Price a lever by the units it removes, not by Ir.

### 1.4 What R22 asked for, and what happened (R22 §7, §8; later DL rows)

| R22 item | Result | Mark |
|---|---|---|
| 1-2 layout pin, alignment rule | done in month 11; C2 closed (spread 0.0091) | M (R23 §0 item 4) |
| 3 REG-SLOT | KILL x0.990 (fewer ALU instructions do not buy time) | M (R23 §0) |
| 4 dead statement Ldar | LDAR-ELIDE merged x1.043 | M (R23 §0) |
| 5 time meter, 2-box pooled A/B | in use; it gave clear words in month 11 | M (R23 §0 item 10) |
| 6, 10 open frozen parts; generated interpreter | not built in M2; generated form = an M5c option | M (DL M11-PLAN-D8) |
| PGO | PGO-PROBE slower on the gate items (TS jit net 0.986) | M (DL M10-P0-WPRE-2) |
| BOLT / symbol order | never tried | M (R22 §2.5) |
| 11 gate host | not bought; the gate moved to ep9-x64 (a 9V45 VM) | M (plan v21 §0.2) |

So the engine fixes of R22 worked (months 11 and 13 gave x1.055 and x1.022). Since m13-p1 the code holds x1.062-1.065 more (SET-15, SET-16), and none of it is merged.

---

## 2. SET-16: the members and the 2 STRONG guard cells

### 2.1 The members (M: R1:1-2; DL M15-P1-SET-CUT at DL:6797; month-15 report)

| Member | Head (R1:2) | What it changes | Gate term (model) | Arm |
|---|---|---|---|---|
| CTOR-FIT | 31e7a842 (+ R-C1 eaf6ad59, DL) | in-object capacity counts the constructor chain | x1.009903 | P, S |
| SHAPE-CACHE | 1993ee22 | a (shape, key) cache in front of `lookup_with` | x1.004725 | P, S |
| SRC-HASH | 7411b488 | SHA-NI body for the source hash (TS hashes scalar in every arm: R1:10) | x1.000 | P, S |
| CHARCODE | ede93df8 | `charCodeAt` answered in `call_property::<1>`, no host call | x1.011214 | S |
| TO-BOOL | bb1e2d85 | ToBoolean of an object or symbol cell gives true with no call | x1.006341 | S |

- M (`git merge-base`): CHARCODE and TO-BOOL are cut from 7e29f284; CTOR-FIT and SHAPE-CACHE from 0b710261 (m13-p1). So `git diff 7e29f284 <head> -- crates/` of the 2 month-14 heads also shows the SIMD-DISPATCH files (simd.rs -778, tests/simd.rs -622). They are not member code. The member code read below is the CODE_HEAD form (`git diff 7e29f284 294e55eb -- crates/`: 41 files, +5588 -204).
- D (R1:116-119 against the model): P / 0 jitless x1.0362 against the model x1.014675 = 2.44 in ln; S / P jitless x1.0247 against x1.01756 = 1.40 in ln. Both are >= 1.2, so line (5b) of M16-PRE-MONTH17 (DL:6929) reads above: the price model is low.

### 2.2 The attribution (M: R1 guard cells :60-115 and report cells :196-211; SET-15 read 2: DL:6819; D: S/P = (S/0) / (P/0), a ratio of medians)

| Row, build | P / 0 (M) | S / 0 (M) | S / P (D) | S / 0 SET-15 r2, same binaries (M) | move (pt) | A/A SET-16 box 1 / box 2 (M) |
|---|---|---|---|---|---|---|
| **t0-branchy jitless** | 1.0011 | **1.0100 STRONG** | **1.0089** | 1.0032 | +0.68 | 1.0027 / 1.0032 (R1:128, :144) |
| t0-branchy jit | 1.0002 | 1.0056 | 1.0054 | 1.0033 | +0.23 | 1.0002 / 0.9981 |
| **raytrace jit** | 1.0017 | **1.0127 STRONG** | **1.0110** | 0.9992 | +1.35 | 0.9993 / 1.0024 (R1:131, :147) |
| raytrace jitless | 1.0031 | 0.9971 | 0.9940 | 0.9989 | -0.18 | 0.9975 / 1.0003 |
| earley-boyer jit | 1.0002 | 1.0038 | 1.0036 | 0.9996 | +0.42 | 1.0001 / 1.0013 |
| deltablue jit | 0.9996 | 1.0025 | 1.0029 | 1.0020 | +0.05 | 0.9987 / 1.0010 |
| splay jit / jitless | 0.9999 / 0.9986 | 0.9905 / 0.9907 | 0.9906 / 0.9921 | 0.9877 / 0.9883 | +0.28 / +0.24 | - |
| octane-splay jit / jitless | 1.0013 / 1.0007 | 0.9913 / 0.9902 | 0.9900 / 0.9895 | 0.9911 / 0.9886 | - | - |
| TS jit (decision form) | 0.9632 | 0.9391 | 0.9750 (paired: 0.9763, R1:117) | 0.9325 | +0.66 | - |
| TS jitless (decision cell) | 0.9651 | 0.9417 | 0.9758 (paired: 0.9759, R1:119) | 0.9390 | +0.27 | 1.0041 (R1:39) |

```
 ln(S/0) split into P and S/P (D)
   t0-branchy jitless   P  11% | S/P 89%
   raytrace jit         P  13% | S/P 87%
   TS jitless           P  59% | S/P 41%      (both parts help TS)
```

- D: the ratio of medians matches the paired S / P cell on TS within 0.13 pt, so the S / P column is good to about 0.1-0.2 pt.
- M (DL:6938): SET-16 ran the same binaries as SET-15 read 2 ("10 of 10 lines equal"). So the 2 reads differ only by session. The arm effect on raytrace jit moved by 1.35 pt and on t0-branchy jitless by 0.68 pt. The A/A cells of those rows hold 1.000 in both reads.
- D (geometric mean of the 2 reads): t0-branchy jitless 1.0066, raytrace jit 1.0059. Both are under the 1.010 STRONG line. This is information only: the registered rules do not pool reads (DL M16-PLAN-D24 at DL:6909).
- M (DL M16-PRE-AB96 at DL:6926): the false GUARD-FAIL rate of a null lever at tau 0.0031 is 5.2% per read (0.2% at tau 0.0011). A small real effect on a noisy row (t0-branchy A/A intervals 0.9908-1.0124) raises it (G).
- D: the S / P members also help splay and octane-splay by 0.8-1.1 pt.

### 2.3 Code cause, t0-branchy jitless: TO-BOOL side handlers (D, by code)

```
 t0-branchy.js:8-17 (M)         per loop step: "if (x & 1)" and "if (x & 2)" -> BitwiseAnd, JumpIfToBooleanFalse
                                the value is an int32; about half the branches mispredict by design (t0-branchy.js:1-2)
 CHARCODE                       no call in the loop -> its seam never runs here (D)

 arm 0   cx.table[JumpIfToBooleanFalse] = ep9h__ics__tail__JumpIfToBooleanFalse     (base bytes, fast_truthy_base)
 arm S   cx.table[JumpIfToBooleanFalse] = ep9h__ics__side__JumpIfToBooleanFalse     (second copy, fast_truthy(v, true))
         + side copies of ToBoolean, ToBooleanLogicalNot, JumpIfToBooleanTrue, Wide, ExtraWide (+ 2 cold)
         = 8 extra symbols per table: 596 = 2 x 298, not 580 (R1:18-33)
 merge head (MH_DRAFT)           no side copies; the base handlers get the cell test inline (527728ad ops.rs:1810)
```

- M (`294e55eb ops.rs:3474-3500` `cx_table`; `isolate.rs:311`): the isolate copies the table once and puts the side entries in when the TO-BOOL bit is on.
- M (`ops.rs:126-139`, `:3414-3431`): on an int32 the side body and the base body run the same tests (TRUE, the falsy bit test, `is_i32`). The cell test comes after, and an int32 never reaches it.
- D: so the path is the same in source, but the machine code is another copy at another address, in a kernel that measures branch and dispatch behaviour. H15 notes that layout moves 9-22% between builds on the Zen 3 loop kernel (R21 §3, H15:41). The 2 guard-fail sets so far both fell on t0 kernels: WIDE-SET on t0-loop jit 1.0155 (R24 §0), SET-16 on t0-branchy jitless.
- G: the merge head changes the bytes of the base JumpIfToBoolean handlers (the cell test inline). So a merge-head binary can move t0-branchy too, by another amount. MH_DRAFT was never read on a box (R1:2).

### 2.4 Code cause, raytrace jit: 3 candidates (D by code; G where marked)

| # | Candidate | What runs in arm S only | Evidence for | Evidence against |
|---|---|---|---|---|
| a | CHARCODE hop on other 1-argument host calls | every cold `CallProperty1` with a non-function receiver goes `call_property::<1>` -> `char_code_arm_out` (inline(never)) -> tests 1-2 -> `call_property_host1_from` (inline(never)), which loads FunctionInfo and the host pointer again (`294e55eb slow/call.rs:1292-1321`, `:1565-1569`, `:1638-1660`). Arm 0 goes to `call_property_host1` (`:1615`). raytrace calls `Math.sqrt(x)` and other 1-argument `Math` methods in its inner code (G: the v8-v7 raytrace source is not read here) | the same hop stays in MH_DRAFT (`527728ad slow/call.rs:1297-1299`, `:1609-1610`); so it is a merge-form cost too | the cold call path is shared by both builds (`ops.rs:2353-2368`), but raytrace jitless S / P is 0.9940 (faster) |
| b | TO-BOOL side copies in the jit table | the jit build uses the `sibling` side (`ops.rs:3484-3485`); its `Wide` / `ExtraWide` copies run `scaled_fast_s`, `prefixed_fast_s`, `wide_s` (`ops.rs:3587-3725`), copies of the base prefix bodies | a jit-only table; a jit-only cell | the bodies are copies with the same tests |
| c | session draw | none | same binaries read 0.9992 in SET-15 read 2 (M); the move is 1.35 pt | the A/A cells of the row are tight (0.9993 [0.9916-1.0037], 1.0024 [0.9957-1.0059]) |

- G: (c) is likely a large part. The cause of a session-to-session move of the arm effect at fixed binaries is not known. Known knobs that move per process: the stack address (the C1 test moved CSS root words with a stack pad: R29 §2.2), and the VM host after each deallocate (not read).
- 0-box tests that split a and b (G cost: under 1 h each on ep9-arm64 or the Mac, light):
  1. the `ic-stats` build on raytrace jit and jitless: the counts `ep9 ic-stats: to-boolean slow=N arm=N` (`ops.rs` `to_bool_stats`) and the CHARCODE `off=` / `poll=` / host-run counts (`slow/call.rs:1682-1686`; `call.rs:2212`). If raytrace has few cell-arm hits and many non-charCodeAt `call_property::<1>` runs, (a) leads.
  2. `bits_of` takes only `P`, `S`, `A` (`294e55eb set_arm.rs:66-73`). A one-line diagnostic build with 2 more values (P + CHARCODE, P + TO-BOOL) splits the 2 members in one box session. It is a diagnostic binary, not a merge read.

### 2.5 How the fix looks (D: design from the code; G: the cost)

```
 TO-BOOL'  (the hot handler bytes stay the base bytes)
   fast body      fast_truthy_base(v)  -- no change: TRUE / falsy bit / int32, else Flow::Cold
   cold body      if is_cell(v) && cell_truth(kind(v)) == Always { truth = true }   // inline, 1 byte load
                  else { truth = slow::to_boolean(v) }                              // as today
   effect         an object or symbol still skips the #[inline(never)] call and the conv chain;
                  it keeps the fast -> cold tail jump (a direct jump)
   A/B form       the arm bit is read only in the cold body; arm 0 and arm S run the SAME hot bytes,
                  so no side table, no side copies, no Wide copies
   value (G)      about half of the TO-BOOL term: x1.003 (the term was x1.006341)

 CHARCODE' (no new hop for other host functions)
   call_property::<1>  = the base body (host test first), and inside host_call_property_from::<1>:
                         if is_char_code_at(h) && <seam bit> { the arm: tests 3-6, then the code unit }
                         else { the host call, as today }
   effect         a Math.sqrt call pays one compare of h (already in a register) and one taken branch;
                  no out-of-line hop, no reload of FunctionInfo and h
   A/B form       the seam bit is read only after is_char_code_at(h) is true
   value (G)      the CHARCODE term as read (most of S / P on TS); TS calls `call` about 15.1 M times,
                  mostly for host callees, and 13.3 M of them are charCodeAt (slow/call.rs comment at
                  294e55eb; R28 §4.4)

 the rule for every later member (D)
   R-A  a member's seam sits after the member's own trigger test
   R-B  a member adds no bytes to a hot handler on a path that the member does not take
   R-C  0-box check before any box: disasm of the 596 ep9h__ handlers, base against the new head;
        list each handler whose bytes change; each one needs a reason in the PREREG
```

- G cost: TO-BOOL' 0.5-1 agent-day; CHARCODE' 0.5-1 agent-day; the R-C disasm check 0.25 day (`cargo xtask disasm-check` exists for the handler classes, `dsl.rs:1692` doc). The CHARCODE and TO-BOOL builds took at most 10.2 agent-h (R29 §4.1, M on OL M6-ORCH-1729).
- G risk: the TO-BOOL' value can fall under its gate line (the line wants `slow::to_boolean` calls removed >= 8.0 M per TS run: routes.tsv TO-BOOL). The cold form still removes those calls (the call is the thing that goes), so the count line holds (D); the time value is lower (G).

---

## 3. The other levers (R29 §4.1, R28 §4, routes.tsv; all est. values are G unless marked)

| Lever | What | Evidence | A/B est. low / center / high | agent-h | Gate / blocker | Route |
|---|---|---|---|---|---|---|
| MEGA-LEAN (load + store) | stub-cache hash with no multiply (MH) + a table that fits L1d; a store table | load probe block 2.611% (M, TD-4); store probe D1 misses 0.82 per probe, 11,353,077 probes (M, R28 §4.3); ep9 table 192 KiB vs 32 KiB L1d | x1.004 / 1.008 / 1.012 | 15 | needs a TD-5c line (cachegrind cache sim; no vPMU); a smaller table had 5x more misses on the Mac (363,397 vs 69,354; R27 §1.4) | NAMED-SET, MH, TD-5 |
| NL-1 stage 1 | fewer dependent loads before the named-load shape compare | gap to node +0.380 G = 1.8% (D, TD-4); stall slots +3.976 G | x1.000 / 1.005 / 1.012 | 10 | a design and a priced term (rule 118) | NAMED-SET |
| LIST-FIT (a) | `new Array()` on the construct hit path | 538,940 calls x 92 Ir and more (M, R28 §4.2) | x1.001 / 1.0015 / 1.002 | 4 | its priced term before data | LIST-FIT |
| K set = the 3 above | one set | 1.008 x 1.005 x 1.0015 (D on G) | x1.0146 center; anchored x1.022 (D on G: a = 1.48) | 29 | under the floor x1.015 unless anchored | - |
| JIT-LEAN-V2 | a cheaper record form, jit only | the first form cut 57.1 M Ir, not 120 M (M, R28 §4.1) | jit x1.0018 | 8 | closes if S merges and t(jitless)/t(jit) >= 0.990 (DL:6929 line (1)) | JIT-LEAN-V2 |
| JUMP-INVERT | a Wide conditional jump becomes an inverse short jump over a Wide Jump | 417 sites, 18,016,575 runs on TS (M, routes.tsv) | x1.0014 / - / 1.006 | 8-16 | a bytecode change: only after the DEPS-BUMP-3 merge (dispatch 2026-12-08) | JUMP-INVERT |
| GC-2 | sweep off the main thread | main-thread GC 2.59% (M) | x1.000 / 1.002 / 1.005; top x1.0085 | - | closed until a TD read gives >= 4% | GC-2 |
| NL-2 (new name, this file) | the named-load IC base one load away (V8: one register load) | 4 loads vs 1 (M, R27 §1.4); named load 34.3% | bound x1.018 (named-load cycles at node level) to x1.032 (the stall-slot gap) (D on M) | 40-80 (G) | G8 product call: H15 core / handler ABI; a doc-13 T1 contract row first (DL M11-PLAN-D8) | none |
| BOLT layout | hot / cold block split and handler order after link | never tried (R22 §2.5); PGO with a non-gate training set was slower (M) | x1.00 / 1.01 / 1.03 (G; E: BOLT gains on front-end-bound binaries are reported in this range) | 16-24 | a training set with no gate workload; CI and both builds; AOT / JIT code untouched | none |

- D on G: K set + S' at center is x1.074 A/B (§4.1). The K set alone does not clear the CF jit lows (0.992-0.997, §4.1).
- D (anchor): with a = 1.48 (the S / P anchor, DL M16-PLAN-D9) the K set center becomes exp(1.48 x ln 1.0146) = x1.022. With a = 2.44 (the P / 0 anchor of §2.1) it is x1.036. One anchor read per form; G for a new lever.

---

## 4. The ranked engine options to clear all 4 low ends with margin

### 4.1 The margin math (D on G: low end after = low end x exp(t x ln(A/B gain)); proj.py)

Worst low end after the option (the worst of the 4; it is always jit box 1):

| Option (A/B gain jit / jitless) | CF lows, t 0.626/0.662 | CF, t 0.78 | CF, t 1.0 | ep9-x64 est., t 0.626/0.662 | ep9-x64 est., t 0.78 | ep9-x64 est., t 1.0 |
|---|---|---|---|---|---|---|
| nothing | 0.983 | 0.983 | 0.983 | 0.958 | 0.958 | 0.958 |
| P only (x1.0382 / x1.0362, M) | 1.006 | 1.012 | 1.021 | 0.981 | 0.987 | 0.995 |
| S as read, SET-16 (x1.0648 / x1.0619, M) | **1.022** | 1.032 | 1.047 | 0.997 | 1.006 | 1.020 |
| S' = P x 80% of S/P (x1.0583 / x1.0566, G) | **1.019** | 1.027 | 1.040 | 0.993 | 1.002 | 1.014 |
| S' + K set (x1.0738 / x1.0720, G) | 1.028 | 1.039 | 1.056 | 1.002 | **1.013** | 1.029 |
| S' + K set + NL-1 high (x1.0813 / x1.0795, G) | 1.032 | 1.045 | 1.063 | 1.006 | **1.018** | 1.036 |
| K set alone (x1.0146, G) | 0.992 | 0.994 | 0.997 | 0.967 | 0.969 | 0.972 |

```
 A/B jit gain needed for the worst low end >= 1.010 (D)
                     t 0.626     t 0.78      t 1.0
   CF lows           x1.044      x1.035      x1.028      <- S' alone is enough (x1.058)
   ep9-x64 est.      x1.088      x1.070      x1.054      <- S' alone is enough only if t is near 1
```

- G: on ep9-x64 the A/B and the gate run on the same VM. So t may be nearer 1 there than on the CF pair (the CF t mixed 2 forms). Not measured.
- D: the 9V45 penalty (2.5 pt) is larger than any single lever after S.

### 4.2 The ranked table

Rank key: (1) does it clear all 4 lows with margin on the host as read, (2) gain per agent-day, (3) risk.

| Rank | Option | Kind | Est. TS A/B gain | Effect on the worst low end (D on G) | Cost (G) | Boxes | Risk |
|---|---|---|---|---|---|---|---|
| **E0** | **Read HOST-TIE** (2 Path B sessions on m15-p0, ep9-x64; session 2 runs now) | a read, not a lever | 0 | sets the need: CF-like (0.983) or 9V45-like (0.958) | 0 agent-days | in flight | none; it decides between E1 alone and E1 + E3 |
| **E1** | **S' = SET-16 code with the 2 fixes (§2.5), read as a new set** | code fix + one A/B read | x1.055-1.065 (G on M) | CF: 1.019-1.047. ep9-x64 est.: 0.993-1.020 | 1.5-2.5 agent-days + the 0-box checks (§2.4, §2.5 R-C) | 2 sessions (~2.3 box-h, ~2.6 h wall) | the null false GUARD-FAIL 5.2% per read (M, DL:6926); the clause; TO-BOOL' value lower (G) |
| E2 | P-only set (CTOR-FIT, SHAPE-CACHE, SRC-HASH), no code change; S' members later | narrowed set (rule 115: a new set) | x1.036-1.038 (M, R1:116, :118) | CF: 1.006-1.021 (thin at t 0.626). ep9-x64 est.: 0.981-0.995 (fails) | 0.5 agent-day (an MH for P) | 2 sessions | lowest guard risk (P / 0 max 1.0031 on 14 cells, M); not enough alone on a 9V45 |
| E3 | K set after E1 (MEGA-LEAN + NL-1 + LIST-FIT) | 3 new levers | x1.0146 center; x1.022 anchored (G) | adds +0.9 to +1.5 pt | ~4 agent-days (29 agent-h) + TD-5c (0 box) | 2 sessions | the floor; MEGA-LEAN conflict misses; start the 0-box designs now, in parallel with E1 |
| E4 | NL-2 named-load redesign | engine design | bound x1.018-1.032 (D on M) | +1.1 to +2.0 pt at t 0.626 (D on G) | 5-10 agent-days | 2 sessions | G8 product call (frozen H15 core / ABI); T1 contract; the one large area left |
| E5 | JIT-LEAN-V2 | jit-only lever | jit x1.002 | +0.1 pt jit | 1 agent-day | in a set | small value; closes if S merges and line (1) reads above |
| E6 | BOLT layout | build step, not an A/B code lever | x1.00-1.03 (G) | 0 to +1.9 pt | 2-3 agent-days | 1 probe session | PGO-PROBE was slower (M); a training set with no gate workload; it also fixes the placement draw per commit (G) |
| E7 | JUMP-INVERT | bytecode lever | x1.0014-1.006 (G) | +0.1 to +0.4 pt | 1-2 agent-days | in a set | blocked until the bump merges (DL:6929 line (6)) |
| H | EPYC 7763 gate host | owner action, not engine | 0 | 7763 legs read +5.5 / +5.9 pt over CF (D on M, one-run legs) | 0 engine | - | the owner buys or rents; the gate words name the host rule |

### 4.3 The engine sequence (D on G; dates are G)

```
 now ─────────────────────────────────────────────────────────────────────────────────────────────►
 x64 VM     [HOST-TIE s2] ─► read HOST-TIE ─┬─ CF-like (worst low >= 0.975) ─► E1 read ─► merge ─► end Path B
                                            └─ 9V45-like (worst low < 0.975)  ─► E1 read ─► merge ─► E3 read ─► end Path B
 code       E1: TO-BOOL' + CHARCODE' (1.5-2.5 d) ─► 0-box: disasm diff (R-C), ic-stats counts, unit + truth-table tests
            E3: MEGA-LEAN, NL-1 designs (0 box, start now) ─► TD-5c ─► build after E1 merges
 owner      E4 (NL-2, G8) and H: decide only if E1 + E3 cannot reach 1.010 on the host as read
```

- D: E1 builds no new idea. It removes the 2 code paths that only the harness form ran, and the 1 extra hop that the merge form keeps.
- D: E2 is the fallback when E1 slips. It banks x1.036 with almost no guard risk. It does not clear a 9V45-like host alone.

### 4.4 Stop lines (G; for the engine lens only)

| After | Line | Then |
|---|---|---|
| the 0-box checks of E1 | a hot handler that a guard row runs changes bytes with no member reason (R-C) | fix before any box |
| the E1 read | the decision cell median > 0.990 | the S' fixes cost the gain: go to E2 |
| HOST-TIE | the worst ep9-x64 low end < 0.950 | E1 + E3 cannot reach 1.010 at t 0.78 (D: needs x1.083); E4 or H is the only path |
| E3 TD-5c | the probe line reads under x1.008 | drop MEGA-LEAN; NL-1 + LIST-FIT only |

---

## 5. Not verified, open, limits

| # | Item | Mark | Why open |
|---|---|---|---|
| 1 | The ep9-x64 low ends | G (D on one-run GitHub legs) | HOST-TIE is not read |
| 2 | The split of S / P into CHARCODE and TO-BOOL on raytrace jit | not read | the switch has no 1-member arm (`set_arm.rs:66-73`) |
| 3 | raytrace uses 1-argument `Math` calls in its hot code | G | the v8-v7 source is not in the repo at this head |
| 4 | Why the arm effect moves 0.7-1.35 pt between sessions on fixed binaries | not known | candidates: VM host after deallocate, stack and heap addresses, side-copy addresses |
| 5 | The value of TO-BOOL' (cold form) | G (x1.003) | no count or time read of that form |
| 6 | The transfer t on ep9-x64 | G | rule 101 NOT RESOLVED; no same-host gate read after a merge |
| 7 | Every share in §1.3 | M on Zen 4 only | ep9-x64 (Zen 5) has no vPMU |
| 8 | The MH_DRAFT form on the guard rows | not read | never built on a box (R1:2) |

Limits: one SET-16 read (2 sessions, one VM, one day). The SET-15 read-2 values are seen data from DL:6819 and are used here as research text only. Every option gain is a model value unless marked M.

## Sources

- Box data: `S/m2/m16/kit-r3/reads/read-1.txt` (R1: lines 1-2, 10, 17-33, 39, 43, 45, 60-115, 116-119, 128-151, 160-161, 196-213, 228-229, 234-240); `null-ledger-read-1.tsv` (same A/A values as R1:125-156).
- DL at 7a1b72cc: M13-END-PATHB (:6543), M15-P1-SET-CUT (:6797), M15-P1-SET-VERDICT (:6819), M16-PLAN-D9, -D24 (:6894, :6909), M16-PRE-AB96 (:6926), M16-PRE-MONTH17 (:6929), M16-P0-SET16-VERDICT (:6938), M11-PLAN-D8, M10-P0-WPRE-2.
- Research: R21 §1, §3; R22 §0, §2.1, §2.5, §7, §8; R23 §0; R24 §0; R26 §0, §1; R27 §0, §1.1-§1.5; R28 §4; R29 §0, §2, §4, §6.
- Month reports: 2026-11-24-m2-month11.md :129-138; 2026-11-25-m2-month12.md :148-156; 2026-11-26-m2-month13.md :66-94, :133-146; 2026-11-29-m2-month15.md :1-60.
- Code (`git show <sha>:<path>`): 294e55eb `crates/ep9_vm/src/interp/ops.rs` :126, :1803-1816, :2331-2368, :3414-3500, :3506-3725; `interp/dsl.rs` :890-960, :1692-1838, :1839-1890; `interp/slow/call.rs` :1220-1321, :1476, :1565-1569, :1615-1664, :1682-1686; `call.rs` :2212; `isolate.rs` :311; `crates/ep9_platform/src/set_arm.rs` :1-73. 527728ad `interp/ops.rs` :1810-1816; `interp/slow/call.rs` :1290-1299, :1586-1610. 7e29f284 `crates/ep9_vm/src/stub_cache.rs`. `tools/bench/workloads/t0-branchy.js` at origin/m2/m16. Diffs: `git diff 7e29f284 <head> -- crates/` for each member head and CODE_HEAD; `git diff --stat 294e55eb 527728ad -- crates/`; `git merge-base`.
- Orchestrator: OL M6-ORCH-1934 to -1944 (`S/m1m6/decisions.md`); routes `S/m2/routes.tsv` (CTOR-FIT, SHAPE-LOOKUP-CACHE, CHARCODE, TO-BOOL, LIST-FIT, NAMED-SET, MH, TD-5, GC-2, JIT-LEAN-V2, JUMP-INVERT, HOST-TIE); plan v21 §0 (`S/m2/plan-v21.md`).
