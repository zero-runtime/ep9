# SCOUT 3: the HTTP server and the benchmark method (MVP-2, MVP-4)

- Line read: `origin/m3/m17` = `cce026f8` (git show / git ls-tree only; no checkout). Date 2026-12-16.
- Engine clones read (read only): `E:bun` (a7733435, 2026-11-19; Bun is in Rust now), `E:node` (v26.14.0, 193c052e; llhttp 9.4.4). No Deno clone: Deno facts come from GitHub raw files and docs.rs (URLs in section 7).
- hono 5.0.3 (`mvp/hono-src/pkg/package`, `engines.node >=22.12.0`); `@hono/node-server` 2.1.13 (npm, 2026-12-15; read from the tarball in the scratchpad).
- Marks: **M** = measured or read (path:line, URL, row); **D** = derived from M; **G** = a guess.

## 0. The answer in one picture

```text
 today (cce026f8)                          recommended MVP server (design A, section 5)
 ─────────────────                         ────────────────────────────────────────────
 ep9_rt loop: POLL = ParkReactor            one JS thread (as node):
   (condvar + task list, no OS source)        tokio current_thread (plan 07:18) ─ TCP accept/read/write
 no socket, no TCP, no HTTP code              httparse 1.10.1 + own small HTTP/1.1 state machine
 no Request / Response / Headers / fetch        (keep-alive, Content-Length, chunked, pipelining, limits)
 no node:http, node:net, node:stream,         flat header slices kept in Rust (a slab, like Shared::patterns)
   node:buffer (ids only)                     ─► one turn: handler(request) in JS
 no binary links the T1 JIT (dep-guards 29)       Request: method + url eager, headers lazy (host call)
                                                  Response: string / Uint8Array / null body fast path,
                                                  one write() per response (Date line cached per second)
                                              API: Ep9.serve({ fetch, port }) and `export default { fetch }`
                                              node:http compat = later (plan 07:22 puts it in M6)
```

The server design only removes node's HTTP-stack cost. Whether ep9 beats node on hono also depends on how fast ep9 runs hono's own JS (routing, Context, Response). That number does not exist yet. **Measure it first** (step B0, section 5.3).

## 1. (a) ep9_rt IO today

