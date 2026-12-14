# R37 review B: Part II (V1-V6), the takeaway (TK) and the roadmap rows P1, P2.2, P3.2, P4.1

Date 2026-12-13. Read only: no build, no run, no VM job, no gh.

- **Input.** the outside report (owner input of 2026-12-13, not in the repo; 176 lines, sha256 `4a18c1092d58b05d...`, M: re-hashed). It audited ep9 at `2e20b5e`. It is data to judge.
- **ep9 now.** `origin/m2/m16` = `ba6461f5` (M: `git rev-parse`). Every ep9 cite is at that head.
- **Marks.** M = read at the named line or URL in this run. D = derived (the step is given). G = guess. "M via S/E/X" = read by the toolchain state, engine state or outside facts file of this round (scratch; not in the repo), not read again by me.
- **Short names.** Pnn = `docs/plan/nn-*.md`. Hnn = `docs/adr/Hnn-*.md`. AR = `docs/adr/README.md`. DL = `docs/decisions-log.md`. Rnn = `docs/research/nn-*.md`. R35 and R36 are read in their worktrees. S, E, X = the toolchain state, engine state and outside facts files (scratch).
- **Verdict words.** ADOPT, ADOPT-BEFORE-FREEZE, LATER, ALREADY, STALE, REJECT, CROSS-PROJECT (as the task defines them).

## 0. The answer in one picture

```text
 item   verdict               the one-line reason
 -----  --------------------  ---------------------------------------------------------------
 V1     CROSS-PROJECT         oxc has no id that survives its passes; ep9 part = oxc asks now
   V1.1 REJECT                no-text lowering breaks H05 A2/A3 and Frozen H01
   V1.2 CROSS-PROJECT         H37 key stays open to A4 start; no project gives the ids today
   V1.3 STALE + ADOPT         pin is =0.160.0; send the oxc drafts in speed order (R35 A2)
 V2     LATER                 shape section = an H35 append at A3/A4; measure first
   V2.1 REJECT                key reorder changes Object.keys, for-in, JSON.stringify
   V2.2 LATER                 fits H08; most of the gain is built at run time already
 V3     ALREADY               D17 (d) decides at M7 exit; an oxc linter certificate is REJECT
 V4     LATER                 product call due M7 exit; Rolldown exports no graph facts
 V5     ADOPT-BEFORE-FREEZE   only the slot rule (F20), before the A3 gate
   V5.1 REJECT                dev/test profiles cannot REBASE onto build units
 V6     REJECT                N13 + Frozen H05; a scan cannot prove it; gain is small
 TK     REJECT                as a reason to change contracts now; the thesis is LATER
 P1.1   REJECT                false premise (surviving ids); A1h join passed at 100.000%
 P1.2   LATER                 lazy-deopt form is an A4 gated part (H29), not an A3 item
 P1.3   ADOPT-BEFORE-FREEZE   F20 only; the new sections are appends with no freeze point
 P2.2   REJECT                2 new parts fail; the A1 part is ALREADY (M4)
 P3.2   LATER                 re-tier policy is routed to K-A4P; PGO driver after A3
 P4.1   ALREADY               D17 rule, S2b lane L8, S3 at M8; 2 parts REJECT
```

```text
 What the report asks            What the plan says today (M)
 ------------------------------  ------------------------------------------------------------
 "widen H01, H05, H08, H30,      H01, H05, H08, H30 model: Frozen 2026-11-05 (M1 exit)
  H35, H37 before A1h and A3     H37: Draft, freezes at A4 start   (A1h is not a freeze gate)
  freeze"                        H35 container core: freezes at the A3 gate = M8 exit
                                 H35 code tables + extension section kinds: append-only, no freeze
 so, of the 6 ADRs:              0 need a change before a gate for V1-V6,
                                 except 1 item of H35: the unit-data slot rule (F20)
```

Tally (D: count of the rows above, main items only): ADOPT-BEFORE-FREEZE 2 (V5, P1.3: the same F20 item), CROSS-PROJECT 1, LATER 4, ALREADY 2, REJECT 4. One sub-item is ADOPT (V1.3: the oxc asks).

**Main result (D).** No V item moves the two speed lines that the owner set.
- The JetStream 3.0 gap (0.614) is code load, promise, RegExp and JSON (M: R35:55-61). R35 says "No lever in this report is for L6 AOT" (M: R35:363).
- V8 13.8 `--jitless` makes no machine code at run time (M: R35:46-53). V1-V6 feed A3-A5 code only (D).
- The one toolchain item with a measured speed value is not in the report: a preparse mode or a re-enter API in the parser crate (R35 A2 PREPARSE, +3.63% on the list after A1; M: R35:370).

## 1. The freeze gates: where they are and when they close

```text
 M1 exit            A1h (stage)        M5 start   M5 exit        M7 start       M8 exit
 2026-11-05         due M4 exit        A2 due     K-A3 pre-check A4 start       A3 gate + A4 gates
 ----|------------------|-----------------|----------|--------------|----------------|------->
 FROZEN:            join gate PASS                                H37 freezes   H35 container core
 H01 H05 H08        2026-12-03 (item 4)                           (Schema v0)   H33 IC cell map
 H30 model          item 6 not run                                              H34 unit forms
 H31 API H33 rule                                                               H24 AOT parts
                                                                                H29 A4-built part
                                                                                (lazy-deopt form)
```

