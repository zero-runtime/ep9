# The 0b note: the run tables it cites, and the derived tables

- These are the files behind [R41](../../41-0b-note.md). Step 0b of R37 section 5.3 (lane L1), ep9 at `fa31a818`, run untimed on ep9-x64 (AMD EPYC, Linux x64) on 2026-12-16 and 2026-12-17.
- Marks: **M** = read in a named file; **D** = derived; **G** = a guess.
- The copies are byte for byte, **with 1 exception**: `run1/p12-areas.tsv` has its 16 `d8` rows taken out, because they are INVALID (d8 stopped after 13-15 samples, see below); its 16 `ep9` rows are unchanged. The sha256 of the full file is `5c636ff4aa2b9c68ab32f995c5e5743002b5d8e6e2bfcdb613d97d3023102675` (M: run 1's `summary.txt`).
- **1 extract:** `run2/d8-missed.tsv` holds 40 rows of the 16 `<wl>.d8.self.tsv` files of run 2, with the workload name put in front; the rows are unchanged. The full d8 self tables are not here.
- `SHA256SUMS` holds the sha256 of every other file here (`sha256sum -c SHA256SUMS` in this directory). The other run tables (not the extract) match the `FILE ... sha256=` lines of each run's `summary.txt` (M).
- Not here: the profile binaries, the `perf script` text, most folded stacks, the run logs, the kit (`S/m3/m17/l1-0b`, where `S` is the scratch root of the round: `README.md`, `fold-0b.mjs`, `sum-0b.mjs`, `vm-0b-job.sh`, `d8-prelude-fix.md`) and the 0a stage. They stay in the scratch tree.

## The 2 runs

| Dir | Run | Job | What is valid |
|---|---|---|---|
| `run1/`, `p12/run1/` | `runs/20261216T230820Z` | `l1-0b-12162308`, parts 1-5, 67 min | parts 2-5 and the 12 ep9 profiles of part 1. Its 16 d8 profiles are INVALID: d8 stopped in 1-2 s at `JetStreamDriver.js:352` (`performance.measure` with a mark name), so no d8 file and no d8 row of run 1 is here |
| `run2/`, `p12/run2/` | `runs/20261217T003549Z` | `l1-0b-12170035`, parts 1-2, 4 min | the 16 ep9 and 16 d8 profiles, with the d8 prelude of row V8-138-2X2-KIT-1. Its parts 3-5 are empty by design |

Both runs used the same ep9 jit build, sha256 `4b5b84f5...` (M: both `summary.txt`). The profiles are `perf record` cpu-clock samples at 999 Hz (no hardware PMU on the VM; M: `run1/pmu.txt`): one sample is about 1 ms of CPU, a share is time, not cycles.

## Files

| File | Holds |
|---|---|
| `run1/p12-areas.tsv`, `run2/p12-areas.tsv` | parts 1-2: per workload and engine, the sample count and the self share of each area (the name groups of the kit's `fold-0b.mjs`), the handler, prefixed and Ldar/Star/Mov shares. These shares are from before the re-sorts of `derived/resort.tsv` and `derived/resort-d8.tsv`. Run 1: `ep9` rows only |
| `run2/d8-missed.tsv` | the d8 symbols that have an area in the kit's rules but whose names the rules miss: the `ShortStar` handler (Star0 to Star15) and 5 smaller kinds |
| `run1/p3-ic.tsv` | part 3 and the refill count: every `ic-stats` and `s1` counter per workload, summed over its processes (35 workloads: the 34 of the list and octane-typescript). In 3 counter names of line 1 the site mark is `#` and not the run file's at sign (the push scan reads that form as an address) |
| `run1/p3-sites.tsv` | part 3: the top 10 megamorphic and uninit sites per state per process, keyed by function name and slot |
| `run1/p4-s1.tsv` | part 4: per workload the named miss-path visits, the dictionary visits, objects and `to_dictionary` calls by cause |
| `run1/p5-noproxy.tsv`, `run1/sum-0b.json` | part 5: the medians, moves and the kit rule's word per workload; `parts.p5.rows` holds the 3 rep scores per variant and engine |
| `run1/noproxy.diff` | part 5: the 3 lines taken out of `JetStreamDriver.js` |
| `run1/pmu.txt`, `run2/pmu.txt` | the perf event, the call-graph form, the PMU check |
| `0a/read-0a.json` | the step 0a read (row V8-138-2X2-READ); `jetstream["TL-138 jit"].per` gives r, the per-workload ratio ep9 jit / d8 13.8.258.54 official-like `--jitless` |
| `p12/run<n>/<wl>.ep9.fold.log` | 32 files: the sample count and the perf data size of each ep9 profile of both runs (the kept share) |
| `p12/run<n>/<wl>.ep9.self.tsv` | 16 files: the self symbols of the ep9 profile that the note uses (the run rule of R41 section 2.1) |
| `p12/run<n>/<wl>.ep9.incl.tsv` | inclusive symbols of FlightPlanner, OfflineAssembler, ML and the doxbee pair |
| `p12/run<n>/<wl>.ep9.threads.tsv` | samples per thread of FlightPlanner (both runs), OfflineAssembler and the doxbee pair |
| `p12/run2/doxbee-*.ep9.folded.txt.gz`, `p12/run1/OfflineAssembler.ep9.folded.txt.gz`, `p12/run1/FlightPlanner.ep9.folded.txt.gz` | the folded stacks of 4 profiles (5 to 8 KB each), for the kernel time under `Heap::alloc_slow` and the GC share of each thread |
| `derive.mjs` | makes `derived/` from the files above only; prints the numbers R41 cites. `node derive.mjs` |
| `derived/profiles.tsv` | D: per workload r, the samples and kept share of both runs, the run used, readable or not, the CPU check, the handler and Ldar/Star/Mov shares |
| `derived/resort.tsv` | D: the `Cx` methods that the kit's name rules put in vm-other, each with the area of its source file, its samples and its share |
| `derived/resort-d8.tsv` | D: the rows of `run2/d8-missed.tsv`, each with its new area, and if it counts as Ldar/Star/Mov |
| `derived/tail-loss.tsv` | D: short and full copies of the same profile, split into kernel + libc samples and all others (the end of the run is what is lost) |
| `derived/gap-f.tsv` | D: per workload and area after both re-sorts, the ep9 share, the d8 share and f = ep9 share - d8 share x r |
| `derived/area-rank.tsv` | D: the win if ep9 matched d8 in one area, over the 14 readable workloads and over 12 (Air and multi out) |
| `derived/levers.tsv` | D from G cuts: the list sizes of the levers that R41 sizes from these profiles, with the sample counts, and the halved size without the weak profiles (Air, multi, FlightPlanner) |
| `derived/cited.tsv` | D: the share and the sample count of each symbol or symbol group that R41 cites |
| `derived/gc-threads.tsv` | D: the GC share of the isolate thread and of all threads, and the sweep by thread, for 4 profiles |
| `derived/c3.tsv` | D from G: the part of each no-cause gap that has a named cause (c3 of R39) |
| `derived/t1-reach.tsv` | D: the 34-row table of R40 item W1-2 (handlers, IC, call, built-ins, memory, compile, RegExp, libc) |
| `derived/p5-moves.tsv` | D: per workload the no-Proxy moves, ep9 / node with and without the Proxy, and the TL-138 cell times the move |
| `derived/counters.tsv` | D: per workload the megamorphic probes and hit rate, inserts and refills, store probes, dictionary share of the miss path, cold-body answers (a lower bound), grow-adds, global loads and misses |
