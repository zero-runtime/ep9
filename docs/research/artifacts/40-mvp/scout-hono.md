# SCOUT 2: hono readiness

Line: `origin/m3/m17` = `cce026f8` (2026-12-16 14:34 +0800). Read with `git show` / `git ls-tree` only. No build, no run.
Tags: **M** = measured or read, **D** = derived from M facts, **G** = guess.
"hono file:line" = a file under `hono-src/pkg/package/dist/` (hono 5.0.3, npm tarball). "ep9 file:line" = a file under `crates/ep9_rt/src/` at `cce026f8` unless named otherwise.

## 0. Short answer

```
 hono core on the request path needs:  Request, Response, Headers (+ a body object that
                                       Response accepts back), Promise/async, RegExp, JSON
 ep9_rt has today:                     URL, URLSearchParams, TextEncoder/Decoder, timers,
                                       queueMicrotask, console, process, EventTarget/Event,
                                       structuredClone, ESM + node_modules + exports
 ep9_rt does NOT have:                 Request, Response, Headers, any stream, fetch, Blob,
                                       FormData, crypto, atob/btoa, performance, Buffer,
                                       AbortController, `global`, node:http/stream/net,
                                       an I/O reactor, any socket, `ep9 run`
 and the runtime binary (ep9rt) runs   T0 only: no JIT tier hooks (MVP-3/MVP-4 blocker)

 MVP-2 (hono runs) + MVP-4 (HTTP req/s)
   Path A  native server (Bun/Deno style)   Headers+Request+Response+body handle
           ep9 serves app.fetch             + reactor + HTTP/1.1 server + `ep9 run` w/ JIT
                                            about 6-10 agent-weeks (G)
   Path B  run @hono/node-server on ep9     Path A web part + full streams + Buffer
                                            + node:stream + node:http (+http2 stub)
                                            = the M6 runtime scope: months (G)
```

- M: no work item on the line names hono, `node:http`, a server or a req/s bench (also found by SCOUT 1: `mvp/scout-road.md:100`).
- D: Path A is the short road. Whether ep9 may use its own server (not `@hono/node-server`) in the MVP-4 race is an **owner call** (section 7).

## 1. Inputs

| What | Value | Tag |
|---|---|---|
| hono latest | `npm info hono version` = 5.0.3; `time.modified` 2026-12-14; tarball shasum `c183433da209283375eebd0e351c081f4473466e` | M |
| hono 5 release dates | 5.0.0 on 2026-12-08; last 4.x = 4.13.27 (2026-12-14) (`npm info hono time`) | M |
| hono 5.0.3 format | `"type": "module"`, ESM only, no CJS build; exports `"."` -> `./dist/index.js` (conditions `types`, `default`) (`package.json`) | M |
| hono core closure | `dist/index.js` imports 24 files, 1,513 lines, 49,449 bytes (my import walk; scratch script `apis.js`) | M |
| @hono/node-server latest | 2.1.13; peer `hono ^4 \|\| ^5.0.0-0`; engines node >= 20 (`npm info`) | M |
| Research hono pin | `third_party/hint-hono.commit` = `5ca49b07` (2026-10-17, hono source, `docs/research/artifacts/sound-regions/README.md:54`) | M |
| Which hono version 5ca49b07 is | between 5.0.0-rc.1 (10-10) and 4.13.14 (10-25) by date; branch not read | G |
| Tarballs | `mvp/hono-src/hono-5.0.3.tgz` -> `pkg/`; `mvp/hono-src/node-server/` -> `pkg/` (read only) | M |

## 2. (a) What hono needs from a runtime

### 2.1 The request path of `app.fetch(request)` (hono 5.0.3 core)

