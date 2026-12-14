# R38 reader C: the ep9 side of the ada-url port

Marks: M = read now (file:line or a command), D = derived from M, G = guess. Every number has one.

Owner words (2026-12-13): "For URL implementation, our goal is port ada-url into Rust" (OL M6-ORCH-2809).

Short names. Paths with no prefix are in the ep9 tree at `069903f5` (origin/m2/m16; M: `git log -1`).
`E:` = a local clone (not in the repo): `E:node` at tag v26.14.0 (193c052e, M:
`git describe --tags`), `E:ada-url`. `S/` = the orchestrator scratch root (not in the repo). OL = `S/m1m6/decisions.md`.
DL = `docs/decisions-log.md`. P07 = `docs/plan/07-runtime.md` (P08, P09, P10, P11, P12 the same way).
scout = `S/m2/m16/fwd/w7/webscout/scout.md` (the W7 lane plan of 12-07). usp = `S/m2/m16/fwd/w7/usp/handoff.md`.
R37 = `S/m2/m16/r37/design-final.md`. No build ran (Mac light rule): reads, `git`, `ls`, `grep` only.

## 0. The answer in one picture

```text
 today (M)                                  what the port needs on the ep9 side (D)
 ----------------------------------------   ---------------------------------------------------------------
 ep9_rt web/: TextEncoder, TextDecoder,     a pure Rust crate with the ada port (no JS value, no Cx):
   URLSearchParams (lib/url.js, JS port       in: &[u8] (ASCII or UTF-8)  out: href (ASCII) + 9 numbers
   of node's lib, piece P4a, no host fn)    host functions in ep9_rt web/url.rs, node's internalBinding('url')
 no URL class (piece P4b), no node:url        form: parse, canParse, update, format, getOrigin,
   body, no WPT runner, no node-test pin      domainToASCII, domainToUnicode, pathToFileURL (+ toASCII)
 WPT url: 11 USP files 66/90 subtests;      lib/url.js grows node's URL class (about 800 lines of node JS)
   22 of 24 misses = "URL is not defined"   gates: WPT url 25 files + encoding 27 = 52, at most 5 fail
 strings: Latin-1 or UTF-16 cells;          strings: zero copy for an ASCII Latin-1 input (node v26 does the
   to_rust_string makes UTF-8 (U+FFFD)        same), one UTF-8 copy else; href out is ASCII = a Latin-1 copy
```

Best home (D, section 2.1): crate `crates/ep9_url` in its own workspace (the `ep9_inspector` form), 0
dependencies, `#![forbid(unsafe_code)]` first (scalar + SWAR), with SIMD bodies later behind one allowed
module. It stays off the switch path list. The host functions and node's JS stay in `ep9_rt`.

---

## 1. The runtime today

### 1.1 What `ep9_rt` has (M)

