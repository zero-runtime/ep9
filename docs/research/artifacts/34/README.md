# JetStream 3.0 against Path B: the per-workload note, the harness note and the run data

- These are the files behind [R34](../../34-jetstream-why.md) that R34 cites and that are in the repo. Round of 2026-12-07; ep9 at ad5fc8af; the VM run on ep9-x64 (AMD EPYC 9V45, Linux), a provisional host.
- Marks in the notes: **M** = measured, or read in a named file or code line; **D** = derived; **G** = a guess.
- The notes are copies. Each edit is inside one line, so each copy keeps the line count and the line numbers of its original. The edits: local paths are replaced by the name of the file in this dir, or by "not in the repo"; the trailing spaces of the chart lines of `per-workload.md` are removed, and `per-workload.csv` has LF line ends (the repo rule).

## Files

| File | R34 label | What it holds |
|---|---|---|
| `jetstream.json` | [JS] | The VM run of the 34-workload list (`expectations/jetstream-m2.txt`): 4 configs (ep9 JIT build, ep9 jitless build, node --jitless with `--no-prefetch`, node full), 3 reps. Keys: `host`, `configs`, `summary` (the geomean scores), `table` (the median of 3 reps per workload and config), `runs` (the 408 raw runs) |
| `per-workload.md` | [PW] | All 34 workloads worst first, the spread, the log-share arithmetic, the tags, the noise over 3 reps, and a Mac check of the First / Worst / Average sub-scores |
| `per-workload.csv` | [PW] data | One row per workload: scores per config, the ratios, the rep scores and spreads, the process and wall times, the realm count and mode |
| `harness.md` | [H] | How the JetStream harness and Path B measure ep9 and node, what is inside the timed window, each ep9-only difference of the harness, and the 2 methods side by side |

## Not in the repo

- [RUN]: the Path B run report of the same VM run. Its tables are in [data pack 1](../../../measurements/2026-12-07-data-pack-1.md), section 5.
- [PF] the profile notes, [WL] the workload notes, [PR] the prior-work notes and [MD] the Mac data (profiles, iteration times, node flag runs, the no-Proxy runs, GC stats): research files of the round, kept out of the repo.
- `dp1.sh`, the VM script of the data pack, and the scratch scripts and files that the notes name (`dump.mjs`, `plans.json`, `sub-mac.json`, `decomp.json` and others).
