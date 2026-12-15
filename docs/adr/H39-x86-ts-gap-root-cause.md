# H39: Root cause of the x86 TS gap (item 3 on linux-x64, ep9-x64)

<!--
Draft of 2026-11-30 by the EXIT-PREP ADR writer (redesign §5.5 item 6). File: docs/adr/H39-x86-ts-gap-root-cause.md, filed 2026-12-01 by
the records lane (DL M16-ADR-FILE); the filing changed no Decision or Rules row (see the Change log).
Number: docs/adr holds H01-H37 (37 files, M: directory list at 99fe4ec7). The brief gives the first free number (H38) to the
T1 ADR, so this ADR is H39 (first free + 1). H39-Q1 and H39-Q2 are settled.
Marks: M = measured or read from a source; D = derived (the inputs are cited); G = guess or judgment.
Short names: S = the orchestrator scratch root (as in DL section 27). TIE = S/m2/m16/pathb-port/tie/compare.txt (sha256 842604b0..., DL:6950).
RD = S/m2/m16/redesign/redesign.md (sha256 3045edbe..., DL:6951). R3E = S/m2/m16/redesign/r3-engine.md (sha256 2df1ef14).
The copies of RD, R3E and d2-engine.md are in R30 (docs/research/artifacts/30-m2-redesign/).
DL = docs/decisions-log.md at 99fe4ec7. R21, R22, R27, R29 = docs/research/21-, 22-, 27-, 29-*.md. MR10, MR12, MR13 = docs/measurements/
2026-11-22-m2-month10.md, 2026-11-25-m2-month12.md, 2026-11-26-m2-month13.md. 09, 10Q = docs/plan/09-milestones.md, 10-quality.md.
README = docs/adr/README.md at 99fe4ec7.
pt = 0.01 of a ratio. Gate ratio = node --jitless time / ep9 time (above 1.000 = ep9 is faster).
-->

| Field | Value |
|---|---|
| Status | Draft (2026-11-30; filed 2026-12-01 by the records lane): the cause record for DEBT-5b F5, written by the EXIT-PREP ADR writer (docs only) |
| Fix by | Merged before 2026-12-10 24:00 +0800: DEBT-5b fires only with this ADR merged (F5; RD:306-307; DL:6955). Lane target 12-09 (RD:201) |
| Freeze point | None. A record ADR: it fixes no contract, no value, no code. A read that moves a link changes it by a dated Change-log line |
| Origin | The 09 §5 form "needs a root-cause ADR. The ADR names the missing mechanism" (09:264), applied to item 3 on x86 by DEBT-5b (RD-5, DL:6955); the list of F5 (RD:306-307) |
| Crates | none: a record ADR, it governs no crate (no crate name in code marks on this line, so the ADR lint maps none). The cause sits in ep9_vm (named load) and in the host |
| Owner (plan role) | The GATE role of lane L2 (RD:311); the orchestrator merges (README §3.2) |
| Validated by | Each gate read GR-n on ep9-x64 (RD-3, DL:6953) and the DEBT-5b read; TD-5c for the probe line (DL:6895); a Zen 5 PMU read needs option H (DL:6895, :6960) |
| Plan sources | 09 §5 (09:262-267); 09 §2.2 items 3, 10 (09:106, :113); 10Q:154, :158; RD §6.2-§6.3 (RD:285-316); R3E §1-§4 |

## Context

- Item 3 (TS against `node --jitless`, wall time, low ends >= 1.000) is the one open M2 engine cell. On ep9-x64 (EPYC 9V45) at `m15-p0` it reads AGREE below in both builds (M: TIE:29, :85, :140-143). Items 1, 2, 6 AGREE above, and the 4 memory caps read AGREE holds (M: TIE:27-30, :83-86, :148-151).
- DEBT-5b (RD-5, DL:6955) lets T1 code that runs JS start on 2026-12-10 24:00 under a named x86 TS debt. Its F5 needs this ADR: "the named-load load chain 4 against 1; the profiling cost of the jit build; node helper threads in wall time; the CPU model spread; no cycle profile on Zen 5" (M: RD:306-307).
- Depends on: H15 (handler ABI: at most 4 handler args, Cx, pc, frame base, accumulator; H15:24), H16 (FeedbackVector, stub cache; H16:23, :134). The T1 ADR (H38) fixes the IC and feedback address form; NL-2 is its T0 half (RD:202; S/m2/m16/redesign/d2-engine.md:245). A handler-ABI merge needs a doc-13 T1 contract row first (DL:6039).

