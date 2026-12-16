# MVP fetch gaps (R40 W2-1, W2-2, W2-3 first cut)

Status: the gap ledger of the first cut of the fetch classes and the small globals in
`crates/ep9_rt` (R40 W2-1, W2-2; the HONO-SET programs 1-20 of W2-3). One row per known
difference from node v24.22.1 (undici 7.30.1). Paths only (no line cites). The DL row is
FETCH-CUT-1.

## Differences

| # | Area | node v24.22.1 | ep9_rt (this cut) | Goes to |
|---|---|---|---|---|
| G1 | the globals `Headers`, `Request`, `Response` | data properties from the start | accessors until the first read (the EventTarget form; no JS compile at the bootstrap), then the same data property | owner call O-1 (lazy vs OC-W6); the switch is one function (`crates/ep9_rt/src/web/fetch/mod.rs`, `install`) |
| G2 | `structuredClone` of a Headers, Request or Response | `DataCloneError` | a plain object (the private state is not read) | O-2: a brand check in `crates/ep9_rt/src/clone/write.rs` (the URL form) |
| G3 | `util.inspect`, `console.log` of the 3 classes; the key `nodejs.util.inspect.custom` on their prototypes | node's custom forms | the plain object form; no such key | O-3 |
| G4 | `blob()`, `formData()` | Blob, FormData | a rejected TypeError `ep9_rt: Request.prototype.blob is not in the MVP` (same form for each) | O-4, M6 |
| G5 | `signal` (getter, RequestInit) | AbortSignal | the getter throws; a `signal` other than undefined or null throws (`ep9_rt: Request.prototype.signal is not in the MVP`) | O-4, M6 |
| G6 | `Response.error`, `Response.redirect` | a Response (immutable headers) | TypeError `ep9_rt: Response.error is not in the MVP` (and `Response.redirect`); no header guard modes | O-4, M6 |
| G7 | the body stream | a ReadableStream (`getReader`, `tee`, `pipeTo`, async iteration); a stream or an async iterable as a body | a handle object (`[object ReadableStream]`, `locked`); its stream methods and an async-iterable body throw `ep9_rt: ReadableStream is not in the MVP`; no `ReadableStream` global | O-4, M6 |
| G8 | the time of a body read | settles after some jobs (a stream read) | settles at once | none (programs must not print job order; the twin rules) |
| G9 | brand checks | prototype-based (`Symbol.hasInstance` of the class) | the private field: `Object.create(Headers.prototype)` is a wrong receiver at once (node: later, another error) | none |
| G10 | the record form of HeadersInit for a Proxy | `Reflect.ownKeys` and the enumerable test | own names then own symbols, as for any object | none |
| G11 | `cause` of "Failed to parse URL from X" and of the referrer error | the URL error | no `cause` | none |
| G12 | the lowercase `patch` method | a warning `UNDICI-FETCH-patch` on stderr | no warning | none |
| G13 | `fetch()`; `performance.timeOrigin`, `toJSON`, `mark`, `measure`; the `Performance` global | present | absent | O-4, M6 |
| G14 | `atob`, `btoa` | plain functions with an own `prototype` | host functions with no own `prototype` | O-7 |
| G15 | the built-ins of `lib/fetch.js` | undici is lazy too; it takes its built-ins at its load | taken at the first read of a fetch global, after user code: a patch of a taken built-in before that read reaches the lib (the lib uses host functions, not `TextEncoder`, `TextDecoder` or `URL`) | none |
| G16 | `Response.json(data, null)` | V8's TypeError of `init.status` on null | a TypeError with V8's text | none |
| G17 | the HONO-SET pin | R40 names `third_party/npm-pins.txt` | hono 5.0.3 vendored (`crates/ep9_rt/tests/hono/VENDOR.md`) | O-5 |
| G18 | 7 WPT fetch files (the WPT table below) | the node counts | lower counts, or the run stops with exit 1 | not read: the next step prints the names of the failed tests in `crates/ep9_rt/tests/wpt_fetch/run.js`, then one row for each real difference |

## WPT (information, not a gate)

`bash scripts/sync-wpt-fetch.sh`, then `cargo test --manifest-path crates/ep9_rt/Cargo.toml
--locked --target-dir target --release --test wpt_fetch -- --ignored --nocapture`
(`crates/ep9_rt/tests/wpt_fetch.rs`: 23 files of `fetch/api/headers`, `request`, `response`).

Counts (seen once on the arm64 VM, release, at the commit of `crates/ep9_rt/tests/wpt_fetch.rs`;
WPT at the pin of `third_party/wpt-fetch.commit`; one test file is one row; "exit 1" = the run
stopped with exit code 1 before the end):

| File (under `fetch/api/`) | ep9 pass/total | node pass/total | Same as node |
|---|---|---|---|
| `headers/headers-basic.any.js` | 23/23 | 23/23 | yes |
| `headers/headers-casing.any.js` | 4/4 | 4/4 | yes |
| `headers/headers-combine.any.js` | 6/6 | 6/6 | yes |
| `headers/headers-errors.any.js` | 18/18 | 18/18 | yes |
| `headers/headers-normalize.any.js` | 3/3 | 3/3 | yes |
| `headers/headers-record.any.js` | 4/13 | 13/13 | no (G18) |
| `headers/headers-structure.any.js` | 8/8 | 8/8 | yes |
| `headers/header-values-normalize.any.js` | 0/0, exit 1 | 0/0, exit 1 | yes (the file does not run in either) |
| `headers/header-setcookie.any.js` | 23/24 | 23/24 | yes |
| `request/request-init-001.any.js` | not at the pin | not at the pin | - |
| `request/request-init-002.any.js` | 0/1, exit 1 | 0/8 | no (G18) |
| `request/request-init-003.any.js` | not at the pin | not at the pin | - |
| `request/request-structure.any.js` | 0/0, exit 1 | 0/0, exit 1 | yes (the file does not run in either) |
| `request/request-headers.any.js` | 0/61 | 0/61 | yes |
| `request/request-consume-empty.any.js` | 0/0, exit 1 | 0/14 | no (G18) |
| `request/request-constructor-init-body-override.any.js` | 1/2 | 2/2 | no (G18) |
| `request/request-error.any.js` | 17/22 | 17/22 | yes |
| `response/response-init-001.any.js` | 9/9 | 9/9 | yes |
| `response/response-init-002.any.js` | 1/1, exit 1 | 8/8 | no (G18) |
| `response/response-consume-empty.any.js` | 0/0, exit 1 | 13/14 | no (G18) |
| `response/response-error.any.js` | 10/10 | 10/10 | yes |
| `response/response-static-json.any.js` | 16/16 | 16/16 | yes |
| `response/response-clone.any.js` | 3/21 | 5/21 | no (G18) |
| total | 146/242 | 178/284 | 14 of 21 files the same |

G18: the cause of these 7 differences was not read in this cut (the run prints counts only).
For `headers-record.any.js`, G10 (the Proxy form of a record) is a candidate, not a seen cause.