```
 server ─► app.fetch(req, env, ctx)                        hono-base.js:173-175
   #dispatch: req.method                                   hono-base.js:174
     HEAD? ─► new Response(null, await GET dispatch)       hono-base.js:140
     getPath(req): req.url, charCodeAt/indexOf/slice       url.js:79-100   (new URL only for a
                                                           bad %-escape: url.js:91-95)
     router.match(method, path)                            1st call builds the matcher:
                                                           smart-router/router.js:18-41
       RegExpRouter: static map, else path.match(bigRe)    reg-exp-router/matcher.js:4-17
     new Context(req, {...})  (private fields)             context.js:12-39
     1 handler  ─► call it; Promise? .then/.catch          hono-base.js:151-161
     n handlers ─► compose: async dispatch, await next(),  compose.js:3-35
                   Promise.prototype.finally               compose.js:20
   handler:
     c.req.param / query / header                          request.js:19-52 (decodeURIComponent,
                                                           string scans, raw.headers.get/forEach)
     c.text(s)  ─► new Response(s)  (no header/status)     context.js:152-156
                ─► else #newResponse: new Headers(...),    context.js:116-145
                   new Response(data, {status, headers})
     c.json(o)  ─► JSON.stringify ─► #newResponse with     context.js:157-163
                   {"Content-Type": "application/json"}
   middleware that reads c.res before the handler (cors does: cors/index.js:36):
     c.res getter ─► new Response(null, {headers: new Headers()})   context.js:52-54
     c.res = handlerRes ─► new Response(handlerRes.body, handlerRes) context.js:55-69
                       ─► headers.entries(), getSetCookie(), set/append/delete
   error ─► console.error; err.getResponse(): new Response(res.body, ...) hono-base.js:10-17,
                                                                         http-exception.js:10-16
```

- D: per request the core makes 1 Context, 1+ Response, 0-2 Headers, and touches `Response.body` whenever a middleware reads `c.res` early or sets a header after the reply (`context.js:57`, `:89`). So the body object must go back into `new Response(body, init)`. A full WHATWG ReadableStream is not needed for that; an opaque body handle is enough until the stream helpers are used.
- M: core reads `req.method`, `req.url`, `req.headers` (`get`, `forEach`), and on body routes `req.text()`, `req.arrayBuffer()`, `req.blob()`, `req.formData()`, `req.bodyUsed`, `req.clone()` (`request.js:56-121`).
- M: `Response` is built from: `null`, a string, an `ArrayBuffer` (`request.js:64`), another response's `.body`; init = `{status, headers}` or a Response object (`context.js:57`, `:89`); read back: `status`, `headers`, `body`, `bodyUsed` (`context.js:52-145`, `hono-base.js:13`).
- M: `Headers` use: constructor from nothing, a Headers, a record or a Response's headers; `get`, `set`, `append`, `delete`, `entries`, iterator, `forEach`, `getSetCookie` (`context.js:53-137`, `request.js:45-52`).
- M: `crypto.subtle` and `File` sit in core files but only off the request path: `utils/crypto.js:20-32` (used by `timingSafeEqual`, `utils/buffer.js:24`), `utils/body.js:54` (`instanceof File` with `parseBody({dot:true})`).
- M: `URL` sits in core only on the bad `%`-escape branch (`url.js:91-95`). Query parsing is plain string code (`url.js:114-166`), not `URLSearchParams`. SCOUT 1's line "hono calls `new URL` per request (G)" (`scout-road.md:43`) does not hold for core (D). @hono/node-server on node also skips `new URL` on the plain path (regex check, `node-server dist/index.mjs:179-195`) (M).

### 2.2 JS language features hono core uses

| Feature | hono file:line | ep9 engine | Tag |
|---|---|---|---|
| class fields, private fields and methods, `#x` on another instance | hono-base.js:19-33, 71-139; reg-exp-router/node.js:18-89 | test262 jit expectations list no failure in these areas except decorators and `accessor` (`expectations/test262.x86_64-unknown-linux-gnu.jit.txt`: 490 failing paths in all) | M |
| `??=`, `\|\|=`, `?.`, `??` | context.js:41, 53, 90 | 1 known failure, annexB `emulates-undefined` only | M |
| `new Error(msg, {cause})` | compose.js:2; http-exception.js:6 | no `cause` path in the failure list | M |
| `Array.prototype.flat`, `.at`, `Object.hasOwn`, `Object.fromEntries`, `Symbol.for` | hono-base.js:47; url.js:103,107; trie-router/node.js:103; context.js:114; constants.js | no path in the failure list | M |
| RegExp: lookahead, nested negative lookahead, `[^]`, flags `gs`, empty capture `$()` trick, `match().indexOf("",1)` | request.js:6; reg-exp-router/trie.js:34, 59-69; reg-exp-router/node.js:3-8; matcher.js:10-12 | test262 passes; speed of a large alternation RegExp on ep9 not read | M / G |
| async functions, Promise.all, `.finally`, top-level await (drivers) | compose.js; utils/html.js:17 | yes; TLA works in a module entry (`crates/ep9_rt/README.md:58-59`) | M |