## Decision

### The cause chain (each link with its mark; no link is new data)

```
 CELL  ep9-x64, m15-p0, wall: jitless 0.977 [0.968-0.986] / 0.985 [0.980-0.990]; jit 0.951 [0.942-0.962] / 0.975 [0.972-0.978]  M TIE:29,:85
       need at the 4 low ends: jitless x1.0331 / x1.0204; jit x1.0616 / x1.0288                                         D 1/low end
 C1 WORK   ep9 runs FEWER instructions than node: 51.222 G vs 57.281 G (-10.6%; Zen 4, m13-p1, TD-4)                     M MR13:144
           so no work-saving mechanism is missing (the 09:264 question); the gap is IPC, not work                          D R3E:122
 C2 IPC    IPC 2.441 vs 2.685 (-9.1%); cycles 20.985 vs 21.332 G (ep9 -1.6%, all threads)                       M/D MR13:144; DL:6544
           at m9-p5 the slot gap was about 49% backend, 39% front end (n = 1, multiplexed counters)                         M R22:101,:104
 C3 WHERE  named load = 34.32% of ep9 TS cycles (7.202 G); +0.380 G over node = 1.8% of ep9 cycles                         M/D R27:107
           its backend-stall slots 12.064 G vs 8.088 G: +3.976 G slots = 0.663 G cycles = 3.2%                         M DL:6544; D R27:109
 C4 CODE   4 dependent loads before the shape compare (frame, FunctionInfo, unit root slot, cell)                          M R27:121; R3E:115
           V8 Ignition: 1 load (feedback vector from a fixed frame register); JSC LLInt: a pinned base register        M R29:254; R27:119
           stub cache 8,192 x 24 B = 192 KiB (Zen 4 L1d 32 KiB, outside fact); 18.8 cycles per megamorphic probe; probe block 2.611%   M/D R27:110-111,:121,:123
           C3 -> C4 ("the stall slots are this chain") is NOT measured: time UNPROVEN; no precise sampling on TD-4   G R22:126; R27:114
 C5 WALL   node task-clock/wall 1.040; ep9 1.011-1.012 (TD-4). Node runs part of its work on helper threads              M MR13:98; DL:6544
           in CPU time the same cells read +2.2 to +2.8 pt: jitless 1.000 / 1.007, jit 0.979 / 1.000 (still not AGREE)     M TIE:286,:316; D
 C6 HOST   9684X (Cloudflare, m13-p1) -> 9V45 (ep9-x64, m15-p0), means of 2 reads: wall -2.05 / -2.65 pt, CPU -2.5 / -2.65 pt (jitless / jit)  D TIE:412-413; MR13:98
           host and code (m15-p0 = m13-p1 + SIMD-DISPATCH, 9 files on the switch list) are not split                       M TIE:392; R3E:92; G
           same code (m12-p1), one-run legs: 7763 1.033-1.052; 9V74 0.958-0.972; 8573C 0.930-0.941; 9V45 0.945-0.959; 9684X boxes 0.968-0.988  M MR12:147-154
           no cycle profile on Zen 5: ep9-x64 has no vPMU, so every share in C2-C4 is a Zen 4 share                       M DL:6895; R3E:93,:350
 C7 JIT    t(jit)/t(jitless), same rounds: 1.026 [1.018-1.034] / 1.011 [1.003-1.014]                                       D TIE:363 (inverse)
           Zen 4: jit build +0.579 G instructions (+1.13%), +0.282 G cycles (+1.34%), k = 0.487 cycles per Ir              M/D R27:137-144
 C8 NOISE  same binaries: ep9 TS gross session 2 / session 1 = 0.953 (jit), 0.967 (jitless); cell medians moved 2.4 / 0.8 pt  M TIE:22-23; D :29,:85
           TIE reads the move as session-to-session noise on one VM; its cause is not read                                 M TIE:22-23; G
 ARM64     Mac a64: TS ratio 1.050 / 1.063 (m9-p5), jitless 1.076 [1.072-1.081] (m10-p5); x86 then 0.882-0.942              M R21:74; MR10:87
           m9-p5: ep9 ran about 16% fewer instructions than V8 on a64, about equal on x64; ep9 IPC 4.51 vs 4.85 on a64     M R22:106-115 (tools mixed)
           no Mac or linux-a64 TS ratio since m10-p5 (Mac units only on an exit candidate; linux-a64 item 3 is N/A)        M MR13:9; MR12:39,:56
```