| # | Fact | Mark | Where |
|---|---|---|---|
| a1 | The POLL source is `ParkReactor`: "no OS event source, only the tasks that a Waker posts" (a `Mutex` + `Condvar`). | M | `crates/ep9_rt/src/loop_/reactor.rs:71-127` |
| a2 | The plan for it: "tokio becomes the reactor at the first async I/O source (stage 4); only this file changes then." | M | `reactor.rs:1-3`; ADR H40:46 and H40-Q5 (`docs/adr/H40-runtime-host-contract.md:116`) |
| a3 | The loop has the Node phases; PENDING and CLOSE are "stage 4; none yet". `Waker::post` and `Task::Completion` are `expect(dead_code)` outside tests. | M | `loop_/mod.rs:6-23`, `:68-82`; `reactor.rs:52-62` |
| a4 | A completion carries only `Result<i64, String>`. An HTTP request carries more (method, target, headers, body), so it needs a Rust-side slab keyed by an id. | M / D | `loop_/mod.rs:61`, `:76-79` |
| a5 | Every task is one turn: `with_cx` + the 3-hook module host + the drain (nextTick, then the microtask checkpoint). One request = one turn, as node (one callback + drain). | M / D | `crates/ep9_rt/src/turn.rs:6-15` |
| a6 | No socket, TCP or HTTP code in any crate (git grep `TcpListener`, `TcpStream`, `std::net`, `mio`, `tokio`, `hyper`, `epoll`, `kqueue`: 0 hits outside comments). | M | grep at cce026f8 |
| a7 | `http`, `https`, `http2`, `net`, `stream`, `buffer` are known ids only: "a load of one fails with 'not built yet'". Built: process, path, events, os, fs (sync), module, timers, console, vm, util, url. | M | `crates/ep9_rt/src/module/builtin.rs:1-2,10,24-45`; `crates/ep9_rt/src/node/mod.rs:251-262` |
| a8 | Web globals built: TextEncoder/Decoder, URL, URLSearchParams, URLPattern, structuredClone, EventTarget. No `Request`, `Response`, `Headers`, `fetch`, `AbortController`, `ReadableStream`. | M | `crates/ep9_rt/src/web/mod.rs:1-23`; `crates/ep9_rt/README.md:39-45` |
| a9 | Stage 4 (RT-NODE-B: util, buffer, async fs, "the tokio reactor") is not done; stage 6 (join, `ep9 run`) is not done. The dev binary is `ep9rt`. | M | `crates/ep9_rt/README.md:31-38` |
| a10 | Deps of ep9_rt: 5 engine crates + `ep9_url` (path) + `oxc_resolver = "=11.24.3"`. No tokio, mio, hyper, httparse, socket2, bytes in either lock. `libc 0.2.191` and `windows-sys 0.61.2` are in both locks (via other crates). | M | `crates/ep9_rt/Cargo.toml:31-38`; `crates/ep9_rt/Cargo.lock:821,1767`; root `Cargo.lock:804,1630` |
| a11 | `#![forbid(unsafe_code)]` in `src/lib.rs:19` and `src/bin/ep9rt.rs:1`; rt-guards FORBID also bans the word `unsafe` in src and tests. So ep9_rt cannot call epoll/kqueue itself: it needs a crate with a safe API (mio or tokio). | M / D | `.github/scripts/rt-guards.mjs:26-27,504-513` |
| a12 | Plan 07 names the crates: event loop "tokio 1.54.0, one current-thread runtime per isolate thread" (M4); `node:http/https` "hyper 1.12.0 + rustls 0.23.46" (M6); fetch and streams M6. | M | `docs/plan/07-runtime.md:18,22,23` |
| a13 | Latest on crates.io (2026-12-16): tokio 1.54.2, hyper 1.13.1, mio 1.2.6, httparse 1.10.1, hyper-util 0.1.22, bytes 1.12.2. | M | crates.io API |
| a14 | The `ep9_vm` API has what a fetch bridge needs: `Cx::call`, `new_string`, `to_rust_string`, `is_promise`, `promise_state`, `promise_result`, `perform_promise_then`, `allocate_array_buffer`. | M | `crates/ep9_vm/src/abi/mod.rs:583,693,727`; `abi/jobs.rs:476,507,518,809`; `abi/typed.rs:112` |
| a15 | The JS-to-Rust boundary is costly today: in the URL loop, ep9rt is 1.48x (x64) / 1.18x (arm64) the time of node --jitless, and the parse is only 7.0% / 8.2% of the loop. So a fetch bridge must keep host calls per request few. | M / D | `docs/measurements/2026-12-15-data-pack-2.md:94-99`; decisions-log row URL-SPEED-READ-2 |
| a16 | No shipped binary links the T1 JIT: "No workspace member depends on ep9_baseline or on ep9_tier" (dep-guards check 29). The `jit` feature of ep9_rt / ep9_cli is `ep9_vm/jit` -> `ep9_platform/jit`. So hono JS on ep9 runs on the interpreter today. | M / D | `.github/scripts/dep-guards.sh:568-579`; `crates/ep9_rt/Cargo.toml:42`; `crates/ep9_cli/Cargo.toml` [features] |
| a17 | Interpreter speed now: ep9 / node --jitless time ratio 1.170 / 1.192 (V8 suite, JIT build / jitless build), JetStream 3 (34 workloads) score ratio 0.614 / 0.620. | M | data pack 2:66-77 |

### Rules that limit new deps (all must change for any network design)