| Fact | Cite |
|---|---|
| `ep9_rt` is its own Cargo workspace: the root `Cargo.toml` lists `crates/ep9_rt` in `exclude`, so the root lock does not change | `Cargo.toml:15`; `crates/ep9_rt/Cargo.toml:11-17` |
| Web globals of map M4 W7 at the bootstrap: `TextEncoder`, `TextDecoder` (piece P1 ENC), `URLSearchParams` (piece P4a USP), all data properties (owner call OC-W6, no lazy accessor) | `crates/ep9_rt/src/web/mod.rs:1-9`, `:84-96`; `crates/ep9_rt/src/globals.rs:48-49` |
| `web/url.rs` (45 lines) runs `lib/url.js` (1,262 lines) as `node:internal/url`, keeps the record in `K.mods["ep9:url"]`, defines the global | `crates/ep9_rt/src/web/url.rs:26-45`; `wc -l` |
| `lib/url.js` is a JS port of the URLSearchParams part of node v24.22.1 `lib/internal/url.js` (with querystring helpers). It has no host function | `crates/ep9_rt/src/web/url.rs:1-8`; `lib/url.js:24-36` |
| Host function form (P1 ENC): `object_of(cx, &[(name, length, HostFn)], k)` makes the host object `n`; `run_lib` compiles the embedded file; the file's completion function gets `n` | `crates/ep9_rt/src/web/encoding.rs:50-63`; `crates/ep9_rt/src/node/mod.rs:325-357` |
| `HostFn = fn(&mut Cx, this, Args, data) -> JsResult<Local>`; no captured state (data = the keep table `K`) | `crates/ep9_vm/src/abi/mod.rs:86`; H40 Decision row 5 diagram |
| `web/` denies `unwrap_used`, `expect_used`, `indexing_slicing`, `panic`, `unreachable` (a release build aborts on a panic, H23) | `crates/ep9_rt/src/web/mod.rs:64-70` |
| Startup: compiling `lib/url.js` (about 46 KB) moved `ep9rt -e 0` from 2.5 ms to 4.5 ms (median of 300 runs, release, Mac) | `crates/ep9_rt/README.md:94-96` |
| Under `--gc-stress` the boot went 2.5 s to 5.45 s per process from the eager `lib/encoding.js` + `lib/url.js`. Owner call "option E" (lazy W7 globals, reverses OC-W6) was handed back; no later OL row decides it | OL M6-ORCH-2513 (OL:2918); `grep` of OL after :2918: 0 hits |
| Route RT-STARTUP-BUDGET: "a code cache or lazy compile of the embedded libs before more web globals land" | OL M6-ORCH-2480 (OL:2885) |
| WPT url, the 11 URLSearchParams files, local shim (not committed): ep9rt 66/90 subtests, node v24.22.1 90/90. Misses: 22 "URL is not defined" (P4b), 1 DOMException (now built: CLONE merged), 1 FormData (not planned). Files fully passing: 5 of 11 | usp:198-222; DL LANE-MERGES-5 (#57 CLONE) |
| `node:url` is a known id with no body: a load throws `ERR_UNKNOWN_BUILTIN_MODULE` | `crates/ep9_rt/src/module/builtin.rs:53`; `crates/ep9_rt/src/node/mod.rs:407-418` |

### 1.2 The P4b note (M)

- `web/url.rs:15-18`: "The URL class of piece P4b (`url.searchParams`) gets them inside `lib/url.js`. Until P4b no URLSearchParams has a URL context." "Them" = the hooks of node's static blocks (`setURLSearchParamsContext`, `getURLSearchParamsList`, `setURLSearchParams`, `setURLSearchParamsModified`).
- `lib/url.js:39-44`: the hooks stay inside the file function, not in the record, because user code can reach `K.mods` (debt KEEP-SYM). So the URL class goes into the same file (D: node's file has both classes).
- README `:82-84` says the same. No route row in `S/m2/routes.tsv` names P4b, USP or URL (M: `grep` 0 hits). OL names P4b only in M6-ORCH-2809 (M: `grep P4b` gives 1 row).
- The scout's P4b plan used the `url` 2.5.x crate + idna + idna_adapter (scout:218), size 4-6 agent-days (G). The owner words replace that dependency set; the JS side of P4b stays (D).

### 1.3 What node's lib calls: `internalBinding('url')` at node v26.14.0 (M)

node keeps the URL state in JS: `href` (a string) + 9 offsets (`URLContext`). Getters slice `href` in JS. Only parse and set go to C++ (`E:node lib/internal/url.js:177-259`).

| Binding function | Arguments | Returns | ada calls | Cites (`E:node`) |
|---|---|---|---|---|
| `parse` | input: string; base: string or undefined; raise: bool | href string; on failure `undefined`, or throws `ERR_INVALID_URL` (TypeError, `input` and `base` own properties) when raise | `ada::parse<url_aggregator>(input, base*)`; base parsed first | `src/node_url.cc:421-480`, `:619-645`; `lib/internal/url.js:910`, `:917` |
| `canParse` | input; base (string or not) | bool | `ada::can_parse(input, &base)` | `src/node_url.cc:303-324` (+ 2 V8 fast calls `:326-368`); `lib/internal/url.js:1223`, `:1228` |
| `update` | href: string; action: u32 0-9 (protocol, host, hostname, port, username, password, pathname, search, hash, href); value: string | new href, or `false` | re-parse href, then `set_*` | `src/node_url.cc:482-565`; `lib/internal/url.js:141-152`, `:889-1201` |
| `format` | href; hash, unicode, search, auth: bools (5 args) | string (the input if it does not re-parse) | `ada::parse<ada::url>`, `idna::to_unicode` | `src/node_url.cc:370-419`; `lib/url.js:611` |
| `getOrigin` | input string | origin string, or throws `ERR_INVALID_URL` | `get_origin()` | `src/node_url.cc:278-301`; `lib/internal/url.js:1732` |
| `domainToASCII`, `domainToUnicode` | domain string | string ("" on failure) | `set_hostname` on `ws://x`, then `get_hostname` / `idna::to_unicode` | `src/node_url.cc:224-276`; `lib/internal/url.js:1456`, `:1464` |
| `pathToFileURL` | path (non-empty); windows: bool; hostname (Windows only) | href, or throws | `EncodePathChars` + parse + `set_hostname` | `src/node_url.cc:162-221`; `lib/internal/url.js:916` |
| `urlComponents` (data) | a shared `Uint32Array(9)`: protocol_end, username_end, host_start, host_end, port, pathname_start, search_start, hash_start, scheme type; `0xFFFFFFFF` = omitted | written by parse, update, pathToFileURL | `get_components()`, `type` | `src/node_url.h:79-80`; `src/node_url.cc:82`, `:567-580`; `lib/internal/url.js:177-189`, `:207` |
| `encoding_binding.toASCII`, `.toUnicode` (legacy `url.parse`) | string | string | `ada::idna::to_ascii`, `to_unicode` | `src/encoding_binding.cc:498`, `:511`; `lib/url.js:39`, `:412` |
| `url_pattern.URLPattern` | a C++ class | - | `ada::url_pattern<RegexProvider>`; the provider holds `v8::Global<v8::RegExp>` | `src/node_url_pattern.h:33-40`; `lib/internal/url.js:36` |

Other facts (M): the binding's string path for parse and update: a one-byte V8 string that is ASCII is parsed in place with no UTF-8 copy; if the result href equals that input, `parse` returns the input string itself (`src/node_url.cc:39-67`, `:466-473`). Every other string goes through `Utf8Value` (a UTF-8 copy; a lone surrogate becomes U+FFFD). node's JS skips `toWellFormed` for the URL input for that reason (`lib/internal/url.js:899`).

Both reference nodes ship ada 4.0.0: node v26.14.0 (`E:node deps/ada/ada.h:11609`, M) and node v24.22.1, the e2e reference (scout:7, M by `process.versions` there). ada tags: v4.0.0 b12a893a, v4.1.1 75f282df (M: `git tag`, OL 2809).

### 1.4 What ep9 must provide (D)

The same split as node: the URL state stays in JS (`href` + 9 numbers). So H40 rule 4 holds with no new hook: Rust keeps no URL object across calls (H40 Decision row 4). The host functions run no JS, as `n.decode` does (`crates/ep9_rt/src/web/encoding.rs:17-20`).

| `n.` function (proposed) | Arguments | Return | Notes |
|---|---|---|---|
| `parse(input, base, out)` | string; string or undefined; a 9-slot holder | href string, or `undefined` | `lib/url.js` throws node's `ERR_INVALID_URL` with `input`/`base` from its errors port (no throw in Rust) |
| `canParse(input, base)` | string; string or undefined | bool | no output holder |
| `update(href, action, value, out)` | string; 0-9; string | href or `false` | href is always ASCII (below), so the zero-copy path always hits |
| `format(href, hash, unicode, search, auth)` | string, 4 bools | string | `node:url` legacy `format` |
| `getOrigin(input)` | string | string or `undefined` | JS throws |
| `domainToASCII(s)`, `domainToUnicode(s)` | string | string | `domainToUnicode` can give non-ASCII |
| `pathToFileURL(path, windows, hostname, out)` | string, bool, string or undefined | href or `undefined` | |
| `toASCII(s)`, `toUnicode(s)` | string | string | only for the legacy `url.parse` (node's `encoding_binding`) |

- Output holder `out` (G cost, measure first): (a) a plain Array of 9 numbers that `lib/url.js` keeps in its closure, written with `Cx::set_index` (`crates/ep9_vm/src/abi/index.rs:45`), 9 Cx calls; (b) a `Uint32Array(9)` written with `set_value_in_buffer` (`crates/ep9_vm/src/abi/typed.rs:269`), 9 Cx calls; (c) return `[href, c0..c8]` from `create_array_from_list` (`crates/ep9_vm/src/abi/mod.rs` creation section), 1 allocation. The holder must not be in the record (KEEP-SYM: user code reaches `K`).
- ada's offsets are byte offsets into href. A valid href is ASCII (hosts are punycode, the rest is percent-encoded), so a byte offset equals a UTF-16 index, and the JS getters can slice href as node's do (D).
- Out of P4b by need (D): `URLPattern`. node's form keeps compiled RegExps in C++ (`v8::Global<v8::RegExp>`): ep9 needs HH-1 (`Global<T>`) and HH-8 (host data slot), and neither is built (M: no `pub struct Global` in `crates/ep9_vm/src`; H40 hook list). The WPT gate has no `urlpattern` dir (M: DL 7056 "url + encoding"). The RegExp part must go through the VM: only `ep9_vm` may reach `ep9_regexp` (dep-guards check 14, M: `.github/scripts/dep-guards.sh:280-284`). So the port crate needs a regex-provider trait, filled later by `ep9_rt` with `Cx::regexp_create`/`regexp_exec` (`crates/ep9_vm/src/abi/regexp.rs:87`, `:107`).
- `URL.createObjectURL` refuses until Blob exists (scout:218, D).

### 1.5 Strings: forms, cost, options

VM string kinds (M: `crates/ep9_vm/src/string.rs:1-12`): SEQ_LATIN1 (1 byte per unit), SEQ_UTF16, CONS (rope), SLICED, THIN. Max length 2^29 - 24 units (M: `crates/ep9_vm/src/abi/mod.rs:691-698`). ada reads UTF-8 bytes (`std::string_view`).

| Way (all public `ep9_vm` items, so H40 rule A-2 allows them) | What it does | Cost (D unless marked) |
|---|---|---|
| `cx.to_rust_string(v)` | ToString, then a new UTF-8 `String`; a lone surrogate becomes U+FFFD (`abi/mod.rs:726-729`; `string.rs:1154-1156`, M) | 1 heap allocation + 1 pass over the units. Same result as node's `Utf8Value` (the USVString step the URL standard wants) |
| `cx.flatten(s)` + `cx.json_units(flat)` | the units in place, no copy: `JsStr::Latin1(&[u8])` or `JsStr::Utf16(&[u16])`, any flat kind (`abi/json_parse.rs:56-79`; `string.rs:1612-1618`, M) | 0 copies for a Latin-1 string whose bytes are all below 0x80 (an ASCII scan, SIMD-able). The view borrows `&Cx`: the parse must make no `&mut Cx` call while it holds it, so the port API must be pure: `&[u8] -> owned result`. A rope pays one flatten (a GC point) first |
| UTF-16 or non-ASCII Latin-1 input | transcode into a reused `Vec<u8>`, then parse | 1 pass; no allocation once the buffer is warm. H40 rule 3 forbids only `Local`/`Args`/`Rest`/`Value` in Rust statics, so a byte buffer is allowed (M: H40 rule 3) |
| `cx.new_string(&str)` for href (ASCII) | `is_ascii` then a SEQ_LATIN1 copy (`string.rs:835-841`, M) | 1 pass + 1 copy; non-ASCII text (domainToUnicode) goes through `encode_utf16` into a `Vec<u16>` first |
| return the input string | when href equals the ASCII input bytes (node's `reuse_input`) | 0 allocations; one byte compare |
| H19 external strings (kinds 6-7 reserved) | a Rust-owned href with no copy | not built; H19 "external strings" freezes at M4 exit (R37:144, CF-7; M: `string.rs:16-17`) |

- The name `json_units` says JSON (route JSON-PARSE-FAST), but the method reads any flat string (M). A neutral alias in `ep9_vm` is an append on the switch path list (D; section 2.1). Use the JSON name first; it costs nothing.
- Per-call host overhead in ep9 is not measured in this read (G: tens of ns). node v26 has V8 fast calls only for `canParse` (M: `src/node_url.cc:326-368`).

---

## 2. Repo rules for the new crate

### 2.1 Where the port lives: 3 options

The switch path list (M: `S/m2/m16/fwd/plan.md:86-87`): `ep9_vm`, `ep9_bytecode`, bytecodegen, `ep9_heap`, `ep9_platform`, `Cargo.lock`, the oxc pin. On the list = merge only in a window after a gate read, with R-C 0 (DL RD-7). Off the list = merge on green CI + review. The root `Cargo.lock` is a switch-list path (M: `tools/xtask/src/m4_exit.rs:981-982`).

| | A: root member `crates/ep9_url` | B: own workspace `crates/ep9_url` (the `ep9_inspector` form) | C: modules inside `ep9_rt` (`src/web/url/`) |
|---|---|---|---|
| Root `Cargo.lock` | changes: on the switch list | no change (root `exclude` gets a line) | no change |
| `ep9_rt` changes | path dep: rt-guards `DEPS` (`ALLOWED_DEPS`, `.github/scripts/rt-guards.mjs:44`) and lane rule A-2 change; `LOCK` passes (the root lock has the package) | path dep: rt-guards `DEPS` + A-2 change; `lock-extra.txt` names `ep9_url` (rt-guards `LOCK`, `:12-18`) | none in guards |
| `unsafe` for SIMD loads | allowed with `deny` + one allowed module (the `ep9_math` / `ep9_cli` form) | same | not allowed: rt-guards `FORBID` = no `unsafe` in `src` (M: `rt-guards.mjs:23-24`); SWAR only |
| Tests | `cargo test --workspace` | own CI steps (as `ep9_inspector` at the end of the `rt` job, M: `.github/workflows/ci.yml:1828-1835`) | inside the `rt` legs (windows debug leg timeout 151 min, M: DL RT-CI-LEGS) |
| Fuzz target (cargo-fuzz in `fuzz/`, own workspace) | path dep | path dep | needs the whole runtime |
| wasm32 build of the parser | yes | yes | no |
| At the S6 join | stays | becomes a root member with `ep9_rt` | stays |

D: B is best now. It is off the switch list, it has a precedent (`crates/ep9_inspector/Cargo.toml:10-16`: "the root Cargo.lock and the ep9 graph do not change"), it keeps the parser free of JS values, and it lets a fuzz target and Rust data tests reach it. G: a path dependency from one own-workspace crate (`ep9_rt`) to another (`ep9_url`) is new in the repo; cargo ignores the `[workspace]` table of a dependency, so it should work. Check with one `cargo check` on the VM.

### 2.2 The rules a new crate meets (M unless marked)

| Rule | Value | Cite |
|---|---|---|
| Toolchain, MSRV | channel 1.99.1; `rust-version = "1.99"`; edition 2024 | `rust-toolchain.toml`; `Cargo.toml:17-22` |
| Package keys | root members: `version.workspace = true` etc. + `[lints] workspace = true` (`crates/ep9_rx1/Cargo.toml`); an own workspace writes the 5 keys out and sets lints in `lib.rs` (`crates/ep9_inspector/Cargo.toml:1-16`) | as cited |
| Licence key | `MIT OR Apache-2.0` | P12 §1.1 |
| Workspace lints | `unsafe_op_in_unsafe_fn = "deny"`; clippy `undocumented_unsafe_blocks = "warn"` with `-D warnings` in CI (every unsafe block needs a true `// SAFETY:`) | `Cargo.toml:80-86` |
| `unsafe` habit | `#![forbid(unsafe_code)]` in 12 `lib.rs` files (incl. `ep9_rx1`, `ep9_rt`, `ep9_intl`, `ep9_inspector`); `#![deny(unsafe_code)]` in `ep9_math` (one fn: the fma dispatch, P08 §2), `ep9_unit`, `ep9_baseline`, and `ep9_cli` `main.rs` (only `reprl` opts out: dep-guards check 15) | `grep` of `crates/*/src/lib.rs`; `.github/scripts/dep-guards.sh:299-305` |
| Panic | `panic = "abort"` in release (H23): a panic on any URL input kills the process. So the port denies the `web/` clippy set (`unwrap_used`, `expect_used`, `indexing_slicing`, `panic`, `unreachable`) and gets a cargo-fuzz target | `Cargo.toml:90-97`; `crates/ep9_rt/src/web/mod.rs:64-70`; P10:166-177 (fuzz table) |
| `no_std` | not needed (only `ep9_value` is `no_std`); std is needed for `is_x86_feature_detected!` | `crates/ep9_value/src/lib.rs:14` |
| Dependencies | 0 (the `ep9_rx1`, `ep9_math`, `ep9_hints`, `ep9_masm` form). The owner rule: the `url` and `idna` crates are not the engine's URL parser (OL 2809). ICU4X is in the root graph only for `ep9_intl` (dep-guards check 25: the Intl-only ICU4X components have `ep9_intl` as their only dependent) | `.github/scripts/dep-guards.sh:130`, `:151`, `:454-456`, `:488` |
| New dep-guards checks (D) | (31) `deps_within 31 ep9_url` (0 normal + build deps); (32) no root member depends on `ep9_url` before the S6 join (the check 22 form). For option B, `member_exists` fails, so both pass with a note until the join (the "does not exist yet" form) | `.github/scripts/dep-guards.sh:102-118`, `:458-468` |
| Root `exclude` (option B) | add `crates/ep9_url`; dep-guards check 0 needs it, else every cargo command fails | `Cargo.toml:3-15`; `.github/scripts/dep-guards.sh:11-13` |
| ADR lint | a commit that touches an H-row crate needs `ADR: Hnn` or `ADR: none (<reason>)`. The lint reads the backticked crate names of each ADR "Crates" row. `ep9_url` is in no row, so its commits need no trailer; `ep9_rt` is in the H40 row, so `ep9_rt` commits need one | `tools/xtask/src/adr_lint.rs:14-25`, `:219`; `docs/adr/H40-runtime-host-contract.md:30` |
| P08 crate table | the plan row is `ep9_runtime` ("web APIs") for what is now `ep9_rt`; a new crate gets a row (the "New crates" rows list) | P08:87, :229 |

### 2.3 SIMD rules and the shared helper (M)

- User rules (memory `simd-rules`; DL M11-PLAN-D39, M16-PLAN-D26): detect at run time and dispatch, with a scalar body that gives the same result; x86-64, aarch64 and wasm32; wasm32 by `cfg(target_feature = "simd128")` and it must build with and without it; aarch64 checked on the Mac and on ep9-arm64, x86-64 on ep9-x64 with each body forced by name, run by the orchestrator. AVX-512 only behind run-time detect, as a leaf (MC-w43-6).
- The hub is `crates/ep9_platform/src/simd.rs`: one detection per process into an `AtomicU8`, one body table per hot loop (`SEARCH`, `JSON`, `SHA256`), the `EP9_SIMD=` force, `report()` (`simd.rs:1-45`). SSE2 counts as present on every x86-64 (`simd.rs:219-220`).
- Conflict (D): `ep9_platform` is on the switch path list, and `ep9_rt` may not depend on it (rt-guards `ALLOWED_DEPS`). So a URL body table in `ep9_platform` costs a window. A table inside `ep9_url` keeps detect-and-dispatch (std caches the CPU answer) but sits outside `EP9_SIMD` and `report()` unless the crate reads `EP9_SIMD` itself. This is an orchestrator call (open item O-3).
- ada's SIMD at v4.0.0 is compile-time only: `ADA_SSE2` / `ADA_NEON` / `ADA_LSX` / `ADA_RVV` macros, an SSSE3 table lookup and AVX-512 mask code in `checkers-inl.h` and `url_ip-inl.h` (M: `git grep` at v4.0.0 in `E:ada-url`). D: SSE2 and NEON bodies match the ep9 rule as "base features" (the `SearchBody::Sse2` precedent); SSSE3 and AVX-512 bodies need run-time detect.
- `unsafe` (M): the ep9 SIMD bodies use it today (`crates/ep9_vm/src/string/search.rs` 24 hits, `crates/ep9_platform/src/simd.rs` 13). A SWAR body (u64 words, the `JSON` table has one) needs none, so a first `forbid(unsafe_code)` port can use scalar + SWAR (D).

### 2.4 Licence duties for the port (M unless marked)

- ada is `MIT OR Apache-2.0` (`E:ada-url LICENSE-MIT`, `LICENSE-APACHE` at v4.0.0). It has no NOTICE file (M: `git ls-tree v4.0.0`), so Apache-2.0 §4(d) adds no duty. node ships only `deps/ada/LICENSE-MIT` (M: `ls E:node deps/ada`).
- ada source files carry no per-file copyright header (M: heads of `src/parser.cpp`, `include/ada/url_aggregator.h` at v4.0.0).
- ep9 rules (`THIRD-PARTY-LICENSE:21-26`): the porting PR adds the entry; each ported file keeps the original copyright and licence lines and adds "Ported for ep9 from <project> <path> at <commit>"; the full licence text follows the entry once per project; no NOTICE file. P12 §1.1: "The PR that copies or ports the code adds the entry."
- So (D): each ported file gets a header like the RX1 files (`crates/ep9_rx1/src/parser.rs:1-6`): "Ported for ep9 from ada-url <path> at <commit>. ada-url is MIT OR Apache-2.0: the text is in THIRD-PARTY-LICENSE (entry "ada-url")". The new entry "ada-url (MIT OR Apache-2.0)" gives Project, Ported (file list, tag and commit), Copyright (the line of ada's LICENSE-MIT), then the MIT text with that line and the Apache-2.0 text. The ada copyright line goes only there (task rule). Release notices: include the MIT notice (the Node.js row form).
- P12 §1.3 lists planned ports; it has no ada row (M: P12:37-54). D: add one row: ada-url | MIT OR Apache-2.0 | header line per file + entry | MIT notice in release notices.
- Earlier ports and how they record origin (M): RX1 = V8 at a named commit, one table of files in `crates/ep9_rx1/src/lib.rs:25-39` and the V8 entry (`THIRD-PARTY-LICENSE:190-270`); USP = node at v24.22.1 "no recorded source commit" (`THIRD-PARTY-LICENSE:528-541`); node tests at v26.14.0 (193c052e). Unicode tables are made by in-repo scripts from UCD files with a version constant (`crates/ep9_rx1/data/gen-tables.py`; `UCD_VERSION = "17.0.0"`, `crates/ep9_rx1/src/unicode_tables.rs:9`).
- Unicode version: H26 says "Unicode 17 everywhere" (M: `docs/adr/H26-toolchain-and-unicode.md:23`). ada v4.0.0 names `idna/15.0.0/IdnaMappingTable.txt` in a comment (M: `include/ada/unicode.h:55`). Which UCD version ada's IDNA tables hold is reader A's item; a mismatch with H26 is an open item (O-4).
- WPT test data (urltestdata.json etc.) is BSD-3-Clause (G: WPT's licence, not read here). Test data never ships (the P12 §1.3 test262 row form). Read it from the node-test sync (git-ignored) or copy it with an entry (D).
- ada's `AI_USAGE_POLICY.md` asks for a human in the loop for contributions to ada (M: its first paragraph). A port is not a contribution. Nothing goes to the ada project without the owner (task rule).

---

## 3. Gates and tests

### 3.1 M4 exit 4 (WPT part)

- P09:132: "node/test subset ≥ 80%. WPT url and encoding ≥ 90%." (M)
- DL 7056 (M4-PINS, M): the WPT pin rides the node-test pin (node v24.22.1, ce7aaf1c, `third_party/node-test.commit`, sparse sync). Unit = file (all subtests pass). The DOM-reason skips and the 6 node-limit skips leave the denominator: **52 files, at most 5 fail** (D in the row).
- Split (D): spec files at the pin url 28 + encoding 40 = 68 (M: `docs/research/33-m4-pins.md:35`); DOM skips url 3 + encoding 7 (`:36`); node-limit skips 6, all encoding (`:36`). So url 25 + encoding 27 = 52.
- The 5-fail budget is shared (D). Encoding: P1 ENC covers 16 of the 27 node-run encoding files (scout:238); 11 stream files need P6 (scout:221). So the URL side must get close to 25 of 25 (D).
- Known file-level risks on the url side (D from M): `urlsearchparams-constructor` has a FormData row (usp:219-222; FormData not planned); `historical.any.js` is a node "expected fail" ("searchParams on location object", `E:node test/wpt/status/url.cjs:4-10`), so the runner needs a rule for node's expected fails (O-6). node v26.14.0 itself: url 59 of 65 variants ran, 58 passed, 6 skipped, 1 expected fail; 7,277 subtests passed (M: `S/m2/m16/fwd/w7/webscout/wpt/wpt-url-run26.txt`, last lines).
- The url gate files (M: `ls E:node test/fixtures/wpt/url`, 28 at v26.14.0): 13 are URLSearchParams files (`url-searchparams`, `urlencoded-parser`, 11 `urlsearchparams-*`); the other 12 need the URL class or IDNA: `url-constructor`, `url-origin`, `url-setters`, `url-setters-stripping`, `url-statics-canparse`, `url-statics-parse`, `url-tojson`, `toascii`, `IdnaTestV2`, `IdnaTestV2-removed`, `historical`, `idlharness` (D).

### 3.2 node/test part

- DL 7056: the subset = the `test/parallel` files of the M4 modules + the 29 `test-whatwg-url-*` (M at v24.22.1 in the row). At v26.14.0 there are 31 `test-whatwg-url-*` and 18 `test-url-*` (M: `ls E:node test/parallel`). The v24 counts for `test-url-*` are not read (G: scout says 15, scout:25).
- 17 `test-whatwg-url-*searchparams*` files are already ported as e2e programs with the URL rows taken out (M: `ls crates/ep9_rt/tests/e2e/web`; header of `test-whatwg-url-custom-searchparams.js:1-5`). P4b can put the URL rows back (D).

### 3.3 Pins and runner today (M)

- No `third_party/node-test.commit` and no `scripts/sync-node-test.sh` yet (M: `ls third_party scripts`).
- No WPT runner in the repo (M: `ls tools`). `xtask m4-exit` says exit 4b "Producer: NOT BUILT: a WPT pin (third_party has none), a WPT runner, and the M4 web APIs (URL, TextEncoder, TextDecoder)" (`tools/xtask/tests/m4_exit/golden.md:59`; `tools/xtask/src/m4_exit.rs:274-290`).
- WPT ran only through local shims in scratch (usp:200-201, `S/m2/m16/fwd/w7/usp/wpt/run.mjs`). The scout's P0 WPT-RUN piece (runner, `tools/wpt/`, one ep9rt process per file, JSON for the 4b reader) is not built (scout:216, M; `ls tools`).

### 3.4 How tests run in `ep9_rt` today (M)

- `tests/e2e.rs`: each program in `tests/e2e/<group>/` runs once plain and once with `--gc-stress` (a GC before every allocation); `.out` is the stdout of node with `tests/node_driver.cjs`; `expected_outputs_match_node` checks every `.out` against node (`crates/ep9_rt/tests/e2e.rs:1-30`).
- CI: the `rt` job has 3 legs per target (debug, jitless, release), 12 jobs; timeouts 151/151/28 min (DL RT-CI-LEGS, M). Under `--gc-stress` the GC is 99.7% of the time (OL 2513, M).
- D: so the WPT data cases (thousands: 7,277 subtests in node's url run, M) must not run as gc-stress e2e programs. They belong in Rust tests of the port crate (fast, all 4 targets) and in the WPT runner (plain mode, report job).

### 3.5 Test layers for the port (D)

| Layer | What | Where |
|---|---|---|
| L1 Rust data tests | urltestdata.json, setters_tests.json, toascii.json, IdnaTestV2.json, percent-encoding.json against the port, no JS | `ep9_url` tests (data from the node-test sync, or copied with a licence entry) |
| L2 ada's own tests | the ada test cases that do not need C++ internals | `ep9_url` tests (reader A lists them) |
| L3 fuzz | no panic on any input; a round trip (href re-parses to itself); a cargo-fuzz target in `fuzz/` (`fuzz-smoke`, 60 s per target in CI, P10:166) | `fuzz/fuzz_targets/url.rs` |
| L4 differential | port against ada C++ on the same inputs. P11 D9 allows C++ "only in test and benchmark references that never ship" | a box job (no C++ build on the Mac) |
| L5 e2e | the URL rows of node's tests and new programs with node v24.22.1 `.out` | `crates/ep9_rt/tests/e2e/web/` |
| L6 WPT | url 25 + encoding 27 files, the file unit | the P0 runner; `xtask m4-exit` 4b |

### 3.6 Bench: how a URL speed check could run (M then D)

- `tools/bench/cross/run.mjs`: wall time in paired rounds (class M) and instruction counts (class R); engines `ep9`, `qjs`, `node-jitless`, `d8-jitless`, `brimstone`; `ep9` is required (`run.mjs:19`, `:121`, `:246`). It runs the `ep9` CLI, which has no URL (D: URL is in `ep9rt` only until the S6 join).
- `tools/bench/startup/cold.mjs` already runs `ep9rt` (subject B) against `node -e 0` (`cold.mjs:1-28`). The `ep9-bench` `--expect-stdout` rule refuses a wrong answer (`tools/bench/README.md`).
- D, a URL check in 2 levels: (1) crate level: a Rust bench of `ep9_url` on ada's URL lists against ada C++ on the same host (a box job; reader A names the lists); (2) runtime level: one JS workload (parse a fixed URL list N times, print a checksum) run by `ep9rt` and by node v24.22.1 with and without `--jitless`, paired rounds and `lib/stats.mjs`, with `--expect-stdout`. node's time is mostly ada C++ plus V8 string moves, so node's JIT matters less there (G). This needs an `ep9rt` engine entry in `cross/run.mjs` (a tools change, off the switch list).

---

## 4. ADR and records

- No ADR governs web APIs (M: the "Crates" rows of `docs/adr/H*.md`: H40 names `ep9_rt` and the `ep9_vm` hook points; no row names a web API or a URL crate). The ADR index gives one ADR per H row of P02 §6 (`docs/adr/README.md:3`, M). D: the port needs no new ADR.
- H40 (Draft, M: `H40-runtime-host-contract.md:26`) governs the runtime: hold rule (row 4: no `Local`/`Value` in Rust state), turn rule (row 3: a host function never starts a checkpoint), hook list (row 5). The port touches none of them (D, section 1.4). H40 Accept is an M4 exit scope item (R37:142, M).
- Lane rule A-2 ("`ep9_rt` imports only the 5 engine crates of `ep9_cli`, public items only", `docs/research/artifacts/31-m2-month16-lanes/rt/design.md:167`, M) is enforced by rt-guards `DEPS`, which cites it as "H40 rule A-2" (`rt-guards.mjs:19-21`, M). The oxc_resolver precedent (stage 2) added an exact registry pin there (M: `rt-guards.mjs:46`). D: an `ep9_url` path dep needs the same: a DL row + the rt-guards line + its self-test mutant.
- Rows the decision and the crate need (D):

| Row | Form | Content |
|---|---|---|
| DL `URL-ADA-PORT` | form v2 (at most 1,500 B, one evidence file with one sha256: DL RD-9) | the owner words; replaces the open choice of P07:23; pure Rust port of ada (tag to be fixed by R38: v4.0.0 = the ada of both reference nodes, or v4.1.1); no C++ binding; the `url`/`idna` crates are not the engine's parser; P11 D9 holds; D M6-ORCH-2809 |
| DL `URL-CRATE` (or inside the row above) | form v2 | the home (option B), 0 deps, the unsafe rule, dep-guards checks 31-32, rt-guards `DEPS` + `lock-extra.txt`, the A-2 amend |
| Plan note on P07:23 | a dated note so no line moves (the `P03:248` form: "**Note (2026-12-13, URL-ADA-PORT): ...**") | URL = a Rust port of ada-url; the row's "or url 2.5.8" ends |
| P08 §2 table | a row for `ep9_url` (purpose, unsafe, feature, binaries) | after the join it is linked into `ep9` (JIT and jitless) |
| P12 §1.3 | a row for the ada port | section 2.4 |
| `THIRD-PARTY-LICENSE` | entry "ada-url (MIT OR Apache-2.0)" in the porting PR | section 2.4 |
| scout P4b / P4c rows | P4b = the URL class on the ada port; P4c (url-crate fixes) ends | orchestrator text |
| routes | none exist for P4b (M) | e.g. URL-PORT, URL-STARTUP (lazy or code cache), URL-SPEED, URLPATTERN (after HH-1 + HH-8), URL-SIMD-TABLE (O-3) |

---

## 5. Roadmap (R37 draft, M unless marked)

- Lane L5 RT: exit cells "M4 exit 1, 3, 4 (the runtime)" (R37:713). Tokens a day: was 2.5 M, new 1.5 M (G; R37:418-422). Pause order, first to last: L7, L6, L8, **L5**, L4, L9, lane L1, L3 (R37:450).
- Seats: one "M4 seat" for "L5 (RT S5, S6), then L4, L6 by need" until eval lazy merges (aim 01-05, G), then 1 (R37:433-438). The cost: L4, L5, L6 share 1 seat (owner item OW-9, R37:442, :609). Mac compile slots: 2 (`cargo check` + fmt), one is L5's (R37:444).
- M4 exit read aim 2027-03 (G; R37:35, :178). 2 of 14 M4 cells done (R37:187, M via FP map-m4).
- Slot map 12-15 .. 01-15: Tue + Fri slots; 12-29 no merge under `crates` (R37:455-471). Option B (off the switch list) merges on green CI + review at a free line slot, so it does not need a gate window (D from DL RD-7).
- D, size: ada at v4.0.0 is 64 files, 34,026 lines with the IDNA tables (OL 2809, M there). The scout gave P4b on the `url` crate 4-6 agent-days (G); the port is larger by the parser + IDNA + tests (reader A/B size it).
- D, order inside L5 if the seat is shared: (1) crate skeleton + scalar parser + L1 data tests (no `ep9_rt` change, no slot need beyond `cargo check`); (2) host functions + the URL class in `lib/url.js` + e2e (needs the startup answer, O-1); (3) P0 WPT runner + node-test pin (a gate harness item, not L5 only); (4) `node:url` legacy parse/format; (5) SIMD bodies, speed check; (6) URLPattern after HH-1 + HH-8.

---

## 6. Open items (each needs an owner or orchestrator call, or a read)

| Id | Item | Default (D) |
|---|---|---|
| O-1 | Startup: the URL class in `lib/url.js` adds compile time at every boot (USP alone: +2.0 ms, M). Option E (lazy W7 globals) and RT-STARTUP-BUDGET are open. M4 exit 1 is `ep9 -e 0` ≤ 1.0x `node -e 0` | compile the URL class part lazily on the first `URL` use (the W6 `EventTarget` globals are lazy already, M: `tests/e2e.rs:31-32` ("the lazy web globals of map M4 W6, such as `EventTarget`")), or measure first; owner call because OC-W6 says data property |
| O-2 | ada tag: v4.0.0 (both reference nodes) or v4.1.1 (latest) | v4.0.0 for node-equal output; a bump row later (reader A) |
| O-3 | SIMD table home: `ep9_platform::simd` (switch list, `EP9_SIMD` force, `report()`) or inside `ep9_url` | inside `ep9_url` with its own `EP9_SIMD` read; base bodies first |
| O-4 | IDNA data version vs H26 "Unicode 17 everywhere" | regenerate the tables from UCD 17 with an in-repo script (the RX1 form), if reader A finds a lower version |
| O-5 | Output holder for the 9 offsets (array, Uint32Array, or a returned array) | measure the 3 on one micro-bench; pick the cheapest |
| O-6 | WPT runner rule for node's "expected fail" files (`historical.any.js`) and FormData in `urlsearchparams-constructor` | the M4-PINS skip rule covers DOM skips only; a DL clarify row is needed before the first 4b read |
| O-7 | `json_units` naming for a non-JSON reader | use it as is; an alias only in a later H0 window |
| O-8 | The path dep from `ep9_rt` to an own-workspace `ep9_url` is untested in this repo (G) | one `cargo check` of `ep9_rt` on the VM before the design is final |