1. **The recorded cause (D on M).** On x86, ep9 runs about 10% fewer TS instructions than node, at about 9% lower IPC, so the cycles are about equal (C1, C2). The largest bucket where ep9 pays more is the named load (C3). Its code runs a chain of 4 dependent loads where V8 runs 1 (C4). Wall time adds node's helper-thread work (C5), and the 9V45 host reads lower than the earlier host (C6). The jit build adds its profiling cost (C7).
2. **Each link is about the size of the gap (D).** The jitless medians sit 1.5-2.3 pt under the line (TIE:85). C3 is 1.8-3.2% of cycles, C5 is 2.2-2.8 pt, C6 is about 2.0-2.7 pt. So no single link is "the" cause. The links do not add: the ledger moves cost between buckets (R22:130, :195).
3. **Why arm64 passes (M at m9-p5, D now).** The same code runs a larger instruction lead on a64, and that lead hides the IPC deficit (R22:110-112). "The TS gap is an x86 gap" (MR10:87).
4. **Not the cause (M).** A missing work-saving mechanism: ep9 runs fewer instructions (C1). The structural difference to V8 that the chain names is C4; its time share is not proven (G, the C3 -> C4 link). GC: main-thread share 2.59%, under the 4% line (DL:6544; R27:45). A/A noise on ep9-x64: 0 of 168 null guard cells above 1.010 (RD:91). Workload, harness and build flags (R22:211-235). R22:222 also says "helper threads ... are not the gap": that held for medians 5.8-17.7 pt under the line at m10-p5 (R22:244-253); at 1.5-4.9 pt now (TIE:29, :85) the same effect is the size of the gap (D, C5).
5. **The debt, as DEBT-5b names it (M: RD:309-311; DL:6955).** Each open cell in its line-R form: jitless TS low ends >= 1.000; jit TS whole interval of t(jit)/t(jitless) <= 1.030 (RD-4, DL:6954). It is read at each gate read. One GATE role stays on it. It is due at M5 exit, read with the JIT tiers off (09:266). Status words: "M2 OPEN: x86 TS <the cells> on EPYC 9V45; M5 work started under DEBT-5b". Never PASS, never "exit"; no tag `m2-exit`; M3 does not close.

### The levers and their bounds (copied from R3E §3 and R27; no new design)

| Lever | Link | TS A/B bound or est. (low / center / high) | Mark | State |
|---|---|---|---|---|
| NL-1 stage 1: fewer loads before the shape compare, in the frozen ABI | C4 | x1.000 / 1.005 / 1.012 | G (R3E:259) | car 3, K set (RD:13, :29) |
| NL-2: the IC base one load away (the V8 form) | C3, C4 | bound x1.018 (named-load cycles at node level) to x1.032 (the stall-slot gap) | D on M (R3E:265; R27:127) | G8 product call: H15 handler ABI, H16; a doc-13 T1 contract row first (DL:6039); T1 ADR |
| MEGA-LEAN: probe hash with no multiply + a table that fits L1d | C4 (probe) | x1.004 / 1.008 / 1.012 | G (R3E:258) | opens only by the TD-5c line (3c), load + store >= 0.167 G cycles (DL:6736, :6895) |
| GC-2: sweep off the main thread | C5 | x1.000 / 1.002 / 1.005; top x1.0085 | G; D (R3E:264; R27:93-97) | closed until a TD read gives >= 4% |
| JIT-LEAN-V2: a cheaper record form | C7 | jit x1.0018; all jit-only Ir x1.014 (bound) | G; D (R3E:262; R27:146) | car 3 |
| BOLT layout (front end) | C2 | x1.00 / 1.01 / 1.03 | G (R3E:266) | not on the path; no vPMU for a profile (S/m2/m16/redesign/d2-engine.md:248) |
| H: an EPYC 7763 gate host | C6 | 7763 legs +5.5 / +5.9 pt over Cloudflare (one-run legs) | D on M (R3E:313) | owner; no purchase now (RD-10, DL:6960) |