| Rule | What it says | Where |
|---|---|---|
| rt-guards DEPS | only path deps to the 6 allowed crates and the exact pin `oxc_resolver = "=11.24.3"`; "no feature list, no build-, dev- or target dependencies" | `rt-guards.mjs:21-24,77-79,391-428,493-494` |
| rt-guards LOCK | each ep9_rt lock package is in the root lock (same source, checksum) or named in `lock-extra.txt`; each extra line must be in the ep9_rt lock and not the root lock | `rt-guards.mjs:13-17,432-465`; `crates/ep9_rt/lock-extra.txt:1-6` (42 lines now) |
| H40 rule A-2 | ep9_rt may depend on "the 5 engine crates and ep9_url" (DL URL-CRATE widened it once) | `rt-guards.mjs:21-24,76`; `docs/decisions-log.md:7112` |
| dep-guards 16 | checks the regress/icu4x/oxc patch tables in this workspace too | `crates/ep9_rt/Cargo.toml:67`; `dep-guards.sh:330` |
| deny.toml | licenses MIT, Apache-2.0, BSL-1.0, Unicode-3.0 (+Zlib for foldhash); tokio, mio, httparse, hyper are MIT or MIT/Apache (G for each crate's exact file) | `deny.toml` |

D: tokio needs features (`rt`, `net`, `time`, maybe `io-util`), so DEPS "no feature list" must change, plus A-2 and `lock-extra.txt`. This is an ADR change (H40), not only a script edit. The precedent is DL URL-CRATE (`decisions-log.md:7112`).

## 2. (b) How fast fetch-handler servers are built

### 2.1 What hono needs on its hot path (M, hono 5.0.3 dist)

| Step | Code | Needs |
|---|---|---|
| `app.fetch(req)` | `hono-base.js:173-175` reads `request.method` | Request.method |
| path | `utils/url.js:79-` `getPath` reads `request.url` (char scan, no URL parse unless `%`) | Request.url as a full string |
| one handler | `hono-base.js:150-160`: calls it, returns the Response **without a promise** if the handler is sync | a sync fast path pays off |
| middleware chain | `hono-base.js:161-171`: `compose` in an async IIFE: a promise | promise result path |
| `c.text('Hi')` | `context.js:154`: plain `new Response(text)` when no status/headers were set | Response(string) |
| `c.json(o)` | `context.js:157-162`: `JSON.stringify` + `#newResponse` with a plain-object header `{"Content-Type": ...}` | Response(string, {headers: object}) |
| headers | `context.js:116-145`: `new Headers()` only when 2+ headers or a set header | Headers class |
| body | `request.js:61-76`: `raw.text()`, `raw.arrayBuffer()`, `TextDecoder` | Request body mixins |
| middleware extras | `secure-headers.js:36` `crypto.getRandomValues` (nonce only); `etag/index.js:18` `crypto.subtle.digest` | avoid these in the bench |

So hono always reads `method` and `url`, but not the headers on a plain route (D). Lazy headers help; lazy url does not.

### 2.2 Design points (Bun, Deno, node)

| Point | Bun (`Bun.serve`, uWS) | Deno (`Deno.serve`) | node (`node:http`) + `@hono/node-server` |
|---|---|---|---|
| Parser | uWS `HttpParser.h` (C++): headers as `string_view`s into a fixed array of 200 (`:20-21,199`), a bloom filter for header lookups (`:205,283`), 8-byte SWAR scans (`:760-765,954-959`) (M) | own HTTP/1 crate `deno_http_h1` (httparse + memchr + tokio): "zero allocations in the steady-state request/response hot path", "single-threaded buffer ownership", "flat header representation" (M, docs.rs 0.7.0, 2026-07-23); `http_next.rs` imports it; hyper stays for HTTP/2 (M, raw file) | llhttp 9.4.4 (C) via `src/node_http_parser.cc`; all headers become JS strings at once (`lib/internal/http/common.js:77-110`) (M) |
| Request object | native `Request` points at the request context; headers made from the uWS request on first use (`src/runtime/webcore/Request.rs:296-303`), url built on first use with no fmt (`Request.rs:864-890`: "shows up in per-request profiles") (M) | `InnerRequest`: url and method cached on first use; headers read by an op per call; body null for GET/HEAD; buffered body without a stream (M, `ext/http/00_serve.ts`) | a new `IncomingMessage` (a Readable stream) per request (`common.js:97`) and a new `ServerResponse` (a Writable) (`server.js:1367`); then the adapter's lightweight Request (`@hono/node-server dist/index.mjs:610`) (M) |
| Response path | if the handler returns a Response, render at once; if a promise that is already fulfilled, "skip the extra event loop tick" (`src/runtime/server/RequestContext.rs:2836-2913`, comment at `:2863`); writes are corked (`run_corked_with_type`) (M) | `finishOrReturnNative`: string body -> `op_http_set_response_body_text`, Uint8Array -> `op_http_set_response_body_bytes`, one-header variants; a promise only if `then` is a function (M, `00_serve.ts`) | adapter keeps `[status, body, headers]` in a cache array and calls `outgoing.writeHead` + `outgoing.end(body)` (`index.mjs:678-683,935-951`); node corks headers + body (`lib/internal/http/outgoing.js:331-338`) (M) |
| Objects per request | request context from a pool (`HiveArray`, `src/runtime/server/mod.rs:817`), body slot from a pool (M) | no ReadableStream on string/bytes paths (M) | 2 stream objects + adapter objects + listeners (`res.on('finish')`, `server.js:1407`) (M); an `optimizeEmptyRequests` option skips some stream events (`server.js:1386`) (M) |
| Static fast path | `routes` with a fixed `Response`: no JS per request (`src/runtime/server/StaticRoute.rs`) (M); hono does not use it (D) | `serveFastStatic...` keys (M) | none (D) |
| Date header | cached (G for Bun) | (G) | cached line per second (`lib/internal/http.js:27-45`) (M) |
| Thread | one JS thread; IO on the same loop (G for Bun; M for node: network IO is on the event loop, not the worker pool — nodejs.org "Don't block the event loop") | one JS thread with a current-thread tokio (G) | same (M) |

Why Bun and Deno beat node on hono (D from the table): (1) native parse with no per-header JS string, (2) lazy Request headers and pooled request state, (3) a direct string/bytes Response path with one write, (4) no per-request stream objects, (5) no extra tick when the handler result is ready. `@hono/node-server` 2.x copies (2) and (3) in JS (it replaces `global.Request` / `global.Response` by default: `index.mjs:1054-1056`; README: "uses a lightweight Request/Response to improve performance"), but cannot remove (1) and (4).

## 3. (c) Public numbers (different hosts: compare only inside one row group)

| Source | Method | hono on node | hono on Bun | hono on Deno | Mark |
|---|---|---|---|---|---|
| SaltyAom bun-http-framework-benchmark README (current) | bombardier `--fasthttp -c 500 -d 10s`, 127.0.0.1, one process per server (no cluster), no warm-up, CachyOS kernel 7.0.11 x86_64; CPU not named | ping 143,860; query 119,463; body 104,461 req/s; RSS 96.9 -> 214.4 MB | 271,631; 218,318; 181,696; 33.9 -> 51.3 MB | 270,071; 195,773; 200,203; 66.6 -> 99.4 MB | M (README + `bench.ts`) |
| same table, raw servers | same | (no node raw row) | bun raw ping 233,908 | deno raw ping 236,110 | M |
| `@hono/node-server` 2.1.13 README | bombardier `-d 10s --fasthttp` (default 125 conns), `GET /`, host not named | 74,429 req/s (Express v5: 24,380) | - | - | M |
| zenn.dev article 2026-02-13 | bombardier, 125 conns, 10 s, Apple M2, node 24.12.0 | GET 71,596; POST 32,837 req/s | - | - | M |
| hono docs "Benchmarks" (old) | bombardier `--fasthttp -d 10s -c 100`, M1 Pro, Deno 1.22, hono 3.0.0 | - | - | 136,112 req/s | M |
| hono repo `benchmarks/http-server` | bombardier, Bun, main vs PR; results only in PR comments | - | - | - | M (no table) |
| hono repo `benchmarks/fetch` | in-process `app.fetch()` overhead, mitata; cases ping, query, user (json), body (POST json), mw; fresh process per variant, order reversed each round, median of round averages | - | - | - | M |

D from the SaltyAom rows (same host, same tool): one node process serves hono ping at 6.95 µs per request; Bun 3.68 µs, Deno 3.70 µs. Same hono JS, ~1.88x node. On Bun and Deno, hono adds about nothing over their raw servers (hono ping ≥ raw ping), so the HTTP stack, not hono, is most of node's 6.95 µs (D; the split itself is G).

## 4. (d) A fair benchmark method for ep9 vs node

### 4.1 Host and pinning

| Item | Proposal | Why / mark |
|---|---|---|
| Host | `ep9-x64` (Standard_F32alds_v7, 32 Zen 5 cores, no SMT); repeat on `ep9-arm64` (16 Cobalt 100 cores) | M: `infra/azure/README.md:20-21`. Hyper-V hides governor and turbo, so wall numbers are "provisional" (`README.md:72`) |
| Network | loopback on one VM (client and server on the same box, other cores). Cross-VM is a later check only (the 2 VMs differ in arch) | hono, SaltyAom and the zenn run all use localhost (M) |
| Server CPU | gate row: each server in a 1-core cpuset (`taskset -c 2`), so V8's helper threads (GC, compile) and any ep9 thread share the same 1 core: equal CPU. Report row: a 4-core cpuset (`taskset -c 2-5`), so node's helper threads run free | node runs network IO and JS on one thread (M, nodejs.org); the 2 rows stop "you starved V8" and "you gave ep9 extra threads" claims (D) |
| Client CPU | `taskset -c 8-15` (8 cores); core 0-1 left for the OS | G (layout) |
| Client headroom check | once per host: the client against a trivial native server (e.g. a Rust hello server) on the same 1 core must reach ≥ 2x the best server number below | the tool must never be the limit (D) |
| Versions | node 24.22.1 (on both VMs: `infra/azure/bootstrap.sh:20`), `NODE_ENV=production`, default flags; hono 5.0.3; `@hono/node-server` 2.1.13 default options; ep9 default build (JIT on) and jitless build | M |

### 4.2 Load tool

| Tool | On the VMs? | Pin | Notes | Mark |
|---|---|---|---|---|
| oha 1.17.0 (Rust, tokio) | no (not in `bootstrap.sh:47-49`); `cargo install --locked oha@1.17.0` (Rust 1.99.1 and cmake are there) | exact | `--no-tui --output-format json`, `-z`, `-c`; faster mode with `--no-tui` and no `-q`; not in Ubuntu 24.04 apt | M (crates.io; oha README; packages.ubuntu.com) |
| wrk 4.1.0 (C, epoll) | no; `apt install wrk` = 4.1.0-4build2 (universe, amd64 + arm64) | by the Ubuntu build | lowest client cost (G); `--latency` percentiles; JSON only via a Lua `done()` script | M (packages.ubuntu.com) |
| bombardier 2.0.2 (Go, fasthttp) | no; Ubuntu's `bombardier` package is a game ("The GNU Bombing utility"); use the GitHub release binary + sha256 | exact | the tool of every public hono number above | M (GitHub releases; packages.ubuntu.com) |

Proposal (D): **oha 1.17.0 as the gate tool** (exact pin with the toolchain the VMs already have, JSON out, percentiles). Run **bombardier 2.0.2 `--fasthttp -c 500`** once per host on R1, R3 and R4, to place our node number next to the SaltyAom rows. If the headroom check fails for oha, switch the gate tool to wrk (same rows).

### 4.3 Protocol

```text
 per host, per route R, per round r = 1..5 (order ABAB..., reversed each round; A = node, B = ep9):
   start the server fresh in its cpuset ─► poll GET /health until 200
   check: each route's status, body bytes and Content-Type equal across servers (curl -si)
   warm-up: oha -c 100 -z 10s  (discarded; lets V8 tier up, fills ep9 caches)
   measure: oha -c 100 -z 15s --no-tui --output-format json   (keep-alive on, no pipelining)
   read: /proc/<pid>/status VmHWM and VmRSS, /proc/<pid>/stat utime+stime (server CPU s)
   stop the server
 extra point: c = 500 (the SaltyAom setting), same steps, 3 rounds
 once per host: an A/A run (node vs node) ─► the noise band
```

- Keep-alive on (HTTP/1.1 default). No pipelining (none of the 3 tools pipelines by default; TechEmpower-style pipelining is not what hono users see) (D).
- Header parity: node also sends `Connection: keep-alive` and `Keep-Alive: timeout=5` (G for the exact set on 24.22.1). ep9 sends `Content-Type`, `Content-Length`, `Date`. Note the bytes per response in the report.

### 4.4 Routes (one app file for both; only the serve line differs)

| Id | Route | Handler | Matches |
|---|---|---|---|
| R1 | `GET /` | `c.text('Hi')` | SaltyAom "ping"; hono `benchmarks/fetch` "ping" |
| R2 | `GET /json` | `c.json({ message: 'Hello, World!' })` | TechEmpower JSON; hono "user" |
| R3 | `GET /id/:id?name=bun` | `c.text(\`${c.req.param('id')} ${c.req.query('name')}\`)` + one set header | SaltyAom and hono "query" |
| R4 | `POST /json` body `{"hello":"world"}` | `c.json(await c.req.json())` | SaltyAom and hono "body" |
| R5 | `GET /mw/user/:id` | 3 small `use` middlewares (`await next()`, set a header) + `cors()` + `secureHeaders()` (no nonce) -> `c.json({ id })` | "middleware chain" of MVP-2 |

- Register about 20 more routes (the hono router bench set) so the router is not trivial (D).
- Avoid `etag` (needs `crypto.subtle`) and `logger` (console IO) in R5 (M: `etag/index.js:18`).
- node side: `serve({ fetch: app.fetch, port })` from `@hono/node-server`; ep9 side: `Ep9.serve({ fetch: app.fetch, port })` or `export default app`.

### 4.5 What to report and the MVP-4 rule

| Report | Per server, per route |
|---|---|
| req/s | median of 5 rounds, with min and max |
| latency | p50 and p99 of the median round |
| memory | VmHWM (peak RSS) and VmRSS at the end |
| CPU | server CPU seconds per 1,000 requests |
| errors | non-2xx and socket errors (must be 0) |

Proposed MVP-4 rule (D): on each of R1-R5, in both cpuset rows, ep9 (default build) median req/s > node median req/s by more than the A/A band. ep9 jitless and `node --jitless` go in the table as information (they tie MVP-4 to MVP-1).

## 5. (e) Three server designs

### 5.1 Cost and risk (cost = agent weeks, G)

| | A. Native Rust HTTP/1.1 server -> JS fetch handler | B. node:http compat | C. Full Bun.serve-like API |
|---|---|---|---|
| What runs per request | Rust parse + write; JS: Request (thin), hono, Response | Rust/llhttp parse; JS: IncomingMessage, ServerResponse, streams, then `@hono/node-server` builds Request/Response | as A, plus routes, static responses, upgrade |
| New pieces | (1) real reactor in `reactor.rs` (tokio current_thread or mio); (2) HTTP/1.1 layer: httparse + own state machine, or hyper 1.x; (3) `Headers`, `Request`, `Response` (+ `text/json/arrayBuffer`) as `lib/*.js` on host functions, request data in a Rust slab (the `url_pattern.rs` pattern, `web/mod.rs:20-23`); (4) `Ep9.serve` + `export default { fetch }`; (5) the bench kit | everything in A's (1) and (3) (the adapter extends `global.Request` and reads `global.Response`: `index.mjs:203-204,647`), plus `node:net`, `node:stream`, `node:buffer` (stage 4, not built), `node:http` (node's JS is 6,043 lines in `lib/internal/http/*.js`, M wc), and an llhttp equivalent (C: `forbid(unsafe_code)` blocks FFI inside ep9_rt) | A + `routes` table, static `Response` routes, WebSocket upgrade, `server.reload/stop`, maybe `reusePort` workers, TLS |
| Cost (G) | reactor 1-2; HTTP/1.1 2-3 (httparse + fuzz) or ~1 (hyper glue); web classes 2-3; API + bench 1. Total 6-9 | 12-20 | A + 4-8 |
| Speed risk | low on the server side: Deno's tokio + own h1 + one JS thread reaches 270k hono ping (M, SaltyAom). The JS part is the open risk (5.3) | high: ep9 runs node's per-request stream JS on an interpreter (a16, a17) that is slower than V8's JIT; node's 6.95 µs already is mostly this stack (section 3, D) | as A; static routes do not help hono (D) |
| Correctness risk | own framing code: request smuggling (CL vs TE, chunked). Mitigate: httparse for the header block, port llhttp/node test vectors, a cargo-fuzz target, limits (header size, count, body) | node's semantics are large (events order, backpressure, `close`/`finish`) | API surface and Bun-compat bugs |
| Plan / rules | needs an H40 A-2 + rt-guards DEPS/LOCK change (tokio with features, httparse); tokio is plan-named (07:18) | same deps + more; plan puts node:http in M6 (07:22) | same as A; API is a product call |
| Owner MVP fit | "Not necessary to have all kinds of Node ports; be able to run hono": yes | gives Node ports the owner said are not needed | more than the MVP needs |

