# http

The HTTP bench kit of the MVP lane (R40 items W4-0 and W4-1): one hono app, the pins, the
in-process cost of one request (B0) and the server rounds (N0). Plain files: no cargo member
(the hello server below has its own workspace), not in CI; the VM jobs run the tests first.

```text
app.mjs      the one hono 5.0.3 app: /health, 20 routes for the router, HR1-HR5 (R40 3.7)
cases.mjs    the 5 cases: method, path, body and content type of each request
pins.txt     oha 1.17.0 release binaries (sha256 per platform); node 24.22.1 (the sha256 of the
             Linux x64 and arm64 binaries: the VM jobs refuse another node)
shim.mjs     a JS shim of Headers, Request and Response (the R40 3.3 API only); install(g)
shim-check.mjs  a fixed list of shim operations; node native prints the expected text
b0.mjs       B0, one run: `await app.fetch(new Request(...))`, us per call (node and ep9rt)
b0-run.mjs   B0 cells (paired rounds) and the B0 summary
b0-tiers.mjs the tier trace of the B0 loop on node (when V8 stops making new code; not a read)
serve-node.mjs  the node side of N0: @hono/node-server 2.1.13 serve(app.fetch), default options
serve-ep9.mjs   the ep9 side (R40 W4-4): Ep9.serve({ fetch: app.fetch, port, hostname })
serve-check.mjs the answers of the app on every route: node, Ep9.serve and ep9rt --port
aot-check.mjs   the app built by Rolldown: node, `ep9 run` and `ep9 run --unit-dir` (R40 W3-3;
             scripts/aot-run-check.sh)
n0.mjs       N0 rounds (oha), the 2 hello runs (kfloor; capacity = the client check), the summary
             (the R40 3.7 rule), check, cp0
hello/       the hello server (tokio 1.54.2, 1 current-thread runtime or --workers=<n> of them, +
             httparse 1.10.1; own workspace)
*.test.mjs   the kit tests (node --test); testdata/ holds their fakes and a real oha JSON
```

## Pins and install

- npm: `third_party/npm-pins.txt` holds `hono 5.0.3` and `@hono/node-server 2.1.13` with the
  sha512 integrity of each registry tarball. These 2 lines are the lock of the kit: hono has no
  dependencies and @hono/node-server has only the peer hono.
- `bash scripts/sync-http-bench.sh [npm|oha|all]` (default all) fetches each tarball, checks
  its sha512, unpacks it to `tools/bench/http/node_modules/<name>` and checks the closure (the
  pinned version, no unpinned dependency); then it fetches the oha binary of this platform,
  checks its sha256 and installs it as `tools/bench/http/.bin/oha`. Both dirs are git-ignored.
  This is the only step with network access (registry.npmjs.org, github.com).

## The cases (R40 3.7)

| Case | Request | Handler |
|---|---|---|
| HR1 | `GET /` | `c.text('Hi')` |
| HR2 | `GET /json` | `c.json({ message: 'Hello, World!' })` |
| HR3 | `GET /id/1?name=bun` | `c.header('x-powered-by', 'benchmark')`, then the param and the query as text |
| HR4 | `POST /json`, body `{"hello":"world"}`, `application/json` | `c.json(await c.req.json())` |
| HR5 | `GET /mw/user/1` | 3 middlewares with `await next()`, `cors()`, `secureHeaders()` (no nonce), then `c.json` |

The other 20 routes and `/health` answer `ok`. The app uses the default router of `new Hono()`
(SmartRouter: RegExpRouter, then TrieRouter).

## B0: the in-process cost of one request (R40 W4-0)

B0 reads j of R40 3.5: the JS cost of one request (Request + hono + Response) with no server. One
run is

```bash
<engine> [engine args] tools/bench/http/b0.mjs <HRk> <native|shim> <warm> <iters>
<engine> [engine args] tools/bench/http/b0.mjs <HRk> <native|shim> check
```

