# R38: the Rust port of ada-url

- **Date.** 2026-12-13. ep9 at 069903f5 (the m2/m16 line).
- **Authority.** The owner's words of 2026-12-13, quoted exactly: "For URL implementation, our goal is port ada-url
  into Rust" (orchestrator record M6-ORCH-2809). The standing order, quoted exactly: "Don't ask me questions.
  Deepresearch and descide yourself". So the agent team decides the rest under the delegation of 2026-10-20. This
  file decides. It asks nothing.
- **Records.** 3 DL rows record the decisions (M): URL-ADA-PORT (the owner's words), URL-PORT-BASE and URL-CRATE (the
  agent team). Each row names this file as its evidence, with its sha256. Section 13 lists them with the routes.
- **Posts.** Nothing in this file is sent to the ada project. The owner decides every post.
- **Method.** 3 readers, a design, 2 critics (fidelity, repo rules) and a revision (M; Appendix A, Appendix B). The
  3 reader notes and the port table are in [artifacts/ada-port/](artifacts/ada-port/README.md).
- **Marks.** M = read or measured in this round (by a reader, the architect or a critic). "M now" = read again on
  2026-12-13 in the revision. D = derived from M facts. G = guess. In a table the mark in the last column covers
  every number of the row, unless a cell has its own mark.
- **Cite keys.** A cite is `key path:line`.
  - `a400` = the ada clone at tag v4.0.0 (b12a893a45809da8103bb4f1e2f6f5ee13f9100b).
  - `a411` = the ada clone at tag v4.1.1 (75f282df6bdc87dcb8c1e0b25065915cbe1b4a28).
  - `n26` = node v26.14.0 (193c052e).
  - `e9` = this repo at 069903f5.
  - DL = `docs/decisions-log.md`. P07 .. P12 = `docs/plan/NN-*.md`.
  - OL = the orchestrator log (not in the repo). `S/` = the orchestrator scratch root (not in the repo).
  - RA, RB, RC = the 3 reader notes: [read-ada-core.md](artifacts/ada-port/read-ada-core.md) (the ada core),
    [read-ada-idna-pattern.md](artifacts/ada-port/read-ada-idna-pattern.md) (ada's IDNA and URLPattern, and the test
    data), [read-ep9.md](artifacts/ada-port/read-ep9.md) (the ep9 side). "RA 5.1" is section 5.1 of reader A;
    "RB:22" is line 22 of reader B.
  - PT = [port-table.tsv](artifacts/ada-port/port-table.tsv), the port table of every ada source file.
  - R37 = the roadmap draft `S/m2/m16/r37/design-final.md` (not in the repo). Its rows are not on the line, so every
    R37 cell here is "R37 draft".
- **Labels (once).**
  - ada = ada-url, the C++ URL parser inside node.
  - `url_aggregator` = ada's URL type that node uses: one href buffer and 8 offsets into it. The port has only
    this type.
  - IDNA = Internationalized Domain Names in Applications: the step that maps a non-ASCII host to ASCII (`xn--`
    labels).
  - UTS 46 = Unicode Technical Standard 46, the IDNA processing that the URL Standard uses.
  - WPT = web-platform-tests. node keeps a copy of the WPT `url` folder in its test fixtures.
  - K-list = the node difference ledger, classes K1-K7 (section 2.3).
  - R-UCD = the Unicode-version rule of the URL tables (section 6.3).
  - Block A / B / C = the 3 blocks of the port train: A up to the URL class, B speed, C URLPattern (section 12.1).
  - U0 .. U6c = the phases, in order: U0, U1a, U1b, U1c, U2, U3, U4, U4b, U5a, U5b, U5c, U6a, U6b, U6c. The words
    "PR 3" and "PR 4a" belong to the T1 train (R37 draft:461), so R38 does not use them.

---

## 1. The answer

```text
                    JS (ep9_rt, embedded lib/url.js: a port of node's lib/internal/url.js)
  +-----------------------------------------------------------------------------------------+
  |  class URL { #context = { href, 8 offsets, scheme_type } ; getters slice href }          |
  |  class URLSearchParams (already there, piece P4a)   <-- hooks inside the same file -->   |
  +-------------------------+---------------------------------------------------------------+
                            | host functions  U4 : n.parse / canParse / update
                            |                 U4b: domainToASCII / domainToUnicode / pathToFileURL / getOrigin
  +-------------------------v---------------------------------------------------------------+
  |  ep9_rt  src/web/url.rs   (the port of node's src/node_url.cc; no unsafe; no JS call)    |
  |    string in : Latin-1 ASCII view -> 0 copies | else UTF-8 into a reused byte buffer     |
  |    string out: href is ASCII -> 1 Latin-1 copy, or the input string itself (0 copies)    |
  +-------------------------+---------------------------------------------------------------+
                            | &[u8] in, owned Url out (no Cx, no JS value type)
  +-------------------------v---------------------------------------------------------------+
  |  crates/ep9_url   own workspace, 0 dependencies   = the port of ada v4.1.1               |
  |    parser (state machine) | Url = Vec<u8> href + 8 x u32 + limit | host: IPv4, IPv6,     |
  |    opaque | idna (logic of a411; tables GENERATED in the repo from Unicode 17.0.0 files) |
  |    fast paths + SIMD bodies (run-time test, scalar twin each)        | pattern (last)    |
  +-----------------------------------------------------------------------------------------+
```

