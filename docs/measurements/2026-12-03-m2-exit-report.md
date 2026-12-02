# M2 exit report (2026-12-03)

- **For:** the owner. [ADR README §2](../adr/README.md#2-status-and-life-cycle) says the milestone report tells the user about each move to Frozen. No ADR changed its Status in the tag tree since `m17-p0`; section 9 lists the one Frozen-part amendment that waits for the T1 lane. Section 12 holds the owner items.
- **Milestone:** M2 = the interpreter milestone ([09 §2.2](../plan/09-milestones.md#22-scope-and-exit-criteria), the 10 M2 exit items, and the D11 row of `cargo xtask m2-exit`). Item 10 is read by option R on Linux x64 (decisions log RD-4; the 09 item 10 note of 2026-11-30).
- **Frozen candidate:** C = `63075f7a5f0283db54fc7657859b83267d3cf65c` (tag `m17-p0`, car 1). The M2 engine line held on C twice: GR-1, then the exit read of record XR-1 (decisions log XR1-READ).
- **Head:** the columns ran at TT = `82f47853c0a2790da28f1f14e9f711d38fd4e6bd` (origin/m2/m16 after push B3; decisions log M2X-OPTR). `git diff --stat C TT` outside `docs`: 9 files, all in `fuzz/`, `infra/fuzz/` and `tools/xtask/` (the worker-line merge 65ee2db2 and the xtask option-R merge fac097d7). `crates/`, `Cargo.toml`, `Cargo.lock`, `.github`, `expectations`, `third_party`: 0 lines (MODES-CHECK-w63). So the engine code is the code of C. From E1 to the tag nothing lands on m2/m16 (the freeze of M2X-TICKET), so the rows of the tail and this report are on the side branch `m2m16/m2x-tag`: 4 row commits (M2X-WIN-PRE-2, M2X-WIN-STEP4, M2X-WINVM-PRE, M2X-MAC-PRE), then the report commit 4b23e747 (with the E2 read rows), the fix commit f8a1eff5, and the erratum commit that adds this sentence (decision M6-ORCH-2146). That last commit is Rt, the commit the tag goes on. TT is an ancestor of Rt, and TT..Rt changes only `docs/`.
- **CI:** the exit inputs come from runs on C: the tag CI of `m17-p0`, run 46565611624 (event `workflow_dispatch`, 68 of 68 jobs `success`), and the exit-inputs run 46628341439 (`exit_inputs=all`, completed success; decisions log M2X-EI-READ). The `pathb` run 46824106803 (ladder step 2) was read once and gave no input of record. TT is green: the PR #33 run 46670812033 on TT completed success, 0 unresolved threads. The tag CI of `m2-exit` runs on Rt; the tag message names it. The tag CI run 46956932207 on f8a1eff5 was cancelled as superseded by the erratum commit (decision M6-ORCH-2146).
- **Sources:** [decisions log](../decisions-log.md) §27 (rows XR1-READ, M2X-TICKET, M2X-WIN-PRE, M16-FZKIDS, M16-FUZZ-H-READ, M2X-FZLINE, M2X-FUZZC-PRE, A1H-D1..D7, A1H-HINTSET-PREREG, M2X-OPTR, M2X-WIN-PRE-2, M2X-WIN-STEP4, M2X-WINVM-PRE, M2X-MAC-PRE, and the E2 rows M2X-EI-READ, M2X-FUZZC-READ, M2X-MAC-READ, M2X-WINVM-READ, M2X-READ); [the P-gates exit form](2026-12-01-p-gates-exit-form.md); the m2-exit outputs (scratchpad, `m2exit-{mac-a64,linux-x64,linux-a64,win-x64}.md`).
- **Rule for numbers:** each number names the file or row it comes from. Files that are not in the repo are scratchpad files of the orchestrator (S = the scratch root, T = S/m2/m16/tail). Ratios are the values the tools printed; this report computes no new ratio. A number that this report could not check is marked **(not verified)**.

```text
 C 63075f7a (tag m17-p0) ── tag CI 46565611624 (68/68): --exec, P4
   ├─ XR-1 on ep9-x64 (2 sessions VALID): LINE R HOLDS ── XR1-READ ── linux-x64 --pathb, --line-r
   ├─ exit-inputs 46628341439 (all): memjs x4 ── M2X-EI-READ ── --mem, --jetstream (its win pair read NO AGREEMENT)
   ├─ exit-inputs 46824106803 (pathb, ladder step 2): NO AGREEMENT ── M2X-WIN-STEP4 (no input of record)
   ├─ ep9-win-x64 (Windows Azure VM, ladder step 4): S1 + S2 VALID ── compare paired 9V45 ── M2X-WINVM-READ ── win-x64 --pathb
   ├─ FASTDIFF on ep9-arm64 (A2): 0 mismatches ── --fastdiff
   ├─ FZKIDS smoke on ep9-x64 (counted false) ── --fuzz (crashes only)
   └─ Mac gate host (owner item O1 = yes) ── GW13 A-jit + A-jitless VALID (gw13-20261203) ── M2X-MAC-READ ── mac --gate
 H cfdec3e7 (C + docs + worker-line merge) ── the counted batch on ep9-x64, 16.5 h, 521.1653 CPU-h ── M2X-FUZZC-READ ── --fuzz
 TT 82f47853 (H + AOT rows + xtask option R + P-gates file) ── PR #33 run 46670812033 green
   └─ E1 pass 2 (E1b): cargo xtask m2-exit x 4 columns at TT on ep9-arm64: ALL-4-COLUMNS-EXIT-0 ── M2X-READ
 m2m16/m2x-tag: TT ─ 4 row commits ─ 4b23e747 report ─ f8a1eff5 fix ─ erratum = Rt ── tag CI ── tag m2-exit (MODES-CHECK-w63 ON PATH)
```

## 1. Result

**Rule.** The M2 exit holds when each of the 4 host columns of `cargo xtask m2-exit` exits 0 (row M2X-TICKET). A column exits 0 when every cell is PASS or N/A, or by the host-cell rule V13-D37: a MARGINAL (no gate host) cell with a Path B 2-box agreement on the pass side counts, and it is read again on a gate host when one exists. The jit TS cell (items 3 and 10, linux-x64) reads by option R (RD-4): "by option R: profiling cost within 3% of the jitless build". There is no tool waiver.

**Result (BRANCH A; E1 pass 2 at TT, 2026-12-02 19:10 UTC = 2026-12-03 03:10 +0800): the M2 exit holds.** `verdict=ALL-4-COLUMNS-EXIT-0` (summary.txt sha256 a77924146d704ca946dc49a51753e2c886d7444857e6be077fa1dcdd23a420df). The 4 columns exit 0: mac a64 rc 0, linux x86-64 rc 0, linux a64 rc 0, Windows x64 rc 0. The Result lines:

- mac a64: "every item PASS (N/A cells are by design): the M2 exit holds on this host."
- linux x86-64: "the M2 exit holds on this host by the host-cell rule (V13-D37): every other item PASS or N/A, and items 1, 2, 6, D11 read MARGINAL (no gate host): AGREE above (...); items 3, 10 read MARGINAL (no gate host): AGREE above; jit TS by option R: profiling cost within 3% of the jitless build (DL RD-4: ...)."
- linux a64: "every item PASS (N/A cells are by design): the M2 exit holds on this host."
- Windows x64: "the M2 exit holds on this host by the host-cell rule (V13-D37): every other item PASS or N/A, and items 1, 2, 3, 6, 10, D11 read MARGINAL (no gate host): AGREE above (a Path B 2-box agreement on the pass side; each is read again on the gate host when one exists, and a fail there reopens M2)."

Item 8 is PASS in each column: 521.1653 counted Fuzzilli CPU-h (the tool prints 521.2 / 500), 0 open unique crashes (section 4).

E1 pass 1 (2026-12-02, the same tool and root) is not the read of record: it ran before the owner word on O1 (mac a64 NOT-RUN, rc 1) and on the step-1 Windows draw (NO AGREEMENT, rc 1). The G3 read (ladder step 2) is not either (section 5).

How it ran:

- Tool: `cargo xtask m2-exit` (`tools/xtask/src/m2_exit.rs` at TT, with option R and the item-8 K6 guard of M2X-OPTR), built and run on ep9-arm64 with `--root` at TT (job sha256 c356efc7, stage sums 3f609e3b, 20 input files). It reads JSON and Markdown inputs only. The `--host` value names the column; no x86 binary ran on arm64. `fork_attest` (root) printed `regress=pinned icu4x=pinned oxc=pinned`. The job printed `compare_commit_is_ancestor_of_root=yes HP_files_changed_compare_to_root=0`.
- One run per column. Common flags (M2X-TICKET; TAIL CB-E1): `--fastdiff` the A2 FASTDIFF JSON on C; `--p-gates docs/measurements/2026-12-01-p-gates-exit-form.md` (committed at TT); `--fuzz` the counted batch record and the FZKIDS smoke record (open crashes in any one count; the smoke is counted false, so only its crashes count).
- Freshness: every input names C or a tree with no change on its path list since C (`m2_exit.rs` fresh lists; each evidence line prints "fresh: an ancestor of HEAD ..."). The exit hold of M2X-TICKET kept the 15 hold paths fixed from XR1-READ to the tag; the freeze kept m2/m16 at TT from E1 to the tag.

| Column | `--host` | `--exec` (tag CI 46565611624) | speed input | `--mem`, `--jetstream` (run 46628341439) |
|---|---|---|---|---|
| mac a64 | aarch64-apple-darwin | `m0-exit-inputs-macos-arm64` | `--gate` GW13 `a-m2gate.json` (head `63075f7a5f02`; M2X-MAC-READ) | `m2-exit-inputs-memjs-macos-arm64` (Mac block B by the GitHub leg, V15-D19, `M2X_MAC_MEM_ROW` = M2X-MAC-PRE) |
| linux x86-64 | x86_64-unknown-linux-gnu | `m0-exit-inputs-linux-x64` | `--pathb` XR-1 `compare.json`, `--line-r` XR-1 `xr-read.json` (XR1-READ) | `m2-exit-inputs-memjs-linux-x64` |
| linux a64 | aarch64-unknown-linux-gnu | `m0-exit-inputs-linux-arm64` | none (Linux arm64 is tracked, not a gate host: 10-quality "Platforms") | `m2-exit-inputs-memjs-linux-arm64` |
| Windows x64 | x86_64-pc-windows-msvc | `m0-exit-inputs-windows-x64` | `--pathb` the ep9-win-x64 compare (sha256 15e1b9f9; M2X-WINVM-READ); no `--linux-pathb` (M2X-WINVM-PRE) | `m2-exit-inputs-memjs-windows-x64` |

### 1.1 The 44 cells

P = PASS, M = MARGINAL (no gate host): AGREE above (counts by V13-D37), R = by option R (RD-4), N/A = not applicable by design, NR = NOT-RUN. Source: the 4 m2-exit outputs of E1 pass 2 at TT (scratchpad, `T/m2x/e1b-out/`). "Want" is the pre-registered pass form (M2X-TICKET, XR1-READ, M2X-WINVM-PRE).

| # | M2 exit item | want | mac a64 | linux x86-64 | linux a64 | Windows x64 |
|---|---|---|---|---|---|---|
| 1 | Octane-7 >= 1.33x QuickJS | P (mac); M (x64) | P | M | N/A | M |
| 2 | v8-v7 7-kernel geomean >= 1.0x node --jitless; each >= 0.8x or the debt rule (09 §5) | P (mac); M (x64) | P | M | N/A | M |
| 3 | TS workload <= 2.8 s (mac); >= 1.0x node --jitless (x64) | P (mac); M + R (linux x64); M (win) | P | M + R | N/A | M |
| 4 | Both G7 memory caps hold | P | P | P | P | P |
| 5 | `language/` >= 95%, `annexB/` >= 90%, 8 built-ins dirs >= 95%; fast paths 0 mismatches | P | P | P | P | P |
| 6 | Splay >= 1.0x node --jitless | P (mac); M (x64) | P | M | N/A | M |
| 7 | The JetStream 3 M2 list runs; ratio recorded | P | P | P | P | P |
| 8 | Fuzzilli 500 CPU-h, 0 unique crashes | P | P | P | P | P |
| 9 | P1, P2 and P4 checked | P | P | P | P | P |
| 10 | Gates 1-3 with all H16/H29 profiling on (jit) | P (mac); M + R (linux x64); M (win) | P | M + R | N/A | M |
| D11 | Gates 1-3 also in the jitless build | P (mac); M (x64) | P | M | N/A | M |

| Column | PASS | MARGINAL AGREE above | of them option R | N/A | NOT-RUN | FAIL | exit code |
|---|---|---|---|---|---|---|---|
| mac a64 | 11 | 0 | 0 | 0 | 0 | 0 | 0 |
| linux x86-64 | 5 | 6 | 2 | 0 | 0 | 0 | 0 |
| linux a64 | 5 | 0 | 0 | 6 | 0 | 0 | 0 |
| Windows x64 | 5 | 6 | 0 | 0 | 0 | 0 | 0 |

Missing-input lines: mac a64 none; linux x86-64 `--gate`; linux a64 none; Windows x64 `--gate`, `--linux-gate`, `--linux-pathb`. They print by design and none changes the exit code (`main` returns `exit_holds(cells, forms)`, `m2_exit.rs`:461 at TT; the missing list is not an input to it): (1) `missing input: --gate ...` prints on a speed host with no GW13 file, so linux x86-64 and Windows x64 print it with a valid `--pathb` (`m2_exit.rs`:567-572; A1 GAP-PROBE gate-missing-on-pathb, decision M6-ORCH-2079); (2) `--linux-gate` and `--linux-pathb` print on Windows x64 because the Windows read of record takes `--pathb` only (M2X-WINVM-PRE).

### 1.2 Evidence per item (short) and its input

| # | Evidence (one line) | Input file, row, run |
|---|---|---|
| 1, 2, 6 | mac: the GW13 readings, section 6; linux x86-64: the XR-1 cells, section 2; Windows: the ep9-win-x64 Path B cells, section 5 | M2X-MAC-READ; XR1-READ (`S/m2/m16/xr1/pathb/end/xr-read.txt` sha256 8e90fc0502f352a9a0496fbc62461ea620d65236bbe4238739969cf3504b7267); M2X-WINVM-READ |
| 3, 10, D11 | mac: TS 2.202 s (jit) and 2.163 s (jitless), upper ends 2.208 and 2.180 <= 2.8; linux x86-64: jitless TS AGREE above, jit TS by option R (R-TS whole interval <= 1.030 in both sessions), section 2; Windows: jit and jitless TS AGREE above at 1.0, no option R, section 5 | M2X-MAC-READ; XR1-READ, `--line-r` (M2X-OPTR); M2X-WINVM-READ |
| 4 | the G7 caps: section 3 | XR1-READ caps; memjs `mem.json` of run 46628341439 |
| 5 | each column: `language/` 23389 / 23726 = 98.58%, `annexB/` 1054 / 1086 = 97.05%, the 8 built-ins dirs 99.61% to 100.00% (preset jit; infra 0). The whole suite at C: 53,069 of 53,616 files pass on each of the 4 targets, 547 fail, 0 skipped (P-gates file, P4 row). FASTDIFF at C: 29 fast paths, 85 cases, 302 runs, 0 mismatches, `dirty` false, every fast path >= 1 case | tag CI 46565611624 `m0-exit-inputs-<target>/test262-exec.json`; S/m2/m16/tail/m2x/fastdiff-out/fastdiff.json sha256 5c4c8daa105dd12dacc8b8a21ffed0d57ca2036e99706ecd71054b61aa0fb7ef |
| 7 | 34 of 34 workloads ran in both builds on each column (the M2 list at the pin, `expectations/jetstream-m2.txt`; 34 of 63). Geomean score ratio to node --jitless, ep9 / ep9-jitless (recorded, no line): mac a64 0.580 / 0.591; linux x86-64 0.497 / 0.502; linux a64 0.565 / 0.574; Windows x64 0.503 / 0.513 | memjs `jetstream.json` of run 46628341439 |
| 8 | Fuzzilli 521.2 / 500 CPU-h, 0 open unique crashes (the counted record at `cfdec3e7`, the smoke record at `63075f7a`, not counted) | section 4 records |
| 9 | P1 not tripped (2 local oxc patches; 1 of 3 source patches against the cap), P2 not tripped (about 1.8 h per bump at most; 3 bumps), P4 not tripped (the 16 files pass in all 8 runs) | [2026-12-01-p-gates-exit-form.md](2026-12-01-p-gates-exit-form.md) (committed at TT, blob 7527a79e) |

## 2. The speed reads: XR-1 on ep9-x64 (linux x86-64)

XR-1 is the exit read of record (RD-3): 2 Path B sessions on C, on the Azure VM ep9-x64, both VALID (`ep9-x64-m17-xr-end-1`, `-2`), 31 paired rounds each, both builds, against node --jitless and QuickJS on the same VM. ep9-x64 is not a bare-metal gate host, so each cell is "provisional" and the words take the V13-D37 host-cell form. Numbers as read (`xr-read.txt`):

| Cell | Pass side | Session 1 median [interval] | Session 2 median [interval] | Word |
|---|---|---|---|---|
| I1-jit Octane-7 vs QuickJS | low end >= 1.33 | 1.9403 [1.9339-1.9455] | 1.9212 [1.9149-1.9235] | PASS, PASS |
| I2-jit v8-v7 vs node --jitless | low end >= 1 | 1.1451 [1.1428-1.1498] | 1.1408 [1.1380-1.1456] | PASS, PASS |
| I3-jit TS vs node --jitless (information, printed in every read) | low end >= 1 | 1.0100 [1.0053-1.0138] | 1.0115 [1.0081-1.0169] | PASS, PASS |
| I6-jit splay vs node --jitless | low end >= 1 | 1.1965 [1.1896-1.2077] | 1.1961 [1.1884-1.2079] | PASS, PASS |
| I1-jitless Octane-7 vs QuickJS | low end >= 1.33 | 1.9708 [1.9675-1.9754] | 1.9727 [1.9649-1.9773] | PASS, PASS |
| I2-jitless v8-v7 vs node --jitless | low end >= 1 | 1.1661 [1.1614-1.1694] | 1.1681 [1.1645-1.1768] | PASS, PASS |
| I3-jitless TS vs node --jitless | low end >= 1 | 1.0287 [1.0216-1.0337] | 1.0242 [1.0177-1.0305] | PASS, PASS |
| I6-jitless splay vs node --jitless | low end >= 1 | 1.1918 [1.1823-1.2067] | 1.2025 [1.1957-1.2112] | PASS, PASS |
| R-TS t(jit) / t(jitless), the same rounds | whole interval <= 1.030 | 1.0178 [1.0069-1.0221] (31 rounds, IQR 2.3%) | 1.0111 [1.0078-1.0145] (31 rounds, IQR 1.1%) | PASS, PASS |

Lines: LINE R HOLDS (24 of 24 cell values on the pass side); LINE A HOLDS (24 of 24; information only); the revert line DOES NOT FIRE. "XR WORD: LINE R HOLDS (exit read of record) - THE ENGINE LINE HOLDS ON m17-p0". Owner rule: "gate try 1/10 PASS"; the count ends (OWNER-GATE-CAP (3)).

Words, as written by the reader:

- items 1, 2, 6; item 3 jitless (as written); item 10 as written (jit, items 1-3); D11 (jitless, items 1-3): "MARGINAL (no gate host): AGREE above"
- item 3, the jit build against node --jitless (printed in every read): "MARGINAL (no gate host): AGREE above"
- item 10 and the jit reading of item 3, TS by option R (RD-4): "by option R: profiling cost within 3% of the jitless build"
- item 4 (the G7 memory caps, both builds): "AGREE holds"

The linux x86-64 column of E1 reads these words through `--pathb` and `--line-r`: items 1, 2, 6, D11 "MARGINAL (no gate host): AGREE above"; items 3 and 10 "MARGINAL (no gate host): AGREE above; jit TS by option R: profiling cost within 3% of the jitless build". The item 3 evidence prints the jit cell against node --jitless (box 1 1.010 [1.005-1.014], box 2 1.012 [1.008-1.017]) as "printed, not read; RD-4", and the option R line "t(jit)/t(jitless) session 1 1.0178 [1.0069-1.0221], session 2 1.0111 [1.0078-1.0145]; the whole interval <= 1.030 in both sessions".

Information only (no line or word uses it): rule 101 t, jit: session 1 t 1.506 (y x1.0621), session 2 t 0.924 (y x1.0376); jitless: session 1 t 1.365 (y x1.0529), session 2 t 1.036 (y x1.0399). y holds every change from m15-p0 to m17-p0, not the car alone.

## 3. Memory caps (item 4)

The G7 caps: ep9 peak RSS at most 1.2x node --jitless and at most 1.8x d8 --jitless, in both builds (the cap values as the XR-1 reader prints them). XR-1 read them on ep9-x64 in both sessions, with the load guard passed (`xr-read.txt`; the max is splay in every cell):

| Cap | Limit | Session 1 max | Session 2 max | Word |
|---|---|---|---|---|
| CAP1 ep9 (jit) vs node --jitless | 1.2 | 0.7468 | 0.7399 | PASS, PASS |
| CAP2 ep9-jitless vs node --jitless | 1.2 | 0.7470 | 0.7408 | PASS, PASS |
| CAP3 ep9 (jit) vs d8 --jitless | 1.8 | 1.2152 | 1.2160 | PASS, PASS |
| CAP4 ep9-jitless vs d8 --jitless | 1.8 | 1.2155 | 1.2176 | PASS, PASS |

The m2-exit item 4 cell of each column reads the memjs `mem.json` of run 46628341439 (one GitHub leg per OS, on C); the largest median peak RSS ratio per cap, as the tool prints it:

| Column | jit vs d8 --jitless (1.8) | jit vs node --jitless (1.2) | jitless vs d8 --jitless (1.8) | jitless vs node --jitless (1.2) | Word |
|---|---|---|---|---|---|
| mac a64 | 1.375 (earley-boyer) | 0.822 (splay) | 1.319 (splay) | 0.822 (splay) | PASS |
| linux x86-64 | 1.273 (splay) | 0.788 (splay) | 1.273 (splay) | 0.788 (splay) | PASS |
| linux a64 | N/A by design (no linux-arm64 V8 in jsvu, DL:5351; V15-D18) | 0.798 (splay) | N/A by design | 0.797 (splay) | PASS |
| Windows x64 | 1.171 (splay) | 0.851 (splay) | 1.171 (splay) | 0.851 (splay) | PASS |

The Mac memory unit (block B) did not run on the Mac: its GitHub `memjs-macos-arm64` leg stands in (V15-D19; `MAC_MEM_ROW` = M2X-MAC-PRE; E1 set `M2X_MAC_MEM_ROW=M2X-MAC-PRE`, and the summary prints "--mem from the memjs-macos-arm64 leg by DL row M2X-MAC-PRE (V15-D19)").

## 4. Counted fuzz (item 8)

Pre-registered before the data: M2X-FUZZC-PRE (DL, pushed with B2 at H = `cfdec3e76b68e9cb5f035613cb01459dfa200aff`). Read once by M2X-FUZZC-READ. CPU-h by K6 (M2X-FZLINE): the record `cpu_hours` = the REPRL child-seconds / 3600 (the children seen, cut to JOBS), not seconds x JOBS. The m2-exit item-8 guard (M2X-OPTR) takes a counted Fuzzilli record only with whole `child_seconds` <= seconds x workers and |cpu_hours x 3600 - child_seconds| < 0.5; the tool took this record (item 8 PASS in each column).

| Tool | Campaign | Preset | Commit | Seconds x JOBS | Child-seconds | CPU-h | Crashes | Record |
|---|---|---|---|---|---|---|---|---|
| Fuzzilli (counted) | fz-20261201-ep9-x64-134351 (the job names it fzc-20261201-ep9-x64-134351) | jit + `EP9_REPRL_GC_STRESS=16` | H `cfdec3e7` (the m2/m16 head at the start) | 59,400 x 32 (record `seconds` 59402) | 1,876,195 | **521.1653** (target 500) | **0** | S/m2/m16/tail/fuzz-c/got-x64/records/fuzzilli-record.json sha256 ffd29382f8d765b6607dcab7a77e2edb0edf81217a2c3e1dcf8cf1862a5c4ac7 |
| Fuzzilli (smoke, counted false; only its crashes count) | fz-20261201-ep9-x64-kids (M16-FZKIDS on C + worker-line patch) | jit | C `63075f7a` | 25 min x 32 | 37,082 | 10.3006 (not counted) | 0 | S/m2/m16/lanes/exit/kit/smoke-out/record.json |

- The batch: ep9-x64 alone (rule 124), the job `job.sh` sha256 91bb4db7 (the row value), job start 2026-12-01 13:39:02Z (`BG STARTED 2026-12-01 21:39:02 +0800`, decision M6-ORCH-2094), prep start 13:39:17Z, campaign start 13:43:51Z, campaign end 2026-12-02 06:14:17Z, `counted=true`, `child_sample_s=5`. At the start: the head check (`head_is_m2m16=yes`), the row check (`row=M2X-FUZZC-PRE`), the hold-path check (`fresh=equal`, 15 paths, base m17-p0), `fork_attest` regress, icu4x and oxc pinned. Checks during the run: `phase=campaign`, 31 or 32 REPRL children, `scratch_free_min_gib=3460` (decisions M6-ORCH-2102 to -2121).
- The end (`T/fuzz-c/got-x64/summary.txt`, sha256 feedc0f3a389cfec2f118b101729a731b2683e15d3e3e611a8cbc1a0de29b869): run.sh exit 0, coverage 4.56% to 19.12% (991 lines), 15,640,761 execs, 0 crash files, 0 sealed, 0 left plain; `verdict=PASS`; `fuzzilli_clean=yes`; `SEALED FILES: 0 ()`; `fuzzilli_children: first_300s_max=15 max=32 mean=31.58`; record `counted: true`, `dirty: false`, 32 workers, `crashes: []`. No cargo-fuzz (the counted batch is Fuzzilli only).
- **The job end, said plainly.** The job's first end read `verdict=FAIL ... FAIL(record)` (its exit code is not in the cited files; **(not verified)**): its `post_fuzzilli` step saw a live lane process right after the KILL of the REPRL children and skipped its post step, so the record stayed in the fuzz out dir (decision M6-ORCH-2122). The kit README §5 recovery `job.sh summarize` ran with no lane process left and gave the PASS above on the same `out/`. No fuzz ran again. `post_fuzzilli` is in the byte-equal seal set of the M16 kit, so the fix goes with the month-end fuzz kit (route JOBSH-POSTSTEP-RACE, section 11). ep9-x64 was deallocated after the get (decision M6-ORCH-2122; **(not verified)** here).
- Every crash file is sealed on the VM to `fuzz/crash-recipient.pem` (sha256 d5e96993...); this report names sealed files only by name and never opens one. There were none.
- The smoke (X1): `verdict=FULL (all 32 children from 597 s after the start; max 32, mean 24.63)`; `selftest_exit=0`, `run_sh_exit=0`; `crash_files=0 sealed=0 plain_left=0` (decision M6-ORCH-2082; row M2X-FZLINE).
- No arm64 record: no arm64 counted copy ran (rule 124 (5); RAM of ep9-arm64; row M2X-FUZZC-PRE). The month-16 health run M16-FUZZ-H read its x64 half (256.2133 CPU-h, counted false, 0 crash files; row M16-FUZZ-H-READ); its arm64 half is owed after the tag (section 11).
- Fuzz ledger (S/m2/fuzz/ledger.md, 53 lines before E2, 55 after): E2 added 2 rows in date order: the M16-FUZZ-H ep9-x64 row (run 2026-11-30; row M16-FUZZ-H-READ: "This row goes first so the fuzz ledger stays in date order") before the m17-p0 fuzz.yml 46578933451 row (now line 54), and the M2X-FUZZC-READ row (2026-12-02, line 55) after it. Cell 2 of neither row starts with `m17-p0 (` (tag.sh check 8 reads such rows as fuzz.yml rows of the previous tag): the file has 1 such row and 0 `pending` cells.

## 5. Windows x64 (the M2X-WIN-PRE ladder, then the Windows Azure VM)

09 §2.2 (09:66): from M2 on, Windows x64 is read against Linux x64 on the same hardware class; the tool prints that ratio with "the interval >= 0.9 needed, 09:66". The win-x64 speed cells read Path B legs; a cell takes the same-model form (V15-D16, V16-D27) only from 2 Linux x64 legs of one CPU model and a Windows leg of that model in one GitHub run. Row M2X-WIN-PRE fixed a ladder before the data.

```text
 step 1  run 46628341439 (all on C)    pair 9V45 (l1, l3, w3) drawn                 E1 pass 1: items 1, 2, 3, 10, D11 NO AGREEMENT (void rows), 6 AGREE above
 step 2  run 46824106803 (pathb on C)  l1 Xeon 8573C; l2, l3, w1 7763; w2-w4 9V74   G3 read: items 1, 2, 6, 10, D11 NO AGREEMENT, 3 AGREE above
 step 3  dropped (M2X-WIN-PRE-2: it needs a merge into m2/m16, which the freeze forbids; 6 Linux legs fix the draw, not the void rows)
 step 4  ep9-win-x64 (O2 default (a)): S1 + S2 VALID ─ compare paired 9V45 ─ E1 pass 2: items 1, 2, 3, 6, 10, D11 AGREE above (rc 0)
```

**Steps 1 and 2 (GitHub runners).** Run 46628341439 (`exit_inputs=all` on C, ref `m2m16/car1-merge`, attempt 1 for every leg; one download into a new empty dir; row M2X-EI-READ):

| Leg | CPU | Role | Checks (both builds) |
|---|---|---|---|
| Linux l1 | AMD EPYC 9V45 96-Core | Linux pair (pathb-linux.json `paired`) | commit_ok, 31 rounds, load guard before and after pass |
| Linux l2 | AMD EPYC 9V74 80-Core | unpaired, no value | the same |
| Linux l3 | AMD EPYC 9V45 96-Core | Linux pair | the same |
| Windows w1 | AMD EPYC 9V74 80-Core | Windows Path B pair (pathb-win.json `paired`) | the same |
| Windows w2 | AMD EPYC 9V74 80-Core | Windows Path B pair | the same |
| Windows w3 | AMD EPYC 9V45 96-Core | the Windows leg of the Linux pair model | the same |
| Windows w4 | AMD EPYC 9V74 80-Core | unpaired, no value | the same |

The pair was drawn, but the tool read NO AGREEMENT by void rows: 19 of 28 item-1/2 rows had IQR > 5% (row M2X-WIN-PRE-2). This run still gives `--mem` and `--jetstream` of all 4 columns. Run 46824106803 (`exit_inputs=pathb` on C, attempt 1, read once in a new empty dir; row M2X-WIN-STEP4) drew no same-model pair without void rows. Neither run gives the win-x64 `--pathb` of record. The option-B branch `m2m16/win-optb` (ba3120ff) is parked (route WIN-OPTB-PARK).

**Step 4 (the Windows Azure VM; rows M2X-WINVM-PRE, M2X-WINVM-READ).** ep9-win-x64: the ep9-x64 class, Windows Server 2025, AMD EPYC 9V45 family 26 model 2, 32 CPUs; not a gate host, so every cell is provisional. Kit `win-session.sh` c93a9002 (the row value). Host check H1 on `m15-p0`: h2 VALID (checks only). Then 2 timed sessions on C, each from its own VM start, the VM alone, ROW_REF 73bdd6f2 (decisions M6-ORCH-2136, -2138):

| Session | win-check | Facts (win-check lines) |
|---|---|---|
| S1 (`out-1`, host id az-win-x64-m2x-1, started 2026-12-02T09:10:14Z, job end 10:30:21Z) | `SESSION CHECK out-1: VALID` | commit C clean, affinity mask C (CPUs 2, 3) parent and child, the VM alone at the start and before and after the timed runs, fork_attest pinned before and after, both builds, 31 rounds, load guard before and after pass, EPYC 9V45, 30 kernel rows per build, no void kernel row (IQR <= 5%), 8 m2gate readings none void |
| S2 (`out-2`, host id az-win-x64-m2x-2, started 10:33:42Z, job end 11:53:33Z) | `SESSION CHECK out-2: VALID` | the same |

S3 (the one rerun slot) was not used. C1 compare (once, on the Mac, by `readLeg` + `compare()` of `.github/scripts/exit-inputs.mjs` at TT, sha256 663bf9b0): schema ep9-pathb-compare/v1, platform win32-x64, commit C, result `paired` (AMD EPYC 9V45), 4 box checks ok (31 rounds, load pass), 8 cells, no `legs` block; compare.json sha256 15e1b9f95a9a6b36b5d25ce7c78ceb69f9da0719df37781a96e0efc4f8034d76.

The read of record (E1 pass 2, once, tool and `--root` TT, `--pathb` only): win-x64 rc 0. Each of items 1, 2, 3, 6, 10, D11 reads "MARGINAL (no gate host): AGREE above: no --linux-pathb input (...), so the cell keeps the Path B form (V15-D16): Path B ...". Values as the tool prints them (box 1, box 2):

| Item | jit | jitless |
|---|---|---|
| 1 Octane-7 vs QuickJS (>= 1.33) | 2.201 [2.194-2.211], 2.194 [2.183-2.199] | 2.240 [2.233-2.247], 2.245 [2.238-2.257] |
| 2 v8-v7 vs node --jitless (>= 1) | 1.148 [1.144-1.151], 1.137 [1.133-1.142] | 1.165 [1.162-1.174], 1.167 [1.165-1.170] |
| 3 TS vs node --jitless (>= 1; no option R on Windows) | 1.015 [1.007-1.019], 1.017 [1.014-1.021] | 1.020 [1.017-1.022], 1.036 [1.032-1.043] |
| 6 splay vs node --jitless (>= 1) | 1.254 [1.243-1.261], 1.249 [1.242-1.264] | 1.264 [1.254-1.278], 1.265 [1.255-1.273] |

**The form, said plainly.** This is the Path B 2-box form of V13-D37 (10-quality.md:158), the form the linux x86-64 column takes from XR-1. It is NOT the V15-D16 full form: a same-model Linux x64 reading exists (XR-1, EPYC 9V45, the same VM class, the same C), but the tool frozen at TT reads the V15-D16 form only from the legs of one exit-inputs dispatch and has no input for box sessions. The weaker form is taken because the tool is frozen at TT (M2X-TICKET freeze; M2X-WINVM-PRE). The cells stay "MARGINAL (no gate host)" and are read again on a gate host; a tool input for the box form is route WIN-RATIO-FORM.

**I1, information only (not the read of record; it passes nothing).** Right after E1 pass 2, under the same hand PAUSE: the same win-x64 flags plus `--gate` (the VM session n `m2gate.json`) and `--linux-gate` (the XR-1 session n `m2gate.json`), n = 1, 2 (inputs `T/winvm/i1/SHA256SUMS`). Each of the 12 cells (6 per run) adds "the --gate reading (OPEN): marginal (no gate host ...)"; every Linux x64 reading prints "provisional" (ep9-x64 is not a gate host). The ratio as the tool prints it, "Windows / Linux x64 = q [lo, hi]":

| Part | I1 run 1 (S1 / XR-1 session 1) | I1 run 2 (S2 / XR-1 session 2) |
|---|---|---|
| jit octane7-vs-qjs | 1.135 [1.128, 1.144] | 1.142 [1.135, 1.148] |
| jit v8v7-7-vs-node-jitless | 1.003 [0.995, 1.008] | 0.997 [0.989, 1.004] |
| jit ts | 1.034 [1.024, 1.042] | 1.029 [1.023, 1.037] |
| jit splay-vs-node-jitless | 1.048 [1.029, 1.060] | 1.044 [1.028, 1.064] |
| jitless octane7-vs-qjs | 1.137 [1.130, 1.142] | 1.138 [1.132, 1.149] |
| jitless v8v7-7-vs-node-jitless | 0.999 [0.993, 1.011] | 0.999 [0.990, 1.005] |
| jitless ts | 1.026 [1.018, 1.034] | 1.038 [1.031, 1.044] |
| jitless splay-vs-node-jitless | 1.060 [1.040, 1.081] | 1.052 [1.036, 1.065] |

The lowest interval low end is 0.989 (jit v8-v7, run 2). No part has a whole interval under 0.9 and no interval straddles 0.9. So the one-way stop of M2X-WINVM-PRE (a whole interval under 0.9 = no tag) does not fire, and the open rule call F10 (whether a straddle across 0.9 blocks) does not arise on this data. The 09:66 cell stays OPEN until a gate host reads it.

## 6. The Mac column

The plan names this Mac (m5max-macos, Apple M5 Max) as the only gate host for the macOS speed cells (10-quality §3). A VM cannot measure macOS. The Mac lane needed the owner's word (owner item O1, section 12).

**BRANCH A: M7 done.** The owner's words (2026-12-02): "Okay, you can do it on my Mac" (row M2X-MAC-PRE, pushed at cb37cb00 on `m2m16/m2x-tag`; the freeze keeps it off m2/m16, so gw13 reads it there). The pinned head is `63075f7a5f02`; the 2 release builds of C printed "ep9 build: commit 63075f7a... clean" (decision M6-ORCH-2140).

- **Window gw13-20261202 failed.** 8 tries of A-jit between 20:27 and 23:16 (+0800), all VOID: the before-guard failed (tries 1, 2, 5, 8; load1 up to 9.55), the tool guard read provisional with an inside-unit max load1 up to 24.97 (tries 3, 6, 7), or the after-guard alone failed (try 4: load1 after 14.80 > 3; its inside-unit check was ok); A-jitless did not start; the window ended with 0 VALID (cause.tsv; decision M6-ORCH-2141). Cause: the Mac was in use by other work (compile jobs and desktop apps). The guards worked as designed. By the gw13 README ("both run again in the next day's window") the lane moved to the next day.
- **Window gw13-20261203 held.** The launcher ran under `caffeinate -i` from 00:01. A-jit VALID at try 4 (00:56:15; tries 1-3 VOID by load), A-jitless VALID at try 6 (03:07:17; tries 1-5 VOID by load): 8 VOID tries and 2 VALID in this window, 0 refused starts. `A.status`: "A VALID 2026-12-03 03:07:17 window=gw13-20261203 ... jit try 4 ..., jitless try 6 ..." on the same binaries (G7). The VALID tries: load1 before / after 2.52 / 2.38 (jit) and 2.85 / 2.56 (jitless); inside-unit max load1 4.09 with 1 sample over 4 (VOID at 2) and 3.7 with 0 over; no ep9 process seen and no compile mark at the end of either unit.

Readings (`S/m2/gw12/out/63075f7a5f02/a-m2gate.json` sha256 461eea129b6e47478cce4226f7bdadbc6dd5dce01278931e2154353bfe4dae50; window summary sha256 99992a1905d447e452602daa575c117d1bd6122699d19ffbfa40dd451045fc66; row M2X-MAC-READ). Host m5max-macos (gate host), darwin-arm64:

| Reading | jit: median [interval] | jitless: median [interval] | Gate | Want |
|---|---|---|---|---|
| Octane-7 vs QuickJS | 1.948 [1.919-1.957] | 1.991 [1.982-1.999] | pass, pass | low end >= 1.33 |
| v8-v7 vs node --jitless | 1.379 [1.373-1.388] | 1.404 [1.395-1.417] | pass, pass | low end >= 1.0 |
| TS gross time (s) | 2.202 [2.191-2.208] | 2.163 [2.154-2.180] | pass, pass | upper end <= 2.8 s |
| splay vs node --jitless | 1.272 [1.255-1.289] | 1.278 [1.264-1.290] | pass, pass | low end >= 1.0 |

8 of 8 readings gate `pass`; no reading was `marginal`, so `run.sh marginal A` did not run. The mac a64 column reads `--gate` from this file: "every item PASS (N/A cells are by design): the M2 exit holds on this host." The tool's extra row reads the debt rule PASS (no v8-v7 kernel below 0.8x node --jitless).

## 7. The modes check (MODES-CHECK-w63)

`S/m2/m16/modes/w63.md` (sha256 7b1831052e2823ca07fe442b59c674d7aa0aaf8bfac27674f5575f3989f36953; verify file `w63-verify.md`; decision M6-ORCH-2101), window `63075f7a..82f47853` (33 commits, 2 merges, all signed G). Verdict: **ON PATH**. The window changes no engine code (`crates/`, `Cargo.toml`, `Cargo.lock`, `.github`, `expectations`, `third_party`, plan doc 13: 0 lines), so the 7 versions, the corpus digest f199320e, the oxc pin and the one bytecode stream stay those of w62. G8 in month 16: 0 spent of the +7 cap. Side lanes read: t1-infra c05d3dbe, rt-skel 8b76f50a, a1h-4-6 aef3253c (base e60b118e each). Open items: (b) MC-w63-1 and MC-w63-2 (routes edits at E2, section 11); (c) MC-w63-3 (T1 stage S4), MC-w63-4 (S3), MC-w63-5 (the A3 design), MC-w63-6 (H38 text before any compile off the isolate's thread). The tags.tsv label of `m2-exit` is w63. The commits after TT on `m2m16/m2x-tag` change only `docs/decisions-log.md` and this file.

## 8. The lanes: T1, RT and AOT (not merged)

No lane merged into m2/m16 before the tag. RT and T1 Part B change `crates/` and `Cargo.*`, which are hold paths, and from E1 to the tag nothing lands on m2/m16 (decision M6-ORCH-2066 (7); row M2X-TICKET). Each lane merges after the tag, after its own side CI, outside a car read or a GR session.

| Lane | Branch, head | State at the tag | After the tag |
|---|---|---|---|
| T1 (baseline JIT infra) | `m2m16/t1-infra` 4dd06f76 | Part A + Part B (crate `ep9_baseline`: I2 CodeSpace, I3 sites, I4 stubs; dep-guards 28-30); the Cargo.lock change is granted on this branch only; side CI 46695140415 on 4dd06f76: completed success, 68 of 68 jobs, all 4 OS build + test (decision M6-ORCH-2117) | merge PR with the H28/H07 amendment (below) |
| RT (runtime skeleton) | `m2m16/rt-skel` 8b76f50a | READY (rt2-1 rc 0: 62 tests x 3 builds; node v24.22.1 agrees with 23 programs; gc-stress); side CI 46697283995 on 8b76f50a: completed success (decision M6-ORCH-2118); the H40-Q5 tokio reading needs a DL row before the merge | merge; S4 and R3 stay open product calls (PR body) |
| AOT (A1h hint set) | `m2m16/a1h-4-6` f69de52d (local) | rows A1H-D1..D7 and A1H-HINTSET-PREREG are public at TT; the shakedown a1h-4 read FIX: ts-compiler lacked the build-made `diagnosticInformationMap.generated.ts` (product share 31.1% < P 80); fix 2897b57e + f69de52d (the TS generator step, pinned by sha256); shakedowns a1h-4b, a1h-4c: ts-compiler 99.20%, vscode 97.58%, hono 98.86%, 0 panics (decisions M6-ORCH-2100, -2104) | row A1H-HINTSET-PREREG-2 (head f69de52d) after the tag, then the counted a1h-5 once |

**The T1 macOS W^X finding and fix** (decision M6-ORCH-2109). The T1 side CI run 46679086616 failed one test on `build + test (macos-arm64)`: `crates/ep9_baseline/tests/space.rs:212 a_write_into_published_code_faults`. The child wrote into published code and exited 0, so on that host a write into published code did not fault. Linux arm64 VM runs passed. Root cause (a product fault in `ep9_platform` since M0 fdad2b4e; the lane's R4 test showed it first): the GitHub macos-15 arm64 runner is a VM. On such a host `pthread_jit_write_protect_supported_np()` returns 0 (inferred from Apple's man page and the libpthread test, and from the CI behavior; the next CI log prints it), so MAP_JIT pages are RWX for every thread and the per-thread toggle does nothing. ep9 picked MapJit by target, with no check. This bare-metal Mac has support = 1, so the write faults here (lldb: EXC_BAD_ACCESS); a host simulation reproduced the fault. JSC has the same check (`FastJITPermissions.h:104`); V8 and SpiderMonkey do not. Fix on the lane (e844433c, 4dd06f76): `map_jit_wx_supported()`; when it is false, a plain range with `mprotect` RW<->RX (the Protect mode); `available()` drops MapJit; a new test `a_host_without_map_jit_wx_keeps_w_xor_x`; the R4 child prints the host state. VM checks t1i-wx-1 and t1i-wx-2 rc 0; the side CI 46695140415 passed both tests on the GitHub macOS VM (decision M6-ORCH-2116). The change is behind the macOS arm64 cfg; Linux and Windows do not change. It is not in the tag tree. The Frozen H28 W^X table and the H07 macOS note need an amendment row and a review record in the lane merge PR (route T1-MACOS-WX-AMEND, section 11), with the review items 1-3 of that round.

## 9. Frozen parts

No ADR changed its Status in the tag tree since `m17-p0`. In the window, the H17 rewrite closes the H17 part of MC-w62-1 (H17:145, :181, :286; review record :593-597; G8 0, pre-freeze churn; w63). Waiting for a lane merge after the tag: the H28 and H07 amendment (section 8). The lane rows of H38 (T1) and the AOT rows are not Frozen parts.

## 10. Limits

- **No gate host for Linux x64 or Windows x64.** Every linux-x64 and win-x64 speed cell is "MARGINAL (no gate host)" with a 2-session agreement on one Azure VM (ep9-x64; ep9-win-x64). Each such cell is read again on a bare-metal gate host when one exists, and a fail there reopens M2 (V13-D37). A bare-metal gate host is an owner action.
- **The jit TS cell on Linux x64 is read by option R** (RD-4): t(jit)/t(jitless) on the same rounds, the whole interval <= 1.030 in both sessions. The jit TS ratio to node --jitless (I3-jit 1.0100 and 1.0115, both on the pass side) is information here. Windows has no option R: its jit TS part reads against node --jitless at 1.0, on the pass side in both sessions.
- **The Windows cells take the weaker Path B form** (section 5): not the V15-D16 same-model form, because the tool at TT has no box-pair input. The 09:66 ratio is printed by I1 as information only (OPEN). The VM is the ep9-x64 class but not the GitHub runner image: the local MinGW gcc 14.2.0 builds the QuickJS comparator of item 1 (R3 evidence, risk N7).
- **Inputs from C, columns at TT.** The exec, memjs, Path B, Mac GW13 and FASTDIFF inputs ran on C; TT differs from C only in `fuzz/`, `infra/fuzz/`, `tools/xtask/` and `docs/` (none a hold path), so each input stays fresh (`m2_exit.rs` fresh lists). The counted batch ran on H, an ancestor of TT with no hold-path change since C.
- **One fuzz VM.** Item 8 rests on one 16.5 h batch on ep9-x64 at JOBS=32, Fuzzilli campaign 1 only (jit + GC stress 16). No cargo-fuzz campaign is counted at M2 (09 item 8 is Fuzzilli only). The arm64 Fuzzilli lane builds: the FUZZ-AARCH64-LINK gate is MET (row M16-P1-FZLINK-READ). Its arm64 half on ep9-arm64 on 2026-11-30 passed the link (the sancov build, LLD 23.1.1), the smoke and the Fuzzilli checks, and a 60 s uncounted run gave coverage 7.18% and 0 crash files (decision M6-ORCH-1964). The route FUZZ-AARCH64-LINK closes in the E2 routes batch (section 11). No arm64 fuzz hours count at M2 (section 4); the arm64 half of M16-FUZZ-H is still owed (re-due M17-P1). The job's post step races the REPRL child KILL (section 4; route JOBSH-POSTSTEP-RACE).
- **The Mac windows.** The Mac is a shared desktop: 16 of 18 GW13 tries over the 2 windows were VOID by load. The guards decide; no try was read by hand.
- **P2 hours** are wall time for 2 of the 3 bumps, and no bump has ported patch 0002 yet; DEPS-BUMP-3 (2026-12-08) is the first to measure it (P-gates file, Limits).
- **Web-compat note (route ERR-STACK-WEBCOMPAT, for this review).** With form H and the proposal setter, `o = Object.create(Error.prototype); o.stack = undefined` throws a TypeError in sloppy code; node assigns. test262 `setter-non-string-value.js` asks for the throw. ep9 keeps the test262 behavior; a script that depends on the node behavior can fail.
- **Erratum, M1 exit report (route M1-EXIT-REPORT-H14-CITE).** [2026-11-05-m1-exit-report.md](2026-11-05-m1-exit-report.md) §5, row H14, cites "APPROVER-M6, H14:277". The right row is the H14 Approval row of the M6-P4 clarify (the Frozen step at M1 exit). It is named by row here because its line number moves with each record row.
- **Erratum, row M2X-TICKET.** Its reason cites `m2_exit.rs:607-641` for the `fresh` check; that is the 09275251 numbering. At TT the function is `m2_exit.rs`:653-688. The registered row is not re-worded (route EXIT-FRESH-CITE).
- **INTL lean data (routes INTL-LEAN-DATA, MC-w45-4).** The decision at the M2 exit (the orchestrator, 2026-12-02): keep the full baked ICU4X data in M2; decide a lean option in M3, where Intl is scope, with a measured binary size line (today the route holds 2 estimates and no measured line).
- **Owner calls not needed for the tag** (re-dued past the tag): the upstream report of an identifier-hash denial-of-service in the parser dependency, reported privately by the owner; the upstream text of the parser patches; the CHARCODE stack test word. CTORFIT-LEAVE-C1 is decided (the owner said decide): yes, the other leaves get a test, as car 2 work (decision M6-ORCH-2101).
- **DEPS-BUMP-3** dispatches 2026-12-08. It must merge after the tag: a pin or patch change makes every exit input read OPEN (route FORK-HASH-EXIT-INPUTS). Its 9 merge rows are re-dued M17-P2 (the orchestrator, 2026-12-02).

## 11. Routes at the tag

The routes list (scratchpad S/m2/routes.tsv; rule 47) held 80 open rows due M2-exit: 63 (c), 16 (a), 1 (b). It also held 35 open rows past due on M16-P0..P3 (M16-P0 10, M16-P1 16, M16-P2 6, M16-P3 3); decision M6-ORCH-2114 puts them in the same batch. One routes.py batch at E2 (T/e2-prep/routes-batch.tsv): 131 edits (close 30, re-due 87, add 14). Its dry run on a copy of the list printed "routes.py: 131 edits (dry run; nothing written)" with 21 later-due notes (CM1). Applied to a copy, `check` reads "850 rows, 0 errors, 24 notes", with 0 open rows due M16-P0..P3 or M2-exit (T/e2-prep/scratch-routes/dry.out, check.out; routes-batch.md section 7). The orchestrator writes it:

```text
 80 rows due M2-exit ─┬─ close 10: ERR-STACK-WEBCOMPAT, EI2-R1-PROVENANCE, EI2-R2-UNPAIRED-LEG, EI2-R3-LEG-SLOT,
                      │            EI3-R1-MIXED-ATTEMPT, M1-EXIT-REPORT-H14-CITE, BUMP-HOURS-LEDGER, SRC-HASH-ACTIVATE,
                      │            COUNTED-BATCH-FORM (item 8 PASS), EXIT-WIN-PAIR-DRAW (win-x64 AGREE above at step 4)
                      └─ re-due 70: M3 58 (past the tag, not exit lines; no M2-exit G8 batch ran under the exit hold)
                                    the DEPS-BUMP-3 merge (M17-P2) 9 (DEPS-BUMP, OXC-0160, FORK-HASH-EXIT-INPUTS, 4 oxc rows, 2 owner calls)
                                    car 2 merge (M17-P1) 2 (CHARCODE-STACK-WORD, CTORFIT-LEAVE-C1), M4 1 (STARTUP-ORDER-WIRE)
 35 rows past due on M16-P0..P3 (M6-ORCH-2114) ─┬─ close 20: done 16 (with FUZZ-AARCH64-LINK: gate MET, M16-P1-FZLINK-READ), superseded 4
                                                └─ re-due 15: M3 8, A1h 2, M17-P1 5 (CHARCODE, TO-BOOL, BESIDE-AA,
                                                              M16-TOOLS, M16-FUZZ-H: its arm64 half is owed)
 other: MC-w62-1 keeps only the RD-11 line (MC-w63-1)
 new:   TYPED-KERNELS (M7; A1H-D3-GROUPS), MC-w63-3..6 (T1 lane), T1-MACOS-WX-AMEND (the T1 lane merge)
 new from the tail: JOBSH-POSTSTEP-RACE (the month-end fuzz kit), WIN-RATIO-FORM, WIN-VOID-STOP-TEXT, EXIT-FRESH-CITE,
                    WIN-OPTB-PARK, WINVM-DELETE (tag + 7 days), GW13-SEED-591064, MAC-LANE-README-BRANCH
```

## 12. Owner items

- **O1 (the Mac hour): yes.** The owner's words (2026-12-02): "Okay, you can do it on my Mac". The Mac lane ran (section 6). The first window failed because the Mac was in use; the second window held. No ep9 compile ran on the Mac during a VALID unit.
- **O2 (Windows x64): the default (a) ran.** A Windows Azure VM of the ep9-x64 class (ep9-win-x64), after ladder steps 1 and 2 read NO AGREEMENT and step 3 was dropped (section 5; decision M6-ORCH-2126). The VM is deallocated; it is deleted 7 days after the tag (route WINVM-DELETE); its kit stays for a later gate-host read.
- **Owner note: the I1 values are information only.** The Windows / Linux x64 ratios of section 5 pass nothing and fail nothing; the win-x64 cells are read by the Path B form. The one-way stop did not fire (lowest interval low end 0.989; no whole interval under 0.9). The open rule call F10, whether an interval that straddles 0.9 blocks the exit, did not arise, because no interval straddles 0.9. It stays open for the next read of this cell (route WIN-RATIO-FORM); nothing here decides it.
- **Not needed for the tag:** the open owner calls named in section 10 (re-dued past the tag).

## 13. Statement

**BRANCH A.** The 4 m2-exit columns at TT exit 0: every cell is PASS or N/A, or MARGINAL (no gate host): AGREE above by V13-D37, and the Linux x64 jit TS cell reads "by option R: profiling cost within 3% of the jitless build" (RD-4). Item 8 has 521.1653 counted Fuzzilli CPU-h with 0 unique crashes. The Mac gate host read 8 of 8 readings `pass`. MODES-CHECK-w63 reads ON PATH. **M2 holds on the frozen candidate `m17-p0` (63075f7a), read at TT.** Then the annotated tag `m2-exit` goes on Rt (the erratum commit) after its tag CI is green, m2/m16 fast-forwards to it, and the lanes, car 2 and DEPS-BUMP-3 merge after it (section 8).