| Gate | What freezes there | When it closes | Cite | Mark |
|---|---|---|---|---|
| M1 exit | H01, H05, H08 whole; H30 "model"; H31 API; H33 rule | Closed: 2026-11-05 | Status line 5 of H01, H05, H08, H30, H31, H33; AR:37 | M |
| A1h | Nothing. A1h is a stage (oracle, schema v0, join, 2 reports), due at M4 exit | Join gate PASS 2026-12-03 at 100.000% per group; item 6 (SP-RegionCoverage) is not run | P09:211; `docs/measurements/2026-12-03-a1h-join-gate.md:3-4`; H37:5 | M |
| A4 start | H37 "Schema v0" (the `.ep9h` layout, the key, S1-S9) | With M7. M7 depends on M5 exit. No calendar date (D3: PM is a size only) | H37:7, H37:53; AR:37, AR:93; P09:59, P09:8 | M |
| A3 gate | H35 "container core"; the H33 baseline-AOT IC cell map; the H34 unit finalize forms; H24 "AOT parts"; H31 "Compiled fuse reads" | M8 exit. M5 exit only if D16 = yes; D16 is "No" | H35:7; AR:91-103; P09:214; P11:107 | M |
| A4 gates | H29 "A4-built (gated)": resume in non-T0 code, materialize, the lazy-deopt mechanism; budget numbers | M8 exit | P13 section 5.4 Kind B (H29 row); P09:182 | M |
| No freeze point | H35 "code tables (append-only)": CPU bits, target codes, compat and incompat flag bits, **extension section kinds (0x100 and up)**, RW link kinds. Also the H30 fused HINTED kinds and ref-node kinds, the H31 static fuse list | Never | H35:7, H35:196; P13 section 5.4 Kind A item (4); H30:7; H31:7 | M |

**Must the H37 / H08 / H30 / H35 / H05 changes land before A1h and A3?**

| ADR | The report's change | Answer | Why | Mark |
|---|---|---|---|---|
| H37 | Symbol-keyed records in place of byte spans | No. The gate is A4 start, not A1h | The key part is open until A4 start (H37:53). No codegen reads hints before A4 (H37 S9, line 47). No project gives a surviving id today (section 2, V1.2) | M |
| H08 | Bundle-defined ShapeIds | No change needed | A loader that makes run-local shapes and fills RW cells keeps the rule "other ShapeIds are run-local and never appear in AOT text" (H08:23). The wording "the first execution fills the cell" (H08:36) would get a clarify row at A3. Risk: a reviewer may call it a rewrite, G8 +1 (G) | M, G |
| H30 | Cross-module PROVEN | No change now | The rule cell itself leaves the closed-world bundle mode open: "a product call by M7 exit" (P13:467, P13:745). "The provenance set is open" (H30:24). A later mode "is a new preset or a new guard-table row" (P13:113) | M |
| H35 | Lift the 64 cap; 3 new sections; reverse map | **Yes for 1 item: the slot rule (F20).** No for the sections | `unit_data_slot` is a header field of the core and the slot is baked into the unit entry code (H35:155; `crates/ep9_unit/src/header.rs:206-208`). A new section is an extension kind: an append, never frozen (H35:119: "a later optional section or flag needs no bump") | M |
| H05 | A lean profile with no source and no compiler | No. REJECT (V6) | Frozen 2026-11-05; "There is no lean runtime in full-ECMAScript mode" (H05:22) | M |
| H01 | An AST entry that shares oxc types | No. REJECT (V1.1) | Frozen; only `ep9_frontend` imports oxc (M via S: H01:40-41; `Cargo.toml:25` M) | M |

So "amend before A1h/A3 freeze" (report L18, L150, L176) is wrong for 5 of 6 ADRs (D). The plan already lists the A3-gate items: F6, F11, F18, F19, F20 all have the freeze point "A3" (M: P13:607, :612, :619, :620, :621).

## 2. V1: byte-span hint join, H03 lowering, the oxc pin (report L112-118)

**Verdict: CROSS-PROJECT.** Sub-verdicts: V1.1 REJECT, V1.2 CROSS-PROJECT, V1.3 STALE + ADOPT.

```text
 ep9 only (can start now)                      needs another project (a dependency each)
 --------------------------------------------  ---------------------------------------------
 a  oxc asks, in speed order (drafts; owner    oxc: preparse mode or re-enter at a function
    sends): preparse / re-enter (new),         offset; eval-context options (#11793); a
    eval options (ready), Function() (ready),  depth limit that a caller can set (#21953;
    depth limit (draft; answer PR #28929)      PR #28929 has a fixed 256)
 b  H37-Q7 text: the 3 join forms for bundles  oxc: an origin table kept by Traverse and
    (ep9c from sources / source map / origin   clone_in; Rolldown: keep it through link and
    ids); decide before A4 start               scope hoisting
 c  a Rolldown/Vite plugin that runs           Rolldown: nothing (public `generateBundle`
    `ep9c build --bytecode` on each chunk      hook); needs ep9c first (A1, M4)
    (after A1)
 d  M4: the H03 TS lowering table (needed for  none
    any TS run)
```

