# Scout 1: the tracked benchmarks against node --jitless (MVP-1)

Written 2026-12-16 by scout 1. Read only: no build, no VM, no push. Line read: `origin/m3/m17` = cce026f8 (git show /
ls-tree only).

**Ratio in this file** = ep9 time / node --jitless time. **Above 1 = ep9 slower.** (The data pack and R35 use the other
way round: node time / ep9 time, or ep9 score / node score. Every number here is turned over: x = 1 / that value. Mark D.)

**Marks.** M = read in the named file or line. D = derived here (a ratio, a geomean, a product of M values or of R35
factors). G = guess. Every speed number is from a VM or a GitHub runner or the shared Mac: **provisional, no gate
host** (PG:1-7, P10:151-157).

**Short names.** S = the orchestrator scratch root (not in the repo). PG = `S/m2/m16/data/pack1/PROGRESS.md`. R35, R37 =
`docs/research/35-*.md`, `37-*.md` at cce026f8. P09, P10 = `docs/plan/09-milestones.md`, `10-quality.md` at cce026f8.
DL = `docs/decisions-log.md` at cce026f8. Data files:

| code | file | what, host, ep9 head, date |
|---|---|---|
| P2J | `S/m2/m16/tools/vm/results/perf2-js/out/jetstream.json` (= `page/jetstream-workloads-2026-12-09.csv`, PG:741-778) | JetStream M2 list, 3 reps, ep9-x64 VM (EPYC 9V45), tag m17-p7 6a270945, node 24.22.0 --jitless, 2026-12-09 |
| EIA | `S/m2/m16/tail/ei/run-46628341439/ei/m2-exit-inputs-memjs-linux-arm64/jetstream.json` | JetStream M2 list, 3 reps, GitHub linux-arm64 runner (Neoverse-N2, 4 cpu), ep9 63075f7a, node 24.22.1 --jitless, 2026-12-01 |
| EIM | same run, `...-macos-arm64/jetstream.json` | the same on the GitHub macOS arm64 runner, 2026-12-01 |
| GR10 | `S/m2/m16/gr10/pathb/end/out-{1,2}/run-{jit,jitless}.json` (gate cells: PG:932-949, `page/gate-read-cells-2026-12-15.csv`, DL:7124) | 15 cross workloads, 31 paired rounds x 2 sessions, ep9-x64, tag m17-p9 9ee85257, node 24.22.0 --jitless, 2026-12-15 (+0800) |
| MAC | `S/m2/gw12/out/63075f7a5f02/a-{jit,jitless}.json` (gate words: `docs/measurements/2026-12-03-m2-exit-report.md` section 6) | the same 15, 31 rounds, m5max-macos (Apple M5 Max, the gate host), ep9 63075f7a, node 24.22.0 --jitless, 2026-12-03 (+0800) |
| UR, A2 | PG:1121-1124, PG:1197-1199; `page/url-speed-2026-12-16.csv`, `page/url-class-2026-12-16.csv` | the URL JS loop S-B, ep9-x64 and ep9-arm64 VMs, 2026-12-16 |

The newest file of each kind was used: P2J is the newest per-workload JetStream run (M: `S/m2/m16/tools/vm/results`
lists nothing newer; PG:1009 "No timed speed run ... after PERF2-READ"); GR10 is the newest read of the 15 (M:
PG:923-930); EIA is the newest arm64 per-workload JetStream (M: no other `jetstream.json` in S newer than P2J outside
test fixtures). The step 0a run (d8 13.8) has its prereg row (DL:7143) but no read row (M: grep of DL), so there is no
TL-138 number yet.

---

## 0. The answer

```
 MVP-1 = every tracked workload faster than node 24.22 --jitless, both hosts

 set                      x64 rows slower   arm64 rows slower       geomean x64 / arm64 (>1 = ep9 slower)
 JetStream M2 list (34)   25 of 34  (M,D)   24 of 34 (12-01, M,D)   1.629 / 1.771 (12-01); arm64 now ~1.43 (G)
 Octane-7+v8-v7+TS (15)    0 of 15 (median)  0 of 15 (Mac)           0.865 / 0.733
                           1 cell's interval crosses 1.0 (octane-raytrace, jit)
 v8-v7 RegExp kernel       stale: 5.15 (Mac, 2026-11-02, DL:4004)   no newer read
 URL loop S-B (tracked)    1.480 x64 / 1.183 arm64 (line 12-16); after A-2 (branch): 1.124 / 0.912
 start-up -e 0             0.225 (ep9 much faster; VOID by IQR)
 BENCH-SET                 no node column (ep9 head vs base, instructions)

 biggest gaps (x64): first-inspector x11.4, multi-inspector x10.9, doxbee-promise x6.3,
                     octane-code-load x3.6, regexp-octane x2.7 ... 20 more at x1.01-x2.4
 all 74 R35 levers at their middle factor (G): only 3 of the 25 slower x64 rows cross 1.0
```