### 5.2 Recommendation

**Design A, with a small C-shaped API.**

1. Reactor: tokio current_thread on the JS thread (plan 07:18; H40-Q5 already reads it so). All socket IO on the JS thread, so the 1-core cpuset row stays fair (D). mio-only is the fallback if tokio's per-event cost shows in a profile (G).
2. HTTP/1.1: httparse 1.10.1 (0 deps) + an own small state machine: keep-alive, Content-Length and chunked request bodies, pipelining in one buffer, `Connection: close`, 400/413/431, a Date line cached per second, one `write` per response (or per batch of pipelined responses). This is Deno's 2026 direction (`deno_http_h1`) and maps flat header slices straight to lazy JS headers. hyper 1.x (plan 07:22 pin 1.12.0; now 1.13.1) is the fallback if the fuzz or conformance bar is not met by a set date; Deno's older hyper-based serve also beat node by ~2x (search result row "hono deno 141,552 vs node 42,699", same table, older run: G for the exact setup).
3. Bridge: one host call delivers (method, url, a request id) into JS; `Request.headers` and the body are lazy host calls on the id; the handler result is checked in Rust: a `Response` with a string / Uint8Array / null body and a plain-object or `Headers` header set goes out in one host call; a promise that is already fulfilled after the drain is sent in the same turn (`promise_state`, `abi/jobs.rs:507`; Bun's trick at `RequestContext.rs:2863`); else `then` callbacks.
4. API: `Ep9.serve({ fetch, port, hostname })` returning `{ port, stop() }`, and `export default { fetch }` / `export default app` auto-serve (Bun and Deno style; hono apps already export `fetch`). node:http stays in M6 as planned.

### 5.3 Order of work (each step has a measured exit, G for durations)

```text
 B0  in-process: hono benchmarks/fetch cases on node, node --jitless, ep9 (default, jitless)
     ─► µs per app.fetch for R1-R5. Needs Request/Response/Headers in JS first (a JS shim is enough).
     Decides if MVP-4 is reachable: ep9's JS µs + ~1.5-2 µs native server (G) must be < node's 6.95 µs (D, SaltyAom host)
 S1  reactor (tokio current_thread) + TCP echo test; the dep/ADR change
 S2  HTTP/1.1 layer + fuzz target + test vectors
 S3  Request/Response/Headers bridge with the fast paths above
 S4  Ep9.serve + export default; hono R1-R5 pass byte-equal checks
 S5  the bench kit of section 4 on ep9-x64 and ep9-arm64
```

D/G budget view: node hono ping = 6.95 µs per request (D). If ep9's native server costs ~1.5-2 µs (G: Deno raw at 4.2 µs includes a V8 call), ep9's JS part (Request + hono + Response) must stay under ~5 µs. On V8's JIT that part is small (D: hono on Bun/Deno is no slower than their raw servers), but ep9 runs it on an interpreter (a16) at about node --jitless speed (a17). So B0 is the deciding number, and the T1 JIT (or AOT) on hono's dispatch code may be needed for MVP-4 (G).

## 6. Gaps

- No measured ep9 number for hono `app.fetch` (B0). Everything about MVP-4 reachability is D/G until then.
- No node raw `node:http` and no node + hono number on our VMs; public numbers are on other hosts (SaltyAom CPU not named).
- ep9_rt per-turn cost (`with_cx` + module host + drain) is not measured.
- Whether ep9 runs hono 5.0.3 today (RegExpRouter regexes, private fields, `??=`, etc.) was not checked here (MVP-2 scout).
- Deno facts are from GitHub `main` raw files and docs.rs, not a pinned clone; whether `deno_http_h1` is the default `Deno.serve` HTTP/1 path is read from imports only (`use deno_http_h1 as h1;` in `ext/http/http_next.rs`), not from a run.
- Bun's Date-header cache and Bun's thread model are G (not read).
- oha vs wrk client cost on the VMs is not measured (the headroom check covers it).
- The node 26.14 clone differs from the 24.22.1 comparator; node's http code lines above are from 26.14 (G that 24.22 is the same in these spots).
- The dep change (tokio with features, httparse) under H40 A-2 is an ADR decision, not a scout call.
- Cross-VM (client on the other VM) network numbers are not known.

## 7. Sources (URLs)

- SaltyAom table: https://github.com/SaltyAom/bun-http-framework-benchmark/blob/main/README.md ; method: https://raw.githubusercontent.com/SaltyAom/bun-http-framework-benchmark/main/bench.ts
- hono docs: https://hono.dev/docs/concepts/benchmarks ; repo benches: https://github.com/honojs/hono/tree/main/benchmarks/http-server , https://github.com/honojs/hono/tree/main/benchmarks/fetch , https://raw.githubusercontent.com/honojs/hono/main/benchmarks/fetch/bench.mts
- `@hono/node-server` 2.1.13: npm tarball README and `dist/index.mjs`
- zenn adapter run: https://zenn.dev/chot/articles/hono-node-the-fastest-adapter
- Deno: https://raw.githubusercontent.com/denoland/deno/main/ext/http/00_serve.ts , https://raw.githubusercontent.com/denoland/deno/main/ext/http/http_next.rs , https://raw.githubusercontent.com/denoland/deno/main/ext/http/Cargo.toml , https://docs.rs/crate/deno_http_h1/0.7.0
- node threads: https://nodejs.org/en/learn/asynchronous-work/dont-block-the-event-loop
- tools: https://raw.githubusercontent.com/hatoo/oha/master/README.md , https://crates.io/crates/oha , https://packages.ubuntu.com/noble/wrk , https://packages.ubuntu.com/noble/bombardier , https://github.com/codesenberg/bombardier/releases
- crates: crates.io API for tokio, hyper, mio, httparse, hyper-util, bytes (read 2026-12-16)
