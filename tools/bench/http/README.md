# http

The HTTP bench kit of the MVP lane (R40 items W4-0 and W4-1): one hono app, the pins, the
in-process cost of one request (B0) and the server rounds (N0). Plain files: no cargo member
(the hello server below has its own workspace), not in CI; the VM jobs run the tests first.

```text
app.mjs      the one hono 5.0.3 app: /health, 20 routes for the router, HR1-HR5 (R40 3.7)
cases.mjs    the 5 cases: method, path, body and content type of each request
pins.txt     oha 1.17.0 release binaries (sha256 per platform); the node version (doc only)
shim.mjs     a JS shim of Headers, Request and Response (the R40 3.3 API only); install(g)
shim-check.mjs  a fixed list of shim operations; node native prints the expected text
b0.mjs       B0, one run: `await app.fetch(new Request(...))`, us per call (node and ep9rt)
b0-run.mjs   B0 cells (paired rounds) and the B0 summary
*.test.mjs   the kit tests (node --test); testdata/ holds their fakes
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
  `<warm>` calls (not timed) and `<iters>` timed calls, each `await app.fetch(new Request(url,
  init))` with a new Request (the server makes one per request); the timed loop does not read the
  body. stderr: `b0 ns=<ns> iters=<iters> sink=<sink>`.
- The shim keeps the A-2 form (one private field `#s` with one plain record; at most 1
  private-name operation in an accessor; no closure per call). It does not parse the url and
  makes a Request's Headers at the first read (R40 F6, F1). `blob()`, `formData()`, `signal` and
  stream bodies throw `TypeError('not in the B0 shim')`. `shim-check.mjs` and the b0 check text
  show that node + shim and ep9rt + shim print what node's own classes print.

```bash
node tools/bench/http/b0-run.mjs cells --cell NAME=MODE:CMD[,ARG...] ... --cases HR1,HR2,HR3,HR4,HR5 \
  --expect-from node [--rounds 31] [--warmup-rounds 1] [--warm 5000] [--iters 20000] \
  [--run-timeout 600] --work DIR --out FILE
node tools/bench/http/b0-run.mjs summary [--meta FILE] --b0 FILE [--ratio A/B ...] [--j-cell NAME] \
  --txt FILE --json FILE
```

- cells: the `--expect-from` cell's check runs give the expected text of each case; the check
  run of every (cell, case) and every timed run must print it, else the (cell, case) is REFUSED;
  an exit code other than 0 or a run longer than `--run-timeout` s makes it FAILED (the runner
  kills only the child it started). Neither gets a number. A round runs each (cell, case) once
  in an order that turns by one each round; the warm-up rounds are dropped. JSON schema
  `ep9-httpb0/v1`. Exit 1 when a (cell, case) is REFUSED or FAILED.
- summary: per case and cell the us per call (median and its order-statistic 95% interval); per
  case the paired per-round ratios us(A) / us(B) with the PERF-NOISE verdict against 1.00 (side,
  IQR void rule, `tools/bench/lib/stats.mjs`); the per-round geomean over the cases
  (information). Default ratios: ep9rt-shim / node-jitless-shim (the same JS: T0 against
  Ignition), ep9rt-shim / node-jitless, ep9rt-shim / node, node-shim / node and
  node-jitless-shim / node-jitless (the cost of the shim against node's classes). `summary.json`
  holds `j_us`: the ep9rt-shim median per case (the CP-0 input j). Every number is "provisional
  (no gate host)".
- The cells of the read: `node=native:$NODE`, `node-jitless=native:$NODE,--jitless`,
  `node-shim=shim:$NODE`, `node-jitless-shim=shim:$NODE,--jitless`, `ep9rt-shim=shim:$EP9RT`
  (node 24.22.1; ep9rt release, default features, T0). The read runs only as a VM job after its
  prereg row (HTTP-B0-PREREG); never on the Mac or in CI.
- `bash scripts/http-bench-check.sh b0 <ep9rt path | none>` is the check run of the VM queue:
  the kit tests, the shim check, the b0 check text of each case and a tiny cells run
  ("CHECK RUN, NOT A READ").
