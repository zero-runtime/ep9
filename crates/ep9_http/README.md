# ep9_http

The HTTP/1.1 request parser of ep9, with no IO (R40 W4-3, section 3.2): bytes go in, events come
out. A member of the root workspace with 1 dependency,
httparse `=1.10.1`, behind `src/head.rs` only. The crate doc (`src/lib.rs`) has the API, the
state diagram and the refusal rules F1 to F21.

```sh
cargo test --locked -p ep9_http            # and --release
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
| `node-llhttp.log` | the logs of `tests/node_parser.rs`: the inputs are the cases of llhttp's `test/request/*.md` and `test/response/*.md` at v9.4.3 and texts of our own; what the C code of node v24.22.1 gives for each | MIT (llhttp), as below |
| `llhttp-<name>.vec` (10 files) | llhttp `test/request/<name>.md` at v9.4.4 (82755cf32a23b88c87ac8ef9b8bec649fb06ddf5): the cases of type `request`; made by `data/port-llhttp.py` (`--check <llhttp clone>` compares) | MIT (llhttp, "Copyright © 2018 Fedor Indutny"); the licence text is in `THIRD-PARTY-LICENSE`, entry "llhttp (MIT)" |

A case marked `@differs` expects what ep9 does where its source expects another result; the
mark names the ep9 rule. `port-llhttp.py` skips the lenient, pause, skip-body and finish cases
of llhttp, each by a named list with its reason (it prints them); an llhttp error is
`@want reject any` (llhttp gives no status code).

`data/make-seeds.py` writes the seeds of the fuzz target `http_feed` from these files
(`fuzz/seeds/http_feed/`; `--check` compares the committed blobs).