| Id | Decision | Mark |
|---|---|---|
| D-1 | Port base = ada **v4.1.1** (75f282df...). node ships v4.0.0; a ledger names the classes K1-K7 where results differ (section 2.3) | D |
| D-2 | One URL type only: `url_aggregator`. Not ported: `ada::url`, the C API, `url_search_params`, `url_pattern_list`, the std regex provider, the RVV, LSX and AVX-512 bodies, the table blob and its inflater. Of the 62 files of `include/` and `src/`: 40 in, 2 in part, 20 out (M: `port-table.tsv`) | D |
| D-3 | Home: a new crate `crates/ep9_url`, its own Cargo workspace, 0 dependencies, std | D |
| D-4 | Data model: `Vec<u8>` href (always ASCII) + 8 `u32` offsets + the length limit + 3 flags. Input is `&[u8]` | D |
| D-5 | `#![forbid(unsafe_code)]` until U5b. Then `deny` with one allowed module, `simd/`, and one `unsafe` form: the call of a `#[target_feature]` body after the run-time test of that feature | D |
| D-6 | IDNA tables: generated in the repo from pinned Unicode files, in ada's v4.1.1 layout, as Rust statics. Every table-derived constant is generated too. Not copied from ada. Not ICU4X | D |
| D-7 | Rule R-UCD: the Unicode version of the URL tables = the version of IdnaTestV2.json at the WPT pin. Today 17.0.0 (G until the pin's file is read). It does not move with the engine's Unicode move | D |
| D-8 | URL class = a JS port of node's class in `lib/url.js`; the state stays in JS. No new VM hook | D |
| D-9 | URLPattern: in scope, block C. Regex = a Rust trait; ep9's provider calls `Cx::regexp_create` and `Cx::regexp_exec`. Never the regress crate direct | D |
| D-10 | SIMD: 4 body tables inside `ep9_url`; x86-64 SSE2 and SSSE3, aarch64 NEON, each picked after a run-time test; wasm32 simd128 by build. Every body has a scalar twin and a differential test | D |
| D-11 | Speed aims (provisional, no gate host): `ep9_url` time per URL / ada 4.0.0 time per URL at most 1.00 on the geomean of the data sets (G). Runtime: a `new URL` loop, ep9rt / node 24.22.1 `--jitless` at most 1.00 (G) | G |
| D-12 | Lane L5 (RT), the M4 seat. 14 phases in 3 blocks: A (to the URL class), B (speed), C (URLPattern). About 29-36 agent-days (D from G cells) | G |
| D-13 | Upgrade path: `third_party/ada-url.commit` + a port map with upstream blob hashes + a diff review per ada release (route ADA-BUMP) | D |
| D-14 | Nothing is sent to the ada project. The owner decides every post | M (task rule) |
| D-15 | The length limit is not a global: `Options` at parse time, kept in the `Url`, read by the setters | D |
| D-16 | "The last ada port phase" of OL M6-ORCH-2811 = U5c, the end of block B. Block C runs after it | D |

---

## 2. Scope and version

### 2.1 The tag: v4.1.1

```text
            v4.0.0 (b12a893a, 2026-07-27)                    v4.1.1 (75f282df, 2026-11-19)
            = the ada in node 24.22.x and 26.14.0            = the latest tag
 logic      4 known wrong behaviours (below)                 fixed
 IDNA data  "IDNA 17.0.0", but 5 sections are older          IDNA 18.0.0, all sections one version
 SIMD       compile time only                                first run-time CPU test (SSSE3)
 setters    full URL copy for rollback on each call          no buffer change on failure
 fast paths 2                                                5, + 16-byte scanners
```

| Fact | Cite | Mark |
|---|---|---|
| node v26.14.0 ships ada 4.0.0. node v24.22.2 and v24.22.3 on the Mac also report ada 4.0.0; node v24.11.1 reports 3.3.0 | `n26 deps/ada/ada.h:11609`; `process.versions.ada` on 5 local node builds | M |
| CI uses node 24.22.1 as the reference node | `e9 .github/workflows/ci.yml:320` | M |
| The public URL API does not change from v4.0.0 to v4.1.1 | RA 1 (header diff) | M |
| v4.1.1 fixes 4 behaviours that v4.0.0 has: CheckBidi on ASCII labels, ContextJ, the NFC quick check, `has_opaque_path` for a drive letter against a `file:` base | RA 1.1; RB 1.5 | M |
| Every one of the 896 urltestdata cases of node v26.14.0's WPT fixture is in the v4.1.1 file with an equal expectation: 0 differ. The v4.1.1 file has 8 more cases | a script, run 2 times (architect, critic) | M |
| The 278 setters cases of node's fixture are all in the v4.1.1 file with equal expectations | script | M |
| IdnaTestV2.json: node's fixture = the v4.0.0 file (2,671 cases, 1,117 null). The v4.1.1 file has 2,676. Of the 2,671 common cases, 2 change result (both hold U+3E8AC, assigned in Unicode 18) | script | M |
| No ada tag has the fixed IDNA logic with Unicode 17 data (one commit changed both) | RB 1.5 | M |
| ada's table generator scripts are not in the ada repo | RB 1.4 | M |

Why v4.1.1 (D):

1. **Exact node output is not reachable from any tag.** The v4.0.0 tables mix Unicode versions (RB
   1.6, M) and cannot be made again (no generator, M). A port of v4.0.0 with clean tables already
   differs from node on non-ASCII hosts.
2. **The gate data agrees with v4.1.1.** The WPT files that M4 exit 4 reads test the standard. The
   v4.1.1 logic is tested by ada against a superset of the URL data. Only the IDNA table version
   must follow the pin (section 6).
3. **The fixes are standard fixes.** A port of v4.0.0 would copy 4 known bugs and then port their
   fixes at the first bump.
4. **Less code to make safe.** At v4.1.1 `parse_host` does not change the buffer on failure
   (`a411 src/url_aggregator.cpp:694-700`, M), so most setters need no rollback copy.
5. **The upgrade path only goes forward.** The next node line will carry a later ada (G).

Cost (D): `src/parser.cpp` grows from 1,331 to 2,897 lines (M). The extra lines are fast paths and
scanners. They are block B. The general state machine `parse_url_impl` is lines 1840-2897 of the
v4.1.1 file, 1,058 lines (D), and it is ported first.

### 2.2 In and out

The file list with line counts and blob hashes is PT, [port-table.tsv](artifacts/ada-port/port-table.tsv)
(62 files, 33,348 lines; in 40 files and 17,231 lines; in part 2 files and 7,101 lines; out 20 files
and 9,016 lines; M: a script over `git ls-tree -r v4.1.1 include src`, run now).

| Part of ada (a411) | In | Why | Mark |
|---|---|---|---|
| `parse<url_aggregator>`, `can_parse`, `href_from_file` | in | node's binding calls them (`n26 src/node_url.cc:303-324, 421-480, 647-768`) | M |
| `url_aggregator`: the 8 offsets, getters, 10 setters, `get_origin`, `clear_*`, `has_*`, `validate` | in | the type node uses | M |
| Host parser: domain, IPv4 (fast and general), IPv6, opaque host | in | | M |
| Percent-encode sets (7 bitmaps), `percent_encode`, `percent_decode` | in | | M |
| IDNA: `to_ascii`, `to_unicode`, map, NFC, punycode, label checks, identifier tables | in (logic) | tables are generated, section 6 | D |
| The v4.1.1 fast paths and scanners | in, block B | speed only; each gets a "fast = general" test | D |
| URLPattern (`url_pattern*`, `parser-inl.h`), 4,862 lines (D: sum of 9 M counts; the std regex provider, 87 lines, is out) | in, block C | node has a global `URLPattern`. Not in M4 exit 4 | M |
| `ada::url` (1,808 lines) | out | node uses it only in `format` and `domainTo*` (`n26 src/node_url.cc:237, 264, 386`); both are done on the one type (section 8.1) | D |
| `url_search_params` (575 lines) | out | node does not use it; ep9 has node's JS port (`e9 crates/ep9_rt/src/web/lib/url.js`) | M |
| `url_pattern_list` (2,443 lines) | out | ada-only, not a web standard, not in v4.0.0 | M |
| C API (`ada_c`), `expected.h`, `log.h`, `common_defs.h` macros | out | Rust has `Result`; no C surface | D |
| std regex provider | out | node does not use it | M |
| RVV and LSX bodies | out | no ep9 target | D |
| AVX-512 IPv4 and IPv6 kernels | out | ada compiles them only when the build sets the AVX-512 flags (RA 9.1). ep9 allows AVX-512 only as a run-time leaf. Reopen only with a measured need | D |
| The DEFLATE table blob, `inflate_raw`, the atomic table init, simdutf | out | the tables are Rust statics; Rust decodes UTF-8 | D |
| `set_max_input_length` (a global atomic) | changed | `Options { max_input_length: u32 }` at parse time; the `Url` keeps it (D-15, section 4.5). Default `u32::MAX` as ada (`a411 src/implementation.cpp:23-31`) | D |

### 2.3 The node difference ledger (K-list)

The port and node (ada 4.0.0) may give different results only in the named classes. Every other
difference is a bug in the port.

| K | Class | node (ada 4.0.0) | Port (a411 logic, UCD 17 tables) | Mark |
|---|---|---|---|---|
| K1 | An ASCII label in a Bidi domain, for example "1" in "1.ا" | accepted | rejected (CheckBidi on every label) | M (RA 1.1) |
| K2 | ContextJ (U+200C, U+200D) | the check returns "valid" at the first joiner after a virama; lists are short | full rule with Joining_Type | M (RB 1.2) |
| K3 | NFC quick check: a composite starter before a lower-class mark | taken as NFC: wrong punycode | normalized | M (RA 1.1) |
| K4 | A Windows drive letter against a `file:` base | `has_opaque_path` set: later setters refuse | not set | M (RA 1.1) |
| K5 | An ASCII `to_ascii` input above 16,384 bytes | rejected | accepted | M (RA 1.1) |
| K6 | Code points where the v4.0.0 tables are stale: 248 marks, 15,942 Bidi_Class entries, 46 CCC values, 20 decompositions | old data | UCD 17 | M (RB 1.6) |
| K7 | URLPattern: the 6 result changes of the v4.1 cycle: #1215 (file pattern, port 0), #1312 (string match with no base URL), #1313 (special pathnames on a special dummy URL), #1329 (braces with a longer prefix), #1351 (canonicalize: bare ":", opaque pathname, "'" in a search), #1309 (a regex engine error now passes through) | v4.0.0 code | fixed | M (`git log v4.0.0..v4.1.1` on the pattern files, now: 16 commits; 6 change results, 5 are `url_pattern_list` only, 3 are memory, 1 speed, 1 includes) |

K7 is **open in detail**: the input class and both results of each of its 6 lines are written at the
start of block C (route URL-K7), from a read of the 6 diffs.

Not K classes, and why (M: RA 1.1): the length-limit fixes (#1282, #1328, #1235) need a limit that
node never sets; #1320 (an aliasing input view) cannot happen with Rust borrows; #1244 is in
`ada::url` only; #1335 is an allocation size. The node differential checks these claims.

Rules (D):

1. A mismatch against node is a K row **only if** the port equals ada C++ v4.1.1 on that input, or
   the host has a code point that Unicode 17 does not assign. So a port bug in CheckBidi or ContextJ
   cannot hide as "K1" or "K2" (critic FIDELITY-1).
2. e2e programs whose `.out` comes from node do not use K inputs, or name the K row in a comment.
3. The ledger shrinks when the reference node ships ada 4.1 or later (route URL-NODE-LEDGER).

One limit note, not a K class (D): an href that passes 4,294,967,295 bytes at any step of a parse
is rejected by the port (section 4.3, rule P-3). ada lets its 32-bit offsets wrap there and rejects
at the final length check (`a411 src/parser.cpp:1861-1893`, M). The results are equal when the final
href is too long. They can differ only if the buffer shrinks again below the limit, and no test of
ada defines that case.

### 2.4 Upgrade path

```text
 third_party/ada-url.commit        one line: 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28   (the port base)
 scripts/sync-ada-url.sh           the form of the other sync-*.sh: a git-ignored checkout in
                                   third_party/ada-url/ at that commit (test data, reference source)
 crates/ep9_url/PORT.md            the port map: ada path | git blob hash at the pin | Rust module | state
                                   (it starts as a copy of port-table.tsv)
 route ADA-BUMP                    at each 14-day deps bump: read the ada tags (a public read).
                                   A new tag -> scripts/ada-port-diff.sh <tag> lists the upstream files
                                   whose blob hash moved -> a diff review -> one bump PR
```

One pin per checkout (`e9 docs/plan/08-repo.md:49`, M). So there is no side folder for a second ada
commit (critic REPO-12). The Unicode 17 `IdnaTestV2.json` comes from the node-test pin (section
9.2). The one check that needs the v4.0.0 source (section 6.2) runs once in U2 and keeps its output
as a research artifact.

Each upstream commit of a bump gets one class in the bump PR body (D):

| Class | Meaning | Act |
|---|---|---|
| L | logic of a ported file | port it, add its test |
| S | speed only | port it, or defer with a route row |
| N | a part that is out (section 2.2) | no act |
| U | IDNA table data | no act: ep9 makes its own tables (section 6) |
| T | test data | move the pin, run the data tests |

The pin moves only when classes L and T are done. The file headers name the tag (section 11).

---

## 3. The port table

Line counts are `wc -l` at v4.1.1 (M). The full file list is PT,
[port-table.tsv](artifacts/ada-port/port-table.tsv): 62 files; 40 in, 2 in part, 20 out (M). Rust sizes
are G.

| ada file (a411) | Lines | Rust module in `crates/ep9_url/src/` | Phase |
|---|---|---|---|
| `include/ada/errors.h` | 20 | `error.rs` (`ParseError`) | U1a |
| `include/ada/character_sets.h`, `-inl.h` | 24 + 523 | `character_sets.rs` (7 bitmaps, the `%XX` table) | U1a |
| `include/ada/scheme.h`, `-inl.h` | 86 + 128 | `scheme.rs` (`SchemeType`, the perfect hash, default ports) | U1a |
| `include/ada/url_components.h`, `-inl.h`, `src/url_components.cpp` | 95 + 86 + 50 | `components.rs` | U1a |
| `include/ada/checkers.h`, `-inl.h`, `src/checkers.cpp` | 132 + 252 + 124 | `checkers.rs` (no AVX-512 body) | U1a |
| `include/ada/unicode.h`, `-inl.h`, `src/unicode.cpp` | 253 + 55 + 717 | `unicode.rs` (lowercase, encode, decode, forbidden-byte tables, dot segments) | U1a |
| `include/ada/helpers.h`, `src/helpers.cpp` | 237 + 1,093 | `helpers.rs` (the scalar and table bodies) | U1a |
| `include/ada/url_ip-inl.h` | 294 | `ip.rs` (no AVX-512 body) | U1a |
| `include/ada/serializers.h`, `src/serializers.cpp` | 58 + 136 | `serializers.rs` | U1a |
| not in ada | - | `transcode.rs` (Latin-1 and UTF-16 to UTF-8, for the VM boundary) | U1a |
| `include/ada/state.h` | 138 | `state.rs` | U1b |
| `include/ada/url_base.h`, `-inl.h` | 148 + 36 | in `url.rs` (one type, no virtual base) | U1b |
| `include/ada/url_aggregator.h`, `-inl.h`, `src/url_aggregator.cpp` | 465 + 1,143 + 1,732 | `url.rs` (struct, getters, buffer edits, the shift helper), `host.rs` (`parse_host`, IPv4, IPv6, opaque, the ASCII half of `to_ascii`), `setters.rs` (U3) | U1b, U3 |
| `include/ada/parser.h`, `src/parser.cpp:1840-2897` | 104 + 1,058 | `parser.rs` (`parse_url_impl`, the `store_values = false` mode) | U1c |
| `include/ada/implementation.h`, `-inl.h`, `src/implementation.cpp` | 234 + 124 + 552 | `lib.rs` (`parse`, `can_parse`, `Options`); `href_from_file` and the limit (U3); the `can_parse` fast paths go to `fast.rs` (U5a) | U1c, U3, U5a |
| `include/ada/ada_idna.h`, `src/ada_idna.cpp` | 209 + 7,012 | `idna/` : `mod.rs`, `map.rs`, `normalize.rs`, `punycode.rs`, `validity.rs`, `to_ascii.rs`, `to_unicode.rs`, `identifier.rs`, `tables.rs` (generated). About 4,084 of the lines are blob hex (RB 1.1, M): not ported | U2 |
| `src/parser.cpp:1-1839` | 1,839 | `fast.rs` (class tables, scalar scanners, 3 fast paths), `simd/scan.rs` | U5a, U5b |
| `src/unicode_percent_encode.cpp` | 313 | `simd/pct.rs` | U5b |
| the SIMD parts of `src/unicode.cpp`, `src/helpers.cpp` | (inside the counts above) | `simd/tabs.rs`, `simd/delim.rs`, `simd/mod.rs` (test, tables, force, report) | U5b |
| the 9 pattern files (8 in, 1 part) | 4,862 (D) | `pattern/` : `init.rs`, `tokenizer.rs`, `parser.rs` (U6a); `mod.rs`, `component.rs`, `canonicalize.rs`, `regex.rs` (U6b) | U6a, U6b |

Size of the Rust port (G): core 4,500 lines, setters 1,200, IDNA logic 2,200 (+ a 700-line Python
generator and a 150-line check script), fast paths 1,500, SIMD 1,200, URLPattern 3,500, tests 6,000
(the in-scope ada test files alone are 5,265 lines, D: 2,484 + 380 + 149 + 496 + 1,756, each M).
Total about 14,100 lines of Rust without tests and about 20,000 with them (D from G), plus one
generated table file of about 1 MB of text (G).

Review rule (D): one module = one ada file where the table says so. Function names keep ada's names
in snake case. Each function doc names the ada function and line it comes from. No credit line and
no person handle of an ada comment is copied (the repo rule; critic REPO-13).

---

## 4. The crate

### 4.1 Name and home

- Name: `ep9_url`. It follows the `ep9_<part>` form of every crate in P08 §2. It is not the `url`
  crate and has no relation to it.
- Home: `crates/ep9_url`, **its own Cargo workspace** (the `ep9_inspector` form, `e9
  crates/ep9_inspector/Cargo.toml:10-16`, M). The root `Cargo.toml` `exclude` list gets
  `crates/ep9_url` (`e9 Cargo.toml:15`, M).
- Why not a root member (D): the root `Cargo.lock` is a switch-list path (RC 2.1, M), so a root
  member needs a gate window. Why not modules inside `ep9_rt` (D): rt-guards FORBID allows no
  `unsafe` in `ep9_rt` (M), a parser inside the runtime cannot have a cargo-fuzz target without the
  whole runtime, and it cannot build for wasm32.
- Dependencies: 0 normal, 0 build, 0 dev (the `ep9_inspector` and `ep9_hints` form; M: the
  inspector manifest, P08:81). The owner rule: the `url` and `idna` crates are not the engine's
  parser (OL M6-ORCH-2809, M).
- std, not `no_std` (D): `is_x86_feature_detected!` and the `EP9_SIMD` read need std.
- The crate has no execution mode: one build for JIT, jitless and hybrid (D).
- At the S6 join `ep9_url` becomes a root member together with `ep9_rt` (D).
- cargo accepts a path dependency between 2 own-workspace crates (M: the critic's 2-crate
  `cargo check`, 3 targets). So open item O-2 of the first draft is closed for cargo. The rt-guards
  LOCK half is checked in U1a.

Files that change (D from M facts; critic REPO-5, REPO-15, REPO-18):

| File | Change | Phase |
|---|---|---|
| `crates/ep9_url/Cargo.toml` | the package keys written out; `[workspace]`; no dependency table; a copy of the root `[profile.release]` and `[profile.dev-opt]` (a `[profile]` table applies only at a workspace root, M) | U1a |
| `crates/ep9_url/Cargo.lock` | committed (CI uses `--locked`; the inspector has one of 157 B, M) | U1a |
| `.gitignore` | the line `/crates/ep9_url/target/` | U1a |
| root `Cargo.toml` | `exclude` + `"crates/ep9_url"` | U1a |
| `.github/scripts/rt-guards.mjs` | a new check URLCRATE: the `ep9_url` manifest has no `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` or `[target.*]` entry, and its 2 profile tables equal the root ones; 1 self-test mutant per rule. The header comment of the file gets the URLCRATE line ("the 5 engine crates" is the `crates/ep9_rt/Cargo.toml` comment of the U4 row) | U1a |
| `.github/scripts/rt-guards.mjs` | DEPS: `ALLOWED_DEPS` + `ep9_url` (path `../ep9_url`), + 1 mutant. LOCK: `crates/ep9_rt/lock-extra.txt` + `ep9_url 0.0.0`. The comment in `crates/ep9_rt/Cargo.toml` is updated. The VEC rule already covers `web/url.rs` (every `Vec` names its element type; M: its file list, the URLSearchParams file of P4a) | U4 |
| `.github/scripts/dep-guards.sh` | checks 31 (0 dependencies) and 32 (no root member depends on `ep9_url`). **They pass with a "does not exist yet" note until the join**, because `deps_within` reads root members only (`e9 dep-guards.sh:95-107`, M). The real guard until then is URLCRATE | U1a |
| `.github/workflows/ci.yml` | named `ep9_url` steps (fmt, clippy `-D warnings`, rustdoc, tests in debug and release) with the ada sync and a cache entry; 2 wasm32 builds; the leg time is read again and the limit set by rule 25 | U1a |
| `docs/plan/08-repo.md` | a bracket note inside the `ep9_runtime` row (line 87) and a guard note in §7, each "in the cell so no line moves" | U1a |
| `docs/plan/12-governance.md` | the ada duty as a dated note after the last cited line of the file (no row is added to the §1.3 table) | U1a |
| `THIRD-PARTY-LICENSE` | the entry of section 11 | U1a |
| `.github/CODEOWNERS` | a line for `crates/ep9_url/src/simd/` (P10: 2 reviews on every `unsafe` change) | U5b |
| `fuzz/` | section 9.5 | U1c, U2, U3 |

The "Changes vs plan v1" table of P08 is history and is not touched (critic REPO-4).

### 4.2 Data model

```text
 pub struct Url {
     buffer: Vec<u8>,            // the href. Invariant I-1: every byte < 0x80
     components: UrlComponents,  // 8 x u32, ada's meaning and order
     max_len: u32,               // the length limit this Url was parsed with (ada: a global)
     scheme_type: SchemeType,    // Http 0, NotSpecial 1, Https 2, Ws 3, Ftp 4, Wss 5, File 6
     host_type: HostType,        // Default, Ipv4, Ipv6
     has_opaque_path: bool,
 }
 pub struct UrlComponents { protocol_end, username_end, host_start, host_end,
                            port, pathname_start, search_start, hash_start: u32 }
 pub const OMITTED: u32 = 0xFFFF_FFFF;

 https://user:pass@example.com:1234/foo/bar?baz#quux
       |     |    |          | ^^^^|       |   |
       |     |    |          | |   |       |   `- hash_start
       |     |    |          | |   |       `----- search_start
       |     |    |          | |   `------------- pathname_start
       |     |    |          | `----------------- port (the NUMBER)
       |     |    |          `------------------- host_end
       |     |    `------------------------------ host_start (AT the '@' when there are credentials)
       |     `----------------------------------- username_end
       `----------------------------------------- protocol_end (after ':')
```

- This is `url_aggregator` 1:1 (`a400 include/ada/url_components.h`; RA 4.1, M). The scheme type
  values are ada's and node's (`a400 include/ada/scheme.h:41-48`; `n26 lib/internal/url.js:196-199`,
  M). node's JS reads the same 9 numbers.
- No `is_valid` flag in the struct: an invalid parse is `Err`. ada also uses the flag as control
  flow inside the host parser and the setters; rule P-2 of section 4.3 maps that.
- **`Vec<u8>`, not `String` (D).** The href is always ASCII: every encode set covers C0 and
  0x7F-0xFF, and hosts are ASCII (RA 8, RA 13, M; the critic read `a411 src/unicode.cpp:317-334`).
  `Url::href() -> &str` uses `core::str::from_utf8` (one ASCII pass). `Url::as_bytes()` has no pass.
- Invariant I-1 (ASCII buffer) and I-2 (`validate()`: offsets ascend, `buffer[protocol_end - 1] ==
  b':'`, port below 65,536; ada's `check_offset_consistency`) are `debug_assert!` at the end of
  `parse` and of each setter, and hard checks in every fuzz target (D).
- Size: 24 + 32 + 4 + 3 = 63 bytes, padded to 64 on a 64-bit target (D).
- **An href can pass `u32`** (critic FIDELITY-4; the first draft was wrong here). A JS string is at
  most 2^29 - 24 = 536,870,888 units (`e9 crates/ep9_vm/src/abi/mod.rs:692`, M). One UTF-16 unit
  from U+0800 to U+FFFF is 3 UTF-8 bytes, and each byte becomes `%XX`: 9 href bytes per unit. So the
  worst href is 536,870,888 x 9 = 4,831,837,992 bytes (D), above 4,294,967,295. The UTF-8 input is
  1,610,612,664 bytes (D) and passes the input check. A Latin-1 input stays below: 6 bytes per unit,
  3,221,225,328 bytes (D). Rule P-3 handles it.

### 4.3 Errors, panics and the 3 port rules

| ada | Rust | Mark |
|---|---|---|
| `ada::result<T>` = `tl::expected<T, errors>`, one error value `type_error` | `Result<Url, ParseError>`; `ParseError` is one unit value (`#[non_exhaustive]` enum with `Invalid`) | D |
| `can_parse` returns bool | `bool` | D |
| setters return bool; `set_search`, `set_hash` return void | the same: `bool` and `()` | D |
| `to_ascii` returns an empty string on failure | `Result<String, IdnaError>` (one unit value) | D |
| `to_unicode` never fails for a label | `String` | D |
| `href_from_file` returns an empty string at the limit | `Option<Vec<u8>>` | D |
| `ADA_ASSERT_TRUE`, `ada_log` | `debug_assert!`; no logging | D |

**P-1, the offset shift (critic FIDELITY-3).** ada keeps a shift as a `uint32_t` that wraps:
`replace_and_resize` returns `input_size - current_length` (`a411
include/ada/url_aggregator-inl.h:108-128`, M), a wrapped negative number when the new text is
shorter, and every caller adds it to the later offsets. 3 comments say "unsigned arithmetic has
well-defined overflows" (`a411 src/url_aggregator.cpp:152, 177, 198`, M). In Rust:

```text
 a shift is an i64:  delta = new_len as i64 - old_len as i64
 one helper:         shift(offset: &mut u32, delta: i64, flow: &mut Flow)
                       skips OMITTED; computes offset as i64 + delta;
                       a result outside 0 ..= 0xFFFF_FFFE sets flow.too_long (rule P-3)
 no other code adds to or subtracts from a component offset.
 no saturating_* and no wrapping_* on a component offset: a source test (tests/guards.rs reads
 url.rs, host.rs, setters.rs, parser.rs with include_str!) fails on either word outside the helper.
 unit test: every buffer-edit helper with a shorter, an equal and a longer replacement.
```

**P-2, the `is_valid` side channel (critic FIDELITY-7).** Inside ada the flag is control flow: the
host and IP parsers do `return is_valid = false` (27 places, M now), `set_port` reads the flag
after `parse_port` and resets it, `set_host_or_hostname` saves and restores it (`a411
src/url_aggregator.cpp:361, 594, 617, 629, 649, 701, 729, 801`, M now: 8 reset or save lines). In
Rust: every ada function that writes `is_valid` returns `Result<(), ParseError>` or `bool`, and each
of those 8 ada lines is marked in the Rust code with a comment that names the ada line. The fuzz
target `url_setters` checks: after a failed setter, the URL equals its clone, and `parse(href)` of
it still gives the same URL.

**P-3, the length limit (critics FIDELITY-4, FIDELITY-5).**

```text
 limit        ada: one global atomic, read by parse, the setters, can_parse, href_from_file
              (a411 src/url_aggregator.cpp: 10 code lines, M now; src/implementation.cpp:426, 478, 491)
              ep9: Options { max_input_length } at parse; the Url keeps it as max_len; the setters
              and set_href read self.max_len. So needs_rollback_snapshot ports 1:1, and the 17
              setter tests of ada's tests/max_input_length.cpp port too (31 tests in the file, M now)
 limit math   in u64 (wasm32 has a 32-bit usize): buffer.len() + input_len * 3 + 16 > max_len
 where ada    at the same places: the input check, the exits of the parser, the end of each setter
 checks       (a buffer can shrink again inside a parse, so the port does NOT reject earlier)
 4 GiB        every write of buffer.len() into an offset goes through u32::try_from; a failure
              sets flow.too_long. flow.too_long ends the parse as Err, and ends a setter with the
              restored snapshot. The snapshot exists whenever a setter can pass 4 GiB (D: ada's own
              bound "3x + 16", M). Tests set a small crate-private hard bound, because no test
              input can reach 4 GiB.
```

Other C++ idioms and their Rust form (D; the critic's table, each row M in the ada source):

| ada idiom | Rust form |
|---|---|
| `(0xFFFFFFFF >> clz) + 1` for the reserve size wraps to 0 for an input of 2 GiB or more (`a411 src/parser.cpp:1978-1982`) | `checked_next_power_of_two`, else the input length |
| A view that points into a local owner (`tmp_buffer` + `url_data`) | `Cow<[u8]>` |
| A setter input that aliases the buffer (`helpers::overlaps`) | cannot happen: `&mut self` + `&[u8]` |
| A getter view used while the buffer changes (`a411 src/url_aggregator.cpp:659`) | copy first, or keep index ranges |
| Templates with `if constexpr` (`parse_url_impl<T, store_values>`, `set_host_or_hostname<bool>`, `percent_encode<bool>`) | a const generic `bool` or a `bool` argument |
| `friend` access between parser, URL type and pattern | `pub(crate)` |
| Pointer walks (NUL-ended mapping strings, `p[4] == ':'` probes, `memmove` in place) | slices and `.get()` |
| A lazy atomic table init with a spin wait | Rust statics, no init |
| `tl::expected`, `ada::unreachable()`, `std::from_chars`, `string::erase/insert/replace` | `Result`, a total `match`, a hand parse, `Vec::splice` |

Panic rule (D): a release build aborts on a panic (`panic = "abort"`, H23; `e9 Cargo.toml:97`, M).
A URL is user input. So `lib.rs` denies the `web/` lint set: `clippy::unwrap_used`, `expect_used`,
`indexing_slicing`, `panic`, `unreachable` (`e9 crates/ep9_rt/src/web/mod.rs:19-25`, M now). Slices
use `.get()`. One helper, `tables::at(&[T; 256], u8) -> T`, carries a local
`#[allow(clippy::indexing_slicing)]`: a `u8` index into a 256-entry array cannot fail.

Out of memory: as ada and as Rust std, an allocation failure ends the process (D).

### 4.4 `unsafe` policy

```text
 U1a .. U5a          #![forbid(unsafe_code)]            scalar + SWAR (u64 words) only
 U5b (SIMD)          #![deny(unsafe_code)] + one module, src/simd/, with #[allow(unsafe_code)]
                     on ONE form only (each block has a true // SAFETY: line):

   U-1  the call of a #[target_feature(enable = "<f>")] body from the dispatcher
        proof: the body is picked only after the run-time test of <f> gave true:
          is_x86_feature_detected!("sse2")     is_x86_feature_detected!("ssse3")
          is_aarch64_feature_detected!("neon")
```

Why every x86-64 and aarch64 body has the attribute, also for a base feature (critic REPO-3; checked
again now with rustc 1.100.1 on the Mac, metadata only, no build, M):

| Check | Result | Mark |
|---|---|---|
| A NEON or SSE2 intrinsic in a plain function, no `unsafe` | error E0133: "the neon target feature being enabled in the build configuration does not remove the requirement to list it in `#[target_feature]`" (the same for sse2) | M |
| The same intrinsics inside a `#[target_feature]` function (table lookup, compare, narrow, movemask; a vector made from 2 `u64` words) | compiles with no `unsafe` | M |
| A call of that function from plain code | error E0133: the call needs `unsafe` | M |
| A wasm32 SIMD intrinsic in a plain function, with and without `+simd128` | compiles in both builds, no `unsafe` | M |

- So the form of the repo today is the form here: `Path::Sse2 => unsafe { x86::find_u8_sse2(hay, b) }`
  (`e9 crates/ep9_vm/src/string/search.rs:201, 274-275`, M now). The hub tests NEON at run time too
  (`e9 crates/ep9_platform/src/simd.rs:131`, M now). The test is cached by std. It meets the owner
  rule "every SIMD path keeps runtime detect and dispatch" (DL M16-PLAN-D26, M now) to the letter.
- Count (D from the table of section 5.2): 11 bodies need U-1 (3 sse2, 4 ssse3, 4 neon). With one
  dispatch per function there are at most 26 `unsafe` call sites: url-tabs 3 x 1 function, url-delim
  3 x 2, url-scan 3 x 5, url-pct 2 x 1.
- No second form. The first draft held "U-2, an unaligned 16-byte load". It is not needed: a vector
  made from 2 `u64` words is safe (row 2 above).
- No raw pointer arithmetic. No read past the end of a slice: the tail of an input is a `&[u8; 16]`
  window that ends at the slice end (ada re-reads the last 16 bytes the same way, RA 9.1, M), or a
  copied 16-byte stack block for inputs under 16 bytes.
- The simd128 bodies need no `unsafe` (row 4). Their guard is in section 5.2.
- The workspace lints `unsafe_op_in_unsafe_fn = "deny"` and `undocumented_unsafe_blocks` (with
  `-D warnings`) are copied into `lib.rs`, because the root lint table does not reach an own
  workspace (M).
- `ep9_rt` keeps `#![forbid(unsafe_code)]`. It gets no `unsafe` from this route.

### 4.5 Public API for `ep9_rt`

```rust
// crates/ep9_url/src/lib.rs (names are final; bodies are the port)
pub struct Options { pub max_input_length: u32 }            // Default: u32::MAX, as ada
pub fn parse(input: &[u8], base: Option<&Url>) -> Result<Url, ParseError>;
pub fn parse_with(input: &[u8], base: Option<&Url>, options: &Options) -> Result<Url, ParseError>;
pub fn can_parse(input: &[u8], base: Option<&[u8]>) -> bool;
pub fn can_parse_with(input: &[u8], base: Option<&[u8]>, options: &Options) -> bool;
pub fn href_from_file(path: &[u8]) -> Option<Vec<u8>>;
pub fn href_from_file_with(path: &[u8], options: &Options) -> Option<Vec<u8>>;

impl Url {                                   // Clone
    pub fn as_bytes(&self) -> &[u8];         // the href, ASCII
    pub fn href(&self) -> &str;
    pub fn components(&self) -> &UrlComponents;
    pub fn scheme_type(&self) -> SchemeType;
    pub fn max_input_length(&self) -> u32;   // the limit this Url was parsed with
    pub fn protocol(&self) -> &str;          // + username, password, host, hostname, port,
                                             //   pathname, search, hash
    pub fn origin(&self) -> String;
    pub fn set_href(&mut self, input: &[u8]) -> bool;   // + set_protocol, set_username,
                                             //   set_password, set_host, set_hostname, set_port,
                                             //   set_pathname
    pub fn set_search(&mut self, input: &[u8]);
    pub fn set_hash(&mut self, input: &[u8]);
    pub fn clear_port(&mut self);            // + clear_search, clear_hash
    pub fn has_credentials(&self) -> bool;   // + the other has_* of ada
    pub fn validate(&self) -> bool;          // ada's validate(): tests and fuzz
}
pub mod idna {
    pub const UNICODE_VERSION: (u8, u8, u8);
    pub fn to_ascii(domain: &[u8]) -> Result<String, IdnaError>;
    pub fn to_unicode(domain: &str) -> String;
}
pub mod transcode {
    pub fn latin1_to_utf8(bytes: &[u8], out: &mut Vec<u8>);
    pub fn utf16_to_utf8_lossy(units: &[u16], out: &mut Vec<u8>);   // a lone surrogate -> U+FFFD
}
pub mod simd { pub fn report() -> String; }  // from U5b
pub mod pattern { /* U6a, U6b; section 7 */ }
```

- Input contract, as ada (RA 11, M): the bytes are UTF-8. Invalid UTF-8 cannot cause undefined
  behaviour in Rust: outside the host the bytes at or above 0x80 are percent-encoded one by one, and
  in the host the IDNA step fails (D).
- `to_ascii` takes bytes, because a host can hold percent-decoded bytes that are not UTF-8.
  `to_unicode` takes `&str` (critic FIDELITY-11): it keeps a label "as it is" when a step fails
  (`a411 src/ada_idna.cpp:6815-6900`, M now), and a `String` cannot keep bytes that are not UTF-8.
  Every caller of section 8.1 has valid UTF-8.
- Inside `idna/` a code point is a `u32`, as ada's `char32_t`: `punycode_to_utf32` can give a
  surrogate or a value above 0x10FFFF, and `map` rejects it later (`a411 src/ada_idna.cpp:5819-5886`,
  M now). The 2 edges convert.
- No `&mut Cx`, no `Local`, no callback: the API is pure. That lets `ep9_rt` hold a zero-copy view
  of a VM string during the parse (section 5.1).
- The logic of node's binding is a port of node's `src/node_url.cc`. It lives in `ep9_rt`, under the
  Node.js licence entry. `ep9_url` holds only ported ada code (D). So each crate has one origin.

---

## 5. The string boundary and SIMD

### 5.1 The string boundary

```text
 JS string argument
     |  cx.flatten(s)                      (a rope pays one flatten; a GC point; BEFORE the view)
     v
 cx.json_units(flat) -> JsStr::Latin1(&[u8]) | JsStr::Utf16(&[u16])     borrows &Cx, 0 copies
     |
     +-- Latin1 and bytes.is_ascii()   ------------------------->  ep9_url::parse(bytes, base)     0 copies
     +-- Latin1 with a byte >= 0x80    -- latin1_to_utf8 ------->  parse(&scratch, base)           1 pass
     +-- Utf16                         -- utf16_to_utf8_lossy -->  parse(&scratch, base)           1 pass
     |                                                              |
     |   (no &mut Cx call while the view lives; the result is owned) v
     |                                                           Url (owned)
     v
 href out:  url.as_bytes() == the ASCII input bytes  ->  return the INPUT string     0 allocations
            else                                     ->  cx.new_string(url.href())   1 Latin-1 copy
 9 numbers: written to the holder (section 8.1)
```

| Fact | Cite | Mark |
|---|---|---|
| `Cx::flatten`, `Cx::json_units` (a view of any flat string), `Cx::new_string(&str)`, `Cx::new_string_utf16`, `Cx::to_rust_string` are public | `e9 crates/ep9_vm/src/abi/mod.rs:693, 702, 716, 727`; `abi/json_parse.rs:77` | M |
| There is no public `new_string_latin1(&[u8])` on `Cx` | grep of `e9 crates/ep9_vm/src/abi/*.rs` | M |
| node parses a one-byte ASCII V8 string in place and returns the input string when the href equals it | `n26 src/node_url.cc:39-67, 466-473` | M |
| A lone surrogate becomes U+FFFD in node (`Utf8Value`) | RC 1.3 | M |
| A Rust static may hold a byte buffer (H40 rule 3 forbids only `Local`, `Args`, `Rest`, `Value`) | RC 1.5 | M |

- The scratch buffer is one `thread_local!` `RefCell<Vec<u8>>` in `ep9_rt` (safe code): no
  allocation once it is warm (D).
- Passes over the bytes for a 100-byte ASCII URL (D): in: 1 (`is_ascii`). Out: 1 compare when the
  href equals the input; else `from_utf8` + `is_ascii` inside `new_string` + the copy. A public `Cx`
  method that makes a Latin-1 string from ASCII bytes would remove 2 passes. It is an append to
  `ep9_vm` (a switch-list path), so it is a route (URL-VM-LATIN1), taken only if the speed read
  shows a need.
- `update(href, action, value)`: the href is always ASCII Latin-1, so its input path is always the
  zero-copy one (D).

### 5.2 SIMD

Rules that apply (M: DL M16-PLAN-D26, read now; RC 2.3): test at run time and dispatch; a scalar
body with the same result; x86-64, aarch64 and wasm32; wasm32 is a build fact; aarch64 runs on the
Mac (light) and on the arm64 VM; x86-64 on the x64 VM with each body forced by name, run by the
orchestrator; AVX-512 only as a run-time leaf.

```text
 table       ada source (a411)                                        bodies                          scalar twin
 ---------   ------------------------------------------------------   -----------------------------   -----------------
 url-tabs    src/unicode.cpp has_tabs_or_newline                      swar sse2 ssse3 neon simd128    byte loop
 url-delim   src/helpers.cpp find_next_host_delimiter(_special)       sse2 ssse3 neon simd128         256-entry table loop
 url-scan    src/parser.cpp:421-979 scan_plain_host, scan_path_run,   sse2 ssse3 neon simd128         class-table loop
             scan_query_run, scan_hash_run, authority_has_at
 url-pct     src/unicode_percent_encode.cpp (suffix of 48+ bytes)     ssse3 neon simd128              bitmap loop

 test        x86-64   sse2 and ssse3: is_x86_feature_detected!, once each
             aarch64  neon: is_aarch64_feature_detected!, once
             wasm32   simd128 = a build fact: 2 builds
 pick        one AtomicU8 per table, set at the first use from the tests and from EP9_SIMD
 force       EP9_SIMD items "url-scan=ssse3", or a bare body name ("scalar" forces every table),
             the grammar of the hub (e9 crates/ep9_platform/src/simd.rs:28-41, M)
 report      ep9_url::simd::report(): "SIMD-REPORT-URL target=<arch> ssse3=yes|no url-tabs=<body> ..."
```

| Decision | Why | Mark |
|---|---|---|
| The tables live in `ep9_url`, not in `ep9_platform::simd` | `ep9_platform` is on the switch list and `ep9_rt` may not depend on it (RC 2.3, M). A 0-dependency crate cannot name the hub. At the join the tables move to the hub (route URL-SIMD-HUB) | D |
| The bodies are ada's, one for one. ada has no wasm body (0 hits for `wasm_` in `a411 src include`), so the 4 simd128 bodies are new ep9 code | | M, D |
| The simd128 tab body is written from the NEON form | the tab scan uses the raw input byte as the table index. `pshufb` reads the low 4 bits for 0x10-0x7F; `i8x16_swizzle` gives 0 there, as NEON `vqtbl1q_u8` does. The result is equal only because the compare is against the full byte (`a411 src/unicode.cpp:70-147`, M now; critic FIDELITY-15) | D |
| The simd128 percent-encode body is written from the SSSE3 form (2 lookups) | the NEON body uses a 32-byte table (`vqtbl2q_u8`), which has no single wasm instruction (`a411 src/unicode_percent_encode.cpp:122-131, 186`, M now) | D |
| The nibble tables are built by a `const fn` from the scalar class tables, with a const assert | ada does the same so that scalar and vector cannot disagree (`a411 src/parser.cpp:144-197`, M) | D |
| No AVX2 body | ada has none; add one only after a measurement | D |
| Inputs under 16 bytes use the scalar body | as ada (RA 9.1, M) | D |
| The NEON "any match" test is an integer compare | ada's double compare was wrong under flush-to-zero (#1289, #1311; RA 1.2, M) | D |

The scalar-twin test (one per table; it runs for every body the host has, each forced by name):

1. Exhaustive small: every byte value at every position 0-64 of buffers of length 0-80 (D sizes).
2. Random, from a fixed seed, with the stop bytes of the table placed at random: 20,000 buffers of
   length 0-4,096 per body in CI, debug and release (G); 1,000,000 as a VM job per SIMD PR (G); 200
   under Miri (G).
3. Corpus: every input of the WPT data files.
4. Compare: the index and the flags equal the scalar result, exactly.

Why 2 sizes (critic REPO-10, D): 1,000,000 buffers with a mean of 2,048 bytes are about 2.0 GiB per
body. An x86-64 host has 8 non-scalar bodies (D: 3 + 2 + 2 + 1), in debug and again in release. The
release leg limit is 30 min (M now).

Who runs what (critic REPO-22; DL M16-PLAN-D26):

| Host | Run | By |
|---|---|---|
| Mac | part 1 only (one filter name), neon, swar, scalar | the implementer |
| ep9-arm64 | the full twin test: neon, swar, scalar | the implementer, through the queue |
| ep9-x64 | the full twin test with each body forced (sse2, ssse3, swar, scalar); the report lines go into the row | the orchestrator |
| CI linux-x64 | `cargo test --target wasm32-wasip1` of the twin tests under a small `node:wasi` runner script, simd128 on and off (node 24.22.1 is in that job, M) | CI, every run |

The wasm "off" build (critic REPO-14): a simd128 intrinsic compiles also without `+simd128` (M now),
so "both builds pass" proves nothing. 2 guards: the simd128 module is declared only under
`cfg(all(target_arch = "wasm32", target_feature = "simd128"))` (a source test), and a test that the
report line of the "off" build names no simd128 body.

ada shipped 3 SIMD or fast-path bugs in the v4.1 cycle and fixed them (RA 1.2, M). The twin test is
the guard against the same class.

---

## 6. Data tables

### 6.1 Decision

**Generate the tables in the repo from pinned Unicode files, in ada's v4.1.1 layout, as Rust
statics.** Do not copy ada's blob. Do not use ICU4X.

| Option | Verdict | Why | Mark |
|---|---|---|---|
| Copy the v4.0.0 blob | no | 5 sections are stale (RB 1.6, M); no generator, so no update | D |
| Copy the v4.1.1 blob | no | Unicode 18: the Unicode 17 IdnaTestV2.json fails 2 of its 2,671 cases, and the gate unit is the file. No generator | D |
| ICU4X at run time | no | dep-guards check 25 and rt-guards DEPS forbid it (RB 1.7, M); ICU4X 2.4 is Unicode 18 (M); it is not ada's structure | D |
| Generate from ICU4X baked data | no | Unicode 18 only | D |
| **Generate from Unicode files** | **yes** | one version for all sections; the `ep9_rx1` form (`e9 crates/ep9_rx1/data/gen-tables.py`, M now); the version is an input | D |

### 6.2 The generator

```text
 crates/ep9_url/data/fetch-ucd.sh <dir>      fetches the pinned files (a public read), checks each sha256
 crates/ep9_url/data/gen-idna-tables.py <dir>  >  crates/ep9_url/src/idna/tables.rs
 crates/ep9_url/data/gen-idna-tables.py <dir> --check   compares with the committed file (CI)

 inputs (one Unicode version; the version line of each file that has one must agree):
   IdnaMappingTable.txt            (new pin)    UTS 46 status + mapping
   UnicodeData.txt                 (pinned for ep9_rx1; it has no version line: its sha256 is the proof)
   DerivedNormalizationProps.txt   (pinned for ep9_rx1)   Full_Composition_Exclusion
   DerivedCoreProperties.txt       (pinned for ep9_rx1)   ID_Start, ID_Continue
   DerivedBidiClass.txt            (new pin)    Bidi_Class
   DerivedJoiningType.txt          (new pin)    Joining_Type
 outputs: Rust statics in ada's v4.1.1 layout (RB 1.3):
   idna stage1 (u16 per 64 code points), stage2 blocks, bool blocks, UTF-8 mapping strings
   NFD index / block / data, CCC index / block, NFC index / block / data
   ID_Start, ID_Continue ranges; Bidi start / end / value; combining ranges; Joining_Type ranges
   pub const UNICODE_VERSION
   EVERY table-derived constant: IDNA_LOW_RANGE_END, the 2 high-ignored bounds, the block column
   counts. Table sizes are .len() of the statics, never a number in the logic source.
```

**Constants (critic FIDELITY-2).** The v4.1.1 source holds `IDNA_LOW_RANGE_END = 0x3FC40` next to
the lookup code (`a411 src/ada_idna.cpp:5130-5140`, M now). It is "derived from the highest
non-disallowed code point", so it is Unicode 18 data. The Unicode 17 value is 0x33480 (M, RB 1.3);
the Unicode 17 stage 1 has 3,282 entries against 4,081 (M, RB 1.3). A hand copy of 0x3FC40 would
read stage 1 past its end for U+33480..U+3FC3F. 8 more constants are table sizes
(`a411 src/ada_idna.cpp:4900-4911`, M now). Rules: the generator writes them all; a const assert
`stage1.len() == (IDNA_LOW_RANGE_END >> 6) as usize`; `PORT.md` says "no numeric constant of the ada
table headers is copied by hand"; 2 unit cases, U+3347F and U+33480 (the last table code point and
the first one above it at Unicode 17).

| Fact | Value | Mark |
|---|---|---|
| ep9 already pins 3 of the 6 inputs at UCD 17.0.0, with sha256 lines; the input files are not in the repo | `e9 THIRD-PARTY-LICENSE:446-460`; `ls e9 crates/ep9_rx1/data` now | M |
| 3 generator inputs are new, + 1 test file (`IdnaTestV2.txt`, section 9.2): 4 new fetches (D). They are not in any local clone. The U2 implementer fetches them once from the Unicode site (a public read; the paths are G) and adds their sha256 lines | | M, G |
| Size in the binary | about 220-230 KB of read-only data (G; the inflated ada tables are 224,608 B at v4.0.0 and 216,077 B at v4.1.1, M) | G |
| Size in the repo | one generated `.rs` file of about 1 MB (G). Precedent: `e9 crates/ep9_rx1/src/unicode_sets.rs` is 699,075 B (M) | G |
| No DEFLATE, no lazy init, no heap table | ada's blob is 62-65 KB compressed (M). The docs name no binary size budget for URL (RB 5.3). Port `inflate_raw` later only if a size budget asks (route URL-TABLE-SIZE) | D |

Why ada's layout (D): the lookup code then ports line for line, and each section can be compared
with ada's blobs.

Trust in the generated file (critic REPO-16):

```text
 one time, in U2     crates/ep9_url/data/check-against-ada.py <ada_idna.cpp>
                     (a rewrite: reader B's decoders stayed in a session scratch folder, RB:22, M)
                     it inflates ada's blob (Python zlib, raw DEFLATE) and compares section by section:
   at Unicode 17.0.0:  mapping, ID_Start, ID_Continue      == the v4.0.0 blob, every code point
                       combining, Bidi, CCC, decomposition,
                       Joining_Type                        == the v4.1.1 blob, on every code point
                                                              assigned in UCD 17
                     every other difference is printed and explained in the PR, or it is a generator bug.
                     the output file is kept as docs/research/artifacts/ada-port/u2-table-check.txt
 every CI run        the dependency-guards job: fetch-ucd.sh (one retry, the cldr-tables form,
                     e9 ci.yml:1079-1083, M now), then gen-idna-tables.py --check
 .gitattributes      crates/ep9_url/src/idna/tables.rs linguist-generated
```

### 6.3 The Unicode-version rule (R-UCD)

```text
 R-UCD   ep9_url::idna::UNICODE_VERSION = the Unicode version of IdnaTestV2.json at the WPT pin
         (the node-test pin of DL M4-PINS). Today: 17.0.0.
         It moves only when the WPT pin moves to a fixture made from a later Unicode version:
         one generator run + new sha256 lines + the data tests.
         It does NOT move with the engine's Unicode version (H26).
```

| Fact | Cite | Mark |
|---|---|---|
| node v26.14.0's IdnaTestV2.json is byte-equal to ada v4.0.0's, whose tables say IDNA 17.0.0 | RB 4.1; `a400 src/ada_idna.cpp:4873` | M |
| That file is a Unicode 17 file by its code points: 3 cases with CJK Extension J code points have a non-null output; the 2 U+3E8AC cases are null | the critic's script | M |
| The file names no Unicode version | `n26 test/fixtures/wpt/url/resources/IdnaTestV2.json:1-3` | M |
| The gate pin is node v24.22.1 (ce7aaf1c), `third_party/node-test.commit`, a sparse sync. It is decided and not built | DL M4-PINS (`e9 docs/decisions-log.md:7056`, M now); `ls e9 third_party` now | M |
| The fixture of node v24.22.1 is not in the local clone | RB 5.1 | M |
| So "17.0.0 at the gate pin" is G until the pin's file is read (route URL-PIN-CHECK) | | G |
| H26 says "Unicode 17 everywhere" today | `e9 docs/adr/H26-toolchain-and-unicode.md:23`, M now | M |
| The roadmap draft has UNICODE18-MOVE (an H26 rewrite) at the 01-08 slot (aim) | R37 draft:468; `S/m2/routes.tsv:515` | M |

So after 01-08 the engine can be at Unicode 18 while the URL tables stay at 17 (D). That is right:
with Unicode 18 tables the pin's IdnaTestV2 file fails.

Where the rule lives (critic REPO-17): in the DL row URL-PORT-BASE. Until UNICODE18-MOVE rewrites
H26, H26 is at 17 and there is no conflict, so this route touches no ADR. The UNICODE18-MOVE rewrite
PR adds one sentence that names R-UCD (route URL-UCD-RULE). The first draft's fall-back "a clarify
line on H26" is dropped: a new exception to "everywhere" is not a clarify.

The ID_Start and ID_Continue sections (URLPattern group names) come from the same generator run and
version. A 1-version gap to the engine's identifier tables is accepted (D).

---

## 7. URLPattern (block C)

| Fact | Cite | Mark |
|---|---|---|
| ada: `url_pattern<regex_provider>`; the provider is a C++20 concept with 3 static functions (`create_instance`, `regex_search`, `regex_match`) | `a400 include/ada/url_pattern_regex.h` | M |
| ada compiles a regex only for a component of type REGEXP. For EMPTY, EXACT_MATCH and FULL_WILDCARD it stores a default-built regex | `a411 include/ada/url_pattern-inl.h:283-321`, M now | M |
| The constructor-string parser compiles one more protocol component only to test the special-scheme flag | `a411 include/ada/url_pattern_helpers-inl.h:875-898`, M now | M |
| node v26.14.0: the provider holds a V8 `RegExp`; flags `v` + `s`, + `i` for `ignoreCase` | `n26 src/node_url_pattern.cc:76-99` | M |
| node's binding throws 4 codes: `ERR_CONSTRUCT_CALL_REQUIRED` (1 site), `ERR_INVALID_ARG_TYPE` (8), `ERR_INVALID_URL_PATTERN` (1), `ERR_OPERATION_FAILED` (2) | count of `THROW_ERR_*` in `n26 src/node_url_pattern.cc`, now | M |
| WPT `urlpattern` is not in the M4 gate | DL M4-PINS | M |
| Only `ep9_vm` may depend on `ep9_regexp` and `ep9_rx1` | `e9 .github/scripts/dep-guards.sh:280-298, 458-468` (RB 3.4) | M |
| `Cx::regexp_create(proto, pattern, flags)` and `Cx::regexp_exec(re, s, index)` are public; `v` is known | `e9 crates/ep9_vm/src/abi/regexp.rs:87, 107`; `e9 crates/ep9_regexp/src/lib.rs:59` | M |
| HH-1 (`Global<T>`) and HH-8 (host data slot) are on the H40 hook list and not built | `e9 docs/adr/H40-runtime-host-contract.md:56-58`; RC 1.4 | M |
| Every `ada::parse` in the pattern code is `parse<url_aggregator>` (7 sites) | the critic's read | M |

Decisions (D):

1. **The regex provider is ep9's own RegExp engine, through the public `ep9_vm` API.** Not the
   regress crate direct: the guards forbid it, and a URLPattern regex must behave as `new RegExp`
   does in the same engine.
2. **A Rust trait in `ep9_url::pattern`:**

   ```rust
   pub trait RegexProvider {
       type Regex;
       type Error;   // an engine error that must pass through (the v4.1.1 contract, #1309)
       fn create(&mut self, pattern: &str, ignore_case: bool) -> Result<Option<Self::Regex>, Self::Error>;
       fn search(&mut self, input: &str, re: &Self::Regex)
           -> Result<Option<Vec<Option<String>>>, Self::Error>;
       fn is_match(&mut self, input: &str, re: &Self::Regex) -> Result<bool, Self::Error>;
   }
   pub struct UrlPattern<R: RegexProvider> { /* 8 components, as ada */ }
   // a component holds Option<R::Regex>: None for EMPTY, EXACT_MATCH and FULL_WILDCARD
   ```

   `&mut self` replaces ada's static functions, because the ep9 provider must hold `&mut Cx`. One
   pattern makes 0 to 9 regexes (D: 8 components + the temporary protocol test), not 8 (critic
   FIDELITY-8). The temporary one is dropped after the flag test.
3. **Flags follow node:** `"vs"`, or `"vis"` with `ignoreCase`. The RegExp objects have a null
   prototype and never reach user code.
4. **State.** `UrlPattern<R>` is Rust data, and H40 rule 4 allows no `Local` in Rust state. The rule
   at the start of block C: if HH-8 is merged, the pattern lives in the host data slot of the
   URLPattern object. If not, it lives in a per-thread slab in `ep9_rt`; the JS object keeps the slab
   index and a JS array of its RegExp objects in private fields (the array can grow; the provider's
   `Regex` type is an index into it), and a `FinalizationRegistry` (present, M) frees the slab
   entry. The second form needs no new VM hook. Route URLPATTERN-HOSTDATA moves it to HH-8 later.
5. **Tests.** The crate tests cover the parts that need no regex: tokenizer, pattern parser,
   canonicalization, the generated regex source text (goldens), and the 3 component types that skip
   the regex. The 369 cases of urlpatterntestdata.json (equal in node's fixture and both ada tags, M)
   run in `ep9_rt` with the real engine.
6. **Ledger.** Block C starts with the K7 read (section 2.3). The e2e files of U6c avoid K7 inputs
   or name them in the file comment.
7. **Order:** after URL and after block B. It is not "the last ada port phase" of OL M6-ORCH-2811
   (D-16, section 12.2).

---

## 8. Runtime wiring

### 8.1 Host functions

They replace node's `internalBinding('url')` (`n26 src/node_url.cc:585-592`, M now: 7 methods +
`canParse`). They run no JS and throw nothing for a bad URL: the JS throws node's error.

| `n.` function | Arguments | Returns | Rust side (`ep9_rt/src/web/url.rs`) | Phase |
|---|---|---|---|---|
| `parse(input, base, out)` | string; string or undefined; holder | href, or `undefined` | parse the base first (owned), then the input; write the 9 numbers | U4 |
| `canParse(input, base)` | string; string or undefined | bool | `ep9_url::can_parse` | U4 |
| `update(href, action, value, out)` | string; 0-9; string | href, or `false` | parse the href, call the setter of the action (0 protocol, 1 host, 2 hostname, 3 port, 4 username, 5 password, 6 pathname, 7 search, 8 hash, 9 href; `n26 lib/internal/url.js:141-152`, M) | U4 |
| `domainToASCII(s)`, `domainToUnicode(s)` | string | string ("" on failure) | parse `ws://x`, `set_hostname(s)`, read the hostname (+ `idna::to_unicode`), as node (`n26 src/node_url.cc:224-276`, M) | U4b |
| `pathToFileURL(path, windows, hostname, out)` | string, bool, string or undefined | href, or `undefined` | node's `EncodePathChars` table (ported from node), then parse, `set_hostname` for a UNC host | U4b |
| `getOrigin(input)` | string | string, or `undefined` | `Url::origin` | U4b |
| `format(href, hash, unicode, search, auth)` | string, 4 bools | string | below | route NODE-URL |
| `toASCII(s)`, `toUnicode(s)` | string | string | `idna::to_ascii`, `idna::to_unicode`: only for the legacy `url.parse` | route NODE-URL |

Why the split (critic REPO-7; M now: `grep bindingUrl. n26 lib/internal/url.js`): the URL class
calls only `parse`, `update` and `canParse`. `domainTo*`, `pathToFileURL` and `getOrigin` are called
only by exports of the `node:url` module. `format`, `toASCII` and `toUnicode` are called only by the
legacy file `lib/url.js`. A host function merges in the phase that has its JS caller and its test.

- **The holder `out`** is a `Uint32Array(9)` that `lib/url.js` keeps in its closure and passes in
  (node's `urlComponents` form, `n26 src/node_url.cc:567-579`, M). Rust writes the 9 values with
  `Cx::set_value_in_buffer` (`e9 crates/ep9_vm/src/abi/typed.rs:269`, M). The holder is not in the
  record `K.mods` (debt KEEP-SYM: user code can reach `K`). U4 measures this form against a plain
  array and against a returned array, once, and keeps the fastest (G: the difference is small).
- **`format` on one type (D), for route NODE-URL.** node uses `ada::url` and clears fields
  (`n26 src/node_url.cc:370-419`, M). The port: clone the `Url`; `clear_hash()` if not `hash`;
  `clear_search()` if not `search`; `set_username(b"")` and `set_password(b"")` if not `auth`; then,
  if `unicode` and the URL has a hostname, build the result as href before the host +
  `to_unicode(hostname)` + href after the host. If the href does not parse, return the input, as
  node does. The fidelity critic read both sides and found the results equal (M, D). It is new code
  and not a copy, so node's `test-url-format-whatwg` cases are its check.

### 8.2 The URL class: a JS port, not native

```text
 lib/url.js today (1,262 lines, M now): URLSearchParams + helpers + error builders, one function expression
 lib/url.js after U4:                   + URLContext + class URL + isURL
                                        (about 500 lines of node's JS, G; node's file is 1,758 lines at
                                         v26.14.0, M now)
 lib/url.js after U4b:                  + domainToASCII, domainToUnicode, the file URL helpers
```

| Why a JS port | Mark |
|---|---|
| node keeps the state in JS: `href` + 9 numbers; the getters slice `href`; only parse and set call the binding (`n26 lib/internal/url.js:177-259`). The offsets are byte offsets, and the href is ASCII, so they are also JS string indexes | M |
| So Rust keeps no object between calls. H40 rule 4 holds with no new hook | D |
| The hooks between URL and URLSearchParams are closures of node's static blocks. They must stay inside the file function (KEEP-SYM), and the P4a file was written for that (`e9 crates/ep9_rt/src/web/url.rs:15-18`) | M |
| Brand checks, the order of argument conversions and node's error codes come with the port | D |
| A native class would need per-object Rust state and a second copy of the USP link | D |

Source of the port: node v24.22.1's `lib/internal/url.js`, read from the node binary as P4a did
(`e9 THIRD-PARTY-LICENSE:528-541`, M now), and diffed against the v26.14.0 clone. The
captured-built-ins policy RT-PRIMORDIALS of the P4a file applies to the new code.

2 hooks of node's URL class (critic REPO-21; the URL class lines are `n26 lib/internal/url.js:924`
and `:935`, M now):

| Hook | U4 |
|---|---|
| `markTransferMode(this, false, false)`: a URL cannot be cloned | in: `isURL` goes into the record, and `structuredClone` refuses a URL, as `isURLSearchParams` did for P4a |
| `[inspect.custom]` | in: the method is ported with the class. Its output test (`test-whatwg-url-custom-inspect.js`) needs `util.inspect`; the e2e file names that in its comment if `util.inspect` is not there |

### 8.3 The link URL <-> URLSearchParams

```text
 url.searchParams (getter, first use)
     -> new URLSearchParams(search of the context); setURLSearchParamsContext(params, url)
 params.append / delete / set / sort ...
     -> setURLSearchParamsModified(url)            marks #searchParamsModified (lazy; no parse yet)
 any URL getter or setter after that
     -> #ensureSearchParamsUpdated()               n.update(href, 7 /* search */, params.toString())
 url.search = v   or   url.href = v
     -> n.update(...); #updateContext(href, true)  -> setURLSearchParams(params, new search)
```

This is node's flow (`n26 lib/internal/url.js:889, 980, 1026, 1176`, M now). The 4 hook variables
exist in the P4a file as inner names with no URL side; U4 fills the URL side. The 22 "URL is not
defined" misses of the 11 URLSearchParams WPT files (RC 1.1, M) end with it.

### 8.4 Error codes

| Code | Class | Where | Phase | Mark |
|---|---|---|---|---|
| `ERR_INVALID_URL` | TypeError, own properties `input` and (if given) `base` | `new URL`, the `href` setter. The `input` text is the well-formed form of the input (node builds it from UTF-8, `n26 src/node_url.cc:619-645`), so the JS uses `toWellFormed` | U4 | M, D |
| `ERR_MISSING_ARGS` | TypeError | `new URL()`, `URL.canParse()`, `URL.parse()`, `domainTo*` | U4, U4b | M |
| `ERR_INVALID_THIS` | TypeError | getters and methods on a wrong receiver | U4 | M |
| `ERR_INVALID_ARG_TYPE`, `ERR_INVALID_ARG_VALUE` | TypeError | `fileURLToPath`, `pathToFileURL` | U4b | M |
| `ERR_INVALID_URL_SCHEME`, `ERR_INVALID_FILE_URL_HOST`, `ERR_INVALID_FILE_URL_PATH` | TypeError | the file URL helpers | U4b | M |
| `ERR_ARG_NOT_ITERABLE`, `ERR_INVALID_TUPLE` | TypeError | URLSearchParams (already ported) | - | M |
| `ERR_CONSTRUCT_CALL_REQUIRED`, `ERR_INVALID_ARG_TYPE`, `ERR_INVALID_URL_PATTERN`, `ERR_OPERATION_FAILED` | TypeError (node's classes) | the `URLPattern` global | U6c | M |

**U4b, the `node:url` WHATWG part (critic REPO-7).** `node:url` has no body today: a load throws
`ERR_UNKNOWN_BUILTIN_MODULE` (RC 1.1, M). `url` is an M4 module (`e9 docs/plan/07-runtime.md:22`, M
now). U4b gives the module its exports `URL`, `URLSearchParams`, `domainToASCII`, `domainToUnicode`,
`fileURLToPath`, `pathToFileURL`, `urlToHttpOptions`, with the 4 host functions of its rows above.
The legacy part (`parse`, `format`, `resolve`, the `Url` class; node's `lib/url.js`, 1,045 lines, M
now) is route NODE-URL (2-3 agent-days, G). It is not a port phase.

Not in U4 or U4b (D): `URL.createObjectURL` and `revokeObjectURL` (they need Blob; RC 1.4); the
global `URLPattern` (U6c).

**Startup (critic REPO-10).** Compiling `lib/url.js` moved `ep9rt -e 0` from 2.5 ms to 4.5 ms (M:
`e9 crates/ep9_rt/README.md:94-96`). Under `--gc-stress` the boot is 5.45 s per process (RC 1.1, M),
and 212 e2e programs boot once more there (M: the critic's `.out` count), so each +1 s of boot is
+212 s on that leg (D). The Windows debug leg is at about 75.5 min of a 151 min limit (M now:
`e9 ci.yml` matrix comment). U4 adds about 500 lines (G) to the eager library.

```text
 before U4 code:   one arm64 VM run of the gc-stress e2e test with a 500-line stub appended to
                   lib/url.js (route URL-STARTUP). Result: the leg time against today.
 stop rule:        above +10% of the leg time (G for the threshold), U4 does not merge the eager
                   form. It waits for a lever of route RT-STARTUP-BUDGET (a code cache of the
                   embedded libs, or lazy compile of inner functions).
 not a lever here: a lazy global. The owner call OC-W6 (data-property globals, eager) stands.
```

---

## 9. Tests and gates

### 9.1 Layers

```text
 L1  data tests in ep9_url (no JS)        WPT json + ada's extra json + IdnaTestV2.txt   every CI target, debug + release
 L2  ada's own unit tests, ported         basic_tests, max_input_length, ...             the same
 L3  property + twin tests                fast = general; SIMD body = scalar;            the same + forced bodies on the VMs
                                          a seeded mutation test (deterministic)
 L4  fuzz                                 cargo-fuzz targets that mirror ada's           month-end campaigns; smoke for 3
 L5  differential                         (b) port vs ada C++ v4.1.1 = THE exact oracle  VM jobs; a done line of U2, U3, U5a, U5b
                                          (a) port vs node, with the K classifier
 L6  e2e in ep9_rt                        node's test-whatwg-url-* + own files           the rt job (plain + --gc-stress)
 L7  WPT in ep9_rt                        url 25 gate files (+ encoding 27)              the WPT runner (route WPT-RUN)
```

### 9.2 L1 and L2: the data (counts M: RB 4.1, RB 4.2, and a count now where marked)

| Data file | Cases | Checked value |
|---|---|---|
| `urltestdata.json` (a411) | 904 (270 failures) | href and the 9 getters, or failure. Also the pin's file |
| `urltestdata-javascript-only.json` (a411) | 2 (M now; 1 at node v26.14.0's fixture) | the same. These are the only lone-surrogate cases: the 904 + 284 cases hold 0 (M: the critic's script). `url-constructor.any.js` and `url-origin.any.js` read both files (`n26 test/fixtures/wpt/url/url-constructor.any.js:54-55`, M now) |
| `setters_tests.json` (a411) | 284 | each setter, then the expected getters |
| `IdnaTestV2.json`, the Unicode 17 file (from the node-test pin) | 2,671 (1,117 null; M now) | 2 forms (below) |
| `IdnaTestV2.json` (a411, the Unicode 18 file) | 2,676 | the same 2 forms; a case is skipped only if its input holds a code point that the generated tables do not assign (the count is printed, not hand-listed) |
| `IdnaTestV2-removed.json` | 20 | all fail |
| `toascii.json` | 87 (19 null) | host parse and host setters |
| `ada_extra_urltestdata.json`, `ada_extra_setters_tests.json`, `ada_long_urltestdata.json`, `verifydnslength_tests.json` | 28, 18, 1, 17 | ada's own cases |
| `IdnaTestV2.txt` at Unicode 17.0.0 (new pin, from the Unicode site) | G: several thousand lines | the Bidi and joiner lines (below) |
| `urlpatterntestdata.json` | 369 | U6c, in `ep9_rt` |
| ada gtest files | 311 test macros at v4.1.1 | the cases that do not need `ada::url`, the C API, search params or the pattern list are ported as Rust tests; `PORT.md` lists each file with "ported / not (why)" |
| not used: `percent-encoding.json` | 7 (M now) | its WPT file is skipped by node's status file (M now) |

**The 2 forms of the IdnaTestV2 run (critic FIDELITY-10).** ada's test calls
`ada::unicode::to_ascii` direct (`a411 tests/wpt_url_tests.cpp:73-97`, M now). The gate file does a
full parse: `new URL("https://" + input + "/x")`, checks host, hostname, pathname and href, and
skips the empty input (`n26 test/fixtures/wpt/url/IdnaTestV2.any.js:5-24`, M now). The 2 forms
differ for an input with a URL delimiter, a tab or a space. L1 runs both. The done line of U2 counts
the WPT form.

**The Bidi rule has no reject-side data in the WPT file (critic FIDELITY-1; M now by a script on
the Unicode 17 file).** The file was made with `--exclude-bidi` (its line 2). 0 of its 2,671 cases
have a B1-B6 status. 208 cases hold an R, AL or AN character and 130 of them are valid, so only the
accept side is there. The ContextJ rule has data: 727 cases have a C1 or C2 status. The reject side
of CheckBidi is the K1 fix, the first reason for v4.1.1. So:

```text
 oracle 1   differential (b), port = ada C++ v4.1.1 (section 9.4): exact, a done line
 oracle 2   IdnaTestV2.txt at 17.0.0 (the Unicode file; it has the B1-B6, C1, C2 lines).
            Filter as the URL Standard sets the flags: ignore V2, V3, A4_1, A4_2, U1; skip pure
            ASCII inputs (ada only lowercases them: a411 src/ada_idna.cpp:6563-6566, M now).
            Line: 0 unexplained misses. A miss where the port equals ada C++ v4.1.1 stays: the goal
            is a port of ada. It is listed, and a draft goes to docs/upstream/ (the owner decides).
```

**The JSON reader (critics FIDELITY-9, REPO-9).** The crate has 0 dev-dependencies, the root lock has
no `serde_json` (M), and a reader that makes a Rust `String` cannot hold `\uD800`. So U1c adds
`tests/support/json.rs` (own code, about 300 lines, G): strings come out as UTF-16 units. Every L1
input goes through `transcode::utf16_to_utf8_lossy` and then `parse`. That is the one path that
tests the transcoder against gate data.

Data source (D): the tests read the git-ignored checkout `third_party/ada-url/tests/wpt`. No test
data is copied into the repo. CI runs the sync step and sets a variable that makes a missing folder
a failure; a local run without the folder prints a skip line. When the node-test pin exists, the
same tests also read the pin's `test/fixtures/wpt/url/resources`.

### 9.3 L6 and L7: the M4 gate

| Fact | Cite | Mark |
|---|---|---|
| M4 exit 4: "WPT url and encoding ≥ 90%"; unit = file; 52 files, at most 5 fail; url 25 + encoding 27 | P09:132 (M now); DL M4-PINS (M now); RC 3.1 | M, D |
| Of the 25 url files, 13 are URLSearchParams files and 12 need the URL class or IDNA | `ls n26 test/fixtures/wpt/url` now + node's status file | D |
| `xtask m4-exit` part 4b has no producer: "a WPT pin (third_party has none), a WPT runner, and the M4 web APIs" | `e9 tools/xtask/src/m4_exit.rs:285-292`, M now | M |
| The encoding side misses 11 stream files today | RC 3.1 | M |
| node tests at v26.14.0: 31 `test-whatwg-url-*` (18 searchparams files, 13 others), 15 `test-url-*`, 3 `test-urlpattern*`. The gate subset names 29 at the pin | `ls n26 test/parallel` now; DL M4-PINS | M |
| Of the 13 others: 3 call `require('url')` (canparse, invalidthis, properties), 2 use `--expose-internals` (canparse, custom-properties), 1 needs `util.inspect` (custom-inspect) | grep now | M |
| 17 `test-whatwg-url-*searchparams*` files are e2e programs today, with the URL rows taken out | RC 3.2 | M |
| e2e programs run plain and under `--gc-stress` | RC 3.4 | M |

What the port train gives, and what it does not (critic REPO-2):

```text
 the train gives     the URL class, the parser and IDNA, checked in CI by L1 (every WPT data case
                     as a Rust test) and L6 (e2e programs)
 the gate also needs N0  third_party/node-test.commit + scripts/sync-node-test.sh   (lane L2; route NODE-TEST-PIN)
                     W0  the WPT runner, tools/wpt/, a CI report job (plain mode)   (scout piece P0; route WPT-RUN)
                     the 11 encoding stream files (piece P6)
 so                  after U4 the url files can be COUNTED once W0 exists. The gate cannot be read
                     after U4: there is no "url half", the line is 52 files with at most 5 misses,
                     and the encoding side misses 11 today (D).
```

- N0 and W0 are lane pieces with their own routes and sizes (section 12.1). They are not port
  phases. Their edges are hard: U4 needs N0 for the e2e `.out` files of node 24.22.1's tests; the
  25-file count needs W0.
- U4 puts the URL rows back into the 17 files and adds the other `test-whatwg-url-*` files as e2e
  programs with `.out` from node 24.22.1. Each file has a comment that names the rows taken out and
  why (the P4a form). The 3 files that call `require('url')` land in U4b.
- The 25 url WPT files: a run with the local shim of P4a (`S/m2/m16/fwd/w7/usp/wpt/run.mjs`, not in
  the repo) is information only. It is not a done line, because CI cannot run it. The count becomes
  a CI fact with W0.
- The thousands of WPT data cases run as L1 Rust tests, not as `--gc-stress` e2e programs (D; under
  gc-stress the GC is 99.7% of the time, RC 3.4, M).
- Known file risks (critic REPO-19; `n26 test/wpt/status/url.cjs`, M now): `historical.any.js` is an
  "expected fail"; `toascii.window.js` has `skipTests` for the DOM rows; `urlsearchparams-constructor`
  has a FormData row; `idlharness.any.js` needs the IDL harness inputs (G for their state in ep9).
  The runner rule for the 4 is route WPT-EXPECTED-FAIL (a DL clarify row before the first 4b read).
  Until that row: 21 of 25 are sure aims (D), not 25.

### 9.4 L5: differential

```text
 tool   tools/url-ref/   (plain files; no cargo member; never built in CI)
          crates/ep9_url/examples/urldiff.rs   lines in -> lines out: href + 9 numbers, or "fail";
                                               also setter chains; it reads JSON lines with \uXXXX
                                               escapes (tabs, LF, CR and lone surrogates survive)
                                               and can emit the transcoded input as hex lines
          tools/url-ref/ada_ref.c              the same protocol on ada's C API, hex lines in
          tools/url-ref/node_ref.mjs           the same from node's `new URL`, JSON lines in
          tools/url-ref/compare.mjs            the classifier of section 2.3

 (b) port vs ada C++ v4.1.1   THE exact oracle. A C++ reference build of ada on the VM, from the
                              git-ignored checkout, never in the repo tree and never shipped
                              (P11 D9 allows references that never ship; the d8 builds of route
                              V8-138-PIN are the precedent). Route URL-REF-ADA.
       inputs   the WPT corpus + mutations from a fixed seed (1,000,000, G) + setter chains
       line     0 mismatches on inputs whose host has only code points assigned in UCD 17
       done     U2 (IDNA inputs), U3 (setter chains), U5a (the same corpus), U5b (the same corpus,
                each SIMD body forced)
       later    the fuzz corpora of url_parse, url_setters and url_idna go through (b) at each
                month-end campaign

 (a) port vs node (ada 4.0.0) node 24.22.1 on the arm64 VM; node 26.x as a second run.
       level 1  bytes: the same corpus. Every mismatch must be a K row by rule 1 of section 2.3.
                Line: 0 unexplained. Done line of U3.
       level 2  JS, after U4b: one script on ep9rt and on node for `new URL`, the 10 setters,
                `canParse`, `domainToASCII`, `domainToUnicode`; `url.format` with its 4 flags joins
                with route NODE-URL.
```

ada's own differential (its two URL types against each other, `a411 fuzz/parse.cc`, M now) is lost
with D-2. (b), (a) and the L3 tests replace it.

### 9.5 L3 and L4: the seeded test and the fuzz targets

**The seeded mutation test (L3; D).** A cargo test in `ep9_url`: 200,000 inputs (G) made from the
WPT inputs by a fixed-seed mutator, through `parse`, `validate()`, the re-parse check and
`can_parse`. It is deterministic, so it can fail only on the PR that changes the crate. It is the
panic guard that runs in CI from U1c, before any fuzz target is in the smoke job.

Fuzz targets (in `fuzz/fuzz_targets/`, the mirror of ada's `fuzz/*.cc`):

| ep9 target | Mirrors (a411) | Checks | Written in | In `FUZZ_SMOKE` |
|---|---|---|---|---|
| `url_parse` | `parse.cc` | no panic; I-1, I-2; `parse(href)` gives the same href; `can_parse` agrees with `parse`; the getters rebuild the href; with a base too; a random limit (`max_length.cc`) | U1c | yes, after its first clean run |
| `url_idna` | `idna.cc` | `to_ascii` of an ASCII result is a fixed point; punycode encode then decode gives the input; `to_unicode` never fails | U2 | yes, after its first clean run |
| `url_setters` | `parse.cc` (setter part), `basic_fuzzer.cpp` | a random setter chain keeps I-1 and I-2; rule P-2's check | U3 | yes, after its first clean run |
| `url_can_parse` | `can_parse.cc` | fast `can_parse` = the validation-only parse | U5a | no: month-end only |
| `url_fast_paths` | `simple_absolute.cc` | each fast path = the general path, byte for byte | U5a | no |
| `url_simd` | none (ep9's rule) | each body of each table = its scalar twin | U5b | no |
| `url_transcode` | `unicode.cc` (part) | the 2 transcoders against `String::from_utf16_lossy` and a char loop | U1c | no |
| `url_pattern` | `url_pattern.cc` | tokenizer, parser and canonicalize: no panic | U6b | no |
| not mirrored | `ada_c.cc`, `url_search_params.cc`, `url_pattern_list.cc`, `serializers.cc` (folded into `url_parse` hosts) | out of scope parts | | |

Venue and order (critic REPO-6):

| Fact | Cite | Mark |
|---|---|---|
| `fuzz-smoke` has a 30 min limit and 5 targets x 60 s = 300 s of mutation | `e9 .github/workflows/ci.yml:1194-1198`, now | M |
| `fuzz-smoke` runs on every change that is not docs only, for every lane | the job's `if:` line, now | M |
| The repo already keeps targets out of the smoke list ("month-end fuzz only, not in FUZZ_SMOKE") | `e9 fuzz/Cargo.toml:77`, now | M |
| The quiet week before the tag M3H: the 12-28 night must read 0 crash files or the tag moves | R37 draft:201-206 | M |
| An uncounted fuzz run gets one v2 row that names its job script | DL RD-9, now | M |

Rules (D):

1. A new target is first **built and replayed on its seeds** in CI (`-runs=0`), not mutated.
2. Its first mutation run is an uncounted VM run of 8 CPU-h (G) with its own v2 row, run by the
   orchestrator: at the first cycle health night after the tag M3H, or as its own run (route
   URL-FUZZ-FIRST). A target joins `FUZZ_SMOKE` only after that run is clean.
3. At most 3 URL targets are in `FUZZ_SMOKE`. The PR that adds them reads the job time again and
   sets the limit by rule 25.
4. No URL target joins `FUZZ_SMOKE` between 12-22 and the tag M3H. No URL target is in the counted M3
   campaign (its row names its targets).
5. **U4 does not merge before `url_parse`, `url_idna` and `url_setters` each had their first clean
   run.** U4 is the first phase that gives the parser to user JS.
6. Files that change with a target: `fuzz/Cargo.toml` (the target, the path dependency),
   `fuzz/Cargo.lock`, `fuzz/README.md` (the target table and its count), `fuzz/seeds/<target>/` (own
   seeds, not WPT copies), `fuzz/dict/url.dict` (own entries, written from the code point sets of the
   URL Standard; ada's `url.dict` is not copied), the `fuzz.yml` matrix, `ci.yml` `FUZZ_SMOKE`, and a
   bracket note in the P10 §4 table.

Triage of the 2 checks that ada does not have (critic FIDELITY-12). ada's `fuzz/parse.cc` has no
re-parse check (M now), and node's binding says in 2 comments that an ada href is not always parsed
again (`n26 src/node_url.cc:388-391, 499-501`, M). So a hit on "`parse(href)` gives the same href"
or on "a failed setter leaves the URL equal to its clone" is first run on ada C++ v4.1.1. Equal
result: keep the port, weaken the check for that class, write a draft in `docs/upstream/`.
Different result: a port bug.

Miri (D): until U5b the crate has `#![forbid(unsafe_code)]`, so Miri has no `unsafe` to check. From
U5b the `miri` CI job (`e9 ci.yml:1015`, M; limit 40 min, M) also runs the `simd` module tests of
`ep9_url` on Linux x64 at the Miri size; the bodies that Miri cannot run are `cfg_attr(miri,
ignore)` with the scalar body forced.

Release-profile rule (D): every new test passes in debug and in release.

### 9.6 Done, per phase

| Phase | Done when |
|---|---|
| U0 records | R38, its artifacts, the index rows, the P07 note and the 3 DL rows are merged; `adr-lint` part 4 has 0 FIX lines in CI |
| U1a crate + leaves | unit tests of each leaf pass on the 4 targets, debug and release; clippy, fmt, rustdoc clean; both wasm32 builds pass; rt-guards URLCRATE passes with its mutants; the CI leg time is read again |
| U1b url + host | the buffer-edit tests of rule P-1 pass; host tests (IPv4, IPv6, opaque, the ASCII half of `to_ascii`) pass |
| U1c parser | urltestdata: every case passes except those whose host, after percent-decoding, has a byte at or above 0x80 (the count is printed, not hand-listed); `validate()` holds on every success; the seeded mutation test passes; `url_parse` builds and replays its seeds |
| U2 IDNA | IdnaTestV2 at the pin 2,671 of 2,671 in the WPT form (or, if N0 is not there, the a411 file with the printed skip count, and route URL-PIN-CHECK stays open); removed 20 of 20; toascii 87 of 87; urltestdata 904 of 904; the IdnaTestV2.txt run has 0 unexplained misses; the table check of 3.2 has 0 unexplained lines; the CI `--check` step passes; differential (b) on IDNA inputs: 0 mismatches |
| U3 setters | setters 284 of 284 + 18; the ported ada tests pass, the limit tests too; differential (b) on setter chains: 0 mismatches; differential (a) level 1: 0 unexplained |
| U4 runtime | N0 is merged; the 3 fuzz targets had their first clean run; the URL-STARTUP result is under the stop rule; the `test-whatwg-url-*` e2e files that need no `node:url` equal node 24.22.1's output, plain and gc-stress, each with its "rows out" comment; rt-guards self-test passes with the new mutant; the `-e 0` time is measured |
| U4b `node:url` | the module loads; the 3 files that call `require('url')` and the `test-url-*` files of the WHATWG exports pass as e2e programs; differential (a) level 2: 0 unexplained |
| U5a fast paths | fast = general on the corpus and in 2 fuzz targets (built, seeds replayed); all L1 data still passes; differential (b): 0 mismatches |
| U5b SIMD | the twin test passes for every body: CI sizes in CI, the full size on ep9-arm64 and on ep9-x64 (forced, report lines kept); the wasm twin test passes in CI with simd128 on and off; differential (b) with each body forced: 0 mismatches |
| U5c speed read | the read row of section 10 is written (aim met, or the gap named with its next lever) |
| U6a pattern syntax | the K7 lines are written; tokenizer and pattern parser goldens pass |
| U6b pattern core | component, canonicalize and regex-source goldens pass; `url_pattern` builds and replays its seeds |
| U6c pattern runtime | urlpatterntestdata 369 cases, node's 3 `test-urlpattern*` files (outside K7) and the WPT `urlpattern` files that node runs pass in `ep9_rt` |

---

## 10. Speed

### 10.1 Aims (not gate lines)

```text
 S-A  crate      ep9_url::parse time per URL  /  ada C++ 4.0.0 time per URL   (the ada inside node)
                 aim: geomean over the data sets at most 1.00, no set above 1.10   (G)
                 also reported: the same ratio against ada C++ 4.1.1
 S-B  runtime    a JS loop of `new URL(s).href` over a fixed list, with a checksum
                 ep9rt / node 24.22.1 --jitless      aim: at most 1.00              (G)
                 also reported: against node with its JIT
 S-C  allocations  1 heap allocation per parse of an ASCII-host URL (the buffer), as ada (RA 10, M)
```

Status of the numbers (critic REPO-15; `e9 docs/plan/10-quality.md:156-158`, M now): no rented
cloud box is a gate host. A box reading is provisional, follows the box protocol, and never passes
or fails a speed line. So S-A and S-B are **aims**. The read row says "provisional (no gate host)"
and gives intervals. They gate no merge. Every speed number names its comparator version. The V8
13.8 comparator move (route V8-138-PIN) does not touch S-A.

Why S-A can hold (G): the port takes v4.1.1's fast paths and scanners, which ada added after 4.0.0
for speed (RA 1.3, M). Bounds checks and the lack of AVX-512 cost a little. Before U5a the scalar
port is expected above 1.0; that number is information only.

### 10.2 Data sets

| Id | Set | Where | Mark |
|---|---|---|---|
| DS1 | ada's `url-dataset` at commit 9749b92c, file `out.txt` | an external public repo (`a411 benchmarks/CMakeLists.txt:39`, M now). Pin: `third_party/bench-url-dataset.commit` (the `bench-*` form); its licence is read before the pin is added (G today); never copied | M |
| DS2 | the valid inputs of WPT `urltestdata.json` | the ada checkout | M |
| DS3 | the 9 URLs of `benchmarks/bbc_bench.cpp` | the ada checkout | M |
| DS4 | the 18-line list of `benchmarks/bench.cpp` | the ada checkout | M |
| DS5 | the inputs of node's `benchmark/url/whatwg-url-parse.js` and `whatwg-url-canParse.js` | information only; read from the node-test checkout if its sparse list adds `benchmark/url`; never copied | M |

### 10.3 How to measure

```text
 crates/ep9_url/examples/urlbench.rs      per set: paired rounds, ns per URL, ns per byte
                                          (an example of the crate: tools/bench is a root member,
                                           and a root member may not depend on ep9_url, check 32)
 tools/url-ref/ada_ref.c                  the same loop on ada's C API; built on the VM against ada
                                          4.0.0 and 4.1.1 with -O3; never shipped; its header says
                                          "never built in CI"
 tools/url-ref/url-new.js                 the S-B workload; ep9rt and node run it; --expect-stdout
                                          holds the checksum (the ep9-bench rule)
 profile      crates/ep9_url/Cargo.toml has a copy of the root [profile.release] (fat LTO, 1 codegen
              unit; e9 Cargo.toml:88-97, M now), kept equal by rt-guards URLCRATE
 hosts        ep9-x64 and ep9-arm64 through the VM queue. Never the Mac. Never inside a gate window.
 method       paired rounds and tools/bench/lib/stats.mjs (median of the paired ratios, the
              interval, the IQR void rule) for S-A and S-B; instruction counts (cachegrind or
              perf stat) next to wall time for S-A
 allocations  S-C is read with DHAT on the VM (G: valgrind is there for cachegrind). No counting
              allocator in the tree: it would be an `unsafe impl`
```

The cost of the VM string boundary is read as 4 workloads on one host (D): (1) a host function that
returns its argument; (2) + flatten, view and the ASCII scan; (3) + `ep9_url::parse`; (4) + the href
string and the 9 numbers. The steps between them are the costs. ada also reports instructions per
URL (`a411 benchmarks/benchmark_template.cpp:52-66`, M), so S-A has the same unit.

### 10.4 The work list

| Work | From | Phase |
|---|---|---|
| Reserve the smallest power of two above the input size, once | `a411 src/parser.cpp:1972-1982` | U1c |
| Path: no temp buffer per segment | a411 #1334 | U1c |
| Setters: no rollback copy unless `needs_rollback_snapshot` | `a411 src/url_aggregator.cpp:216-220` | U3 |
| `try_parse_simple_absolute`, `finish_simple_absolute_with_port`, `try_parse_simple_relative`, `can_parse` fast paths | `a411 src/parser.cpp:1010, 1284, 1659`; `src/implementation.cpp:88` | U5a |
| The 4 SIMD tables | section 5.2 | U5b |
| Boundary: zero-copy ASCII input, the reused scratch buffer, the input string as the result | section 5.1 | U4 |
| IDNA: stack arrays for labels up to 64 code points, heap above | ada uses 4 heap vectors per call (RA 10) | U2, only if S-A shows it |
| Later levers, each a route and not planned: a Latin-1 string constructor from bytes (URL-VM-LATIN1); one parse per setter in place of node's parse + set (it changes node's flow); host getters | | - |

---

## 11. Licence and origin

| Item | Rule | Mark |
|---|---|---|
| ada's licence | `MIT OR Apache-2.0` (`a411 LICENSE-MIT`, `LICENSE-APACHE`); no NOTICE file | M (RC 2.4) |
| ep9 takes **the MIT side** (critic REPO-13) | the house form for a dual-licensed source: "regress is licensed under MIT OR Apache-2.0. ep9 takes the MIT side" (`e9 THIRD-PARTY-LICENSE:335-348`, M now). The file holds no Apache-2.0 text today (0 hits for "Apache License", M now) | M |
| `THIRD-PARTY-LICENSE` | U1a adds the entry **"ada-url (MIT)"**: Project; Ported (the file list of `PORT.md`, the tag v4.1.1 and its full commit; the ported test cases; the amalgamated IDNA project inside `src/ada_idna.cpp` with its version v0.8.0, M via RA 1.3); Copyright: the first line of ada's `LICENSE-MIT` at the pin, copied exactly, then "ada-url is licensed under MIT OR Apache-2.0. ep9 takes the MIT side"; then ada's `LICENSE-MIT` text, once. The copyright line appears only there. The implementer reads the licence file of the IDNA project when the entry is written (it is not in the local clones, G) | D |
| File header of each ported file | `// Ported for ep9 from ada-url <path> at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).` and `// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").` ada's files carry no per-file copyright line to keep (RC 2.4, M) | D |
| Comments | no credit line and no person handle of an ada comment is copied (4 such lines in `a411 src/helpers.cpp`, 1 in `src/unicode.cpp`, M now) | D |
| Generated tables | the existing entry "Unicode Character Database (Unicode-3.0)" gets the new output file, the generator, the version and the sha256 lines of the inputs (the `ep9_rx1` form, `e9 THIRD-PARTY-LICENSE:434-460`, M now). `deny.toml` already allows Unicode-3.0 | D |
| node's JS and binding logic in `ep9_rt` | the existing "Node.js (MIT)" entry gets the new parts (the URL class, the `node_url.cc` logic, the e2e test files) | D |
| Fuzz dictionary and seeds | own files; ada's `url.dict` is not copied, so it needs no entry | D |
| WPT test data, the data sets | read from git-ignored checkouts; never copied, never shipped (the test262 form of P12 §1.3) | D |
| P12 §1.3 | U1a: a dated note after the last cited line of the file: "ada-url port (`crates/ep9_url`) : ada-url : MIT OR Apache-2.0, ep9 takes the MIT side : header line per file; entry in `THIRD-PARTY-LICENSE` : include the MIT notice in the release notices" | D |
| Posts | none. ada's AI policy asks for a human in the loop for contributions. A port is not a contribution. A bug found in ada during the port is written to `docs/upstream/` as a draft; the owner decides | M (task rule) |

---

## 12. Phases, seat, calendar, risks

### 12.1 The train

```text
 BLOCK A  the URL class (the M4 exit 4 need of the port)
   U0 records ─► U1a crate + leaves ─► U1b url + host ─► U1c parser ─► U2 IDNA ─► U3 setters ─► U4 URL class ─► U4b node:url
                                                            │              ▲            │           ▲
                 fuzz first runs (URL-FUZZ-FIRST) ◄─────────┴──────────────┼────────────┘           │
                 N0 node-test pin (lane L2, route NODE-TEST-PIN) ──────────┴───── hard for U4 ──────┤
                 ada C++ reference on the VM (route URL-REF-ADA) ─► the (b) done lines of U2, U3    │
                 URL-STARTUP stub run ──────────────────────────────────────────────────────────────┘
 BLOCK B  speed
   U5a fast paths ─► U5b SIMD ─► U5c speed read     ═► "the last ada port phase" (OL M6-ORCH-2811):
                                                        route ARCH-PERF-TOOLCHAIN starts here
 BLOCK C  URLPattern (after the trigger; beside the new focus)
   U6a syntax ─► U6b core ─► U6c runtime

 beside the train, not port phases:  W0 the WPT runner (route WPT-RUN)   NODE-URL the legacy node:url part
```

| Phase | Branch | Content | Size (G) | Agent-days (G) | On the switch list |
|---|---|---|---|---|---|
| U0 | `m2m16/r38-url-port` | R38 and the records of section 13 | docs | 0.5 | no |
| U1a | `m2m16/url-u1a` | crate, lock, guards, CI steps, pin + sync script, licence entry, the P08 and P12 notes, `PORT.md`; the leaf modules + `transcode.rs` | 2,300 lines | 2-2.5 | no |
| U1b | `m2m16/url-u1b` | `state`, `url` (with the shift helper), `host` | 1,700 lines | 1.5-2 | no |
| U1c | `m2m16/url-u1c` | `parser`, `lib`; the JSON reader; L1 urltestdata; the seeded mutation test; targets `url_parse`, `url_transcode` | 2,000 lines | 2-2.5 | no |
| U2 | `m2m16/url-u2` | the fetch script, the generator, `idna/`, the generated tables (their own review slice), the check script and its output, the CI `--check` step, L1 IDNA data in 2 forms, the IdnaTestV2.txt run, target `url_idna`, `tools/url-ref/` | 3,100 lines + 1 MB generated | 4-5 | no |
| U3 | `m2m16/url-u3` | setters, `origin`, `href_from_file`, the limit; ported ada tests; target `url_setters`; the classifier | 2,700 lines | 2.5-3.5 | no |
| U4 | `m2m16/url-u4` | 3 host functions, the URL class in `lib/url.js`, `isURL` in the record, e2e files, rt-guards and lock-extra lines, README | 1,500 lines Rust + JS, + tests | 3-4 | no |
| U4b | `m2m16/url-u4b` | the `node:url` WHATWG exports, 4 host functions, e2e files | 600 lines + tests | 1.5-2 | no |
| U5a | `m2m16/url-u5a` | `fast.rs` + 2 fuzz targets | 1,700 lines | 2 | no |
| U5b | `m2m16/url-u5b` | `simd/` + twin tests + the wasm CI step + the Miri line + CODEOWNERS | 1,700 lines | 2.5-3.5 | no |
| U5c | `m2m16/url-u5c` | `urlbench`, the bench files, the prereg row and the read row | 500 lines | 1-2 + VM time | no |
| U6a | `m2m16/url-u6a` | the K7 lines; `pattern/init`, `tokenizer`, `parser` + tests | 2,000 lines | 2-2.5 | no |
| U6b | `m2m16/url-u6b` | `pattern/mod`, `component`, `canonicalize`, `regex` + tests + the fuzz target | 2,000 lines | 2 | no |
| U6c | `m2m16/url-u6c` | the `URLPattern` global in `ep9_rt`, e2e and WPT | 900 lines | 2 | no |
| | | **Block A** | | **17-22** (D) | |
| | | **Block B** | | **5.5-7.5** (D) | |
| | | **Block C** | | **6-6.5** (D) | |
| | | **Total** | about 22,700 lines with the tests, the JS and the generator (D) | **28.5-36** (D), written "about 29-36" in the rows | |

Beside the train (G sizes; critics REPO-2, REPO-7): N0 the node-test pin 0.5-1 agent-day (lane L2);
W0 the WPT runner 2-3 (the scout's size); NODE-URL legacy 2-3; the reference build on the VM is
orchestrator time.

- No phase touches `ep9_vm`, `ep9_bytecode`, `ep9_heap`, `ep9_platform`, the root lock or the oxc pin
  (D). So each merges on green CI and review (DL RD-7), with no gate read.
- Review (D): each PR gets the adversarial review in the background, in slices under 1 MB; the
  generated table file is a slice that reviewers skip and the CI `--check` step checks. Review
  findings outside the PR's own phase become routes, not fixes. From U5b: 2 reviews on every
  `unsafe` change (P10).
- Models (the owner's tier rule): implementers on Opus; the design of R38 on Fable.
- Builds and tests run on the arm64 VM through the queue. The Mac does `cargo check` and fmt only.

### 12.2 Lane, seat and the trigger

| Fact | Cite | Mark |
|---|---|---|
| Lane L5 (RT) owns M4 exit 1, 3, 4; lane L2 owns gate reads, exit readers and pins | R37 draft:709-713 | M |
| One "M4 seat": "L5 (RT S5, S6), then L4, L6 by need". The 6 seats are all named | R37 draft:429-438 | M (the numbers are G there) |
| The seat split is owner item OW-9 of the roadmap draft | R37 draft:609 | M |
| The 2 Mac compile slots stay with L3 and L5. They are not seats | R37 draft:444 | M |
| Route ARCH-PERF-TOOLCHAIN: "Trigger: the last ada port phase merges (R38 phases)"; "the R38 doc names its phases" | OL M6-ORCH-2811; `S/m2/routes.tsv` last row, M now | M |
| The owner's order: "And after ada port finished, we should focus on architecture desgin especially for the perf parts" | OL M6-ORCH-2811, M now | M |

Decisions (D; critic REPO-1):

1. **The port is lane L5 work on the M4 seat, and it goes first on that seat.** The owner's 2
   statements of 2026-12-13 put the ada port before the next focus. There is one implementer on it.
   The first draft's "if a second implementer is free" is struck: no seat is free.
2. **The cost is stated, not hidden.** With blocks A and B first, RT S5 and S6 (M4 exit 3), lane L4
   and lane L6 get the M4 seat about 5-7 weeks later than the roadmap draft says (G: 22.5-29.5
   agent-days at about 0.6 agent-days a calendar day). The row URL-PORT-BASE says so. The seat order
   itself is an orchestrator decision in the next roadmap update (OL M6-ORCH-2811 says the order
   goes there), under owner item OW-9. This route files route URL-SEAT for it and writes no seat row
   of its own, because the R37 rows are not on the line.
3. **The trigger phase is U5c (D-16).** R38 names the phases, as OL M6-ORCH-2811 asks. The
   owner's words are about the URL implementation. That is blocks A and B: the parser, IDNA, the
   setters, the URL class, and ada's speed paths (a port of ada without its fast paths is not yet
   ada, and the speed read is an input of the performance focus). URLPattern is a second web API. It
   is in scope and planned (block C), and it does not hold the trigger. The critic's default, "the
   trigger is U4", is not taken: it would start the performance focus before the port has ada's
   speed paths and before its speed is read. One owner sentence moves the trigger either way.

### 12.3 Calendar (every date is an aim, G; slots from the R37 draft)

| Date | Port work | Rule that applies |
|---|---|---|
| 12-14 Mon | U0 text; the U1a skeleton with `cargo check` + fmt on the Mac | FUZZ-H-C2: no VM job and no queue job until the run ends (R37 draft:627) |
| 12-15 Tue | U0 merges after the batch push. After GR-10: the U1a tests on the arm64 VM | slot 1 is the H0 batch and GR-10; arm64 stays idle during the sessions. No port PR is in that batch |
| 12-16 .. 12-22 | U1a, U1b (critic REPO-23: one CI run has a 75 min leg, and the arm64 queue is paused again on the 12-16 night) | off-list merges on green CI + review. 12-22: DEPS-BUMP-4; the ada tag read joins the bump list |
| 12-23 .. 12-28 | U1c, the start of U2 | no URL target joins `FUZZ_SMOKE` from 12-22 to the tag M3H. 12-28 night: the cycle health fuzz |
| 12-28 night .. the tag M3H (12-29) | no port merge | the 12-29 slot takes docs and tools only; `crates` is the first path of the freshness lists (R37 draft:205) |
| after the tag | U2, U3; the first fuzz runs of the URL targets (aim: the 01-04 health night) | the M3 exit read runs in a branch cut at M3H (R37 draft:234), so a later port merge does not make its inputs stale (D from the draft) |
| 01-08 Fri | - | UNICODE18-MOVE: the H26 rewrite names R-UCD; the URL tables stay at 17 |
| 01-12 .. 01-21 | block A ends (U4, U4b) | D: 17-22 agent-days from 12-15 at about 0.6 a day |
| 01-21 .. 02-03 | block B ends (U5c) = the trigger | the speed read needs a VM window outside gate reads |
| 01-31 .. 02-14 | block C ends (U6c) | the RX switch (aim 01-12) is before it: URLPattern runs on RX1 |

A pause of L5 (4th in the pause order of the R37 draft) moves every date.

### 12.4 Risks

| Id | Risk | Guard | Mark |
|---|---|---|---|
| RK-1 | The gate pin's data files are not the files R38 read (node v26.14.0's) | route URL-PIN-CHECK compares all 5 files of the pin (`urltestdata.json`, `urltestdata-javascript-only.json`, `setters_tests.json`, `toascii.json`, `IdnaTestV2.json`) with the v4.1.1 files, by the same "every case is in the v4.1.1 file with an equal expectation" script (critic FIDELITY-14); the generator takes the version as an input | G |
| RK-2 | The v4.1.1 logic with Unicode 17 tables fails some IdnaTestV2 case (no ada tag has that pair) | U2's done line; a miss is read against the v4.0.0 logic and UTS 46 before any change | G |
| RK-3 | A user sees a result that differs from node (K1-K7) | the ledger and its rule 1; e2e avoids K inputs; the standard is on the port's side | D |
| RK-4 | A panic on user input aborts the process | the deny lint set; the seeded mutation test in CI from U1c; 3 fuzz targets clean before U4; `forbid(unsafe_code)` until U5b | D |
| RK-5 | A SIMD body gives a wrong result (ada had 3 such bugs in one cycle) | the twin test for every body, forced by name, on 3 hosts + wasm in CI; differential (b) per forced body | M, D |
| RK-6 | A port bug hides as a K row | rule 1 of section 2.3; differential (b) as a done line | D |
| RK-7 | The offset or limit rules drift from ada with all data tests green | rules P-1, P-2, P-3 with their own tests; the ported limit tests | D |
| RK-8 | `lib/url.js` growth raises boot time and the gc-stress CI time | the stub run and the stop rule of section 8.4, before U4 code | M |
| RK-9 | The 5-file WPT budget is used by encoding files, so the url side needs nearly all 25 | 4 known file risks go to route WPT-EXPECTED-FAIL; the count is a CI fact only with W0 | D |
| RK-10 | The 1 MB generated file is hard to review, or is hand-edited later | the CI `--check` step; the one-time table check with its kept output | D |
| RK-11 | Scope drift: URLSearchParams in Rust, `url_pattern_list`, AVX-512, a second URL type | D-2 lists them as out; each needs a new DL row | D |
| RK-12 | The seat: RT S5, S6, L4 and L6 wait (section 12.2) | the cost is in the row; route URL-SEAT; one owner sentence changes the order | G |
| RK-13 | URLPattern state without HH-8 leaks until finalization | the slab is per thread and freed by the registry; route URLPATTERN-HOSTDATA | G |
| RK-14 | The 4 new Unicode files and the CI `--check` step need a public fetch | sha256 lines pin them; one retry in CI (the cldr-tables form); no private data is sent | D |
| RK-15 | A fresh fuzz target turns CI red for every lane, or finds a crash in the quiet week | the rules of section 9.5 | D |
| RK-16 | N0 or W0 has no seat, so U4 or the file count waits | both are routes with sizes; N0 is small; U2 has a fall-back done line | G |

---

## 13. Records

### 13.1 DL rows (form v2: at most 1,500 B, one evidence file with one sha256; DL RD-9, M now)

3 rows, because 2 sources decide (critic REPO-11). The DL rule: "Each entry names its source. Only
the user's own words decide, or the agent team under the user's delegation" (`e9
docs/decisions-log.md:6`, M now). Row 1 holds the owner's words and their plain reading. Rows 2 and
3 hold what the agent team chose. The rows are URL-ADA-PORT (row 1), URL-PORT-BASE (row 2) and
URL-CRATE (row 3). Their texts are in the DL, not here. Each row names this file as its one evidence
file, with its sha256.

Later rows, each at its phase: the URL-PIN-CHECK result, the first fuzz run rows (one v2 row per
run), the speed prereg and read (U5c), the K7 lines (U6a), the state form of block C.

### 13.2 The note on P07:23

The note goes **inside the cell of line 23** (critic REPO-4). `cargo xtask adr-lint` part 4 fails
when a `path:line` cite of `docs/adr` or `docs/plan` no longer names its line (`e9
tools/xtask/src/adr_lint.rs:15`, M now). The P07 table ends at line 28 (M now), so a note after the
table would move every later line of a 242-line file (M now). The house form is "in the cell so no
line moves" (`e9 docs/adr/README.md:89-92`, M now). The note is in that cell.

### 13.3 ADR touch

| ADR | Touch | Kind | G8 |
|---|---|---|---|
| New ADR | none. No H row governs a web API, and the index gives one ADR per H row (`e9 docs/adr/README.md:3`; RC 4, M). The port adds no VM hook | - | 0 |
| H40 (Draft) | none needed: its Decision rows do not change, and its text does not hold rule A-2. `ep9_rt` commits keep the `ADR: H40` or `ADR: none (<reason>)` trailer; `ep9_url` is in no "Crates" row, so its commits need none (`e9 tools/xtask/src/adr_lint.rs:14-25`, M) | - | 0 |
| H26 | none from this route. R-UCD lives in the row URL-PORT-BASE. The UNICODE18-MOVE rewrite PR, already planned and counted, adds one sentence that names it (route URL-UCD-RULE) | - | 0 from this route |
| H19 | none. "external strings" (a Rust-owned href with no copy) stays out of this route | - | 0 |

G8 count of route R38: 0 (D).

The stale H26 text "ICU4X 2.3" (the lock has 2.4.0, RB 1.7, M) existed before this route. It is not
fixed here; UNICODE18-MOVE rewrites that line.

### 13.4 Routes

26 new routes (M: the rows of the route file of the round, `S/m2/m16/r38/routes-new.tsv`, not in the
repo). The orchestrator adds them to its route list with its own tool. Each note starts with the owner
of the route. A number in a note has the mark of the section it comes from.

| Id | Sort | Due | Note |
|---|---|---|---|
| URL-U1-CORE | (a) medium | M4 | owner L5 lane; R38 phases U1a, U1b, U1c: the crate ep9_url (own workspace, 0 dependencies), its guards and CI steps, the leaf modules, url + host, the parser, urltestdata, the seeded mutation test; done lines in research 38 section 9 |
| URL-U2-IDNA | (a) medium | M4 | owner L5 lane; R38 phase U2: the table generator with its CI --check step, UCD 17.0.0 tables, IdnaTestV2 2,671 of 2,671 in the WPT form, the IdnaTestV2.txt run, differential (b) against ada C++ v4.1.1 with 0 mismatches |
| URL-U3-SET | (a) medium | M4 | owner L5 lane; R38 phase U3: the 10 setters, the length limit kept in the Url, the ported ada tests, differential (b) on setter chains, differential (a) against node with the K classifier |
| URL-U4-RT | (a) high | M4 | owner L5 lane; R38 phase U4 = scout piece P4b: the host functions parse, canParse, update; the URL class in lib/url.js; e2e files. It needs NODE-TEST-PIN, URL-FUZZ-FIRST and URL-STARTUP first |
| URL-U4B-NODEURL | (a) medium | M4 | owner L5 lane; R38 phase U4b: the node:url WHATWG exports with the host functions domainToASCII, domainToUnicode, pathToFileURL, getOrigin; the end of block A |
| URL-U5-SPEED | (a) medium | M4 | owner L5 lane; R38 block B = U5a fast paths, U5b 4 SIMD tables with scalar twins (the forced x64 runs are run by the orchestrator), U5c the provisional speed read; U5c merged = the trigger of ARCH-PERF-TOOLCHAIN |
| URL-U6-PATTERN | (a) medium | M4 | owner L5 lane; R38 block C = U6a, U6b, U6c: URLPattern on the ep9 RegExp through the public ep9_vm API; after the trigger, beside the new focus; it starts with URL-K7 |
| URL-TRIGGER | (a) low | M4 | owner orchestrator; set the trigger of route ARCH-PERF-TOOLCHAIN to 'U5c merged': R38 names the phase, as OL M6-ORCH-2811 asks; block C (URLPattern) does not hold it; one owner sentence moves it |
| URL-SEAT | (a) medium | M4 | owner orchestrator; the next roadmap update takes the seat order of R38 section 12: blocks A and B (22.5-29.5 agent-days, G) first on the M4 seat, so RT S5, S6 and lanes L4, L6 move by about 5-7 weeks (G); owner item OW-9 of the roadmap draft |
| NODE-TEST-PIN | (a) medium | M4 | owner L2 lane; third_party/node-test.commit (node v24.22.1, ce7aaf1c, DL M4-PINS) + scripts/sync-node-test.sh in the form of research 33; 0.5-1 agent-day (G); before U2 if a seat allows; a hard input of U4 |
| WPT-RUN | (a) medium | M4 | owner L5 lane; scout piece P0: the WPT runner tools/wpt/ and a CI report job (plain mode); 2-3 agent-days (G); the 25 url files become a CI count only with it; not a port phase |
| URL-PIN-CHECK | (a) low | M4 | owner orchestrator; after NODE-TEST-PIN: compare the 5 url data files of the pin with the ada v4.1.1 files (every case in, equal expectation) and read the Unicode version of IdnaTestV2.json (rule R-UCD); one v2 row |
| URL-REF-ADA | (a) low | M4 | owner orchestrator; a C++ reference build of ada v4.1.1 (and v4.0.0 for the speed read) on the VM from the git-ignored checkout, never in the tree and never shipped; before the U2 done line; differential (b) |
| URL-FUZZ-FIRST | (a) low | M4 | owner orchestrator; the first uncounted run of the targets url_parse, url_idna, url_setters: 8 CPU-h each (G), one v2 row per run, at the first health night after the tag M3H or as its own run; a target joins FUZZ_SMOKE only after it; U4 waits for it |
| URL-M3H-QUIET | (a) low | M3 | owner orchestrator; no port merge from the 12-28 night to the tag M3H; no URL fuzz target in FUZZ_SMOKE from 12-22 to the tag; no URL target in the counted M3 campaign |
| URL-STARTUP | (a) low | M4 | owner L5 lane; before U4 code: one arm64 VM run of the gc-stress e2e test with a 500-line stub in lib/url.js; above +10% of the leg time (G) U4 waits for a lever of RT-STARTUP-BUDGET; no lazy global (owner call OC-W6 stands) |
| URL-K7 | (a) low | M4 | owner L5 lane; at the start of block C: read the 6 ada diffs (#1215, #1312, #1313, #1329, #1351, #1309) and write the K7 lines (input class, node result, port result) into the ledger of research 38 |
| ADA-BUMP | (a) low | M4 | owner orchestrator; recurring, with DEPS-BUMP: read the ada tags (a public read); a new tag gets the port diff review of research 38 section 2 (classes L, S, N, U, T); nothing is sent to the ada project |
| URL-UCD-RULE | (b) low | M3 | owner orchestrator; the UNICODE18-MOVE PR adds the R-UCD sentence to H26 (the URL IDNA tables follow the WPT pin); the URL tables do not move with it |
| WPT-EXPECTED-FAIL | (b) medium | M4 | owner orchestrator; a DL clarify row before the first 4b read, 4 items: node's expected fail (historical.any.js), skipTests (toascii.window.js), the FormData row of urlsearchparams-constructor, the idlharness inputs |
| NODE-URL | (a) medium | M4 | owner L5 lane; the legacy node:url part (parse, format, resolve, the Url class) with the host functions format, toASCII, toUnicode; 2-3 agent-days (G); not a port phase |
| URL-NODE-LEDGER | (c) low | M6 | owner orchestrator; when the reference node ships ada 4.1 or later: read K1-K7 again and shrink the classifier |
| URL-SIMD-HUB | (c) low | M4 | owner L5 lane; at the S6 join: move the 4 URL body tables into the SIMD hub (EP9_SIMD, report()), in a window |
| URL-VM-LATIN1 | (c) note | M5 | owner orchestrator; a public Cx constructor of a Latin-1 string from ASCII bytes (an ep9_vm append): only if the speed read shows the 2 extra passes |
| URLPATTERN-HOSTDATA | (c) low | M6 | owner L5 lane; move the URLPattern state from the slab to the HH-8 host data slot when HH-8 exists |
| URL-TABLE-SIZE | (c) note | M6 | owner orchestrator; a DEFLATE form of the IDNA tables (about 62-65 KB against about 225 KB, G): only if a binary size budget asks |

---

## 14. Open items (none blocks U0)

| Id | Item | Default taken here | Who closes it |
|---|---|---|---|
| O-1 | Are the gate pin's 5 data files the files read here? (RK-1) | yes (G) | route URL-PIN-CHECK, after N0 |
| O-2 | Does rt-guards LOCK accept the `ep9_url` line? (cargo itself: closed, M) | yes (G) | U1a |
| O-3 | The holder for the 9 numbers | `Uint32Array(9)` | the U4 measurement |
| O-4 | The URLPattern state form | HH-8 if merged at the start of block C, else the slab | the block C start fact |
| O-5 | node 24.22.1's URLPattern regex flags | as node 26.14.0 (`v` + `s`) | a read at the start of block C |
| O-6 | The exact Unicode site paths of the 4 new files | the UCD `extracted/` folder and the `idna/` folder of the version (G) | the U2 implementer |
| O-7 | The K7 lines in detail | open | route URL-K7, at U6a |
| O-8 | The seat order of the roadmap | blocks A and B first on the M4 seat | the orchestrator's next roadmap update (route URL-SEAT) |
| O-9 | The licence of the `url-dataset` repo and of the IDNA project | not read (no network here) | U5c and U1a, before the pin or the entry |
| O-10 | The time of the twin tests and of the gc-stress leg | not measured | U1a, URL-STARTUP, U5b |

The owner can override any D row with one sentence. The 4 most visible: D-1 (the tag), D-7 (the
Unicode rule), D-8 (JS class, not native), D-16 (the trigger phase).

---

## Appendix A. The review

The method: 3 readers wrote RA, RB and RC; an architect wrote a first draft; 2 critics read it, one for fidelity
to ada and node and one for the repo rules; a revision answered every finding and is the final design, of which R38
is the repo form. The first draft and the 2 critic files are not in the repo. Each cite of a finding was read again
in the revision before its verdict.

40 findings: 16 fidelity, 24 repo. ACCEPT 34, PARTLY 6, REJECT 0 (D: count of the rows). PARTLY means: the finding
is true and taken; a part of the proposed fix is replaced, and the row says which part and why.

| Id | Sev. | Verdict | The finding, and what R38 does |
|---|---|---|---|
| FIDELITY-1 | high | ACCEPT | The one exact oracle (ada C++ v4.1.1) gated no phase, and the WPT IdnaTestV2 file has no Bidi reject-side data. Differential (b) is a done line of U2, U3, U5a, U5b; K rule 1; IdnaTestV2.txt as a second oracle (sections 2.3, 9.2, 9.4, 9.6) |
| FIDELITY-2 | medium | ACCEPT | Constants from the table data sat in the logic source (`IDNA_LOW_RANGE_END` is Unicode 18 data). The generator writes every table-derived constant; a const assert; 2 unit cases (section 6.2) |
| FIDELITY-3 | medium | ACCEPT | "Checked or saturating" is the wrong rule for ada's wrapping offset shift. Rule P-1: an `i64` delta through one helper, a source test, 3-size unit tests (section 4.3) |
| FIDELITY-4 | medium | PARTLY | The "href fits `u32`" proof was wrong. Taken: rule P-3 (`u32::try_from`, `u64` limit math, a test bound). Not taken: a sticky "too long" state at the input limit, because ada checks the limit only at its exits (sections 4.2, 4.3) |
| FIDELITY-5 | medium | ACCEPT | The length limit is a global in ada, read by the setters too. `Options` at parse time, kept in the `Url`; `can_parse_with`, `href_from_file_with` (D-15, section 4.5) |
| FIDELITY-6 | medium | ACCEPT | The K-list had no URLPattern rows. Class K7, open in detail until block C (section 2.3) |
| FIDELITY-7 | medium | ACCEPT | ada's `is_valid` flag is a hidden result channel. Rule P-2 and its fuzz check (sections 4.3, 9.5) |
| FIDELITY-8 | low | ACCEPT | The regex trait did not model components with no regex. `Option<R::Regex>`; 0 to 9 regexes; a growing JS array (section 7) |
| FIDELITY-9 | low | ACCEPT | The only lone-surrogate data file was not in L1. The file is in L1; the JSON reader gives UTF-16 units (section 9.2) |
| FIDELITY-10 | low | ACCEPT | ada's IdnaTestV2 driver calls `to_ascii`; the WPT file does a full parse. L1 runs both forms; U2 counts the WPT form (section 9.2) |
| FIDELITY-11 | low | ACCEPT | 2 type choices of the IDNA API could not hold ada's values. `to_unicode(&str)`; `u32` code points inside `idna/` (section 4.5) |
| FIDELITY-12 | low | ACCEPT | 2 fuzz checks are not ada checks. A triage rule runs each such hit on ada C++ first (section 9.5) |
| FIDELITY-13 | low | ACCEPT | Differential (a) could not carry a tab, LF, CR or lone surrogate. JSON lines with escapes, hex lines for the C side; (a) level 2 at the JS level (section 9.4) |
| FIDELITY-14 | low | ACCEPT | The gate pin check covered 1 of the 5 data files. Route URL-PIN-CHECK compares 5 files (RK-1, section 12.4) |
| FIDELITY-15 | low | ACCEPT | The wasm note was true for the nibble tables only. 2 rows of the SIMD decision table (section 5.2) |
| FIDELITY-16 | low | ACCEPT | The first draft's skip rule for a non-ASCII host did not match ada's host dispatch. U1b ships the ASCII half of `to_ascii`; the U1c skip rule is "the host after percent-decoding has a byte at or above 0x80" (section 9.6) |
| REPO-1 | high | PARTLY | The train takes the one M4 seat and changes the R37 order with no row. Taken: blocks A, B, C; the seat cost in row URL-PORT-BASE; no "second implementer"; every R37 cell marked "draft". Not taken: "the trigger is U4"; the trigger is U5c (section 12.2 item 3). The seat order goes to the roadmap update (route URL-SEAT) |
| REPO-2 | high | PARTLY | The gate cannot be read after U4; the WPT runner and the node-test pin were in no phase. Taken: that claim is gone; N0 and W0 are named with sizes and hard edges; "21 of 25 sure" (section 9.3). Not taken as written: N0 and W0 are lane pieces with routes, not port phases |
| REPO-3 | medium | ACCEPT | The `unsafe` rule was wrong for the SSE2 and NEON bodies (rustc error E0133). One form U-1 for all 11 bodies, each after a run-time test; U-2 dropped; row URL-CRATE reworded (section 4.4) |
| REPO-4 | medium | ACCEPT | Plan notes after a table move cited lines, and `adr-lint` part 4 fails. The P07 note is inside the cell; the P08 and P12 notes move to U1a (section 13.2) |
| REPO-5 | medium | ACCEPT | dep-guards checks 31 and 32 read root members only. rt-guards check URLCRATE is the real guard; 31 and 32 pass with a note until the join (section 4.1) |
| REPO-6 | medium | ACCEPT | New fuzz targets could land in the M3H quiet week and do not fit `fuzz-smoke`. The 6 rules of section 9.5; the seeded mutation test as the CI guard; U4 waits for 3 clean first runs |
| REPO-7 | medium | PARTLY | `node:url` was cut out, but U4's tests and the M4 subset need it. Taken: phase U4b; done lines in the P4a form; NODE-URL sized. Changed: the host function split follows the JS callers (section 8.1) |
| REPO-8 | medium | ACCEPT | As FIDELITY-6: K7; the row text says "the named classes K1-K7"; the "not K" list (section 2.3) |
| REPO-9 | medium | ACCEPT | The data layer missed a gate file and a JSON reader, and the test size was low. The 2 files in the data table; `tests/support/json.rs`; tests about 6,000 lines (G); the precedent list corrected (sections 3, 4.1, 9.2) |
| REPO-10 | medium | PARTLY | No CI time budget for the `rt` legs and the twin tests. Taken: the stub run before U4, the stop rule, the 3 twin-test sizes, the leg time read in U1a. Changed: the lever above the stop rule is one of RT-STARTUP-BUDGET, not a lazy global, which would reverse owner call OC-W6 (section 8.4) |
| REPO-11 | medium | ACCEPT | Row URL-ADA-PORT put agent choices under the owner's words. 3 rows: 1 owner, 2 agent team; the P07 note names both sources (section 13.1) |
| REPO-12 | low | ACCEPT | 2 fetches had no pin file. No side folder; the v4.0.0 check runs once and keeps its output; `third_party/bench-url-dataset.commit` (sections 2.4, 6.2, 10.2) |
| REPO-13 | low | PARTLY | The licence entry did not follow the house form. Taken: the MIT side; the wider "Ported" list; no credit line copied; an own fuzz dictionary. Not taken: a "Planned entries" line in U0; the entry lands with U1a, the PR that ports the code (section 11) |
| REPO-14 | low | ACCEPT | The wasm bodies had no lasting test, and the "off" build proved nothing. The wasm twin test in CI; 2 guards for the "off" build (section 5.2) |
| REPO-15 | low | ACCEPT | The speed read did not follow the measurement rules. Aims, not lines; "provisional"; profile tables and their guard; `urlbench` as an example; DHAT (section 10) |
| REPO-16 | low | ACCEPT | The generated table file rested on scripts that are not in the repo. A rewrite of the check script in U2; the CI `--check` step; `.gitattributes` (section 6.2) |
| REPO-17 | low | ACCEPT | The fall-back H26 line was not a "clarify". No H26 fall-back; R-UCD lives in the DL row (sections 6.3, 13.3) |
| REPO-18 | low | ACCEPT | The guard table missed files. The file table of section 4.1 |
| REPO-19 | low | ACCEPT | Route WPT-EXPECTED-FAIL named 2 of 4 known file risks. 4 items; "21 of 25 sure" (section 9.3) |
| REPO-20 | low | ACCEPT | The names "PR 3" and "PR 4a" are taken. Phases U0 .. U6c |
| REPO-21 | low | ACCEPT | The error code table had no URLPattern codes and missed 2 hooks of the URL class. The 4 codes (section 8.4); the 2 hooks (section 8.2) |
| REPO-22 | low | ACCEPT | The Mac and orchestrator parts of the SIMD rule were not written. The host table of section 5.2 |
| REPO-23 | low | ACCEPT | 3 phases were large for one review, and the first week was tight. U1b and U1c; U6a and U6b; the first aim is 12-22 (sections 12.1, 12.3) |
| REPO-24 | low | ACCEPT | P11 D9 says "C only"; the reference is a C++ library. One sentence in row URL-CRATE; the header of `ada_ref.c` (sections 9.4, 13.1) |

What the review changed against the first draft (D):

```text
 tests     differential (b) "port = ada C++ v4.1.1" is now a done line of U2, U3, U5a, U5b
           the Bidi reject side gets a data file (IdnaTestV2.txt 17.0.0); JSON reader gives UTF-16 units
 port      3 rules for C++ idioms: the offset shift, the is_valid side channel, the length limit
 crate     unsafe: every x86-64 and aarch64 body is a #[target_feature] function (rustc demands it)
           a real 0-dependency guard; profile tables; Cargo.lock; a generator check in CI
 train     phases renamed U0..U6c; blocks A, B, C; node:url WHATWG part = U4b
           the old 1b and 6a are split: now U1b + U1c, and U6a + U6b
           the WPT runner and the node-test pin are named inputs with routes, not silent needs
 records   3 DL rows (1 owner, 2 agent team); notes go inside existing lines; licence: the MIT side
```

---

## Appendix B. Method

This is the method of the revision that wrote the final design. R38 is its repo form: the same decisions and
ids, the sections in the order above, the change list for the writer left out (section 13 names the records
it made), and the critic table cut to one line per finding (Appendix A). Each reader note names its own method
in its head (RB also in its section 6).

- Read in full now: `design.md` (1,127 lines), `critique-fidelity.md` (352 lines),
  `critique-repo.md` (501 lines): the first draft and the 2 critic files of the round (not in the
  repo). Read in parts now: the 3 reader files (heads, section lists, RA 1.1-1.3, RB 1.4, RC 2.4).
- Read again now in the ada clone at v4.1.1 (`git show`): `src/ada_idna.cpp` (the table constants,
  `punycode_to_utf32`, `to_unicode`, the ASCII path of `to_ascii`), `include/ada/url_aggregator-inl.h`
  (`replace_and_resize`), `src/url_aggregator.cpp` (the limit lines, the `is_valid` lines, the host
  dispatch), `src/parser.cpp:1855-1895, 1972-1986`, `src/implementation.cpp` (the limit),
  `include/ada/url_pattern-inl.h:280-340`, `url_pattern_helpers-inl.h:872-900`, `src/unicode.cpp:66-150`,
  `src/unicode_percent_encode.cpp`, `tests/wpt_url_tests.cpp`, `tests/max_input_length.cpp`,
  `fuzz/parse.cc`, the WPT file list, `git log v4.0.0..v4.1.1` on the pattern files and 4 commit
  stats.
- Read again now in node v26.14.0: `lib/internal/url.js` (the binding calls, the class map),
  `src/node_url.cc` (the method list), `src/node_url_pattern.cc` (the error sites),
  `test/wpt/status/url.cjs`, the WPT url folder, the `test/parallel` URL file lists.
- Read again now in the ep9 worktree at 069903f5: P07:15-30, P08:45-96 and :225-235, P09:130-133,
  P10:152-170, P11 D9, P12:28-62, the DL head and rows RD-9, M4-PINS, M16-PLAN-D26,
  `docs/adr/README.md:70-95`, the H26 Decision, the H40 head, `THIRD-PARTY-LICENSE` (rules, the
  regress, UCD and Node.js entries, the planned list), `tools/xtask/src/m4_exit.rs:280-294`,
  `adr_lint.rs:8-30`, `dep-guards.sh:88-110`, `rt-guards.mjs:1-60`, `ci.yml` (fuzz-smoke, the rt
  legs, the cldr-tables step), the inspector and rt manifests, `search.rs` and `simd.rs` (the
  `unsafe` call form), `abi/mod.rs:686-732`, `web/mod.rs:17-26`, the research index and the
  artifact index.
- Read now by fixed grep: OL M6-ORCH-2809, 2810, 2811; `S/m2/routes.tsv` for URL, P4b, USP, WPT,
  UNICODE18 (1 hit: UNICODE18-MOVE) and its column values; the R37 draft lines on seats, slots, the
  tag M3H and the read root.
- Measured now: a Python script (run with `-I`) on the Unicode 17 IdnaTestV2.json (case counts, Bidi
  and joiner status counts); a script that makes `port-table.tsv` from `git ls-tree`; `wc -c` of the
  3 DL rows and the P07 note; 4 rustc metadata checks (`--emit=metadata`, edition 2024, rustc
  1.100.1; the repo pin is 1.99.1 and the critic used it) in a scratch folder that is removed.
- Not done: no build, no cargo command, no network, no VM, no push, no `adr-lint` run.
- No text here proposes any post to the ada project.