- `shim` installs the classes of `shim.mjs` first (on node they replace node's own classes);
  `native` uses the engine's own classes (exit 3 when it has none; ep9rt has none yet).
- Each run first makes one check call and prints its check text: `status <n>`, one
  `<name>: <value>` line per response header, an empty line, the body. A timed run then makes
  `<warm>` calls (not timed) and `<iters>` timed calls. Each call makes a new Request (the server
  makes one per request), awaits `app.fetch`, and reads the answer as the respond step of a
  server does (R40 3.4 F3): the status, each header pair and `await res.text()`. After the timed
  calls one more check call prints its text after the line `b0: after the timed calls`. stderr:
  `b0 ns=<ns> iters=<iters> sink=<sink> bad=<bad>` (sink: the sum of the answer sizes, status +
  each header name and value length + body length, of the warm and timed calls; bad: the calls
  whose size is not the first call's).
- The shim keeps the A-2 form (one private field `#s` with one plain record; at most 1
  private-name operation in an accessor; no closure per call). It does not parse the url and
  makes a Request's Headers at the first read (R40 F6, F1). `blob()`, `formData()`, `signal` and
  stream bodies throw `TypeError('not in the B0 shim')`. `shim-check.mjs` and the b0 check text
  show that node + shim and ep9rt + shim print what node's own classes print.

```bash
node tools/bench/http/b0-run.mjs cells --cell NAME=MODE:CMD[,ARG...] ... --cases HR1,HR2,HR3,HR4,HR5 \
  --expect-from node [--rounds 31] [--warmup-rounds 1] [--warm 100000] [--iters 20000] \
  [--run-timeout 600] --work DIR --out FILE
node tools/bench/http/b0-run.mjs summary [--meta FILE] --b0 FILE [--ratio A/B ...] [--j-cell NAME] \
  --txt FILE --json FILE
```

- cells: the `--expect-from` cell's check runs give the expected text of each case; the check
  run of every (cell, case) must print it, and every timed run must print it twice (before the
  calls and after the timed calls) with `bad=0` and `sink` = (warm + iters) x the size of the
  expected text, else the (cell, case) is REFUSED; an exit code other than 0, no b0 line,
  another iters or a run longer than `--run-timeout` s makes it FAILED (the runner kills only
  the child it started). Neither gets a number (the samples of its earlier rounds are dropped). A round runs each (cell, case) once:
  the cases in an order that turns by one each round, and per case its cells one after the other,
  in the `--cell` order in even rounds and reversed in odd rounds, so the 2 cells of a ratio run
  close in time and each leads in about half of the rounds (a fixed lead with a drift over the
  read gave equal engines a ratio); the warm-up rounds are dropped. JSON schema
  `ep9-httpb0/v1`. Exit 1 when a (cell, case) is REFUSED or FAILED.
- summary: per case and cell the us per call (median and its order-statistic 95% interval); per
  case the paired per-round ratios us(A) / us(B) with the PERF-NOISE verdict against 1.00 (side,
  IQR void rule, `tools/bench/lib/stats.mjs`); the per-round geomean over the cases
  (information). Default ratios, in 2 groups by the classes of the 2 cells: the same JS (the
  shim on both sides), an engine compare: ep9rt-shim / node-jitless-shim (T0 against Ignition)
  and ep9rt-shim / node-shim (T0 against node with its JIT); then different classes (the shim
  against node's own classes), not an engine compare (information): node-shim / node and
  node-jitless-shim / node-jitless (the cost of the shim against node's classes), ep9rt-shim /
  node-jitless and ep9rt-shim / node. node's own classes cost several times the shim per call,
  so a ratio of the second group measures the classes, not the engine. `summary.json` holds
  `j_us`: the ep9rt-shim median per case (the CP-0 input j) and `ratio_kind`. Every number is
  "provisional (no gate host)".
- The cells of the read: `node=native:$NODE`, `node-jitless=native:$NODE,--jitless`,
  `node-shim=shim:$NODE`, `node-jitless-shim=shim:$NODE,--jitless`, `ep9rt-shim=shim:$EP9RT`
  (node 24.22.1; ep9rt release, default features, T0), 100,000 warm calls in every cell: the
  tier trace of node 24.22.1 on ep9-arm64 (`b0-tiers.mjs`, 150,000 calls per case and class)
  had its last new code or deopt after call 95,000, and 19 to 66 of them in the timed calls of
  a run with 5,000 warm calls. The read runs only as a VM job after its prereg row
  (HTTP-B0-PREREG-3); never on the Mac or in CI.
- `bash scripts/http-bench-check.sh b0 <ep9rt path | none> [<gc n>]` is the check run of the VM
  queue: the kit tests, the shim check, the b0 check text of each case, the same JS on ep9rt
  under `--gc-stress=<gc n>` (default 100; its texts and b0 line = node's), and a tiny cells run
  ("CHECK RUN, NOT A READ"). `bash scripts/http-bench-check.sh tiers <calls>` prints the tier
  trace of each case on node (with node's classes and with the shim): the tier changes in the
  timed calls for some warm counts.

## N0: node's numbers and the client capacity (R40 W4-1)

```bash
node tools/bench/http/n0.mjs rounds --server NAME=CMD[,ARG...] --server NAME=CMD[,ARG...] \
  --routes HR1,HR2,HR3,HR4,HR5 --row NAME=CPUS [--row ...] --client-cpus CPUS --oha PATH \
  [--conns 100] [--warm 10] [--measure 15] [--rounds 10] [--port-base 3100] [--start-timeout 15] \
  [--oha-slack 30] [--env K=V ...] --work DIR --out FILE
node tools/bench/http/n0.mjs kfloor --hello PATH --cpus CPU --client-cpus CPUS --oha PATH \
  [--conns 100] [--warm 5] [--measure 15] [--rounds 3] --work DIR --out FILE
node tools/bench/http/n0.mjs capacity --hello PATH --cpus CPUS --client-cpus CPUS --oha PATH \
  [--conns 100] [--warm 5] [--measure 15] [--rounds 3] --work DIR --out FILE
node tools/bench/http/n0.mjs check --server NAME=CMD[,ARG...] ... --routes HR1,... [--env K=V]
node tools/bench/http/n0.mjs summary [--meta FILE] --n0 FILE [--kfloor FILE] [--capacity FILE] \
  --a NAME --b NAME --txt FILE --json FILE
node tools/bench/http/n0.mjs cp0 --b0 B0_SUMMARY_JSON --n0 N0_SUMMARY_JSON [--b0-cell ep9rt-shim] [--row 1core]
```

- A server command gets the port as its last argument and must answer `GET /health` with 200.
  `node serve-node.mjs <port>` serves the app with `@hono/node-server` 2.1.13 and only
  `fetch`, `port` and `hostname` (MD-3); run it with `NODE_ENV=production` (`--env`).
- rounds (R40 3.7): per row (a server cpu set: `1core=2`, `4core=2-5`) and round, the routes in
  an order that turns by one each round, and per route both servers, A then B in even rounds and
  B then A in odd rounds. One run: a new port; the server under `taskset -c CPUS`; `/health`;
  the route check (status, Content-Type, the sorted set of header names but `date`,
  `connection`, `keep-alive`, `content-length` and `transfer-encoding`, and the body bytes of
  every route; the first good answer of a route is the expected value, another value makes the
  server REFUSED: so a server that sends fewer headers, with less work, cannot pass); oha warm-up (10 s,
  dropped); oha measure (15 s) between 2 reads of the server's CPU ticks (`/proc/<pid>/stat`);
  VmHWM and VmRSS; SIGTERM to the saved PID, after 5 s SIGKILL to the same PID. oha:
  `--no-tui --output-format json -c 100 -z <s>s -w` (keep-alive, no pipelining; `-w` waits for
  the running requests at the deadline, so no request is cut), the client under
  `taskset -c 8-15`. Each oha run has a time limit of its `-z` time + 30 s. A failed start,
  check or oha run is a FAILED run (no number). No taskset or `CPUS=none`: no pin (a NOTE line);
  no `/proc`: CPU and memory are null. JSON schema `ep9-httpn0/v2`.
- kfloor and capacity: the hello server alone, route HR1, the oha command of the rounds, 3 runs.
  It answers every request with node's HR1 answer (status 200, `text/plain; charset=UTF-8`,
  `Hi`). A run with a socket error, a non-2xx answer, a deadline error or no answer is a FAILED
  run (oha counts failed requests in its req/s). Each run gives the req/s and the CPU use of both
  sides (the client's only inside the `-z` time: after it oha works on its records).

```text
  kfloor     hello with 1 runtime on 1 core (--cpus 2)        this core is full before oha is: the
                                                              limit of the server = k_floor of cp0
  capacity   hello --workers=6 on 6 cores (--cpus 2-7)        the client check; the limit word of the
                                                              summary says which side was full
```

- summary, the R40 3.7 rule: per row and route the per-round ratio B / A of the req/s (oha
  `summary.requestsPerSec`) with the PERF-NOISE verdict against 1.00 (10 rounds: ranks 2 and 9).
  **pass** = the whole interval above 1.00, 0 non-2xx answers and 0 socket errors on both sides
  in all measured rounds, and no FAILED run of the cell; else, in this order: **refused** (a
  route check), **fail (FAILED runs)** (a run of the cell got no number: the start, the route
  check, oha, or the server ended during the run), **fail (non-2xx)**, **fail (socket
  errors)**, **insufficient data** (fewer than 6 paired rounds), **void** (the IQR is above 5%
  of the median: the host was not quiet; run again, P10), **marginal** (the interval holds
  1.00), **below**. Printed beside: p50 and p99 of the median round, VmHWM, CPU s per 1,000
  requests, bytes per response, the non-2xx, socket error, deadline and FAILED run counts.
  With 2 equal server commands (N0: node against node-aa) the run is an A/A run: the words show
  the band of the method (information). The client check: x = the capacity median over the best
  server median of the read (both servers, all rows and routes). A side is full at 0.90 of its
  cpus or more; the server full and the client not = `server-limited` (the client can do more),
  else `client-limited` (no CPU numbers: `limit unknown`). x of at least 2.00 with no FAILED or
  REFUSED capacity run is "client ok" (`summary.json` `client_capacity.ok` true); else there is
  no read and the job ends rc 1: "CLIENT CAPACITY FAIL" (client-limited: the next step is a wrk
  4.1.0 client, a new kit change, job and row), "CLIENT CAPACITY NOT SHOWN" (the client is not
  shown to be the limit: more server cpus), REFUSED or NO DATA (HTTP-N0-PREREG-4). With a
  `--capacity` file that is not ok the summary exits 3 (its files are written). The kfloor
  number has no gate here.
- The summary also prints capacity / 2 (`max_read_rps`): the highest req/s of one cell that this
  client supports, and if it covers the kfloor number, the ceiling of a server with one thread.
  MVP-4 uses the same rule with its own capacity run: x is against the best median of both
  servers, so when ep9 is above node the client must reach 2 times ep9's number.
- What the summary does not check yet (read it by hand): the kfloor and capacity runs must have the
  `--client-cpus` and `--conns` of the rounds; with the word `server-limited`, capacity / 2 is only
  a lower bound, so "not covered" means not known; a hello server on 1 core with a CPU use below
  0.90 was not full, so its k_floor is too high and the one-thread ceiling is too low.
- cp0 (R40 3.5; D arithmetic, information): per case n = 1e6 / node's median req/s in the row,
  k_floor = 1e6 / the kfloor median req/s, j = the B0 median of the cell; it prints j + k_floor
  against n. It refuses 2 files of 2 hosts (the `host` meta line) and an N0 summary whose client
  capacity or k_floor run is not ok or missing; a cell with a fail or refused word gives no n
  ("no data"). B0 keeps the body a JS string and the hello server writes fixed bytes, so the
  string-to-bytes step of the answer is in neither j nor k_floor (server work, R40 3.5 F3):
  j + k_floor is a floor.
- The hello server: `cargo build --manifest-path tools/bench/http/hello/Cargo.toml --locked
  --release`, then `ep9-http-hello [--workers=<n>] <port>` (0 = any free port; it prints
  `listening <port>`). `--workers=<n>` (2 to 64): n threads, each with its own current-thread
  runtime; connection i goes to worker i % n, so 100 connections on 6 workers are 17 or 16 each.
- `bash scripts/http-bench-check.sh n0 <hello path> [<capacity measure s>]` is the check run of
  the VM queue ("CHECK RUN, NOT A READ"): the N0 tests, the route checks, tiny rounds and kfloor
  runs, capacity runs of 2 s or of the given time. On a host with 16 cpus or more it fails unless
  the capacity server had 6 workers and more than 1 busy core, with a CPU number for each side.
  The read runs only as a VM job after its prereg row (HTTP-N0-PREREG-4).
- `bash scripts/http-bench-check.sh serve <ep9rt path>` is the check run of the ep9 server (R40
  W4-4): `n0.mjs check` with `serve-node.mjs` and `ep9rt serve-ep9.mjs` on HR1 to HR5, then
  `serve-check.mjs --ep9rt <path>`: the node server, `ep9rt serve-ep9.mjs` and `ep9rt --port <n>
  app.mjs` (the default-export rule) on `/health`, the 20 routes and HR1 to HR5. Every answer must
  equal its line of `crates/ep9_rt/tests/hono/serve/bench-app.expect` (status, Content-Type, header
  names, body bytes). `bash scripts/http-bench-check.sh serve-expect` writes that file from the node
  server (node v24.22.1 only) and prints it. No time is read.