- D on G (t on ep9-x64 is not read, TIE:408-409): NL-2 alone moves the worst jitless low end 0.968 to 0.985-0.999 at t 1.0. It does not close the cell alone. The merged cars carry the rest (RD:95-102).

## Rules

| Rule | Check | From |
|---|---|---|
| The debt closes only when a gate read holds the line as written (jitless) or by option R (jit), and the exit read holds it again | GR-n + the exit read of record (RD-3, DL:6953; RD:267-278) | DEBT-5b fire |
| While the debt is open, no status, report or row says PASS, "parity" or "exit" for item 3 on x86 | the status words of RD:309; the m2-exit words "FAIL-SIDE (no gate host)" (TIE:137-143) | now |
| This ADR keeps the 5 items that F5 names: the named-load chain 4 against 1 (C4), the profiling cost of the jit build (C7), node helper threads in wall time (C5), the CPU model spread (C6), no cycle profile on Zen 5 because ep9-x64 has no vPMU (C6) | F5 of the DEBT-5b read (RD:306-307; DL:6955) | now |
| NL-2, or any change of the H15 handler ABI or the H16 feedback address, is an amendment of H15 or H16, not of this ADR (README:5, :33). A handler-ABI merge needs a doc 13 §11A T1 contract row first (DL:6039) | adr-lint trailers (H15, H16) | now |
| If the debt is not cleared at M5 exit, the orchestrator records it here and applies the M5 parity rule; the owner may override | 09:266 | M5 exit |

## Consequences

- **Gains.** F5 of DEBT-5b can hold (RD:306). Each lever has a link and a bound in one table (D). A rule that holds a ticket to them is open (H39-Q8).
- **Costs.** T1 may start on a T0 that is 0-3% under node on one workload on one CPU model (DL:6955, risk cell). The C3-C4 link rests on Zen 4 data and on no per-instruction sample (G).
- **Follow-ups.** TD-5c on the newest tag (DL:6895). The NL-2 address form in the T1 ADR (RD:202). The clean HOST-TIE copy in `docs/measurements/` (RD:353); the TIE cites here then move to it.

## Evidence

| Tag | Claim used here | Link |
|---|---|---|
| [TIE] | The cell, CPU cells, t(jit)/t(jitless), session move, host step | S/m2/m16/pathb-port/tie/compare.txt :22-23, :29, :85, :286, :316, :363, :392, :412-413 |
| [TD4] | Instructions, cycles, IPC, task-clock/wall, stall slots, GC share | DL:6544; MR13:98, :144 |
| [R27] | Named-load share and gap, 4 loads vs 1, stub cache, jit-only gap | [27](../research/27-m2-month14-plan-research.md) :107-146 |
| [R22] | IPC at equal instructions (m9-p5); a64 vs x64 instructions; host table | [22](../research/22-m2-stuck-causes.md) :92-117, :217-253 |
| [R21] | Mac ratios, x86 penalty, alignment as a front-end effect | [21](../research/21-m2-x86-ts-time.md) :49, :74, :84-86 |
| [R29] | V8 feedback vector in one load; no vPMU on ep9-x64 | [29](../research/29-m2-month16-plan-research.md) :11, :237, :254 |
| [MR12] | TS by CPU model, one-run legs | [month 12](../measurements/2026-11-25-m2-month12.md) :147-156 |
| [RD], [R3E] | DEBT-5b, F5, the debt words; the lever table | redesign §6.3; r3-engine §1, §3 (copies in R30: `docs/research/artifacts/30-m2-redesign/`) |

## Validation

- Each gate read GR-n on ep9-x64 reads the debt cells (RD:267-278). TD-5c reads the probe link of C4 with cache sizes from `lscpu` (DL:6895).
- No spike validates the cause chain. A Zen 5 PMU read (option H or a bare-metal host) is the only read that can test C2-C4 on the gate CPU (DL:6895).

## Open questions