### V1.1 Direct in-memory lowering, `output.format: 'ep9u'`: REJECT

- H05 A2: "Every unit keeps the decoded source text. AOT units always embed it" and A3: each function records its source range (M: H05:29-30). So the text is always printed, and positions must point into the printed text (D). The report's "text only when required by H05" is every unit (D).
- The identity ladder also needs the source: a build-id or bytecode-ABI mismatch falls back to the source section (M: H35:153, H35-Q7). A unit with no text is a LOAD ERROR after an engine upgrade (D).
- Rolldown `output.format` has 7 fixed values and no custom format (M: the public Rolldown reference page for `output.format`, fetched 2026-12-13). Its Rust crate has no semver (M via S: V1-6).
- H01 is Frozen and keeps oxc types out of every pub item (M via S: H01:40-41). ep9 pins `=0.160.0` (M: `Cargo.toml:28-35`); Rolldown main uses 0.162.0 (M via S).
- Gain if it worked: the parse only. oxc parses at 320-680 MB/s (M via S: R04:4), and the A1 code cache skips the parse on a hit (M via S: PR #70). So the gain is small against compile and load (D).
- What works with no contract change (D): ep9c reads the chunk text that Rolldown writes. One parse at build time, zero at run time.

### V1.2 Facts keyed by `(ModuleId, SymbolId / AstNodeId)`: CROSS-PROJECT, not now

- oxc has no such id. "Semantic analysis replaces them with dense IDs ... Synthetically-created nodes may have `NodeId::DUMMY`" (M: oxc@3464a0d1 `crates/oxc_syntax/src/node.rs:57-59`). The mangler "renumbers the node and label IDs" (M: `crates/oxc_mangler/src/lib.rs:321`). The compiler rebuilds scoping after the transformer and the plugins (M: `crates/oxc/src/compiler.rs:195`, `:218`, `:224`, `:347`). `clone_in` gives a dummy id by default (M: `crates/oxc_allocator/src/clone_in.rs:12-16`).
- So the key is new work in oxc (an origin table) and in Rolldown (keep it through link and scope hoisting; Rolldown internals not read, G).
- ep9 needs no key change today: on source input the join is 100.000% per group (M: a1h-join-gate.md:4), and "`ep9c` builds the module graph from original sources, so its output keeps hints" (M: P01:236).
- Value check on the hints themselves (M: `docs/measurements/2026-12-03-sp-hint-precision.md:60-62`, the per-group table):

```text
 group          class-receiver (record form)   slot-found
 ts-compiler    180 / 67,045 = 0.268%          0.154%
 vscode         21,286 / 44,182 = 48.178%      35.933%
 hono           889 / 4,925 = 18.051%          10.416%
```

  On the TS compiler workload a hint names a slot at 0.154% of the nodes. So "100% fact retention across bundling" buys close to nothing there (D). K-A4H can still remove every HINTED consumer at M8 exit (M: P05:381).
- ep9-only part: one text row, H37-Q7 "join forms for bundles": (a) ep9c from original sources (built, 100.000%), (b) a source-map join (the plan says post-v1, P01:236), (c) origin ids (needs oxc and Rolldown). Decide before A4 start with the "shipped bundle" variant of SP-RegionCoverage (M: P09:257 names that variant).
- Cost: ep9 text 0.5 agent-day (G). Other projects: months, in every transform pass (G).
- Risk if done early: an H37 rewrite for a key that no project can fill, plus a second join path to test (D).

### V1.3 The oxc pin and the patches: STALE, with one ADOPT

- STALE: the pin is `=0.160.0` since 2026-12-08 (M: `Cargo.toml:28-35`; M via S: e3b56d60). The 14-day DEPS-BUMP route moves it. "Track oxc HEAD" is REJECT: the exact pin is the D1 = E policy (M: `Cargo.toml:25`; P11:87), and each bump moves measured limits (M via S: H01:29, :53).
- FALSE in the report: the eval-context item is not a patch. It is an ep9 workaround; #11793 has no PR (M via S: V1-9; M: `docs/upstream/oxc-eval-parse-options.md:5-8`).
- PR #28929 as written (a fixed, crate-private 256) does not let ep9 drop patch 0002: ep9 accepts 20,000 AST levels (M via S: V1-8).
- **ADOPT (ep9 part, now):** the D12 note "With an oxc contact: the same plan; local patches weigh less and P1 trips later" would apply if there were an oxc contact (M: P11:98). Order the asks by speed value:

| # | Ask to oxc | Why | ep9 state | Mark |
|---|---|---|---|---|
| 1 | A preparse mode (skip inner function bodies, keep the early errors) or a re-enter-at-offset parse | R35 A2 PREPARSE +3.63% on the list after A1 (D from G factors). P01:182 already names L2 as "Re-enter the parser at a function offset (oxc upstream)". R35 open owner call 9 (A-Q3) is this choice | No draft yet. "the parser crate has no preparse mode" (R35 area A note :462) | M |
| 2 | Eval-context options (#11793) | Drops the E1-E4 workaround | Text "ready (2026-10-21)", not sent | M |
| 3 | `Function()` parameters and body parse | Drops the three-parse check | Text "ready (2026-10-21)", not sent | M |
| 4 | A depth limit that the caller sets | Drops patch 0002 (count 1 of 3) | Text "draft (2026-11-25)"; must answer PR #28929 | M |

- Plan change: a DL row "D12 re-read: drafts go to the owner in the order above"; 1 new draft in `docs/upstream/` for ask 1; R35 A-Q3 gets the answer "ask oxc first, own preparser on `prescan` as the fallback after a P3 or P5 trip" (P3, P5: M at P01:170, :172). Milestone: M4 front-end lane, with L1.
- Cost: 1-2 agent-days for the draft (G). The oxc work is not ep9's (a dependency).
- Gain: ask 1 is the only toolchain item with a number on the V8 13.8 line (+3.63%, D from G). Asks 2-4: 0 speed, less upkeep (D).
- Risk: an upstream "no" or a slow review. The local fallback for each ask exists or is named (D).

**Correction to S section 5 (D).** S says the top lever, lazy compile of eval inner functions (+8.94%), "needs an oxc API to re-parse one function". It does not. L1 keeps each script's arena in a cache and "re-parses once" on a miss (M: P01:181; `crates/ep9_frontend/src/lazy.rs:1-12`), and R35 lever 1 keeps "the full parse today; a preparser in lever 2" (M: R35 area A note :443). So A1 EVAL-LAZY is ep9-only work. Only lever A2 and L2 need the parser crate.

- ADRs and crates: H37 (Q7 text), H01 (no change), `docs/upstream/`, `ep9_frontend`, a new `tools/` plugin after A1.
- Conflict with R35: none. R35 risk text says "`Function.prototype.toString` and error positions need the source kept with the unit" (M: area A note, lever 1 risks), which goes against V1.1.

## 3. V2: key-order canonicalization and a unit shape table (report L120-124)

**Verdict: LATER** (the shape table, V2.2). V2.1 is REJECT.

### V2.1 Bundle-wide key reorder and `undefined` fill: REJECT

- Own string keys keep creation order, so a reorder changes `Object.keys`, `for-in`, `JSON.stringify` and spread; an added `b: undefined` changes `'b' in o` (D: ECMA-262 OrdinaryOwnPropertyKeys; M via S: V2-6; M via X: X54). The limit is the language, not the engine.
- "Directly targets the 42%" is FALSE: the 42% is the named load plus the named store on every site, mono sites too. The megamorphic probes are about 0.548 G cycles, about 2.6% of TS cycles (M via S: V2-4, from R27:111, R21:347, R29:254-256).
- The report's exit ">30% fewer poly/mega IC misses" is worth at most 0.30 x 2.6% = 0.8% of TS cycles (D), and only if every such site came from key order. No count supports that (M via S: V2-5 UNSUPPORTED).
- R36 S1 has a measured-first shape item that comes before this: dictionary receivers on the SLOW IC case (M: R36:160-168).

### V2.2 A unit shape section that the loader turns into run-local shapes: LATER

- It fits Frozen H08: the shapes stay run-local and the guard still compares an RW cell (M: H08:23, :36). The report's word "pre-seed ShapeIds" (L172) is wrong: a ShapeId in AOT text is allowed for snapshot root shapes only (M: H08:35).
- Most of the claimed run-time gain is built:

| The report's gain | ep9 today | Cite | Mark |
|---|---|---|---|
| "allocate directly at exact inline slot capacity" | The capacity of `new F` objects comes from a scan of F's bytecode at the first construct; CTOR-FIT also counts the constructor chain | `crates/ep9_vm/src/slack.rs:1-14`, `:45-49` | M |
| "zero slack-tracking warmup" | "no instance runs first with another capacity"; a run-time tracker was measured and lost (richards +12.7%, deltablue +9.1% instructions) | `slack.rs:21-27` | M |
| "zero transition steps" for literals | A literal site keeps the result shape; a hit "allocates with the result shape and copies the constants" | `crates/ep9_vm/src/literal_site.rs:1-8` | M |
| constructor root shape | `construct_ic::miss` caches the root shape of the first instance | `slack.rs:13` | M |

- What is left (D): the first-run misses that fill the RW IC cells of AOT code. That is a start-up cost of A3/A4 units only. It is 0 on the JetStream list and 0 on the V8 13.8 line (no unit code runs there).
- An ep9-only form exists (D): ep9c takes the shapes from the PROFILED FactSnapshot of the training run and the H37 classes table ("class id -> decl file:offset, field order, slot count", M: H37:30) and the fused HINTED kind "slot pre-size" (M: H30:24). No Rolldown or tsrs export is needed.
- Not a freeze item: a new section is an extension kind, an append with no freeze point (M: H35:119, :196).
- Trigger: the A3 SIZE-REPORT and a count of IC-cell fills in the first 100 ms of a unit run on STARTUP-SET (a new measure; G that it shows a cost). Milestone: A3 measure, A4 build.
- Cost: 1 counter run, then 2-4 agent-weeks (G). Gain: start-up only, not sized (G). Risk: a pre-filled cell that names a shape of another realm or a wrong prototype; cover with the GC-stress and realm tests of the A2 gate (D).
- ADRs and crates: H35 (append fill), H08 (clarify row), `ep9_unit`, `ep9_vm/src/unit_loader.rs`, `ep9_aot`.
- Cross-project (optional): a tsrs or Rolldown layout export. Not needed (D).
- Conflict with R36: none. R36 G5 keeps the RW-cell guard for the same reason (M: R36:74).

## 4. V3: the oxc linter + tsrs as a soundness gate (report L126-130)

**Verdict: ALREADY** for VERIFIED regions. The oxc linter certificate is REJECT.

- D17 (d) is the same idea with the prover inside ep9c: "ep9c finds and proves regions in normal code; each fact has a static proof, a check or a fuse; failure runs generic code" (M: P11:108). The rule picks at M7 exit (M: P11:108; P09:189).
- An outside certificate is trusted input. A wrong one removes tag checks, which gives type confusion (D). Units are trusted code like native addons (M: P11:92, D6), and for untrusted units v1 runs from SOURCE only (M: P13 section 9, the D6 row). So the prover stays in ep9c, or ep9 checks the certificate again (D).
- The oxc linter's type-aware rules return diagnostics only; there is no fact output (M via S: V3-4).
- The coverage data says real apps will likely fail the first kill rule (G from M): K-A5v-cov trips when the hot-time share in regions is below 15% on 2 of 3 groups (M: P05:383). R18 measured 0-11% of CPU time in tsc, hono, zod and date-fns, and 24-39% in the vscode diff engine (M: P11:138). The estimated real-app gain is +0.2-3.7% (M: P11:139).

```text
 ep9 only (now)                                   other project
 -----------------------------------------------  ------------------------------------------
 run A1h item 6, SP-RegionCoverage (not run;      the oxc linter: a perf-lint rule set as
 route A1H-ITEM5-6-HINTSET; due M4 exit)          diagnostics (no engine contract); ep9 can
 -> K-A5v-cov -> the D17 rule at M7 exit          give the pattern list (R36 S1, C1)
```

- Cost: 1 VM job; the plan budget is <= 1 PM (M: P09:257). Gain: it decides P4.1 with data, months before M7 (D).
- Risk: none for the engine. The lint preset that the outside report names has no source (M via S: V3-6).
- ADRs: none now. H30-Q5 and H31-Q4 stay at "M7 exit (D17 rule)" (M: H30 Q5 row; H31:124).
- Conflict with R35/R36: none.

## 5. V4: a Rolldown world seal and effect summaries (report L132-136)

**Verdict: LATER.** Trigger: the closed-world product call at M7 exit (M: P13:745) and the T2 design ADR. The Rolldown half is CROSS-PROJECT.

- The rule the report cites keeps the mode open: "This rule does not decide the closed-world bundle mode (section 9: a product call by M7 exit)" (M: P13:467). R19 LRN-07 (b) already routes the input memo: a declared open interface, an in-band fallback marker, the two-bundle trap; due "M7 exit (product call)" (M: R19:162).
- FALSE parts:
  - "all 22 H31 fuses": the registry has 11 static fuses and 3 dynamic descriptor kinds (M: `crates/ep9_vm/src/fuse.rs:200-212`, `:138-145`).
  - A scan cannot prove "no eval, no `new Function`, no prototype write": `%Function%` is `f.constructor`, keys can be computed, code can load at run time (D; M via S: V4-5).
  - Rolldown purity trusts user annotations, so it is not a proof (M via S: V4-3). It exports none of it (M via S).
- The gain is narrow: an InvalidatingFuse costs zero on the fast path; only a GuardFuse costs "One load + branch", in AOT-jitless code (M: H31:28-29). CHA is already a fused HINTED kind (M: H30:24; H31:37).
- The run-time half is built: `HostEnsureCanCompileStrings` runs before every eval and `Function` compile and may throw (M: `crates/ep9_vm/src/abi/script.rs:88`, `:189`, `:300`). A host policy plus fuses is the sound form of a seal (D).
- Effect summaries (D): a summary of one function body is a fact about immutable bytecode, so it holds once the callee identity is guarded. It needs no world seal and no Rolldown call graph. ep9c can compute it over its own module graph (M: P05:292). But a JS body with any property read can run a getter or a proxy trap, so few functions get a clean mask without a shape guard (G). It is an input for the T2 design ADR, with R36 note F3 ("a generic op is an effect and a GC point", M: R36:175).

```text
 ep9 only                                         other project
 -----------------------------------------------  ------------------------------------------
 now: nothing to build. Add the R37 inputs to     Rolldown: an export of reachability and
 the LRN-07 (b) memo: host policy + fuses, not    side-effect results (none today); it would
 a scan; fuse count 11; jitless-only gain         be a hint source, never PROVEN
 M7: product call; effect masks in the T2 ADR
```

- Cost now: 0.5 agent-day of text (G). Gain now: none (D). Risk of acting early: a PROVEN fact that outside code breaks. The plan's own evidence is a bundler bug class: 472 of 3,432 forms wrong, 164 crashed (M: P13:467).
- ADRs later: P13 section 9 (decision row), H30 (a preset or guard-table row, an append), H35 (a manifest = an extension section or an incompat flag bit, an append).
- **Conflict with R36 (M).** The JetStream driver itself sets a Proxy as `__proto__` of 3 objects, and that pops fuse 6 in every realm (R36:137). A static seal would mark this program "not sealed". R36 C1 fixes the real cost with a narrower fuse (fuse 11), a run-time fix. Also 1 of 11 static fuses is wired and no compiled reader exists (R36:76), so "fuses start proven-intact" has nothing to speed up yet (D).

## 6. V5: PGO flow and the 64-slot cap (report L138-142)

**Verdict: ADOPT-BEFORE-FREEZE** for the slot rule (V5.2). V5.1 is REJECT as written.

### V5.1 Zero-config PGO from `vite dev` / `vite test`: REJECT as written; the build-output form is LATER

- REBASE matches a function by "digest (bytecode body + source-text hash)" (M: P13:438-439). Vite dev and Vitest run transformed module text through `new AsyncFunction` (M via S: V5-3). That text differs from the hoisted, minified build chunk, so the digests do not match (D).
- That path is also the `Function` path, so it makes no unit at all (D). "HMR units exhaust 64 slots" (L142) has no base: dev code holds no unit slot (D).
- What works with ep9 alone (D): train on the built output. `build -> ep9 run --profile-out (tests on the bundle) -> ep9c build --opt --profile`. Step 1 exists as a flag (M via S: V5-1); ep9c and REBASE are A3 work (M: P05:291; P13 C-21). Wrapping the 3 steps is a job for a Vite build wrapper (CROSS-PROJECT, small).
- Trigger: A3 (the `.ep9prof` container and REBASE), value at A4 (K-A4P, FV2). A replayed profile can cost steady state: Leyden replay gave 20-40% slower steady state, so RUNTIME always wins (M: P05:304; P13 F-R6).

### V5.2 The 64-slot cap: ADOPT-BEFORE-FREEZE (gate: A3, M8 exit)

- TRUE: `UNIT_DATA_SLOTS: u8 = 64` (M: `crates/ep9_unit/src/header.rs:206-208`). ep9c gives slots 1-63; "64 or more gives BYTECODE, and a slot in use gives BYTECODE at load" (M: P13:697). The code still runs, as bytecode (D).
- Why before the gate: the slot is a header field of "container core" and an immediate in the unit entry code, `x27 = [[x28 + CX_UNIT_DATA] + 8 * slot]` (M: H35:155). After the A3 gate a change is a Frozen-part rewrite and every older unit loses its native code (D).
- The plan already has it: F20 has the freeze point "A3" (M: P13:621), and C-20 says "the slot word is the path if many independent units must share one isolate" (M: P13:697).
- The measured cost of the slot word (M: P13:697; D for the differences): stream 0.317 - 0.241 = +0.076 ns per entry; chain 0.402 - 0.335 = +0.067 ns per entry (mac a64).
- The real use case (D): one Rolldown build with code splitting can give more than 63 chunks, and pre-built dependency units add to that. Whether ep9c makes 1 unit per chunk or 1 per build is not written (G).
- Change: add one line to the A3 gate list: "F20 decision row with a test that loads 64 or more units into one isolate; each loads native, or the row says why BYTECODE is accepted". Name the unit-unload question with it: `Runtime.units` and `Runtime.infos` are never freed (M: `crates/ep9_vm/src/runtime.rs:252`, `:257`; R35 lever A9 UNIT-FREE, route RT-UNIT-FREE, M: R35:440).
- Cost: 1-2 days with a measure (the plan's own size, M: P13:697 row) plus 1-2 agent-days for the test (G). Gain: no speed; it keeps native code for unit 64 and up. Risk: +0.07 ns on each unit entry if the slot word wins (M).
- LRN-05 (the inlinee -> inliner index) and LRN-04 (one registry for `codegen_flags`) are routed: "A3 (name), A4 (index)" and "A3" (M: R19:159-160). ALREADY.
- ADRs and crates: H35-Q9, P13 section 9 row "Unit-data slot rule", `ep9_unit`, `ep9_vm/src/unit_loader.rs`.
- Conflict with R35/R36: none. R35 A9 agrees that unit freeing is open.

## 7. V6: a lean profile with no source and no compiler (report L144-146)

**Verdict: REJECT** for v1. A later owner call can reopen it after the M8 G15 size report.

- H05 is Frozen: "There is no lean runtime in full-ECMAScript mode" (M: H05:22). User decision 2 is full ECMAScript (M: P11:22). M8 exit 9 needs the same test262 pass set in every shipped mode (M: P09:183). A lean mode is a second semantics (D).
- The proof is not there: a scan cannot show "no eval, no `toString`"; `toString` also runs through `String(f)`, a template and `f + ""` (D; M via S: V6-2).
- A unit with no source loses the SOURCE step of the identity ladder (M: H35:153) and error positions (D).
- Vite dev and Vitest need the compiler (they run modules through the `Function` path; M via S: 3.4), so a lean host cannot run them (D).
- Gain: small. "Hermes's compiler is 2.4 of its 6.0 MB" (M: H05:45). No ep9 size number exists for the front-end share at this head (not read; G).
- ep9-only part that is built: the host hook that refuses code from strings (M: `abi/script.rs:88`, `:300`). That gives a Workers-like host its policy with no contract change.
- Cost of the lean mode: an H05 and N13 rewrite (G8 counts it), a second test262 mode, a second fuzz matrix: 2-4 PM (G).
- **Correction to S V6-2 (D).** S says the lean profile "works against lazy compile" (R35 A1). The link is weak: `ep9c` units carry eager bytecode and L1 applies only to source loaded at run time (M: P01:185), and a lean host forbids that source. The real conflicts are the 4 bullets above.

## 8. TK: the "Key Architectural Takeaway" (report L167-176)

**Verdict: REJECT** as a reason to change contracts now. The thesis itself is LATER (it is already the plan's shape).

| Part | The claim | Judgment | Evidence | Mark |
|---|---|---|---|---|
| TK-a | Standalone ep9 tops out near a Maglev/DFG-class tier: ~50-55% of V8 full on micro kernels, ~90-100% on compiler code | ALREADY the plan's claim: no T3 in v1 (P09:199), D15 = (a) (P11:106) | 54.6% is D from R06 (13.98x vs 25.6x); "90-100%" rests on 1 workload on 1 host (M via X: X46b) | M, D |
| TK-b | Fusing with oxc, Rolldown, the oxc linter, Vite "changes the game" | Not supported by ep9's own numbers | Guard removal gives 2-8% (P11:144). Regions cover 0-11% of CPU in real libraries (P11:138). Slot hints: 0.154% on ts-compiler (sp-hint-precision). Megamorphic probes about 2.6% of TS cycles (S V2-4). N10 rejects "AOT with TS types beats V8 in general" (P11:106) | M |
| TK-c | Make the P1 contract changes now, before A1h and A3 freeze | FALSE premise on the gates (section 1) | 4 of 6 ADRs froze on 2026-11-05; H37 freezes at A4 start; new H35 sections are appends | M |

- The plan already has the seams the thesis needs (M): HINTED as a fact source (H30:24), VERIFIED reserved (P13 section 4.4), the closed-world mode reserved (P13:745), ep9c on original sources (P01:236), a facts section in the unit (P13 F-R1).
- Each "fusion" item depends on data that Rolldown, the oxc linter and Vite do not export today (M via S: 3.3-3.5). Each one is a dependency on another project (D).
- "V8 and JSC can structurally never access" toolchain facts is too strong: V8 takes a compile-hint comment, and node and Bun keep code caches (M via X: X12).
- What to keep (D): (1) the oxc front-end asks of V1.3, which serve the speed line now; (2) a build plugin that makes A1 bytecode units from Rolldown chunks, which is the first real link to the toolchain and needs no contract change; (3) the 3 product calls at their plan dates (closed world and D17 at M7 exit; K-A4H at M8 exit).
- Conflict with R36: R36 judged a guide of the same kind: "ADOPT 0", "The guide gives ep9 no new mechanism" (M: R36:45, :49). Part II is the same case: 0 new mechanism to build now, 1 freeze item that the plan already lists (D).

## 9. The roadmap rows

| Row | Verdict | Reason | What replaces it | Mark |
|---|---|---|---|---|
| **P1.1** Pivot A1h to symbol-keyed `ep9_toolchain_facts`; exit "100% fact retention across Rolldown bundling" | REJECT | No surviving id exists in oxc (V1.2). The A1h join passed at 100.000% on source input. H37 freezes at A4 start, not before A3. A new crate for facts doubles `ep9_facts` + `ep9_hints` (D) | H37-Q7 text before A4 start; SP-RegionCoverage with its shipped-bundle variant | M, D |
| **P1.2** Shadow-stack-safe lazy deopt before the A3 freeze | LATER | The lazy-deopt mechanism is the H29 part "A4-built (gated)"; it freezes at the A4 gates, M8 exit (P13 section 5.4 Kind B). The build refusal is temporary, "until the H29 A4 part proves a lazy-deopt form" (M via E: E7b). "V8 and SpiderMonkey migrate to post-call checks" is FALSE: all 3 engines patch code (M via X: X37b), which does not fit read-only unit text (D). Linux lists a WRSS feature bit that a process can turn on (M: the Linux kernel docs page on x86 shadow stacks); that it lets a runtime write both stacks is G. Reviewer A owns E7 | Add the candidate forms (swap + shadow-stack write, a check after the call) and a CET/GCS criterion to the H29 A4 part text | M, G |
| **P1.3** Container v5: lift the cap, shape table, seal + effect section, reverse map, one-registry hashes | ADOPT-BEFORE-FREEZE for F20 only | F20 must be decided before the A3 gate (V5.2). The 3 new sections are extension kinds: appends with no freeze point (H35:119, :196). LRN-04 and LRN-05 are routed to A3 (R19:159-160). Exit ">64 units load natively" is a fair A3 test | The A3 gate list gets the F20 test line | M |
| **P2.2** Direct Rolldown `format: 'ep9u'` + shape canonicalization + A1 snapshot; exit G13 >= 2x and ">30% fewer poly/mega IC misses" | REJECT (2 new parts); ALREADY (the A1 part) | No-text lowering fails H05 and H01 (V1.1). Key reorder is observable and worth <= 0.8% of TS cycles (V2.1). G13 and the snapshot are M4 exit items 2 and 8 (P09:130, :136); the A1 code cache merged (M via S) | After `ep9c build --bytecode` exists (A1, M4): a plugin on the public `generateBundle` hook that runs it per chunk. 3-5 agent-days (G) | M, D |
| **P3.2** Smooth hybrid re-tier + zero-config PGO in a Vite build wrapper; exit FV2 with no mid-run dip | LATER | The re-tier items are in the plan as open rows with deciders: the start-up delay, queue cap and load-scaled thresholds at the A4 gate (P13:750, LRN-02); the give-up rule and the re-tier cost measure with the fallback "re-tier through aot-baseline, or T2 with probes" at K-A4P (P13:751, LRN-01, LRN-03). The .NET "+11%" is on the wrong path (M via X: X41); the risk stands on .NET's 2 written reasons. The PGO half: V5.1 | K-A4P decides with data (M8 exit). A PGO step in a Vite build wrapper after A3 | M |
| **P4.1** VERIFIED regions certified by the oxc linter, S2b/S3, LeanCertified, H25 tables | ALREADY, with 2 parts REJECT | VERIFIED: the D17 rule at M7 exit (V3). S2b is not an M8-M10 item: it is M5 scope and lane L8 runs now (P09:57; DL:7028 item 4; DL:7060). S3 is M8 (P09:172). test262 >= 98.5% in every tier is M8 exit 1 (P09:175); T0 is at 99.07% now (M via E). REJECT: the oxc linter certificate (V3) and LeanCertified (V6). H25 pointer tables: D6 = no sandbox in v1, "only an owner request re-opens it" (P11:92) | Run SP-RegionCoverage now (A1h item 6) | M |

**Correction to E (M).** E row E3f says of LRN-01/02/03 "only LRN-04 and LRN-06 entered the plan". P13:750 and P13:751 carry dated notes (2026-11-19, M10-P0 MODES-TEXT-M10) that put LRN-01, LRN-02 and LRN-03 into section 9 as open rows with a decider and a date. They are routed, not adopted as numbers.

## 10. Roadmap inputs, in order

```text
 NOW (M3 + M4 + M5 lanes; no contract change)
  1  oxc asks in speed order: preparse / re-enter (new draft), eval options, Function(),
     a settable depth limit. The owner sends them. A DL row re-reads D12.          [V1.3]
  2  Run A1h item 6, SP-RegionCoverage, with the shipped-bundle variant. It gives
     K-A5v-cov, which decides the VERIFIED-region road before M7.              [V3, P4.1]
  3  Text only: H37-Q7 (3 join forms for bundles); R37 inputs in the LRN-07 (b) memo
     (host policy + fuses, 11 fuses, jitless-only gain).                       [V1.2, V4]

 WITH A1 (M4)
  4  A build plugin: `ep9c build --bytecode` per Rolldown chunk (public hook).  [V1, P2.2]

 BEFORE THE A3 GATE (M8 exit; pre-check at M5 exit)
  5  F20: decide the unit-data slot rule with a test of 64 or more units; name the
     unit-unload rule with it. Already on the plan's A3 list: F6, F11, F18, F19. [V5.2, P1.3]

 AT A3 / A4
  6  Measure IC-cell fills at unit start; only then a unit shape section (append). [V2.2]
  7  PGO on the built output (ep9 run --profile-out -> ep9c --opt); a Vite build wrapper.  [V5.1]
  8  H29 A4 part: pick the lazy-deopt form with CET/GCS as one criterion.          [P1.2]

 AT M7 EXIT / M8 EXIT (product calls, with data)
  9  Closed-world bundle mode; the D17 rule; effect masks in the T2 design ADR.  [V4, V3]
 10  K-A4H (keep HINTED?), K-A4P (hybrid; re-tier policy LRN-01/02/03).        [P3.2, V1.2]

 NOT TAKEN
  -  no-text `format: 'ep9u'`; key-order canonicalization; an oxc linter certificate as
     trusted input; a bundle scan as a proof; dev/test profiles onto build units;
     LeanCertified; an H01, H05, H08 or H30 rewrite for any of these.
```

## 11. Limits of this review

- Read only. Every cost is G. Every gain is D or G; the R35 gains are D from G factors (M: R35:365).
- Not read by me: Rolldown and Vite source; the oxc issue and PR pages (M via S); H01:40-41, R04, R21, R27, R29 lines (M via S); the SpiderMonkey and V8 deopt lines (M via X).
- P13 has 943 long lines. I read sections 0, 4, 5.4, 6, 7.2 and 9 in full and searched the rest; a rule in another section can change a detail (G).
- GR-9 (m17-p8) is not in the repo; the speed numbers used here are the m17-p7 ones in R35.
- Whether ep9c makes one unit per chunk or one per build is not written in the plan lines I read. It sets how fast 63 slots run out (V5.2).
- The D16 state ("No") is read at P11:107. I found no later DL row that changes it in a scan of DL lines 6900-7102 (M for the scan; the scan used 6 search words).