- Faster on the **geomean** needs a list gain of x1.63 on the 34 JetStream rows (x64), anywhere in the list (D).
- Faster on **every workload** needs x11.4 on one workload, x10.9 on another, and a gain on 12 workloads that R35 has
  almost no lever for (the 11 "no cause" rows + cdjs). R35's whole list leaves 22 of 25 slower rows still slower (D from
  G factors). R37 already says the R35 list does not reach 1.0 even on the geomean (R37:404-408).

---

## 1. The sets ep9 tracks

| set | workloads | comparator | defined at | gate or tracked | newest node --jitless data |
|---|---|---|---|---|---|
| M2 gate cells I2, I3, I6 (+ I1 vs QuickJS, caps) | v8-v7 7-kernel geomean, TS workload, splay | node 24.22 --jitless | P09:104-113; DL:7124 (GR-10) | gate lines A and R at each GR-n | GR10, 2026-12-15, x64 only (M) |
| Octane-7 | richards, deltablue, crypto, raytrace, earley-boyer, splay, navier-stokes | QuickJS (gate); node --jitless printed | P09:104; `expectations/jitless-set.txt` | gate vs QuickJS | GR10 per kernel (M) |
| V8 Benchmark Suite v7, 7 kernels | as Octane-7, v8-v7 copies | node --jitless | P09:105 | gate | GR10, MAC (M) |
| v8-v7 RegExp kernel | regexp.js | node --jitless (RX1 gate >= 0.8x, M5 exit 4) | P09:146; `jitless-set.txt`:31 | M5 gate | GW7, 2026-11-02, Mac: 0.194x speed (M: DL:4004) |
| TS workload | octane/typescript (3 files, N = 5) | node --jitless, QuickJS | P09:106 | gate | GR10, MAC (M) |
| JITLESS-SET | Octane-7, 8 v8-v7 kernels, v8-v7 combined, TS | node --jitless; ep9 T0; baseline-AOT | P10:99; `jitless-set.txt` | FV1 (AOT-jitless >= 1.6x node --jitless), K-A3 | the rows above; `combined` has no read (M: none found) |
| JetStream 3 M2 list | 34 of 63 JS workloads (`expectations/jetstream-m2.txt`, "Count: 34 of 63") | node --jitless | P09:110 (ratio recorded); R35 "list" | recorded; TL-138 tracked (P09:449) | P2J x64 12-09; EIA arm64 12-01 (M) |
| TL-138 | the same 34 | d8 13.8.258.54 --jitless (the pin) | P09:449; DL:7108 | tracked, not a gate | none yet: 0a not read (M: DL:7143 only) |
| JetStream 3 M7 list | 63 (`expectations/jetstream-m7.txt`) | node full JIT, node --max-opt=2 (G4) | P09:165 | M7 gate, JIT mode | no ep9 run (M); the 29 extra rows have no ep9 number |
| BENCH-SET | t0-loop, t0-branchy, t0-call, t0-prop, t0-gen, 7 v8-v7, Octane-7 (19 jit rows, 12 jitless) | ep9 base commit (cachegrind Ir), no node | `tools/bench/README.md` "Bench mode"; P10:70 | rule 13 floor +0.5% | not a node comparison (M) |
| URL loop S-B | `new URL(s).href` over 99,999 URLs | node --jitless (bar <= 1.00) | P09:498 (row URL-BARS) | tracked bar | UR, A2, 2026-12-16 (M) |
| start-up | `ep9 -e 0` | node --jitless (perf1/2); plain `node -e 0` for M4 exit 1 | P09:128; PG:519-528 | M4 gate is vs plain node | perf2 12-09 (M) |
| HINT-SET, TYPED-KERNELS, SHORT-RUN, STARTUP-SET | hono, tsc, vscode; typed ports; tsc 6; tsc small | ep9 hints off; V8 full; node warm cache; plain node | P10:94-101 | AOT kill rules | no node --jitless comparator by design (M); typed ports and tsc 6 pins are TBD (M: `expectations/typed-kernels.txt`, `short-run.txt`) |
| HTTP (MVP-4) | hono req/s | node (JIT on) | not in any plan (M: no load tool under `tools/`, `.github/`, `expectations/`) | none | none |

---

## 2. Per-workload ratios (ep9 time / node --jitless time; >1 = ep9 slower)

### 2.1 JetStream 3 M2 list (34)

