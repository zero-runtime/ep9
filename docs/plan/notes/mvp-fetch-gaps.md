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

## WPT (information, not a gate)

`bash scripts/sync-wpt-fetch.sh`, then `cargo test --manifest-path crates/ep9_rt/Cargo.toml
--locked --target-dir target --release --test wpt_fetch -- --ignored --nocapture`
(`crates/ep9_rt/tests/wpt_fetch.rs`: 23 files of `fetch/api/headers`, `request`, `response`).

Counts: not read yet. The first WPT sync on the VM is the info job ff-08 (plan open item O-8);
its counts come with the DL row FETCH-CUT-1.
