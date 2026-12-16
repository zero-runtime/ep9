# The R40 MVP round: the 5 scout reports

- These are the files behind [R40](../../40-mvp-plan.md), the MVP plan. Round of 2026-12-16, after the owner's MVP words of that day (decisions-log row MVP-1216); ep9 at `origin/m3/m17` = cce026f8.
- The round: 5 read-only scouts, then one plan, written once (owner rule of 2026-12-13: a plan is not reviewed). Nothing was built or run for any file here. No VM job ran.
- Marks in the files: **M** = read in the named file, line, commit or page in this round; **D** = derived from M (the step is given); **G** = a guess.
- Ratios: the scouts use time ratios (ep9 time / node time; above 1 = ep9 slower). R40 uses score ratios (above 1 = ep9 faster).
- Keys in the files: `S/` (in `scout-bench.md`: S) = the orchestrator scratch root (not in the repo); `mvp/` = `S/m3/m17/mvp/`, the round folder; `E:` = a local engine clone (not in the repo); `scratchpad/` = a session scratch folder (not in the repo); OL = the orchestrator log `S/m1m6/decisions.md` (not in the repo; OL n or OL:n = entry M6-ORCH-n). A file under `S/` is not in the repo, except the 5 scout reports, which are copied here.

## Files

| File | R40 tag | What it holds | Lines | sha256 |
|---|---|---|---|---|
| `scout-bench.md` | [SB] | Scout 1: the sets that ep9 tracks, the ratio of every workload against node `--jitless` on x64 and arm64, the geomeans, every slower workload with the R35 levers that target it, and what "faster on every workload" needs that "faster on the geomean" does not | 320 | a94e52aaaf1fd0f3ef3fcf5fb5a21029d0c40c47211936deea4f70d529eec3e5 |
| `scout-hono.md` | [SH] | Scout 2: what hono 5.0.3 needs from a runtime (the request path, the language features, the middleware), what `@hono/node-server` 2.1.13 needs, what `ep9_rt` has today, the R18 hono drivers, and the API table with work sizes | 280 | a769379452d1e0d77bb18977cebf0318f20413aaed272ed219f473853d83d0f6 |
| `scout-http.md` | [ST] | Scout 3: the IO of `ep9_rt` today, how Bun, Deno and node build a fetch-handler server, the public hono numbers, a benchmark method (host, cpuset, load tool, protocol, routes), and 3 server designs with a recommendation | 234 | 2e2ab54213b0ad8cc1172d37344e6544c2c5ea280b410e9bec75063f22a6bd75 |
| `scout-aotjit.md` | [SA] | Scout 4: what T1 is today, the rows that hold T1 OFF, what AOT ep9 can do today, what "basic AOT" could mean, which form helps which MVP line, and the shortest path | 238 | 11999eb5a5c85ca851be9772fbeab570d154eb65b4342f63b9038a10f533da14 |
| `scout-road.md` | [SR] | Scout 5: the roadmap impact: the MVP numbers today, the items in flight and planned, what the MVP can pause, the gates it cannot skip, and what no item covers | 149 | be608d5541ca42693b95e6e4c51e58cc35d4487c3ae8f07a26718c517d30d193 |

Each sha256 is of the copy in this folder (`shasum -a 256`).

## How the copies differ from the originals

The copies keep the line count and the line numbers of their originals, so the cites of R40 stay true. Each edit is inside one line and changes a local path only; no number and no other word changed. The 11 edits, in 9 lines:

- `scout-aotjit.md` line 8: the OL path reads `S/m1m6/decisions.md`. Line 9: the hono path reads `S/m3/m17/mvp/hono-src/pkg/package/dist`, and the V8 clone reads `E:v8`.
- `scout-bench.md` line 13: the key S reads "the orchestrator scratch root (not in the repo)".
- `scout-hono.md` line 272: the node clone reads `E:node`. Line 276: the hono path reads `S/m3/m17/mvp/hono-src/pkg/package/`. Line 279: the scan script reads `scratchpad/apis.js`. Line 280: the scout 5 path reads `S/m3/m17/mvp/scout-road.md`.
- `scout-http.md` line 4: the 2 clones read `E:bun` and `E:node`.
- `scout-road.md` line 4: the OL path reads `S/m1m6/decisions.md`.

R40 itself changed in 2 lines: line 6 links the 5 tags to the copies here, and lines 6 and 476 name this folder `40-mvp/` (the round file said `mvp-r40/`).

## Not in the repo

- The hono 5.0.3 and `@hono/node-server` 2.1.13 npm tarballs and their unpacked trees (`mvp/hono-src/`). Both are public npm packages; `scout-hono.md` section 8 gives the registry addresses and section 1 the hono tarball shasum.
- The copies of repo files that scout 5 read (`_37-roadmap-r37.md`, `_lanes.md`, `_routes-new.tsv`, `_39.md`, `_09.md`): copies of repo files at cce026f8, with the same line numbers.
- The data files under `S/` that scout 1 read (data pack 1 `PROGRESS.md`, the JetStream run files, the GR-10 outputs) and the hono scan script of scout 2.
- The orchestrator log and the engine clones.
- The Azure VM notes and setup script that `scout-http.md` cites in its method table (rows Host and Versions): `infra/azure/README.md` (lines 20-21 and 72; the cite `README.md:72` is this file) and `infra/azure/bootstrap.sh` (line 20). The folder `infra/azure/` was never committed.