x64 = P2J (2026-12-09, m17-p7). arm64 = EIA (2026-12-01, ep9 63075f7a: before the PR #66 levers, M: PG:595-597). Each
ratio = node score / ep9 score of the run table (D). "arm64 now, est." = the arm64 ratio / the x64 ep9 change from the
line b4224644 to m17-p7 (`ep9_change` of the CSV): G, it assumes the PR #66 gain is the same on arm64. Bold = ep9 slower
on x64. The x64 jit geomean 1.629 = 1 / 0.614 of PG:726-727 (D check).

| set | workload | ratio x64 jit (jitless) | ratio arm64 jit (jitless) | arm64 now, est. (G) | run date x64 / arm64 | source |
|---|---|---|---|---|---|---|
| JS-34 | first-inspector-code-load | **11.374** (11.356) | 10.446 (10.680) | 10.221 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | multi-inspector-code-load | **10.941** (11.253) | 17.577 (17.543) | 10.137 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | doxbee-promise | **6.303** (6.377) | 7.387 (7.112) | 4.608 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | octane-code-load | **3.619** (3.619) | 3.739 (3.729) | 3.521 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | regexp-octane | **2.715** (2.730) | 4.010 (3.988) | 2.652 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | doxbee-async | **2.382** (2.399) | 2.692 (2.819) | 1.712 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | OfflineAssembler | **2.073** (2.100) | 3.202 (3.158) | 1.814 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | validatorjs | **2.047** (2.014) | 2.881 (2.870) | 2.163 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | js-tokens | **2.034** (2.058) | 2.628 (2.615) | 1.805 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | Basic | **1.831** (1.826) | 1.554 (1.550) | 1.516 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | mobx-startup | **1.714** (1.687) | 1.713 (1.677) | 1.644 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | UniPoker | **1.663** (1.672) | 2.385 (2.429) | 1.358 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | raytrace-private-class-fields | **1.642** (1.579) | 1.478 (1.372) | 1.463 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | Sunspider | **1.609** (1.630) | 1.541 (1.497) | 1.485 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | Air | **1.576** (1.530) | 1.524 (1.457) | 1.497 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | ai-astar | **1.575** (1.590) | 3.566 (3.587) | 1.115 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | json-stringify-inspector | **1.553** (1.540) | 3.536 (3.507) | 1.526 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | proxy-mobx | **1.536** (1.514) | 1.441 (1.407) | 1.443 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | FlightPlanner | **1.507** (1.482) | 1.586 (1.564) | 1.224 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | hash-map | **1.419** (1.310) | 1.285 (1.232) | 1.301 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | proxy-vue | **1.400** (1.326) | 1.221 (1.207) | 1.218 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | cdjs | **1.351** (1.355) | 1.316 (1.307) | 1.264 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | ML | **1.287** (1.208) | 0.968 (0.936) | 1.026 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | Babylon | **1.171** (1.175) | 1.124 (1.123) | 0.995 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | json-parse-inspector | **1.012** (1.008) | 2.606 (2.588) | 1.107 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | Box2D | 0.947 (0.935) | 0.784 (0.758) | 0.746 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | delta-blue | 0.935 (0.934) | 0.819 (0.818) | 0.804 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | raytrace-public-class-fields | 0.918 (0.906) | 0.830 (0.811) | 0.811 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | earley-boyer | 0.883 (0.868) | 0.779 (0.740) | 0.779 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | richards | 0.822 (0.812) | 0.697 (0.694) | 0.706 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | raytrace | 0.821 (0.814) | 0.689 (0.671) | 0.674 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | crypto | 0.793 (0.791) | 0.674 (0.670) | 0.663 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | navier-stokes | 0.782 (0.738) | 0.619 (0.577) | 0.623 | 12-09 / 12-01 | P2J; EIA |
| JS-34 | splay | 0.677 (0.673) | 0.670 (0.651) | 0.656 | 12-09 / 12-01 | P2J; EIA |

Per-rep spread (D from the `runs` rows; 3 reps, no interval in the file, PG:500): json-parse-inspector x64 0.990-1.045
(crosses 1.0: a tie, not a result); ML x64 1.186-1.314; UniPoker x64 1.659-2.168; ai-astar x64 1.294-1.586. The macOS
arm64 runner (EIM, 12-01) gives the same picture: geomean 1.725 (jit), 24 of 34 slower (D).

### 2.2 Octane-7, V8 Benchmark Suite v7 (7), TS workload (the 15 cross workloads)

x64 = GR10, net median, session 1 / session 2, jit (jitless). arm64 = MAC (no Linux arm64 kernel read exists: the
m2-exit linux a64 speed cells are N/A by design, M: m2-exit report section 1.1). Ratio = 1 / the file's
t(node)/t(ep9) median (D). [ ] = the order-statistic interval, turned over (D).

| set | workload | ratio x64 jit s1 / s2 (jitless s1 / s2) | ratio arm64 jit (jitless) | run date x64 / arm64 | source |
|---|---|---|---|---|---|
| v8-v7 | richards | 0.806 / 0.824 (0.779 / 0.787) | 0.681 (0.665) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | deltablue | 0.901 / 0.904 (0.896 / 0.897) | 0.786 (0.785) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | crypto | 0.837 / 0.834 (0.819 / 0.826) | 0.533 (0.525) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | raytrace | **0.988** [0.977-0.994] / 0.988 [0.979-0.996] (0.969 / 0.973) | 0.840 (0.835) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | earley-boyer | 0.874 / 0.876 (0.840 / 0.848) | 0.796 (0.758) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | splay | 0.823 / 0.832 (0.816 / 0.821) | 0.786 (0.783) | 12-15 / 12-03 | GR10; MAC |
| v8-v7 | navier-stokes | 0.786 / 0.794 (0.748 / 0.752) | 0.692 (0.682) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | richards | 0.810 / 0.821 (0.784 / 0.783) | 0.692 (0.667) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | deltablue | 0.896 / 0.897 (0.884 / 0.885) | 0.786 (0.782) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | crypto | 0.795 / 0.800 (0.783 / 0.791) | 0.541 (0.525) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | raytrace | **0.996 [0.988-1.002] / 0.996 [0.983-1.003]** (0.978 / 0.979) | 0.846 (0.834) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | earley-boyer | 0.900 / 0.898 (0.856 / 0.868) | 0.805 (0.765) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | splay | 0.832 / 0.830 (0.818 / 0.820) | 0.793 (0.785) | 12-15 / 12-03 | GR10; MAC |
| Octane-7 | navier-stokes | 0.800 / 0.796 (0.754 / 0.752) | 0.686 (0.675) | 12-15 / 12-03 | GR10; MAC |
| TS | octane/typescript | 0.964 [0.957-0.970] / 0.945 (0.929 / 0.925) | 0.843 (0.834) | 12-15 / 12-03 | GR10; MAC |
| gate I2 | v8-v7 7-kernel geomean | 0.857 / 0.861 (0.834 / 0.840) | 0.725 (0.712) | 12-15 / 12-03 | PG:938, :942; m2-exit report s.6 |
| gate I3 | TS workload | 0.964 / 0.945 (0.929 / 0.924) | Mac gate is seconds: 2.202 s (2.163 s) <= 2.8 s | 12-15 / 12-03 | PG:939, :943; m2-exit report s.6 |
| gate I6 | splay | 0.822 / 0.832 (0.816 / 0.821) | 0.786 (0.782) | 12-15 / 12-03 | PG:940, :944; m2-exit report s.6 |

- The GR10 file marks octane-raytrace (jit, s1) "marginal": its interval crosses 1.0 (M: out-1/run-both.md row
  `octane-raytrace | node --jitless | 1.004 | 0.998-1.012 | ... | marginal`). So 1 of 15 x64 cells is a tie today.
- MAC is 2 weeks older (63075f7a) than GR10 (9ee85257); the PERF2 change on these 15 was 1.000-1.008, the same as the
  comparator drift (PG:735-736), so the Mac cells are likely still close (G).

### 2.3 Other tracked rows

| set | workload | ratio x64 | ratio arm64 | run date | source |
|---|---|---|---|---|---|
| v8-v7 RegExp kernel | regexp.js | no x64 read (M: none found) | **5.15** (= 1 / 0.194, Mac, jit) | 2026-11-02 (71a1a61; stale: before RX0 work of months 5-17) | DL:4004 (M5-P5-GW7) |
| URL loop S-B, the line | `new URL(s).href` | **1.480** [1.474-1.488] | **1.183** [1.177-1.189] | 2026-12-16, head fcac3a08 | UR; PG:1121 |
| URL loop S-B, A-2 (branch, url-bench build) | same | **1.124** [1.112-1.137] | 0.912 [0.902-0.917] | 2026-12-16, head 58a9b092 | A2; PG:1198 |
| start-up | `-e 0` | 0.225 (= 1 / 4.440, VOID by IQR) | none | 2026-12-09 | PG:728, :738 |

- A-2 (PR #112) merged into the line after the read: 5cf04448, 2026-12-16 10:39 (M: `git log --first-parent
  origin/m3/m17`). No S-B read of the line after it exists (M: PG:1242). The bench build check gives the default build
  1.0194 / 1.0151 of the v1 time (M: PG:1201), so the line now is about 1.146 x64 / 0.925 arm64 (D from 2 runs, G).

---

## 3. Geomeans

| set | x64 jit (jitless) | arm64 jit (jitless) | how |
|---|---|---|---|
| JetStream M2 list, 34 | **1.629** (1.612) | **1.771** (1.743), 12-01; now ~1.43 (G) | D: 1 / PG:726-727 values 0.614 / 0.620; EIA summary 0.565 / 0.574 (m2-exit report item 7) |
| 15 cross workloads | 0.865 (0.841) s1; 0.867 (0.844) s2 | 0.733 (0.719) Mac | D: 1 / the file geomean 1.1568, 1.1539, 1.1898, 1.1845; MAC 1.3637, 1.3901 |
| v8-v7 7-kernel (gate I2) | 0.857 / 0.861 | 0.725 | D: 1 / 1.1669, 1.1609; 1 / 1.379 |
| all 49 rows (34 + 15; the 7 kernels count twice) | 1.342 (1.321) | 1.352 (1.329), 12-01 mix | D |
| JetStream 34 if all 74 R35 levers land (middle factors) | about 1.19 | - | G: 1 / 0.84 (R35:71, R37:404) |

---

## 4. Every slower workload and the levers that target it

"need" = the factor ep9 must gain to tie (= the ratio above). Levers = every R35 lever whose "main workloads" cell
names the workload (R35:361-451, matched by name; "doxbee pair", "proxy pair", "5 regexp workloads" expanded; D).
Factor = R35's middle factor on that workload (G, R35:342-344). Gain = R35's list-geomean gain (D from G). "all R35
levers" = the product of the factors on that workload (D from G; overlaps not removed, as R35 says). "in data" = a lever
already merged in PR #66 before P2J (M: PG:595-597), so its gain is already in the x64 ratio but not in EIA.

State codes (M unless marked):

| code | state | source |
|---|---|---|
| S1 | R37 step 1 (A1 EVAL-LAZY): prototype on branch `m3m17/a1-eval-lazy`, head bf391124, VM tests rc 0, **not merged, no speed read**; aim slot 01-08 (G) | `S/m3/m17/a1-proto/impl.md`; R37:374; no A1 merge in `git log --first-parent origin/m3/m17` |
| S2 | R37 step 2 (C11): RX1 step 5 PR 1 merged ae31eb01 (PR #99, 2026-12-15), switch OFF; switch aim 01-12 (G) | git log; R37:375 |
| S3 | R37 step 3 (A8): needs an owner yes (OW-3) and 2 Frozen rewrites (CF-6); measure after 01-05 (G) | R37:379, :509 |
| S4/S7 | R37 steps 4 and 7 (A2 PREPARSE): part 1 after 01-15 (G); part 2 XL, needs an oxc API | R37:378, :380 |
| S5 | R37 step 5 (E8): routes PRIVATE-NAME-IC and R36-P1-PRIVATE-IC open; aim 01-15 (G) | R37:376; `S/m2/routes.tsv` |
| S6 | R37 step 6 sets (A7, B1, E1, D1, B2, E3, F2, F1, D2, F3, C3, C6); batch 1 = B1, B2, D2, aim 12-22 if a read is free, else 01-12 (G); its work dir `S/m3/m17/l1-batch1` is empty | R37:377 |
| DEF | deferred until the 0b note ranks them (C1, C10, C5, E10, B6, B3, F7, F8) or by trigger (F14); 0b has not run | R37:382, :579-581; `S/m3/m17/l1-0b/README.md` "Not run on a VM yet" |
| RE | D4, D5: ranked again after the 0a read; 0a not read | R37:384; DL:7143 (prereg only) |
| NO | in the R35 table, in no R37 step | R37:366-382 |

x64 need = P2J; arm64 need = EIA (12-01) and the G estimate of 2.1.

| # | workload: x64 need / arm64 need (12-01), est. now | R35 levers on it: id xfactor [list gain, state] | all R35 levers (G) | left after all (G) |
|---|---|---|---|---|
| 1 | first-inspector-code-load: x11.36 / x10.45, est. x10.22 | A1 x3.41 [+8.94%, S1]; A2 x1.74 [+3.63%, S4/S7]; A8 x1.38 [+1.99%, S3]; A4 x1.2 [+0.28%, NO; "today" size, R35 sizes it after A1 on octane only]; A7 x1.08 [+0.48%, S6]; A5 x1.01 [+0.15%, NO]; A6 x1.01 [NO] | x10.83 | **x1.05** |
| 2 | multi-inspector-code-load (in data: EVC): x10.99 / x17.58, est. x10.14 | A1 x3.85 [S1]; A2 x1.68 [S4/S7]; A8 x1.35 [S3]; A4 x1.15 [NO]; A7 x1.07 [S6]; A3 x1.05 [+0.17%, NO]; +3 at x1.005-x1.01 | x11.57 | x0.95 |
| 3 | doxbee-promise (in data: PSF): x6.29 / x7.39, est. x4.61 | B1 x1.18 [+0.48%, S6]; B2 x1.087 [+0.29%, S6]; F14 x1.08 [+0.72%, DEF]; B6 x1.064 [+0.36%, DEF]; B4 x1.064 [+0.24%, NO]; F10 x1.048 [+0.25%, NO]; +13 at x1.01-x1.03 | x2.15 | **x2.92** |
| 4 | octane-code-load: x3.62 / x3.74, est. x3.52 | A1 x1.4 [S1]; A2 x1.15 [S4/S7]; A4 x1.10 [NO]; A8 x1.05 [S3]; A5 x1.03 [NO]; A6 x1.03 [NO]; A7 x1.02 [S6] | x2.01 | **x1.80** |
| 5 | regexp-octane: x2.72 / x4.01, est. x2.65 | C11 x1.36 [+2.41%, S2]; C5 x1.10 [+0.37%, DEF]; C6 x1.05 [+0.17%, S6]; C10 x1.03 [+0.43%, DEF]; C4 x1.03 [NO]; C8 x1.03 [NO]; +5 at x1.005-x1.02 | x1.83 | **x1.48** |
| 6 | doxbee-async (in data: AAF): x2.38 / x2.69, est. x1.71 | B3 x1.087 [+0.32%, DEF]; B6 x1.064 [DEF]; F14 x1.06 [DEF]; B8 x1.047 [+0.19%, NO]; F6 x1.037 [+0.23%, NO]; F2 x1.03 [+0.26%, S6]; +12 at x1.005-x1.03 | x1.70 | **x1.40** |
| 7 | OfflineAssembler (in data: RXG): x2.07 / x3.20, est. x1.81 | C11 x1.18 [S2]; C1 x1.15 [+0.47%, DEF]; C2 x1.04 [+0.26%, NO]; C3 x1.04 [+0.17%, S6]; F14 x1.03 [DEF]; C10 x1.02 [DEF]; +6 at x1.005-x1.015 | x1.64 | **x1.27** |
| 8 | validatorjs (in data: ESL): x2.04 / x2.88, est. x2.16 | C11 x1.05 [S2]; C1 x1.02 [DEF]; C5 x1.02 [DEF]; C2, C3, C6 x1.01; +3 at x1.005-x1.01 | x1.15 | **x1.78** |
| 9 | js-tokens (in data: RXG): x2.03 / x2.63, est. x1.80 | C11 x1.24 [S2]; C10 x1.10 [DEF]; F14 x1.03 [DEF]; C2 x1.02 [NO]; B8 x1.02 [NO]; F8 x1.015 [+0.20%, DEF]; +5 at x1.005-x1.01 | x1.55 | **x1.31** |
| 10 | Basic (no-cause group): x1.83 / x1.55, est. x1.52 | D12 x1.03 [+0.10%, NO]; D11 x1.01 [NO]; D13 x1.01 [NO]; D3 x1.005 [NO] | x1.06 | **x1.73** |
| 11 | mobx-startup (no-cause group): x1.72 / x1.71, est. x1.64 | A3 x1.01 [NO] | x1.01 | **x1.70** |
| 12 | UniPoker (in data: ADF): x1.66 / x2.38, est. x1.36 | C11 x1.08 [S2]; E6 x1.02 [NO]; E4 x1.015 [NO]; C5 x1.01 [DEF]; +4 at x1.005-x1.01 | x1.16 | **x1.44** |
| 13 | raytrace-private-class-fields: x1.64 / x1.48, est. x1.46 | E8 x1.5 [+1.20%, S5] (R35's D bound x1.79 would tie it, R35:373) | x1.50 | **x1.09** |
| 14 | Sunspider (no-cause group): x1.61 / x1.54, est. x1.49 | E3 x1.01 [S6]; E12 x1.01 [NO]; G6 x1.002 [NO] | x1.02 | **x1.57** |
| 15 | ai-astar (in data: ADF): x1.57 / x3.57, est. x1.12 | E1 x1.10 [+0.47%, S6, after 0b]; E7 x1.02 [NO]; E2 x1.01 [NO] | x1.13 | **x1.39** |
| 16 | Air (no-cause group): x1.57 / x1.52, est. x1.50 | F15 x1.02; E11 x1.015; E4 x1.015; E10 x1.01 [DEF]; F10, E3 x1.005; +2 | x1.08 | **x1.45** |
| 17 | json-stringify-inspector (in data: JSF): x1.55 / x3.54, est. x1.53 | D1 x1.15 [+0.41%, S6, after 0a]; D4 x1.10 [RE]; D2 x1.08 [S6]; D5 x1.08 [RE]; D3 x1.04 [NO]; D14 x1.03 [NO] | x1.58 | x0.98 (tie) |
| 18 | proxy-mobx (no-cause group): x1.54 / x1.44, est. x1.44 | E10 x1.065 [+0.40%, DEF]; E9 x1.02; E11 x1.015; E5 x1.005 [all NO] | x1.11 | **x1.39** |
| 19 | FlightPlanner (no-cause group): x1.51 / x1.59, est. x1.22 | E4 x1.015 [NO] | x1.01 | **x1.49** |
| 20 | hash-map (no-cause group): x1.42 / x1.29, est. x1.30 | E3 x1.05 [S6]; E1 x1.025 [S6]; E12 x1.01 [NO] | x1.09 | **x1.31** |
| 21 | proxy-vue (no-cause group): x1.40 / x1.22, est. x1.22 | E10 x1.065 [DEF]; E11 x1.04; E9 x1.02; E5, E13 x1.005 [NO] | x1.14 | **x1.23** |
| 22 | cdjs (no-cause group): x1.35 / x1.32, est. x1.26 | none in R35 | x1.00 | **x1.35** |
| 23 | ML (no-cause group): x1.29 / x0.97 (faster on arm64), est. x1.03 | F15 x1.02; E4 x1.015; E12 x1.01; +8 at x1.002-x1.005 | x1.08 | **x1.19** |
| 24 | Babylon (no-cause group): x1.17 / x1.12, est. x1.00 | D11 x1.005; D13 x1.005 [NO] | x1.01 | **x1.16** |
| 25 | json-parse-inspector (in data: JPF): x1.01 (per rep 0.99-1.05) / x2.61, est. x1.11 | D6 x1.10 [+0.28%, NO]; D7 x1.07 [NO]; D9 x1.04 [NO]; D8 x1.02 [NO]; D11 x1.015 [NO] | x1.27 | x0.80 |
| + | v8-v7 RegExp kernel: arm64 x5.15 (11-02, stale) | the RegExp levers C1-C12 (none sized on this kernel); C11 is the RX1 switch | - | unknown |
| + | URL loop S-B: x1.48 x64 / x1.18 arm64 (line); x1.12 / x0.91 with A-2 | A-2 merged 12-16 (not read on the line); parts I and X open (routes ARCH-INTERACT-I, the probe read; PG:1243) | - | unknown |
| tie | Octane-7 raytrace (jit): x0.996, interval up to 1.003; v8-v7 raytrace x0.988 | no R35 lever names raytrace (D) | - | a tie |

Count (D from G factors): with all R35 levers at the middle factor, **22 of the 25 slower x64 rows stay slower**; only
multi-inspector (x0.95), json-stringify-inspector (x0.98) and json-parse-inspector (x0.80) cross 1.0. The
levers on the 25 rows with a dated step by 2027-01-15 are A1 (01-08), C11 switch (01-12), E8 (01-15) and batch 1
B1, B2, D2 (12-22 or 01-12) (all aims G, R37:374-377). A1 has a prototype on a branch (not merged); C11 has its first PR
merged with the switch OFF; the others have no code yet (M: work dirs above).

Where the "no cause" rows likely go (R35:466-476, G there): the JS call path, global loads, the Smi and number fast
paths with feedback in the arithmetic and compare handlers, and the string built-ins. These are interpreter core. R37
step 0b (profiles of the 12 rows with none) is the first step for them (R37:373). The T1 baseline JIT is OFF by default
on the line (M: R37:223; DL 7028 item 5) and no T1 number against node --jitless exists (M: grep of DL); if MVP-1 is read
as "ep9 default (JIT on) vs node --jitless", T1 ON is the lever class that hits these rows, and its size is unknown (G).

---

## 5. What "faster on every workload" needs that "faster on the geomean" does not

```
 geomean rule                          every-workload rule
 one number, x1.63 gain on the 34      the worst row decides: x11.4 (first-inspector), x11.0 (multi),
 can come from any rows                x6.3 (doxbee-promise), x3.6, x2.7, ... 25 rows on x64
 strong rows (splay 0.68) help         strong rows help nothing
 a tie row (json-parse 1.01) is fine   a tie row fails unless its interval is below 1.0
```

1. **A lever on every slower row.** 12 rows (the 11 "no cause" + cdjs) have R35 factors of x1.00-x1.14 against needs
   of x1.17-x1.83 (D). R35 has no lever at all for cdjs (D). The geomean can ignore them; every-workload cannot.
2. **Very large single-row gains.** The code-load pair needs about x11 each; R35's whole area A gives x10.8 / x11.6 (G).
   doxbee-promise needs x6.3 against x2.15 from all R35 levers (G). For the geomean these 3 rows are 3 of 34.
3. **A margin on the tie rows.** json-parse-inspector (x64 per-rep 0.99-1.05), Octane raytrace (jit interval
   0.988-1.003), v8-v7 raytrace (0.977-0.994), Babylon (arm64 est. 0.995), ML (arm64 0.968). No R35 lever names
   raytrace (D). Under the P10 verdict a cell passes only when its whole interval is on the pass side (P10:154).
4. **A read form per row.** JetStream has no per-row interval today (3 reps; PG:500). Class M needs at least 7 JetStream
   repetitions (P10:147); the void rule reads only the list ratio's per-rep range (> 10%, P10:155), so no per-row rule
   exists yet. UniPoker x64 per-rep 1.66-2.17 and ai-astar 1.29-1.59 show why one is needed (D). The geomean has one
   interval; every-workload needs 34 + 15 + more, each with its own.
5. **No per-row fall.** A lever that lifts the list can drop one row (perf2: ML 0.943, richards 0.988 ep9 change, PG:787).
   The GR lines read the 15 cross rows and the caps only, not JetStream (M: PG:917-920). Every-workload needs a
   per-row no-fall line on all 34.
6. **Both hosts, both builds, fresh.** arm64 per-row data is from 2026-12-01, before PR #66, on a GitHub runner, not on
   ep9-arm64 (M: EIA host). Linux arm64 has no read of the 15 at all (M: m2-exit report, linux a64 speed cells N/A). The
   arm64 picture differs row by row (multi x17.6 vs x10.9; ML faster on arm64), so the x64 list does not stand in (D).
7. **The comparator.** MVP-1 is node 24.22 (V8 13.6) by the orchestrator reading; TL-138 (d8 13.8) sits beside. Under
   13.8 the JSON.stringify fast path is ON: json-stringify-inspector goes from x1.55 to about x2.4-x4.3 (G: R35:75-76,
   turned over). The geomean moves 0.614 -> 0.606..0.595 (G); one row moves a lot. 0a has not run (DL:7143 only).
8. **The list scope.** "Tracked" today = the M2 list (34). The M7 list has 29 more (P09:165); TypedArray, BigInt and
   Atomics are now on the line (M: `crates/ep9_builtins/src/typed_array/`, `bigint.rs`, `atomics.rs`), so many of the 29
   may now run, but none has an ep9 number. 4 of them use WebAssembly (babel-wtb, babylonjs-scene-es6,
   babylonjs-startup-es6, source-map-wtb) and WebAssembly is undefined under node --jitless (M: PG:560-561;
   `expectations/jetstream-m2.txt` drop list), so those 4 cannot be compared with node --jitless at all; 4 use Worker (M4).
   If the owner counts the M7 list, every-workload adds up to 29 unread rows; the geomean adds only a mean.
9. **Rows outside JetStream.** The v8-v7 RegExp kernel (x5.15 on the Mac at 11-02, no newer read; RX1 gate wants >= 0.8x
   speed = <= 1.25 here, P09:146) and the URL loop S-B (x1.48 / x1.18 on the line) are tracked rows that are slower today.
   v8-v7 `combined.js` (in JITLESS-SET) has no read. BENCH-SET has no node column.

---

## 6. Gaps (what this scout could not read)

- No arm64 per-row JetStream after 2026-12-01 (pre-PR #66); the "est. now" column is a guess (G).
- No Linux arm64 read of the 15 cross rows (by design at M2).
- No v8-v7 RegExp kernel read after 2026-11-02; no v8-v7 `combined.js` read.
- No TL-138 (d8 13.8) number: the 0a read has not run.
- No S-B read of the line after A-2 (PR #112) merged.
- No T1 (JIT ON) speed number on any of these rows; T1 is OFF by default.
- No ep9 number for the 29 extra M7-list workloads; no list of which of them run on ep9 today.
- No HTTP benchmark exists in the repo or plans (MVP-4 is new).
- Every number is from a VM, a GitHub runner or the shared Mac: no gate host (P10:151-157).
- R35 factors are middle guesses from Mac profiles taken before PR #66 (R35:469); the "left after all" column
  inherits that.

## 7. Facts checked twice (D cross-checks)

- 1 / geomean of P2J jit rows = 0.6137 = PG:726-727 "0.614" (D).
- 1 / geomean of EIA jit rows = 0.5646 = m2-exit report item 7 "linux a64 0.565" (D).
- GR10 per-kernel s1 jit node ratios equal `out-1/run-both.md` rows (M) and the I2/I3/I6 cells of PG:938-944 (M).
- R35's per-workload names matched against `expectations/jetstream-m2.txt` (34 names, M).
