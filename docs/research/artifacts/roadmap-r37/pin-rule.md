# R37 pin rule: the V8 13.8 bar is a tracked line; no gate cell moves

- Evidence file of decisions-log row R37-PIN-RULE. Part of [R37](../../37-roadmap-r37.md) section 5.1 and 5.2.
- Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Nothing was built or run for this file. No V8 13.8 number exists yet.
- Marks: **M** = read at the named source in this round. **D** = derived from M facts. **G** = a guess.
- Short names: DL n = line n of `docs/decisions-log.md`. Pnn = `docs/plan/nn-*.md`. AR = `docs/adr/README.md`. M2X = `tools/xtask/src/m2_exit.rs`. M6-ORCH-n = an entry of the orchestrator log (scratch).

## 1. Facts

- No node release ships V8 13.8. node 24.22 has V8 13.6.233.17 (M: R35:13; R35 section 11).
- The pin of R35: d8 13.8.258.54 `--jitless`, built from the tag, official-like: pointer compression, the sandbox, builtins optimization, `v8_jitless=false` (M: R35:539-547).
- The owner words (2026-12-13): "We will target to v8 13.8 soon, so we need to learn how they optimize everything as well." (M: M6-ORCH-2782; R35:5). They say "soon" and "learn". They name no gate line.

## 2. Why no gate cell moves

- RD-12: "No gate line changes again before M5 exit without the owner's own words" (M: DL 6962). A new comparator is a gate line change.
- The speed lines are goal measures: G2, G7, G14 (M: P02:20, :25, :32). A change to a goal goes to the owner as a statement; the row stays; no work waits (M: AR:67).
- The 1.8 cap is a cell of M2 exit 4, of every GR-n and of M3 exit 3. Its comparator is d8 15.8.24, not node (M: `third_party/shells.toml:23-26`; M2X:274; DL 7103).
- Speed gates are hard on macOS arm64 and Linux x64 (M: P02:28). No d8 13.8 build exists for the Mac today, and no d8 at all for linux-arm64 (M: `third_party/shells.toml:25`). A line that moved would have no comparator on a host where it is hard (D).

## 3. The line table

```text
 LINE (every open speed line of P09 and P05)        COMPARATOR TODAY (M)              BY THIS ROW
 M2 exit 1-10 (closed)                              node 24.22 --jitless; QuickJS;    stays, for ever. A pin result does not open M2 again
                                                    d8 15.8.24 (the 1.8 cap)
 GR-n lines A and R, the 4 caps; M3 exit 3          the same                          stays
 M4 exit 1, 2, 3                                    plain node 24.22.1 (DL 7056)      stays; no pin cell (d8 has no node runtime)
 M5 exit 1 (Octane-7, TS seconds)                   QuickJS, seconds                  stays; no pin cell
 M5 exit 4 RX1 gate (P09:146); M5 exit 6 M2 debt    node 24.22 --jitless              stays; the pin cell is printed beside
 FV1 (P05:134) and JITLESS-SET lines with a         node 24.22 --jitless              stays; the pin cell is printed beside; owner item
   node term                                                                          at the A3 review
 K-A3, K-A4J (P05:378-379)                          ep9 T0, baseline-AOT              no V8 term: nothing to move
 M7 exit 1, 2                                       QuickJS, seconds                  stays
 M7 exit 3, FV2, FV3, K-A4 (JIT-mode lines)         node 24.22 (P10:138)              stays until M7 start; decided again in the T2 design ADR,
                                                                                      as an owner statement if a goal changes
 M8 exit 2: the G7 caps (P02:25)                    node --jitless (1.2);             stays; each read names its d8; the d8 13.8 RSS is printed
                                                    d8 15.8.24 (1.8)                  beside from step 0a on
 NEW  TL-138: the JetStream M2 list (34 workloads)  the pin                           tracked at each PERF-n; both builds; NOT a gate
 information for lane L3 (T1 work)                  d8 13.8 --max-opt=1               routed to L3; no gate (M: R35:574)
                                                    --regexp-interpret-all
```

## 4. How a gate cell can move later

Only by a later row that quotes the owner's own words for that line, and only when the pin runs on every host where that line is hard, and only after a second pin read with class M counts (JetStream at least 7 repetitions, M: P10:147). Until then each status shows both cells and names the gate cell. This is owner item OW-8, as a statement with the default "no move".

## 5. The 5-cell run (step 0a)

It has its own row, V8-138-2X2-PREREG, before its data. The 2x2 sessions do not start before R37-PIN-RULE and that row are on the line. The d8 builds give no data and may start before.

```text
 cell   engine and build                                          effect read from it (D)
 c0     node 24.22 --jitless (V8 13.6.233.17; the comparator now)
 c1     d8 13.6.233.17, node-like (no pointer compression)        shell effect   = c1 / c0   (d8 against node: script form, microtask policy)
 c2     d8 13.6.233.17, official-like                             build effect   = c2 / c1 and c4 / c3
 c3     d8 13.8.258.54, node-like                                 version effect = c3 / c1 and c4 / c2
 c4     d8 13.8.258.54, official-like = THE PIN
```

| Term (fixed in the row, before the data) | Value |
|---|---|
| Cells | 5 cells, 4 d8 builds. R35's table has 4 cells with node as one of them (M: R35:562-572); c1 is added so that the shell effect stands apart |
| Host | ep9-x64 alone, at night (+0800); ep9-arm64 idle and the lane queue paused, as for PERF2 (M: DL 7098). One try of the c4 build on ep9-arm64; if it fails, TL-138 is an x64 line and the row says so |
| Workloads | The JetStream M2 list, 3 repetitions; Path B; the ep9 jit and jitless builds at one tag |
| Words | "provisional; counted false; not a gate read" (the PERF1 form, M: DL 7064). VOID as for PERF1: IQR above 5% |
| The line that decides | "The read reports the 3 effects per workload and on the list. It sets the first TL-138 cell. It moves no gate." |
| What the owner statement says | If the build effect times the shell effect on the list is more than 5% in either direction (G for the number): "the pin differs from node 24.22 mostly for build reasons; keep the gate cells on node 24.22". Else: "the pin is close to a version change; a move is cheap" |
| Script form (M: R35:620) | Each Path B kernel as a classic script in both shells where the kernel allows it; the CommonJS against classic difference of node is its own cell |
| Microtask policy (M: R35:559, :608) | No d8 flag is assumed (G). The shell effect on the doxbee pair is printed as its own line |
| Route text | Route V8-138-PIN says "on the 4 hosts" (the routes board, scratch). This plan builds the pin on ep9-x64 and tries ep9-arm64. A Mac or a Windows pin is built only when an owner word moves a line that is hard there |

## 6. Words in every status

- TL-138 is printed with its V8 version and build. Every speed number names its V8 version.
- Risk (D): 2 cells beside a line can be read as 2 gates. Each status names the gate cell.