| ID | Question | Needed by | Proposed default |
|---|---|---|---|
| H39-Q1 | The number. doc 13 §7.3 keeps a conditional name "H38" (13:700, :711; DL:2966, :4607). The ADR lint and README §5 know H1-H37 only (`tools/xtask/src/adr_lint.rs` and `tools/xtask/src/exit/records.rs`: MAX_ADR = 37), so an `ADR: H39` trailer fails and the Counts part does not read H38/H39 | the records step | one DL row names H38 and H39 and the lint gap; a lint change is a separate tool PR. **Settled 2026-12-01 by the filing:** H38 = T1, H39 = this ADR, H40 = the runtime host contract (DL M16-ADR-FILE). The xtask PR `m2m16/l0-adr-max` (ab1ea817) takes the ADR ids from the files `docs/adr/H<nn>-<slug>.md`, so `ADR: H39` is good once this file is in the tree, and the Counts part reads H38-H40. The README §5 rows and the Counts line are in the filing |
| H39-Q2 | Status word: the brief says Proposed; README §2 uses Draft / Accepted / Frozen | the records step | Draft. **Settled 2026-11-30 in this draft:** README §2 has no word Proposed; the Author writes a new ADR as Draft (README:22, :31), as M9-P4 did for H37 v0 (README:170). The Status line reads Draft |
| H39-Q3 | Why does the 9V45 read 2-3 pt lower than the 9684X, and the 7763 5-6 pt higher, at the same code (C6)? | M5 exit (the debt read) | open; no PMU on the gate VM |
| H39-Q4 | Do the C3 stall slots come from the C4 chain? | NL-2 build | a count read (loads per handler) on the NL-2 head |
| H39-Q5 | Which node threads hold the 4% CPU over wall (C5): GC, compile, or other? The node thread names put every sample off the main thread (R27:101) | GC-2 reopen | open |
| H39-Q6 | The TS ratio on arm64 at the current code (no read since m10-p5) | the Mac exit window | read at the exit candidate (RD:292) |
| H39-Q7 | Must a report, DL row or lever ticket name each cycle, IPC or stall share as a Zen 4 share until a Zen 5 PMU read exists? F5 asks only this ADR to name the missing Zen 5 profile (RD:307); no plan row asks it of other records | the first lever ticket that cites this ADR | Yes: a rule row "a cycle, IPC or stall share is named as a Zen 4 share until a Zen 5 PMU read exists", checked in the review of each lever ticket (a fill) |
| H39-Q8 | Must a lever ticket that cites this ADR name its link (C1-C8) and stay within its bound in the lever table, with a new read first for a claim above the bound? AB-STD-1 asks for one ticket file and the fallback order of the arms (DL:6952 items (2), (6)), not a link or a bound | the first lever ticket that cites this ADR | Yes: a rule row with that text, checked in the ticket review (a fill) |

## Reopens if

- A Zen 5 PMU read gives a named-load share or a stall gap less than half of the Zen 4 values (C3).
- A head that removes the 4-load chain (NL-2) reads a TS A/B gain under x1.005 (C4 is then not a cause).
- A gate read gives CPU-time TS cells at or under the wall cells in both builds (C5 is then wrong).
- The owner strikes DEBT-5b: this ADR stays as the cause record; its debt part goes out by a Change-log line.

## Change log

| Date | Change kind | Change | By |
|---|---|---|---|
| 2026-11-30 | draft | First text for DEBT-5b F5 (redesign §5.5 item 6): the cause chain C1-C8 and arm64, the debt words, the levers and bounds | EXIT-PREP ADR writer |
| 2026-11-30 | draft | Check fixes A1-A3: Rules rows 3 and 4 hold only plan text (RD:306-307; README:5, :33; DL:6039); the Zen 4 word rule and the lever-ticket rule move to H39-Q7 and H39-Q8; Status Draft (H39-Q2 settled); 2 cites fixed | EXIT-PREP ADR writer |
| 2026-12-01 | draft | Filed in `docs/adr` by the records lane (DL M16-ADR-FILE): H39-Q1 settled (the number, and the lint reads the ids from the files after ADR-MAX); the Status line drops "Not merged"; the header and the Evidence row name the R30 copies. No link, rule or bound changed | records lane |
