# ep9_http

The HTTP/1.1 request parser of ep9, with no IO (R40 W4-3, section 3.2): bytes go in, events come
out. Its own Cargo workspace (the root `Cargo.toml` lists it in `exclude`) with 1 dependency,
httparse `=1.10.1`, behind `src/head.rs` only. The crate doc (`src/lib.rs`) has the API, the
state diagram and the refusal rules F1 to F21.

```sh
cargo test --manifest-path crates/ep9_http/Cargo.toml --locked --target-dir target            # and --release
```

## Ported code

`src/status.rs` is node's `STATUS_CODES` table (`lib/internal/http/server.js` at
193c052e408b17c35a6c867858c16bcdfe89f5da, v26.14.0; MIT, the file keeps node's copyright and
licence lines). The rest of the crate is ep9's own code.

## Test data

The files of `tests/data` are embedded with `include_str!` (no file read at run time). The form
is in `tests/support/vecfile.rs`. Each case runs whole, in every cut and byte by byte.

| File | Source | Licence |
|---|---|---|
| `node-parser.vec` | Node.js `test/parallel/test-http-parser.js` (its request cases) at 193c052e408b17c35a6c867858c16bcdfe89f5da (v26.14.0) | MIT (Node.js); the file keeps the Joyent header of its source; the licence text is in `THIRD-PARTY-LICENSE`, entry "Node.js (MIT)" |
| `node-reject.vec` | Node.js `test/parallel`, 12 server-side refusal tests (each case names its file and lines), at the same commit | MIT (Node.js), as above |
| `ep9-extra.vec` | ep9's own cases (each rule F1 to F21) | ep9 (MIT OR Apache-2.0) |

A case marked `@differs` expects what ep9 does where its source expects another result; the
mark names the ep9 rule.
