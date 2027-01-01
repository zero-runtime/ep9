# MVP fetch gaps (R40 W2-1, W2-2, W2-3 first cut)

Status: the gap ledger of the first cut of the fetch classes and the small globals in
`crates/ep9_rt` (R40 W2-1, W2-2; the HONO-SET programs 1-73 of W2-3). One row per known
difference from node v24.22.1 (undici 7.30.1). Paths only (no line cites). The DL rows are
FETCH-CUT-1 (G1 to G20), HONO-SET-1 (G21 to G29), SERVE-CUT-1 (G30 to G46) and SR-FETCH (G47,
G48; the classes in Rust, 2026-12-27).

## Differences

| # | Area | node v24.22.1 | ep9_rt (this cut) | Goes to |
|---|---|---|---|---|
| G1 | the globals `Headers`, `Request`, `Response` | data properties from the start | accessors until the first read (the EventTarget form; no JS compile at the bootstrap), then the same data property | owner call O-1 (lazy vs OC-W6); the switch is one function (`crates/ep9_rt/src/web/fetch/mod.rs`, `install`) |
| G2 | `structuredClone` of a Headers, Request or Response | `DataCloneError` | a plain object (the private state is not read) | O-2: a brand check in `crates/ep9_rt/src/clone/write.rs` (the URL form) |
| G3 | `util.inspect`, `console.log` of the 3 classes; the key `nodejs.util.inspect.custom` on their prototypes | node's custom forms | the plain object form; no such key | O-3 |
| G4 | `blob()`, `formData()` | Blob, FormData | a rejected TypeError `ep9_rt: Request.prototype.blob is not in the MVP` (same form for each) | O-4, M6 |
| G5 | `signal` (getter, RequestInit) | AbortSignal; a Request as the init gives its signal to the new Request | the getter throws; a `signal` other than undefined or null throws (`ep9_rt: Request.prototype.signal is not in the MVP`); a Request as the init gives no signal; `for...in` or another read of every key of a Request throws at `signal` [2026-12-25: the globals AbortController and AbortSignal exist (PR #266); the gap of Request stays] | O-4, M6 |
| G6 | `Response.error`, `Response.redirect` | a Response (immutable headers) | TypeError `ep9_rt: Response.error is not in the MVP` (and `Response.redirect`); no header guard modes | O-4, M6 |
| G7 | the body stream | a ReadableStream (`getReader`, `tee`, `pipeTo`, async iteration); a stream or an async iterable as a body | a handle object (`[object ReadableStream]`, `locked`, `cancel`); its other stream methods and an async-iterable body throw `ep9_rt: ReadableStream is not in the MVP`; no `ReadableStream` global | O-4, M6 |
| G8 | the time of a body read | settles after some jobs (a stream read) | settles at once | none (programs must not print job order; the twin rules) |
| G9 | brand checks | prototype-based (`Symbol.hasInstance` of the class) | the private field: `Object.create(Headers.prototype)` is a wrong receiver at once (node: later, another error) | none |
| G10 | the record form of HeadersInit for a Proxy | `Reflect.ownKeys` and the enumerable test | the same traps in the same order (since SR-FETCH). Left: when the Proxy gives an index key after another key and both pairs are wrong, node names the pair of the index key, ep9 the first one | none |
| G11 | `cause` of "Failed to parse URL from X" and of the referrer error | the URL error | no `cause` | none |
| G12 | the lowercase `patch` method | a warning `UNDICI-FETCH-patch` on stderr | no warning | none |
| G13 | `fetch()`; `performance.timeOrigin`, `toJSON`, `mark`, `measure`; the `Performance` global | present | absent | O-4, M6 |
| G14 | `atob`, `btoa` | plain functions with an own `prototype` | host functions with no own `prototype` | O-7 |
| G15 | built-ins that a program replaces | undici is lazy too; it takes some of its built-ins at its load, and reads the others at each use | the classes are Rust: `JSON.parse`, `JSON.stringify` and `Headers.prototype.entries` are read at each use, as undici does; a patch of another built-in that undici uses for itself is not seen, at no time (nor one of `TextEncoder`, `TextDecoder` or `URL`) | none |
| G16 | `Response.json(data, null)` | V8's TypeError of `init.status` on null | a TypeError with V8's text | none |
| G17 | the HONO-SET pin | R40 names `third_party/npm-pins.txt` | hono 5.0.3 vendored (`crates/ep9_rt/tests/hono/VENDOR.md`) [2026-12-27: `third_party/npm-pins.txt` exists and has hono 5.0.3; the vendored copy stays] | O-5 |
| G18 | 5 WPT fetch files (the WPT table below) | the node counts | lower counts, or the run stops with exit 1 | the causes under the WPT table (`crates/ep9_rt/tests/wpt_fetch.rs` prints the failed tests); the 4 files that stop with exit 1: not read (the run drops stderr) |
| G19 | `bodyUsed` of a record that shares its body with a record that is then cloned (`a = new Response(r.body)`, then `r.clone()` and a read of either branch) | the clone tees the stream; a read of a branch reads the old stream, so `a.bodyUsed` turns true | the clone moves `r` and the clone to new handles and locks the old one; a read of a branch does not mark the old handle, so `a.bodyUsed` stays false (`text()` and `clone()` of `a` still throw, as in node) | none (codex review r1, F3: no use seen; hono drops the old response when it wraps one). Fix sketch: each branch keeps a link to the old handle state, and a read marks it |
| G20 | a detached or out-of-bounds DataView as the body of a Request or Response | the body converter reads only the view's `buffer`; the init keys after `body` are read, then (Request) the GET/HEAD check; the copy then reads the bounds and throws V8's TypeError | the body converter reads the bounds, so the TypeError of `DataView.prototype.byteOffset` comes before the later init keys are read and before the GET/HEAD check (a GET with such a body gets that error, not node's GET/HEAD one); a detached TypedArray or ArrayBuffer body gives 0 bytes, as in node | none (codex review r1, F4: no use seen). Fix sketch: read the bounds only at the copy |
| G21 | body-limit of hono on a body with no `Content-Length` header | reads the body through `getReader` and counts the bytes | the request answers 500 (`getReader`, G7) | with G7. A chunked request of a server has no `Content-Length` |
| G22 | `cancel()` of one branch of a clone | the promise stays pending until the other branch is read or cancelled | the promise is settled at once | none (no use seen: pretty-json and etag of hono read the other branch before the cancel) |
| G23 | the parts of hono that read a form: `c.req.parseBody` and `c.req.formData` of a form body, `validator('form')` of a form, `methodOverride` with the form option | FormData | `formData` rejects (G4), so the request answers 500, and 400 under `validator('form')`; a body that is not a form gives `{}`, as in node | with G4 |
| G24 | the parts of hono that use `crypto`: etag, jwt, jwk, signed cookies, the default hash of basic-auth and bearer-auth, the default id of request-id, the default nonce of secure-headers | `crypto.subtle`, `getRandomValues`, `randomUUID` | no `crypto` global. Programs 58, 67 and 68 give their own nonce or `hashFunction`, or use `verifyUser` and `verifyToken` [2026-12-26, PR #280: the global `crypto` has `getRandomValues` and `randomUUID`; each function of `crypto.subtle` gives a rejected promise with an error that names it, so what needs it still fails: etag, jwt, jwk, signed cookies and the default hashes] | not in MVP-2 (R40) |
| G25 | `hono/proxy`; `c.req.raw.signal`; the clone of a request whose body was read (`cloneRawRequest`) | `fetch()`, AbortSignal | `fetch` is absent (G13), `signal` throws (G5) | with G5 and G13 |
| G26 | `hono/context-storage` | `AsyncLocalStorage` of `node:async_hooks` | no `node:async_hooks` module [2026-12-31: closed. `node:async_hooks` is there (lane async-context)] | not in MVP-2 (R40) |
| G27 | the parts of hono that write a stream: `hono/streaming` (`stream`, `streamText`, `streamSSE`), `hono/compress`, `hono/jsx/streaming` | `ReadableStream`, `TransformStream`, `CompressionStream` | no such globals: the request answers 500 (`ReferenceError`); `renderToReadableStream` throws the same error | with G7. Not in MVP-2 (R40) |
| G28 | the old body handle of a Request that a new Request took (`h = a.body; b = new Request(a)`), after a read of `b` | unlocked: `h.locked` is false and `h.cancel()` resolves | stays locked: `h.locked` is true and `h.cancel()` rejects `ERR_INVALID_STATE` | none (no use seen: `hono/mount` gives the old Request as the init, and there both reject) |
| G29 | the other parts of the R40 list: the globals `AbortController`, `File` and `WebSocket`; a TypeScript source file as the entry | present; node strips the types | absent; a SyntaxError (an app is built to JS first). `caches` is absent in node too, so `hono/cache` does the same in both [2026-12-25: AbortController exists (PR #266) and a TypeScript file runs as the entry (PR #256); `File` and `WebSocket` are still absent] | not in MVP-2 (R40) |
| G30 | (W4-4, `Ep9.serve`; G30 to G46 compare with `@hono/node-server` 2.1.13; the node side of G43 to G46 was run with the pin v24.22.1; G32, G33, G35 to G37 and G39 to G42 were run on both servers with node v26.15.0, not with the pin v24.22.1: the program and its output are in the evidence of DL SERVE-CUT-1, under the old numbers G21 to G33, 9 less) the first read of `req.headers` | one header is read when the handler asks for it | the whole list is made at the first read; a route that reads none makes none | W4-6, if the profile shows it |
| G31 | a request body | read from the socket when the handler asks | complete before `fetch` runs (at most `maxBodyBytes`), then a `Uint8Array`; `text()` copies it again | W4-6, if the profile shows it |
| G32 | the Content-Type of a string body | `text/plain; charset=UTF-8` from the server's fast path | the same: the server writes the exact value `text/plain;charset=UTF-8` with a space; `response.headers` in JS keeps the form with no space, and so does the answer to a HEAD request to a hono GET route (its body is null, not a string; node has the space there) | owner call (the other way is a change of the bench kit) |
| G33 | a first read of `req.headers` after the answer was sent | works | `TypeError: ep9: the request is closed` | none |
| G34 | `hostname` | any name; a DNS lookup | an IP address or `localhost` | M4 (DNS) |
| G35 | the arguments of `fetch` | the request and the node bindings | the request only | none |
| G36 | a handler that never answers | no time limit of the server; when the client leaves, the connection closes and `req.signal` aborts | no timer runs in the answer phase; when the client leaves, the connection closes, but the handler is not told (`req.signal`: G5) | none |
| G37 | a body of bytes with no Content-Type | the server adds `Content-Type: text/plain; charset=UTF-8` | no Content-Type is added | none |
| G38 | `stop()` | `close(callback)` of node's server | gives `undefined`; no way to wait for the end | M4 (`node:http`) |
| G39 | 2 values of one response header that is not `set-cookie` | one line, joined with `, ` | 2 lines | none |
| G40 | a Response with a null body | GET: `Transfer-Encoding: chunked` with no bytes; HEAD (hono gives a null body for each GET route): the `Content-Length` of the handler, else no length line | GET: `Content-Length: 0`; HEAD: the same as node | none |
| G41 | the connection lines of an answer | `Connection: keep-alive` and `Keep-Alive: timeout=5` | no such line (HTTP/1.1 keeps the connection open without one) | none |
| G42 | the order of the handlers of pipelined requests that come in one read | all handlers start first, then their ticks and jobs run; the answers keep the order of the requests | one handler at a time: it runs, its ticks and jobs run, its answer is ready, then the next one starts (R40 3.4; H40 Decision row 3) | none |
| G43 | a client that stops reading, and then `stop()` | `close()` drops the connection when the handler ended its answer, so the client gets a part of it; an answer that still streams holds the server with no limit; `closeAllConnections()` ends every connection | the connection stays until the client reads all bytes or leaves, and so does the process; no limit, and no way to force the end | M4 (`node:http`) |
| G44 | one Response object as the answer to 2 requests | sent again if it was made after `serve()` ran; for one that was made before, the second answer is a 500 | the second answer is a 500 with a report, in both cases | none |
| G45 | a `Date` header of the handler | sent as it is | dropped; the server writes its own | none |
| G46 | a handler that throws | a 500 with an empty body and no report; a 504 for an error with the name `TimeoutError` | a 500 with the body `Internal Server Error` and one report on stderr, also for a `TimeoutError` | none |
| G47 | (SR-FETCH) a program puts an accessor with no setter for the index 0 or 1 on `Array.prototype`, then gives pairs to `new Headers` | undici pushes to Arrays of its own, so the constructor throws `Cannot set property 1 of [object Array] which has only a getter` | no error: a list has own elements only | none (no use seen) |
| G48 | (SR-FETCH) `Response.json` when a `JSON.stringify` of the program gives no string and not undefined | an AssertionError with the code `ERR_ASSERTION` | a TypeError with that code and text | the lane that moves `node:assert` to Rust |

## WPT (information, not a gate)

`bash scripts/sync-wpt-fetch.sh`, then `cargo test --locked -p ep9_rt
--release --test wpt_fetch -- --ignored --nocapture`
(`crates/ep9_rt/tests/wpt_fetch.rs`: 23 files of `fetch/api/headers`, `request`, `response`).

Counts (seen on the arm64 VM, release, at head 28094809, after the fix of review A-F1; WPT at
the pin of `third_party/wpt-fetch.commit`; one test file is one row; "exit 1" = the run stopped
with exit code 1 before the end; since SR-FETCH `headers-record.any.js` has 13, and a run of all files on
linux-x64 gives the other counts of this table again):

| File (under `fetch/api/`) | ep9 pass/total | node pass/total | Same as node |
|---|---|---|---|
| `headers/headers-basic.any.js` | 23/23 | 23/23 | yes |
| `headers/headers-casing.any.js` | 4/4 | 4/4 | yes |
| `headers/headers-combine.any.js` | 6/6 | 6/6 | yes |
| `headers/headers-errors.any.js` | 18/18 | 18/18 | yes |
| `headers/headers-normalize.any.js` | 3/3 | 3/3 | yes |
| `headers/headers-record.any.js` | 13/13 | 13/13 | yes (4/13 before SR-FETCH) |
| `headers/headers-structure.any.js` | 8/8 | 8/8 | yes |
| `headers/header-values-normalize.any.js` | 0/0, exit 1 | 0/0, exit 1 | yes (the file does not run in either) |
| `headers/header-setcookie.any.js` | 23/24 | 23/24 | yes |
| `request/request-init-001.any.js` | not at the pin | not at the pin | - |
| `request/request-init-002.any.js` | 0/1, exit 1 | 0/8 | no (G18) |
| `request/request-init-003.any.js` | not at the pin | not at the pin | - |
| `request/request-structure.any.js` | 0/0, exit 1 | 0/0, exit 1 | yes (the file does not run in either) |
| `request/request-headers.any.js` | 0/61 | 0/61 | yes (no test passes in either) |
| `request/request-consume-empty.any.js` | 0/0, exit 1 | 0/14 | no (G18) |
| `request/request-constructor-init-body-override.any.js` | 2/2 | 2/2 | yes |
| `request/request-error.any.js` | 17/22 | 17/22 | yes |
| `response/response-init-001.any.js` | 9/9 | 9/9 | yes |
| `response/response-init-002.any.js` | 1/1, exit 1 | 8/8 | no (G18) |
| `response/response-consume-empty.any.js` | 0/0, exit 1 | 13/14 | no (G18) |
| `response/response-error.any.js` | 10/10 | 10/10 | yes |
| `response/response-static-json.any.js` | 16/16 | 16/16 | yes |
| `response/response-clone.any.js` | 3/21 | 5/21 | no (G18) |
| total | 156/242 | 178/284 | 16 of 21 files the same (3 of them pass no test in either) |

G18, the causes seen in the failed tests of that run:

- `request-constructor-init-body-override.any.js`: was 1/2 at the first count; the cause was
  review A-F1 (a Request as the init threw at its `signal`); 2/2 after the fix.
- `headers-record.any.js`: was 4/13; the tests read the traps of a Proxy record (G10). 13/13 since
  SR-FETCH.
- `response-clone.any.js`: G7 and G13 (`ReadableStream`, `fetch`).
- `request-init-002`, `request-consume-empty`, `response-init-002`, `response-consume-empty`:
  the ep9 run stops with exit 1 (cause not read: the run drops stderr; candidates: G4, G7).