- D: the engine is not the blocker for running hono; the host APIs are.

### 2.3 Optional middleware and helpers (not on the core path)

Per export entry, the import closure and the Web APIs it names (scratch script `apis.js`, M). Only rows that add an API beyond core are listed.

| hono export | Adds (beyond Request/Response/Headers) |
|---|---|
| `hono/cors`, `pretty-json`, `body-limit`, `ip-restriction`, `powered-by`, `http-exception` | nothing |
| `hono/logger` | `Date.now`, `console.log`, probes `globalThis.process`/`Deno` (`utils/color.js:2-6`) |
| `hono/timing` | `performance.now` |
| `hono/timeout` | `setTimeout`, `clearTimeout` |
| `hono/request-id` | `crypto.randomUUID` |
| `hono/secure-headers` | `crypto.getRandomValues`, `atob`/`btoa` |
| `hono/basic-auth`, `bearer-auth` | `crypto.subtle.digest`, `atob`/`btoa`, TextEncoder/Decoder |
| `hono/etag` | `crypto.subtle.digest` |
| `hono/cookie` (signed) | `crypto.subtle` (HMAC), `atob`/`btoa`, `Date.now` |
| `hono/jwt`, `hono/jwk` | `crypto.subtle` (sign/verify), `fetch` (JWKS), `atob`/`btoa` |
| `hono/csrf`, `trailing-slash`, `mount`, `route` | `URL` |
| `hono/method-override` | `URL`, `URLSearchParams`, `FormData` path |
| `hono/validator` (form) | `FormData`, `File` |
| `hono/compress` | `CompressionStream`, `ReadableStream.pipeThrough` |
| `hono/streaming` (stream, SSE) | `ReadableStream`, `TransformStream` |
| `hono/jsx`, `jsx-renderer`, `jsx/streaming` | `ReadableStream`, `AsyncLocalStorage` (via `node:async_hooks`), `setTimeout` |
| `hono/context-storage` | `AsyncLocalStorage` (`import from "node:async_hooks"`) |
| `hono/cache`, `language` | `caches` (Cache API) |
| `hono/proxy`, `hono/client`, `ssg` | `fetch`; client also `WebSocket` |
| `hono/adapter` | `navigator.userAgent` probe; `process.release.name === "node"` -> key `node` (`helper/adapter/index.js:25-34`) |

### 2.4 What @hono/node-server 2.1.13 needs (the node side of MVP-4; also Path B)

- M: top-level imports `node:http` (`STATUS_CODES`, `ServerResponse`, `createServer`), `node:http2` (`Http2ServerRequest`, `constants`), `node:stream` (`Readable`), `hono/ws` (`dist/index.mjs:1-5`).
- M: it replaces the globals `Request` and `Response` with its own lightweight classes through `global` (`dist/index.mjs:203`, `:647`, `:1054-1057`), uses `Buffer` (9 uses), `AbortController` (3), `ReadableStream` (5), `Symbol.hasInstance`, `#field in obj`, and `class extends Event` at module load (`:1114`).
- M: its fast path is lazy: a plain object with getters (`requestPrototype`, `:489-547`) builds a real `Request` only when a body, `signal` or `clone` is used; a `Response` with a string or null body is written from a cache with no stream (`:647-700`, `:897`, `:935`, `:1085-1088`).
- D: so the node comparator in MVP-4 already avoids most undici cost on simple routes. ep9 must do the same (a lazy Request made in Rust, and a Response whose string/bytes body the server reads with no stream) to be faster.

## 3. (b) What ep9_rt has today (`cce026f8`)

### 3.1 Globals

