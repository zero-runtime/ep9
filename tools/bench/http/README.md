# http

The HTTP bench kit of the MVP lane (R40 items W4-0 and W4-1): one hono app, the pins, the
in-process cost of one request (B0) and the server rounds (N0). Plain files: no cargo member
(the hello server below has its own workspace), not in CI; the VM jobs run the tests first.

```text
app.mjs      the one hono 5.0.3 app: /health, 20 routes for the router, HR1-HR5 (R40 3.7)
cases.mjs    the 5 cases: method, path, body and content type of each request
pins.txt     oha 1.17.0 release binaries (sha256 per platform); the node version (doc only)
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