| Global | State | ep9 file:line | Tag |
|---|---|---|---|
| setTimeout, clearTimeout, setInterval, clearInterval, setImmediate, clearImmediate, queueMicrotask | done | globals.rs:27-48, 198-212 | M |
| TextEncoder, TextDecoder (UTF-8, UTF-16LE/BE) | done | web/mod.rs:57-71; web/encoding.rs, web/codec.rs, web/lib/encoding.js | M |
| URL, URLSearchParams (ada-url port `crates/ep9_url`) | done | web/mod.rs:72; web/url.rs; web/lib/url.js (2,327 lines) | M |
| URLPattern | done | web/mod.rs:73; web/url_pattern.rs | M |
| process (lazy accessor), `process.release.name = "node"` | done | node/mod.rs:448-461; node/lib/process.js:82 | M |
| console (lazy) | done | node/mod.rs:464-477 | M |
| EventTarget, Event, CustomEvent, MessageEvent (lazy) | done | node/mod.rs:445-446; node/event_target.rs:1-27 | M |
| structuredClone, DOMException (lazy) | done | node/mod.rs:478; clone/mod.rs:1-12 | M |
| Error.captureStackTrace / prepareStackTrace | done | node/mod.rs:462-463 | M |
| Request, Response, Headers, fetch, AbortController, Blob, FormData, File, atob, btoa, crypto, performance, navigator, CompressionStream, Buffer | **none** (0 word hits in `crates/ep9_rt/src`; "ep9 has no node:crypto" node/lib/comparisons.js:2; AbortSignal only planned: node/event_target.rs:25; Buffer is stage 4: node/fs.rs:5) | - | M |
| ReadableStream / any WHATWG stream | **none** (1 hit: an error text in node/lib/util.js:844) | - | M |
| `global` (node's alias of globalThis) | **none** (no `"global"` define in `crates/ep9_rt/src`) | - | M |

### 3.2 node:* modules

- M: bodies exist for `node:events`, `process`, `path` (+posix, win32), `os`, `fs` (sync subset), `module`, `util`, `util/types`, `sys`, `console`, `vm`, `url`, `timers` (node/mod.rs:374-418).
- M: every other id is known (`module/builtin.rs:6-61`, incl. `http`, `http2`, `stream`, `buffer`, `crypto`, `async_hooks`, `net`) but a load throws `ERR_UNKNOWN_BUILTIN_MODULE` "ep9_rt has no body ... yet" (node/mod.rs:419-428). Test: `node:http` "has none yet" (module/tests.rs:245-250).
- M: plan puts `stream`, `http/https` (hyper 1.12.0 + rustls 0.23.46), `net`, `crypto` subset, `zlib`, fetch and streams in M6; `buffer` and AbortController in M4 (`docs/plan/07-runtime.md:22-23`).

### 3.3 ESM and package resolution

- M: `oxc_resolver` 11.24.3 (`crates/ep9_rt/Cargo.toml`), `node_modules` walk, `exports`, `imports`, self-name, conditions `node`+`import` for `import` (`fully_specified: true`) and `node`+`require` for `require` (module/resolve.rs:6-19, 80-109).
- M: format by `.mjs`/`.cjs`/`.json` and the nearest `package.json` `type` (module/package.rs:18-33); syntax detection for untyped `.js`; CJS facade for `import` of CJS (module/mod.rs:5-18).
- D: `import { Hono } from "hono"` resolves to `node_modules/hono/dist/index.js` as ESM (`type: module`; exports `default` matches; all internal imports have `.js`). Not run (no build allowed), so "works" is D, not M.

### 3.4 Event loop and I/O

- M: Node phases in own Rust code; POLL uses `ParkReactor` (a task list + condvar); "tokio becomes the reactor at the first async I/O source (stage 4)" (loop_/reactor.rs:1-3); PENDING and CLOSE phases are "stage 4; none yet" (loop_/mod.rs:12, 17).
- M: no socket code in any crate (no `TcpListener`/`TcpStream`/`tokio` in `crates/`; the `hyper` hits are `hyperbolic` in math).

### 3.5 `ep9 run` and the JIT in the runtime

- M: `ep9 run` does **not** exist. `ep9_cli` does not depend on `ep9_rt`; the root `Cargo.toml:15` lists `crates/ep9_rt` in `exclude`; "The ep9 binary does not link this crate before the join (stage 6)" (lib.rs:9-10; bin/ep9rt.rs:2-3). Stages 4 (buffer, async fs, tokio), 5 (VM hooks HH-1..HH-9) and 6 (join, `ep9 run`) are open (`crates/ep9_rt/README.md:36-38`; `docs/research/artifacts/roadmap-r37/m4-exit-state.md:14`).
- M: only `ep9rt` runs the runtime. Its `RuntimeOptions.exec = ExecOptions::default()` (options.rs:38) -> `build_default()` -> `jit()` = `..jitless()` with `tier: TierSeat::NONE` (`crates/ep9_vm/src/exec.rs:142`, `:225-228`). The T1 hooks come only from `ep9_tier::exec_options`, which `ep9_rt` cannot depend on (`docs/plan/notes/t1-s4-design.md:429`, row O-8: "ep9rt ... stays T0 unless H40 gives the edge, or `ep9 run` is the one runtime entry").
- D: today hono on ep9 could only run in T0 (interpreter). MVP-3 ("JIT on in the MVP build") and MVP-4 need the S6 join or an `ep9_tier` edge first.

## 4. (c) The hono drivers of `docs/research/artifacts/sound-regions`

| Driver | What it runs | ep9 file |
|---|---|---|
| `hot/drivers/hono/fetch.ts` | `new Hono({router: new RegExpRouter()})`; routes `/`, `/id/:id` (param + query + `c.header`), `/user` (`c.json`), `/mw/*` middleware + `/mw/hello`; 4 prebuilt `new Request(...)`; loop `await app.fetch(r)` for `argv[2]` ms (default 1500); `performance.now()` timer; top-level await | lines 1-24 |
| `hot/drivers/hono/routers.ts` | 12 routes (static, params, `/static/*`) into RegExpRouter, TrieRouter, PatternRouter; 7 lookups from hono's own `benchmarks/routers`; `r.match(method, path)` loop, ms/3 each | lines 1-27 |

- M: both import hono **TS source** at the pin (`$EP9_RESEARCH_REPOS/hono/src/...`); they were bundled to one `.mjs` (bundle command not saved) and run on **node 24.22.0** with `--cpu-prof`, plus a second `-noinl` profile (README:51, 65-66). They never ran on ep9.
- M: results are CPU profile shares, not req/s. The printed request counts were not kept (README:72: profiles not copied; no `hono fetch` line in `results/`).

| Result (node 24.22.0) | hono-fetch | hono-fetch-noinl | hono-routers | Source |
|---|---|---|---|---|
| samples (~318 us) | 4,797 | 4,839 | 4,780 | `results/hot/res/hono-*.json` `samples` |
| `node-internal` (frames with a `node:` URL: hotmap.py:251-252) | **64.7%** | **73.3%** | 8.4% | `breakdown_pct` |
| hono JS outside qualifying regions (`not-Q`) | 20.1% | 13.8% | 69.7% | `breakdown_pct` |
| GC | 3.3% | 3.1% | 6.0% | `breakdown_pct` |
| top inclusive | `fetch` 82.7%, `text` 45.9%, `Context.#newResponse` 37.2%, `createResponseInstance` (= `new Response`) 35.2%, `json` 20.3%, `compose dispatch` 16.0%, `getPath` 2.8%, RegExpRouter match 2.4% | - | PatternRouter.match 30.6%, RegExpRouter matcher 17.0%, TrieRouter Node.search 15.3%, splitPath 6.2% (self) | `top_inclusive`, `top_self_plus_builtins` |

- D: on node, about 2/3 of in-process `app.fetch` time is node's own JS for Request/Response/Headers (undici), and `new Response` alone is about 1/3. hono's own JS is about 1/5. So for MVP-4 the speed of ep9's native Response/Headers and the server path matters more than JIT quality of hono's code.
- D: on ep9 today, `fetch.ts` fails at `new Request` (no global) and `routers.ts` fails at `performance.now()` (no global); both also need the TS -> JS bundle step.
- M: no tracked bench set has hono speed: `expectations/jitless-set.txt` is Octane + v8-v7; hono is only in `expectations/hint-set.txt` (type-hint precision).

## 5. The table: API -> needed by hono core? -> ep9 state -> work size

Size = agent work for one impl agent (G): **S** <= 2 days, **M** 3-7 days, **L** 2-4 weeks, **XL** > 1 month. Size refs (M): undici in the node clone (v26.14.0) `headers.js` 722, `request.js` 1,117, `response.js` 638, `body.js` 583, `webidl/index.js` 992 lines; node `lib/internal/webstreams/*.js` 9,083; node http+net+streams JS 11,388; `abort_controller.js` 720; `blob.js` 708 + `file.js` 152; `buffer.js` 1,587 + `internal/buffer.js` 1,155. ep9's URL JS port is 2,327 lines + 680 Rust (M).

| API | hono core? | Users outside core | ep9 state (file:line) | Size (G) |
|---|---|---|---|---|
| **Headers** | **yes**: every reply, `c.header`, `req.header` | all | none | **M** |
| **Response** (ctor, status, headers, body, bodyUsed, text/json/arrayBuffer/blob/formData, content-type defaults) | **yes**: every reply (`context.js:11,154`) | all | none | **M** (native, lazy) to L (spec-full) |
| **Request** (method, url, headers, body readers, bodyUsed, clone, ctor for `app.request`) | **yes**: the input of `app.fetch` | all | none | **M** (lazy, made by the server) to L |
| **body handle** that `new Response(res.body, res)` accepts | **yes** when a middleware reads `c.res` early (cors) (`context.js:57,89`) | - | none | **S** (opaque) |
| ReadableStream (full), TransformStream | no | streaming, SSE, jsx streaming, compress, node-server request bodies | none (util.js:844 text only) | **L-XL** |
| URL | edge case only (`url.js:92`) | csrf, trailing-slash, mount, route, cache, client | done: web/url.rs, web/lib/url.js | 0 |
| URLSearchParams | no | method-override, client | done | 0 |
| TextEncoder / TextDecoder | body paths (`request.js:61-62`) | auth, cookie, jwt | done: web/mod.rs:57-71 | 0 |
| JSON, RegExp, Promise, private fields | yes | all | engine; test262 jit expectations clean for these (section 2.2) | 0 |
| console | error path (`hono-base.js:15`) | logger | done: node/mod.rs:464-477 | 0 |
| process (env, release) | no | logger color, `env()`, adapter key | done: node/lib/process.js:82 | 0 |
| queueMicrotask | no | jsx/signal | done: globals.rs:35, 200-212 | 0 |
| setTimeout / clearTimeout | no | timeout, streaming, concurrent | done: globals.rs:28-36 | 0 |
| structuredClone | no (0 uses) | - | done: clone/mod.rs | 0 |
| Event / EventTarget | no | node-server `CloseEvent` fallback | done (lazy): node/event_target.rs | 0 |
| crypto.subtle.digest (SHA-1, SHA-256) | imported, not on the path (`utils/crypto.js:27`) | basic-auth, bearer-auth, etag | none | **S-M** |
| crypto.subtle HMAC / RSA / EC (sign, verify, importKey) | no | signed cookie, jwt, jwk | none | **L** |
| crypto.randomUUID, crypto.getRandomValues | no | request-id, secure-headers | none | **S** |
| atob / btoa | no | basic-auth, cookie, jwt, secure-headers | none | **S** |
| performance.now | no | timing; both R18 drivers | none (internal `n.now()` only: node/event_target.rs:257) | **S** |
| FormData, Blob, File (+ multipart parser) | no (form bodies only: `utils/body.js:1-23`, `utils/buffer.js:36-38`) | validator form, `parseBody` | none | **M** |
| AbortController / AbortSignal | no | node-server (`signal`) | none; EventTarget hooks ready (node/event_target.rs:25) | **S-M** |
| CompressionStream | no | compress | none | **M** (+ full streams) |
| AsyncLocalStorage (`node:async_hooks`) | no | context-storage, jsx | id known, no body (builtin.rs:9) | **M-L** (needs async-context propagation in the VM: G) |
| fetch() client (+ TLS) | no | proxy, jwk, client, ssg | none | **L** |
| caches, WebSocket | no | cache, ws, client | none | skip for MVP |
| `global` alias | no | node-server (`global.Request`) | none | **S** |
| Buffer | no | node-server | none (stage 4: node/fs.rs:5) | **L** |
| node:stream (Readable) | no | node-server | none | **XL** |
| node:http (createServer, ServerResponse, STATUS_CODES) | no | node-server | none (module/tests.rs:245-250) | **XL** |
| node:http2 (`Http2ServerRequest`, `constants`) | no | node-server (top-level import) | none | **S** stub / XL real |
| **I/O reactor + TCP** | needed by any server | - | ParkReactor only (loop_/reactor.rs:1-3) | **L** |
| **HTTP/1.1 server + `serve(app.fetch)` entry** (native, keep-alive, pipelining, writes Response body without a stream) | needed to serve hono | - | none | **L** |
| ESM + node_modules + `exports` | needed (hono 5 is ESM only) | - | done, stage 2 (module/resolve.rs:6-19, 93-103) | 0 (run check: S) |
| **`ep9 run` + JIT tier hooks in the runtime** | needed for MVP-3/MVP-4 | - | none: no `ep9 run`; `ep9rt` T0 only (options.rs:38; exec.rs:142; t1-s4-design.md:429) | **M-L** (S5 hooks + S6 join; G) |

## 6. Two roads (G sizes)

```
 Path A: ep9 serves app.fetch itself                       (Bun.serve / Deno.serve style)
   [S6 join or tier edge] ─► `ep9 run` with T1 (MVP-3)          M-L
   [reactor + TCP] ─► [HTTP/1.1 server] ─► serve(fetch)          L + L
   [Headers] [Request lazy] [Response + body handle]             M + M + M + S
   small globals: performance, atob/btoa, randomUUID,
                  getRandomValues, global                        S each
   => MVP-2 core app runs; MVP-4 race possible                   ~6-10 agent-weeks, 2-3 agents in
                                                                 parallel ~3-5 weeks (G)
   add later for common middleware: subtle.digest (S-M),
   FormData/Blob (M), AbortController (S-M)

 Path B: @hono/node-server on ep9
   Path A web part (minus the native server)
   + full ReadableStream (L-XL) + Buffer (L) + node:stream (XL)
   + node:http on the reactor (XL) + node:http2 stub (S)
   + AbortController (S-M) + global (S)
   => the M6 runtime scope of 07-runtime.md:22-23             months (G)
```

- D: Path A also gives the speed shape MVP-4 needs: the server makes a lazy Request in Rust and reads a string/bytes Response body directly, as node-server does on node (section 2.4). Path B would put ep9 behind node's own fast path plus a JS http stack.
- G: hono-side hot code for MVP-4 is small (Context, compose, RegExpRouter match, getPath); a T1 baseline JIT plus fast Response/Headers host calls is likely enough; T2 not needed for a hello/JSON route (no measurement backs this).

## 7. Gaps and open questions

1. **Owner call (product):** in MVP-4, may ep9 run hono on its own native server (Path A) while node uses `@hono/node-server`? The orchestrator reading names `@hono/node-server` for the node side only. If ep9 must also use `@hono/node-server`, Path B (months) is forced.
2. Not run: ESM load of `hono` from `node_modules` on ep9rt (no build allowed). D only.
3. RegExpRouter builds one large alternation RegExp with an empty-capture trick (`reg-exp-router/trie.js:49-75`, `matcher.js:10-12`); ep9 RegExp speed on it is not read (RX1 engine switch is OFF per `scout-road.md:52`).
4. What RT S5 (dispatched 12-16) holds was not read; whether it already plans the `ep9_tier` edge for `ep9rt` is open.
5. No HTTP load tool, host or req/s harness exists on the line (M, also `scout-road.md:142`). Picking one (for example oha or wrk, same host, keep-alive, fixed connections) is open.
6. Which hono version the research pin `5ca49b07` is: not read (G). The R18 shares come from that pin, not 5.0.3.
7. The node clone in `E:node` is v26.14.0, not the gate pin 24.22.1; undici line counts above are from v26.14.0 (size guide only).

## 8. Sources

- hono 5.0.3 tarball: `https://registry.npmjs.org/hono/-/hono-5.0.3.tgz`, extracted at `S/m3/m17/mvp/hono-src/pkg/package/`.
- @hono/node-server 2.1.13: `https://registry.npmjs.org/@hono/node-server/-/node-server-2.1.13.tgz`, at `.../mvp/hono-src/node-server/pkg/package/`.
- ep9 line `origin/m3/m17` `cce026f8`: `crates/ep9_rt/src/**`, `crates/ep9_rt/README.md`, `crates/ep9_rt/Cargo.toml`, `Cargo.toml`, `crates/ep9_vm/src/exec.rs`, `docs/plan/07-runtime.md`, `docs/plan/notes/t1-s4-design.md`, `docs/research/artifacts/sound-regions/**`, `docs/research/18-sound-regions.md`, `expectations/*.txt`.
- Import-closure and API scan script: `scratchpad/apis.js` (scratch; may be wiped).
- SCOUT 1 notes: `S/m3/m17/mvp/scout-road.md`.
