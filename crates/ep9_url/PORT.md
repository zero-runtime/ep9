# `ep9_url`: the ada-url port map

- **Port base.** ada-url tag v4.1.1, commit 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28
  (`third_party/ada-url.commit`; DL URL-PORT-BASE). `scripts/sync-ada-url.sh` puts that commit
  into the git-ignored checkout `third_party/ada-url` (the reference source and the test data;
  never copied into the repo).
- **The plan.** [R38](../../docs/research/38-ada-url-port.md): the parts in and out (section 2.2),
  the port table (section 3), the crate rules (section 4), the phases (section 12.1), the done line
  of each phase (section 9.6).
- **The table below.** One row per file of ada's `include/` and `src/` at the pin (62 files), and
  one row for the modules that are not in ada. Columns: the ada path; its line count (`wc -l`); its
  git blob hash at the pin; the state (in = ported, part = ported in part, out = not ported, R38
  section 2.2; new = ep9 code that is not in ada); the Rust module in `crates/ep9_url/src/`; the
  phase; the status; a note. It started as a copy of R38's port table
  ([port-table.tsv](../../docs/research/artifacts/ada-port/port-table.tsv)).
- **Status.** `planned`: no Rust code yet. `ported`: every phase of the row merged. `ported: U1a`
  (a list of phases): a row of several phases, with the parts of the listed phases merged (the
  first phases of the row, in order). `-`: out. Each phase PR sets the status of its rows.
- **The check.** `tests/port_map.rs` reads this table: every row names a known phase and a state,
  and the table names the pin of `third_party/ada-url.commit`. It also reads the files of `src/`:
  each file is named in the module column; each `Ported` line of a file header (rule 1) names the
  pin, the tag and a row that names the file and is not `planned`; each row that is `ported` (or
  `ported: ...`) is named by a `Ported` line of one of its files; each module of the `new` row
  starts with the ep9 line. When the checkout is there (CI syncs it and sets
  `EP9_URL_REQUIRE_ADA=1`, so a missing checkout fails there; a local run without it prints a skip
  line), the file list of `include/` and `src/`, each line count and each blob hash must equal the
  table.

## Rules of the port (R38 sections 3, 4.3, 6.2, 11)

1. **File header.** Each ported file starts with these lines: one `Ported` line per ada file it
   ports (the path is the ada file), then the licence line:

   ```text
   // Ported for ep9 from ada-url <path> at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
   // ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").
   ```

   Each module of the `new` row (code that is not in ada) starts with
   `// ep9 code, not ported from ada-url` instead.

2. **One module, one ada file**, where the table says so. Function names keep ada's names in snake
   case. Each function doc names the ada function and the line it comes from.
3. **No credit line and no person handle** of an ada comment is copied.
4. **No numeric constant of the ada table headers is copied by hand.** The IDNA table generator
   (phase U2) writes every table-derived constant; table sizes are `.len()` of the statics.
   `data/gen-idna-tables.py` writes `src/idna/tables.rs` (ada's layout, data from the Unicode
   files that `data/fetch-ucd.sh` fetches and checks); the CI step "ep9_url IDNA tables check"
   runs it with `--check`; `data/check-against-ada.py` compared its output with ada's table
   blobs once ([u2-table-check.txt](../../docs/research/artifacts/ada-port/u2-table-check.txt)).
5. **The 3 port rules** of R38 section 4.3: P-1 (an offset shift is an `i64` through one helper),
   P-2 (each ada function that writes `is_valid` returns a `Result` or a `bool`), P-3 (the length
   limit is kept in the `Url`; the 4 GiB edge sets a flag).
6. **Upgrade** (route ADA-BUMP, R38 section 2.4): a new ada tag gives the list of files whose blob
   hash moved; each upstream commit gets one class (L logic, S speed, N a part that is out, U IDNA
   table data, T test data); one bump PR moves the pin and this table, after the L and T commits
   are done.

## The ada test files

R38 section 9.2: the cases of ada's gtest files (311 test macros at the pin) that need no
`ada::url`, no C API, no search params and no pattern list are ported as Rust tests. The test
data of `tests/wpt` is read from the checkout, never copied. `tests/port_map.rs` does not read
this table. Test macros = the `TEST`, `TYPED_TEST` and `TEST_F` lines of the file.

| ada test file (v4.1.1) | Lines | Test macros | Rust test | Status |
|---|---|---|---|---|
| `tests/ada_c.cpp` | 679 | 20 | - | out: the C API (R38 section 2.2) |
| `tests/basic_fuzzer.cpp` | 442 | 0 | `fuzz/fuzz_targets/url_setters.rs`; `tests/support/mutation.rs`; `tests/support/fast_paths.rs`; `fuzz/fuzz_targets/url_fast_paths.rs` | ported, U1c; U3; U5a: length_fuzz (setter chains from `http://x/` under a limit of 512, set_href too) in `url_setters` (bit 4, start 2) and in the seeded setter chains of `tests/support/mutation.rs` (U3); fancy_fuzz, simple_fuzz and roller_fuzz (parse loops over mutated URLs) in the form of the seeded mutation test (U1c; on the WPT inputs, not ada's list of site URLs); simple_absolute_fuzz (its 35 seeds, its counter mutator, 80,000 trials) and simple_absolute_roller_fuzz in `tests/support/fast_paths.rs` (U5a: ada compares its 2 URL types, the port the fast path and the general parser, with ada's invariants), the seeds and the candidate forms in the target `url_fast_paths` |
| `tests/basic_tests.cpp` | 2484 | 123 | `tests/basic_tests.rs`; `src/fast.rs` (a unit test) | part, U1c; U2; U3; U5a: the tests of parse, can_parse and the getters (U1c: whole, or up to the first setter or get_origin call); the 4 IDNA tests (U2: host_nfc_reorders_precomposed_starter, nodejs_51593, idna_mixed_label_xn_prefix_regression, a `TEST` on `ada::url` run on the one URL type, and idna_bidi_domain_rejects_ascii_labels_that_break_rfc5893); the setters, set_href and get_origin (U3; get_href_size_after_setters, get_href_size_empty_components and get_href_size_all_port_lengths as a unit test in `src/setters.rs`); try_parse_simple_absolute_ada_url (U5a: a unit test in `src/fast.rs`, on the one URL type); the `ada::url` halves out (R38 D-2) |
| `tests/from_file_tests.cpp` | 18 | 1 | `tests/from_file_tests.rs` | ported, U3: href_from_file against set_pathname on `file://` (on the one URL type; ada's `long_way` uses `ada::url`) |
| `tests/max_input_length.cpp` | 380 | 31 | `tests/max_input_length.rs` | ported, U1c; U2; U3: the parse and can_parse tests (U1c); can_parse_matches_parse_for_idna_expansion (U2); the 16 setter tests and the 3 href_from_file tests (U3); the 3 url_search_params tests out (R38 D-2) |
| `tests/max_length_fuzzer.cpp` | 236 | 0 | `tests/max_length_fuzzer.rs`; `fuzz/fuzz_targets/url_parse.rs` (a limit); `fuzz/fuzz_targets/url_setters.rs` (a limit) | ported, U1c; U3: the whole program as 4 tests (U3: parse, parse against a base, the setters, the cumulative setters; on the one URL type; 3 hosts changed, each with a comment); its parse part in `url_parse` (U1c) and its setter part in `url_setters` (U3) |
| `tests/url_components.cpp` | 149 | 1 | `tests/support/wpt_url_tests.rs` | ported, U1c: the 8 offsets cut the href into the getters, on each urltestdata success (on the one URL type; ada runs it on `ada::url`) |
| `tests/url_pattern_list_tests.cpp` | 1995 | 55 | - | out: url_pattern_list |
| `tests/url_search_params.cpp` | 598 | 38 | - | out: url_search_params (R38 D-2) |
| `tests/wpt_url_tests.cpp` | 496 | 6 | `tests/support/wpt_url_tests.rs`; `tests/idna/idna_test_v2.rs`; `tests/idna/toascii.rs` | part, U1c; U2; U3: urltestdata_encoding (U1c: on urltestdata.json, urltestdata-javascript-only.json and ada's 2 extra files; every case runs from U2, when the skip of the IDNA cases went; U3: its origin check) and verify_dns_length (U1c; R38 section 9.2 names its file and no phase; on the one URL type); idna_test_v2_to_ascii (U2) in its direct form (ada's unicode::to_ascii on each case of IdnaTestV2.json and IdnaTestV2-removed.json, no URL), and in the WPT form, which ada does not run (`new URL("https://" + input + "/x")`, as node's IdnaTestV2.any.js; `tests/idna/idna_test_v2.rs`); toascii_encoding (`tests/idna/toascii.rs`; U2: the parse rows; U3: the host and hostname setter rows, in ada's form and in the form of toascii.window.js); setters_tests_encoding (U3: on setters_tests.json and ada's extra file, every expected getter; all 284 and 18 cases run, none skipped); percent_encoding out (R38 section 9.2) |
| `tests/wpt_urlpattern_tests.cpp` | 1756 | 36 | `src/pattern/tokenizer.rs`, `src/pattern/parser.rs`, `src/pattern/canonicalize.rs`, `src/pattern/component.rs` and `src/pattern/mod.rs` (unit tests); `tests/support/pattern_syntax.rs`; `tests/support/pattern_compile.rs`; `crates/ep9_rt/src/web/url_pattern/tests.rs` and `crates/ep9_rt/tests/urlpattern.rs` (U6c) | part, U6a; U6b; U6c: parser_tokenize_basic_tests, parser_tokenize_malformed_utf8_progress, tokenizer_advances_after_invalid_utf8_byte and malformed_utf8_large_payload_no_nonprogress (U6a, unit tests of `tokenizer.rs`); parse_pattern_string_basic_tests (U6a, `parser.rs`: an encoding callback that keeps the value in place of canonicalize_protocol); the strings of the tests below are inputs of the U6a goldens (`user` for the plural of string_input_without_base_must_parse_alone: the repo text avoids the form of a local home path), with those of urlpattern_test_data (section "The U6a goldens"). U6b, unit tests of `mod.rs` with a test provider that runs no regex (R38 section 7, decision 5): test_std_out_of_range, test_regex_difference, wildcard_empty_string_capture and wildcard_nonempty_string_capture (the FULL_WILDCARD captures), nested_parens_patterns_rejected, basic_tests, hostname_ipv4_and_idna_canonicalization, port_leading_zeros_canonicalization, file_zero_port_not_dropped_as_default, search_and_hash_keep_leading_delimiter and pathname_encodes_query_and_fragment_delimiters (their canonicalizer parts in `canonicalize.rs`), constructor_string_unterminated_group (whole: U6a had the parser part), protocol_bare_colon_is_rejected, opaque_pathname_keeps_leading_slashes, search_uses_special_query_percent_encode_set, the 5 exec_owns_* and match_owns_* tests, has_regexp_groups, throwing_regex_provider_fast_test_propagates_exception (its url_pattern_list part out) and special_scheme_pathname_converts_backslash; in part, as their match results need a regex engine: grouped_part_keeps_braces_without_prefix_option and grouped_part_keeps_braces_with_longer_prefix (the pattern strings and their round trip), file_protocol_matches_special_scheme (the regex source of the pathname, and `/` for no pathname), string_input_without_base_must_parse_alone (the inputs with no base; with the base, the input the provider gets). U6c, with ep9's RegExp engine (in `ep9_rt`, which has the engine): those match results (grouped_part_keeps_braces_with_longer_prefix, file_protocol_matches_special_scheme and string_input_without_base_must_parse_alone whole), multiple_capture_groups_correct_mapping, unmatched_optional_group_keeps_alignment and empty_input_capture_group_reported (unit tests of `web/url_pattern.rs`), and urlpattern_test_data (the 369 cases: R38 section 7, decision 5; `tests/urlpattern.rs` runs WPT's checks of each case in `ep9rt`, all pass). Out: the url_pattern_list part of throwing_regex_provider_fast_test_propagates_exception (url_pattern_list); its class with ep9's engine is a unit test of `web/url_pattern.rs` (the K7 line #1309) |

## The K7 lines

Class K7 of the node difference ledger (R38 section 2.3; route URL-K7, O-7): the 6 changes of
ada's v4.1 cycle that change a URLPattern result. Route URL-K7 names the ledger of R38 for these
lines; R38 is the plan and is not edited, so they are written here (the K7 line of the
classifier header in `tools/url-ref/compare.mjs` points here). Read from the 6 diffs (the ada
checkout, `git log v4.0.0..v4.1.1`), then measured once on probes of each class: node v24.22.2
(it reports ada 4.0.0) against ada C++ v4.0.0 and v4.1.1, each built from its tag with the std
regex provider. node and ada 4.0.0 gave the same result on every probe. The port follows
v4.1.1, but for the last line, which is a later fix (the port follows the standard there, not node: a
decision of the URL review, 2026-12-23). No line is in the code of U6a; each is in the code of U6b (last column). The U6b
goldens hold a probe of each but #1309 (the `x` patterns of `tests/support/pattern_compile.rs`);
the unit test throwing_provider_errors_pass_through of `pattern/mod.rs` checks #1309 with a
provider that fails, and U6c the class with ep9's engine (below the table).

| PR | Input class | node (ada 4.0.0) | Port (ada 4.1.1) | Port code |
|---|---|---|---|---|
| #1215 | protocol `file` with port `0` (`{protocol: "file", port: "0"}`, or the string `file://example.com:0/`) | the port component is `""` on both inputs (0 taken as a default port); `{protocol: "file", port: "0"}`: `test("file:///a")` is true; the string: `test("file://example.com/")` is true | the port stays `"0"` on both inputs; `{protocol: "file", port: "0"}`: `test("file:///a")` is false; the string: `test("file://example.com/")` is false. On both sides: `http` with port `0` keeps `"0"`; 80 (http), 443 (https) and 21 (ftp) become `""` | U6b: parse_url_pattern_impl (parser-inl.h, `pattern/parser.rs`), the default port step |
| #1312 | a string input with no base URL that does not parse alone (a path, or not a URL) | `{pathname: "/user/:id"}`: `test("/user/1")` is true and exec gives a result; `{pathname: "/admin/*"}`: `test("/admin/x")` is true; `new URLPattern("*://*")`: `test("not a url")` is true | false for each test, and exec gives null; with the base `https://example.com`, `{pathname: "/user/:id"}`: `test("/user/1", "https://example.com")` is true on both sides | U6b: url_pattern::match and test (url_pattern-inl.h, `pattern/mod.rs`) |
| #1313 | a special scheme pathname with an escaped backslash: protocol `https` or `ftp`, hostname `h`, pathname `/a\\b` or `/a/..\\b` (each a value with 2 backslashes, in JS source `"/a\\\\b"`) | the pathname getter keeps the value (`/a\\b`, `/a/..\\b`), and `test` is false on each of 3 pairs: https `/a\\b` on `https://h/a/b`; ftp `/a\\b` on `ftp://h/a/b`; https `/a/..\\b` on `https://h/b` | the pathname is canonicalized on a special dummy URL: the getter gives `/a/b` and `/b`, and `test` is true on the same 3 pairs. On both sides: `/a/../b` gives `/b` | U6b: canonicalize_pathname (url_pattern_helpers.cpp, `pattern/canonicalize.rs`) |
| #1329 | a group whose prefix is longer than `/` (`{/9*}`, `/a{/9*}?`, `/a{/ab:id}?`) | the pathname property drops the braces (`/9*`, `/a/9*?`, `/a/ab:id?`), so a pattern made from it matches other URLs (`/a{/9*}?` on `https://example.com/a`: false; `/a{/ab:id}?` on `.../a`: false, on `.../a/ab`: true) | the braces stay, and the pattern made from the property matches as the first (`/a{/9*}?` on `.../a`: true; `/a{/ab:id}?` on `.../a`: true, on `.../a/ab`: false). The first pattern's results are the same on both sides | U6b: generate_pattern_string (url_pattern_helpers.cpp, `pattern/component.rs`) |
| #1351 | (a) protocol `\:` or `\:?`; (b) an opaque pathname that starts with `//` (`{protocol: "foo", pathname: "//x/y"}`, `//x/../y`); (c) a `'` in a search (`q='x'`) | (a) TypeError (undefined behaviour in the C++ of 4.0.0; node threw); (b) `/y`; (c) the search stays `q='x'`, and `test("https://h/?q='x'")` is false | (a) TypeError: no visible change; (b) the pathname as given; (c) `q=%27x%27`, and `test` is true | U6b: canonicalize_protocol, canonicalize_opaque_pathname, canonicalize_search (url_pattern_helpers.cpp, `pattern/canonicalize.rs`) |
| #1309 | an error of the regex engine in exec or test (probe: `{pathname: "/((?:a\|ab)*)"}`, test and exec on `/` + 10,000,000 `a` + `X`; ada's own test uses a provider that throws) | test and exec throw a RangeError ("Maximum call stack size exceeded"): node's regex provider gives no match with the V8 exception pending | the provider's error passes out of test and exec (R38 section 7, item 2): the same class shows when the ep9 RegExp raises; it depends on the engine, so U6c checks it | U6b: the regex provider and fast_test (url_pattern_regex.h, url_pattern-inl.h; `pattern/regex.rs`, `pattern/component.rs`) |
| #1376 (after v4.1.1: not in the pin; ada 4.1.1 gives what node gives) | an init input whose search (its own, or that of its `baseURL`) still starts with `?` after the process step: `??x`, and `\t?x`, as the canonicalizer drops tabs and newlines after the cut | the process step cuts one `?` and `test` and `exec` cut one more: `{search: "\\?"}`: `test({search: "??"})` is false, and `exec` gives null; `{search: "*"}` on `{search: "??x"}`: `search.input` is `x` | one `?` is cut, as in the standard and in ada's test init_search_preserves_leading_question_mark: `test` is true and `search.input` is `?`; `?x` on the second. A string input (`https://h/??`) gives the same on all sides | `UrlPatternMatchInput::parts` (`pattern/mod.rs`): the commit takes the 2 cuts out of url_pattern::test and match |

#1309 with ep9's RegExp engine (U6c, unit tests of `crates/ep9_rt/src/web/url_pattern.rs`): an
error of the engine in a match passes out of `test` and `exec` as it is (a throw of
`Cx::regexp_exec`, and a termination in a long match: no catch runs). On the probe of the row,
RX1 (`ep9_vm` with `rx1` and without `rx0`) throws node's RangeError (V8's backtrack stack cap);
RX0 (without `rx1`, or with `rx0`) has no backtrack limit, so it gives `false` and `null`: a
difference of the engine, not of the port. A regex that the engine refuses is a failed construct
(`ERR_INVALID_URL_PATTERN`), as node's `RegExp::New` failure. No case of the 369 of
`urlpatterntestdata.json` shows a K7 difference: node v24.22.1 (ada 4.0.0) passes them all (its
WPT status file lists no failure; M on v24.22.2 too), ada v4.1.1 too, and so does `ep9rt`
(`crates/ep9_rt/tests/urlpattern.rs`).

## Past ada in the URLPattern code

Places where the port does less work than ada v4.1.1 for the same answers. The goldens of U6b keep
ada's form: their engine has `RegexProvider::STEPS` false, so each component that ada gives a regex
has one there, with ada's source.

| Lever | ada v4.1.1 | Port | Why the answers are equal, and the proof |
|---|---|---|---|
| PU2 | each component is compiled, also the 6 or 7 that the pattern does not name (their value is `*`) | the pattern `*` is a component made at compile time of the crate, with no allocation (`UrlPatternComponent::wildcard`) | a compile of `*` gives this component with every option set, and asks its canonicalizer only for the empty string: unit test a_wildcard_is_the_component_of_a_compile |
| PU3 | EMPTY, EXACT_MATCH and FULL_WILDCARD have no regex; any other component has one | a component type more, STEPS (`pattern/steps.rs`): a list of texts and groups for each part list whose regular expression has one way at most to match any input (`/users/:id`, `/a/:b/c/:d`, `/static/*`, `/:file.json`, `/users/:id?`, `/files/:path*`, `*.example.com`, with ignoreCase too). The condition is the table of the module docs | with one way to match, the order in which an engine tries the ways cannot be seen: unit test steps_give_what_the_regular_expression_gives (random pairs against a matcher that tries all ways), and steps_give_what_the_regexp_engine_gives of `ep9_rt` (random pairs against ep9's RegExp engine: `test`, and `exec` with the groups, their order and the undefined ones) |
| PU3, 2 visible edges | a match can end in an error of the engine (#1309): V8's backtrack stack on a very long input | a component with steps has no engine, so it gives the answer. A pattern with more than 64 parts or 4,096 bytes of text keeps its regex, so a limit of the engine on the pattern (captures, program size) refuses the same patterns | the 2 limits: unit test the_condition |
| PU2, parser | a hash set of the names, the segment wildcard regexp for each parse, a token list that grows | the names of up to 16 parts are compared one by one; the regexp is made only for a regexp token; the token list has its size at the start | the same tokens, parts and duplicate names: the goldens of U6a and U6b, unit test duplicate_names |

`test` and `match` share the first half that ada writes twice (`UrlPatternMatchInput`), and the groups
of `match_components` borrow from the inputs; ada copies each into the result.

## The U6a goldens

`tests/support/pattern_syntax.rs` (a crate unit test, as the L1 tests) checks the tokenizer and
the 2 parsers of U6a against `tests/support/pattern_syntax.golden`: ada v4.1.1's token lists,
part lists, constructor results and special scheme answers for the pattern strings of
`urlpatterntestdata.json` (read from the checkout), the strings of the test's `EXTRA` list and
the components of their constructor results (3,801 lines at U6a). The text of a line of the data
file is a hash, so the golden holds none of its strings. The golden comes from a driver on ada
v4.1.1 (C++ with the std regex provider, built from the tag outside the repo: no C++ in the
repo, plan 11 D9):

1. `EP9_URL_PATTERN_GOLDEN_LIST=<file>` on the test `pattern_syntax_goldens` writes the input
   list (`key`, `s` or `c`, the hex of the input) and checks nothing.
2. The driver prints `key kind text` lines: for each input, `tokenize` (strict, lenient) and
   `parse_pattern_string` (the 3 option sets, an encoding callback that keeps the value); for a
   constructor string (`c`) also `constructor_string_parser::parse` with the lines of each
   component of its result, and for each `:` of the lenient token list (a char, escaped-char or
   invalid-char token) `url_pattern_component::compile` (canonicalize_protocol, the default
   options) and `protocol_component_matches_special_scheme` on the input before it.
3. The text of each `w` line but `ask` becomes `#` and its FNV-1a 64 hash.

## The U6b goldens

`tests/support/pattern_compile.rs` (a crate unit test) checks the URLPattern constructor,
`exec`, `test`, the 11 canonicalizers and "process a URLPatternInit" against
`tests/support/pattern_compile.golden`: what ada v4.1.1 gives for the cases of
`urlpatterntestdata.json` (read from the checkout) and the test's lists `EXTRA_PATTERNS`,
`EXTRA_CANON` and `EXTRA_PROCESS` (3,809 lines at U6b). For each pattern: the 8 components
(type, pattern string, group names, exact value, regex source and flag) and the calls of the
regex engine; for each input: the `exec` result, the `test` answer and their engine calls. No
regex runs: the engine is the fake engine F of the test (an answer from a hash of the flag, the
source and the input), written the same way in the test and in the driver. The text of a line of
the data file is a hash. The golden comes from a driver on ada v4.1.1 with F (C++, built from
the tag outside the repo: no C++ in the repo, plan 11 D9):

1. `EP9_URL_PATTERN_COMPILE_GOLDEN_LIST=<file>` on the test `pattern_compile_goldens` writes the
   input list (P: a constructor; X: `exec` and `test` on the pattern before; C: a
   canonicalizer; R: a process) and checks nothing.
2. The driver prints `key kind text` lines: `parse_url_pattern` with its components and F's
   log; `exec` and `test` with F's log; the canonicalizers of `url_pattern_helpers`;
   `url_pattern_init::process` as "pattern" and as "url".
3. The text of each `w` line becomes `#` and its FNV-1a 64 hash.

## Where the port leaves ada's form

Places where the port takes another way than ada v4.1.1 and gives the same href and the same 8
offsets (the older levers UP-1 to UP-31 are in the module docs of their files). The proof of each
is "fast = general" (`tests/support/fast_paths.rs`) or the test named here, and a differential
run against ada v4.1.1 and ada main.

| Step | ada | Port | Why the result is the same |
|---|---|---|---|
| C1 | a parse always makes its result object | `parse_or_same`: a hit whose href is the input gives the 8 offsets and the scheme type, no `Url` (`lib.rs`, `parser.rs` `Answer`) | the hit is the one that `parse` makes its `Url` from; the caller holds the bytes |
| C4 | an absolute input with a base runs the relative path, which declines, then the general parser (`parser.cpp:1917-1926`) | it runs the simple absolute path first (`parser.rs` `absolute_scheme`) | an input with `://` after one of the 5 schemes never reads the base |
| U1 | a host that starts with a digit goes to the general parser (`parser.cpp:1400-1403, 1910-1913`) | a dotted IPv4 host in its own serialization is a hit of the simple absolute path (`fast.rs` `is_canonical_ipv4`); the host type is IPv4 | the general parser copies such a host as it is (`url_aggregator.cpp:1106-1118`); any other number form declines |
| U1 | `authority_has_at` (`parser.cpp:353-402`) reads 16 bytes for an `@` before the simple absolute path | no gate: the path declines at the `@`, or at the `:` of a port that is not digits | the gate only chose the path; the general parser gives the URL in both forms |
| U3 | a host that starts with `[` goes to the general parser | an IPv6 host is a hit of the simple absolute path (`host.rs` `ipv6_host`): a host that is its own serialization is copied, and for any other text the path goes on with the serialization in its place (`fast.rs` `ipv6_hit`); the host type is IPv6; tests `ipv6_hosts_of_the_fast_path`, `another_ipv6_form_at_the_edges` | the general parser writes the serialization too (`url_aggregator.cpp:1348-1353`), and no part after the host depends on the text of the host |
| - | a hit of the simple relative path starts from a copy of the base, and writers put its parts in (`parser.cpp:1765-1811`) | the path gives the offsets and the length of the base prefix, and the parse makes the URL from that prefix and the input (`fast.rs` `RelativeHit`, `href.rs` `from_parts`) | every byte of such an input is copied as it is |
| S2 | a path with a byte to encode or a `%` goes segment by segment (`url_aggregator.cpp:1558-1731`) | with no dot segment and no `%2e` the whole path is encoded in one call (`url.rs` `consume_prepared_path`; test `consume_prepared_path_equals_the_segment_rule`) | the encoding writes no `/`, `\`, `.` or `%2e`, so it makes and hides no dot segment |
| S3 | a host with `xn-` leaves the fast paths and the plain cases of `parse_host` | no test for `xn-` (`fast.rs`, `host.rs`; test `a_host_with_xn_is_only_lowered`) | the domain to ASCII step only lowers an ASCII host (`ada_idna.cpp:6490-6493`) |
| S4 | the general parser edits the middle of the buffer: each part shifts the parts after it | the parts are appended from left to right; a base with an authority is copied as one prefix (`url.rs` `append_hostname`, `only_the_scheme`, `copy_base_prefix`; tests `appended_parts_equal_the_edits`, `copy_base_prefix_equals_the_calls_of_ada`) | the parts after the edit are empty, so an insert is an append; a prefix keeps its offsets |
| S5 | an opaque path is encoded into a string, then copied into the buffer | it is encoded straight into the end of the buffer (`parser.rs`, state OpaquePath; test `opaque_path_goldens`) | the buffer holds only the scheme then |
| S6 | `is_already_nfc` runs 3 tests per code point; the map runs 2 passes; the validity step reads a range table for each code point | a 1-bit table of the code points that no normalization changes (`tables.rs` `NFC_QUICK_BLOCK`, made by `data/gen-idna-tables.py`), one pass, and no table below U+0300 or outside the 5 spans with RTL characters (`idna/normalize.rs`, `map.rs`, `validity.rs`) | tests over every code point: `quick_code_points_pass_the_3_tests`, `shortcuts_equal_the_ranges` |
| S7 | a `%` ends the scan of the fast paths | a `%` that is not `%2e` is stepped over (`fast.rs` `scan_path_escapes`; test `a_path_with_escapes_stays_on_the_fast_paths`) | a `%` is copied as it is; only `%2e` can be part of a dot segment |
| S8 | the credentials are read one `@` at a time, each piece encoded, then inserted (`parser.cpp:2146-2264`) | the last `@` of the authority and its first `:` cut the userinfo, and each part is encoded once into the buffer (`parser.rs`, state Authority; `url.rs` `write_credentials`; test `credentials_equal_the_split_rule`) | `@` and `:` are in the userinfo set, so each `@` before the last one is `%40` |
| S1 | a window with bytes to encode is written with one append per clean run and per `%XX` | 4 bytes per table lookup into a stack buffer, one append per window (`simd/pct.rs` `spread`; test `every_mask_of_a_window`) | the twin test of the body, and each of the 65,536 masks |
| C2 | the NEON scanners are inline in the fast path | the NEON body has them inline too, as the SSE2 and SSSE3 bodies had (`simd/scan.rs` `Windows`, `parse_neon`) | the same drivers and closures as the per-call bodies, which the twin tests check |
| - | an input with no `:` and no base runs the general parser, which fails in the no scheme state (`parser.cpp:2100`) | it fails before the general parser (`parser.rs` `has_no_scheme`; test `no_colon_and_no_base_fails`) | a scheme needs a `:`, and the bytes that the parser drops first are tabs, newlines, spaces and controls |
| - | the general parser returns its own object | it writes into the place of the caller's result (`parser.rs` `parse_general`) | one move less; no other change |

## The port map

| ada file (v4.1.1) | Lines | Blob at the pin | State | Rust module (`src/`) | Phase | Status | Note |
|---|---|---|---|---|---|---|---|
| `include/ada.h` | 69 | e1eed1d41dbbf0f11ee513720d19fbb37fcbefd2 | out | - | - | - | umbrella header |
| `include/ada/ada_idna.h` | 209 | 4e3d1476ffd3efbf4dba1d5f5c28704923f231ff | in | `idna/mod.rs` | U2 | ported | the IDNA public functions: `to_ascii` and `to_unicode` (R38 section 4.5: `to_ascii(&[u8]) -> Result<String, IdnaError>`, `to_unicode(&str) -> String`); the other declarations are crate-private in the modules of the `src/ada_idna.cpp` row; `is_label_valid` and `verify_punycode` have no caller in ada either |
| `include/ada/ada_version.h` | 20 | c1d0a564f166ba4012ba67350f064e2ef7f8f9a7 | out | - | - | - | version constants; PORT.md names the tag |
| `include/ada/character_sets-inl.h` | 523 | 501fe447a8d5b611a4609a379cfbd8e7c68830e4 | in | `character_sets.rs` | U1a | ported | 7 encode-set bitmaps, the %XX table |
| `include/ada/character_sets.h` | 24 | c4ed903874e90080886c52fc3ef3cb2af5f5955f | in | `character_sets.rs` | U1a | ported | - |
| `include/ada/checkers-inl.h` | 252 | 6a3a654fc04d69c7dc150c8ab951c06f3988a4e0 | in | `checkers.rs` | U1a | ported | no AVX-512 body |
| `include/ada/checkers.h` | 132 | 87ca75a16f9476d7a0cb9a11d55a9f7e0c9a4af2 | in | `checkers.rs` | U1a | ported | - |
| `include/ada/common_defs.h` | 300 | 68e9bb775c082ebb30479931ecf52d1d6190deb7 | out | - | - | - | compiler macros |
| `include/ada/encoding_type.h` | 41 | 530a733fe1c85bd94df187276020889a0b99cbe7 | out | - | - | - | the port takes UTF-8 bytes only |
| `include/ada/errors.h` | 20 | 79703f0a659180d8dddfab7d463b1c7db095cde6 | in | `error.rs` | U1a | ported | ParseError |
| `include/ada/expected.h` | 2511 | f85aa053d50072ef9cc1db232a5fe42799164497 | out | - | - | - | tl::expected; Rust has Result |
| `include/ada/helpers.h` | 237 | 5252f8def2bd2ca2aa82493c355661f0dce2b2e6 | in | `helpers.rs`; `url.rs` | U1a; U1b | ported | the declaration of strip_trailing_spaces_from_opaque_path goes with the URL type (U1b: a method of `Url`); overlaps and concat are not ported (Rust borrows; slice concat) |
| `include/ada/implementation-inl.h` | 124 | 03e94dc4b7dec65fc0ebcb43b53364f80d664d8b | part | `pattern/mod.rs` | U6b | ported | URLPattern code only: parse_url_pattern (U6b: `UrlPattern::new`); the 2 parse_url_pattern_list overloads are out (url_pattern_list) |
| `include/ada/implementation.h` | 234 | 4f6ddb848d56b9077900cd305974ffb1a8bba60b | in | `lib.rs`; `pattern/mod.rs` | U1c; U3; U6b | ported | parse, can_parse, the length limit as Options (U1c); href_from_file (U3); parse_url_pattern (U6b: `UrlPattern::new`) |
| `include/ada/log.h` | 45 | c05526ae83148405b18d4e59fa6070ac1c5408f1 | out | - | - | - | no logging |
| `include/ada/parser-inl.h` | 282 | 6f1d915a92e1d513252bb7481fc32856607d960a | in | `pattern/parser.rs` | U6b | ported | the URLPattern parser template: parse_url_pattern_impl, the URLPattern constructor, with the special scheme test it passes to the constructor string parser (a compile of the protocol and protocol_component_matches_special_scheme; the component is dropped after the test). U6b, where R38's port table says U6a: it calls url_pattern_init::process (`src/url_pattern.cpp`) and the component compile, which are U6b's |
| `include/ada/parser.h` | 104 | f24130f21ce95f7444930e86ccf4d17f41b2bb0e | in | `parser.rs`; `fast.rs` | U1c; U5a | ported | parse_url, parse_url_impl (U1c); the 3 fast-path declarations (U5a, with their code in fast.rs); the parse_url_pattern_impl declaration goes with its code (pattern/parser.rs U6b) |
| `include/ada/scheme-inl.h` | 128 | e5332647594eb2a6f98721f4b572301d1da96e93 | in | `scheme.rs` | U1a | ported | SchemeType, the perfect hash, default ports |
| `include/ada/scheme.h` | 86 | df9e95dc2a15670c402d1c7384711a468f9ec50f | in | `scheme.rs` | U1a | ported | - |
| `include/ada/serializers.h` | 58 | c3f21e3af3c1a135fbbbc9c422a406d98d78aec4 | in | `serializers.rs` | U1a | ported | - |
| `include/ada/state.h` | 138 | 7e758824c9e5a7338381233e7f0e3d9681cd5cc7 | in | `state.rs` | U1b | ported | - |
| `include/ada/unicode-inl.h` | 55 | 6811c1627bfda4ff27f54aa983d4a4dbdd53f096 | in | `unicode.rs` | U1a | ported | - |
| `include/ada/unicode.h` | 253 | d22028e4135d4c252b599187ab574a8c04c24f8e | in | `unicode.rs`; `host.rs` | U1a; U1b | ported | U1b: the declaration of to_ascii goes with its body in `host.rs` |
| `include/ada/url-inl.h` | 359 | d4abebd09b1d7e46d224d91d75b4fc06ca74b088 | out | - | - | - | the ada::url type |
| `include/ada/url.h` | 518 | b9d787f639491d07fe160806d5dfc35f0acab8aa | out | - | - | - | the ada::url type |
| `include/ada/url_aggregator-inl.h` | 1143 | 3f8333b50989e2d5063da3a24e70cf42d573b3b2 | in | `url.rs` | U1b | ported | getters, buffer edits, the offset shift helper; the development checks are `debug_assert!` |
| `include/ada/url_aggregator.h` | 465 | b665265c9d4b14498e5cbf93c30f007dbe6183c5 | in | `url.rs` | U1b | ported | the struct; the setters it declares are with their bodies in `setters.rs` (U3) |
| `include/ada/url_base-inl.h` | 36 | 979602af21b569e3ca8fb73353e95b9738fbdedf | in | `url.rs` | U1b | ported | folded: one type, no virtual base |
| `include/ada/url_base.h` | 148 | 3880596d8c1fd6e608c2036fb117e39535d90f13 | in | `url.rs` | U1b | ported | folded: one type, no virtual base |
| `include/ada/url_components-inl.h` | 86 | 18e2dc7cbacb300e3b05fc825061f09575effe0d | in | `components.rs` | U1a | ported | - |
| `include/ada/url_components.h` | 95 | 84bef80853fab6011a6fbae4a8de938650de5d1c | in | `components.rs` | U1a | ported | 8 offsets |
| `include/ada/url_ip-inl.h` | 294 | af0525121b5aa7a2ab3f72cb8756231673019e55 | in | `ip.rs` | U1a | ported | no AVX-512 body |
| `include/ada/url_pattern-inl.h` | 737 | aa095e295fb62c54ba1e05c3098bea94e5b3f163 | in | `pattern/mod.rs`; `pattern/init.rs`; `pattern/component.rs` | U6a; U6b | ported | U6a: the getters of the compile options (`mod.rs`) and operator== of url_pattern_init (`init.rs`); U6b: the component methods (`component.rs`: compile, fast_test, fast_match, create_component_match_result) and the url_pattern methods (`mod.rs`: exec, test_components, test, match, the getters, ignore_case, has_regexp_groups); the copy, move and rebind code of url_pattern_result is not ported (the result owns its inputs: `mod.rs` module docs); operator== of url_pattern_component_result is a derived `PartialEq` |
| `include/ada/url_pattern.h` | 452 | 9b99691b4fd50101b917ee0b43275a0d0fd9361a | in | `pattern/mod.rs`; `pattern/component.rs` | U6a; U6b | ported | U6a: url_pattern_part with its type and modifier, url_pattern_compile_component_options; U6b: url_pattern_component_type and url_pattern_component (`component.rs`; the regex an `Option`, `None` for the 3 types that skip it: R38 section 7, decision 2), url_pattern_input, url_pattern_component_result, url_pattern_result, url_pattern_options and url_pattern (`mod.rs`; PrintTo of url_pattern as `Debug`, the other PrintTo out: test printers) |
| `include/ada/url_pattern_helpers-inl.h` | 1156 | 0e4f5257c3995171ff5ecd29413113ace18c9bc1 | in | `pattern/tokenizer.rs`; `pattern/parser.rs`; `pattern/component.rs` | U6a; U6b | ported | U6a: the Tokenizer methods (`tokenizer.rs`), url_pattern_parser and parse_pattern_string, constructor_string_parser (`parser.rs`; its special scheme test is an argument, as the compile is U6b's: `parser.rs` module docs); to_string(token_type) only in the tests, as ada builds it only for its tests; U6b: protocol_component_matches_special_scheme (`component.rs`), and compute_protocol_matches_special_scheme_flag's compile, the argument that parse_url_pattern_impl passes (`parser.rs`) |
| `include/ada/url_pattern_helpers.h` | 364 | 7c0a2632703baa20ccdb7aa8d9ba240907c71dc6 | in | `pattern/tokenizer.rs`; `pattern/parser.rs`; `pattern/canonicalize.rs`; `pattern/component.rs` | U6a; U6b | ported | U6a: the token types, the Tokenizer, url_pattern_parser, constructor_string_parser, and the declarations of tokenize, parse_pattern_string, escape_regexp_string and generate_segment_wildcard_regexp; U6b: the other declarations, with their bodies (`canonicalize.rs`: the canonicalizers, escape_pattern_string, process_base_url_string, is_absolute_pathname, is_ipv6_address; `component.rs`: generate_regular_expression_and_name_list, generate_pattern_string, convert_modifier_to_string, protocol_component_matches_special_scheme) |
| `include/ada/url_pattern_init.h` | 138 | ffd3b126958d8d47e5d0c83f32237ef47894ebb3 | in | `pattern/init.rs` | U6a; U6b | ported | U6a: the record (9 optional strings) and the encoding callback concept (the `FnMut` bound of parse_pattern_string); U6b: process_type and the declarations of process and its steps, with their bodies (`src/url_pattern.cpp`); the record is public in U6b; operator<< of process_type and PrintTo are out (logging and test printers) |
| `include/ada/url_pattern_list-inl.h` | 663 | cc10307d1973519baa0d8f5c87d532a065bf2bcd | out | - | - | - | url_pattern_list: ada-only, not a web standard |
| `include/ada/url_pattern_list.h` | 487 | d57267add1171438314261d063a1729e90a065fa | out | - | - | - | url_pattern_list |
| `include/ada/url_pattern_regex.h` | 89 | 1e19ed634ccb5afa72482a6b9fd15931eda9e527 | part | `pattern/regex.rs` | U6b | ported | the provider concept becomes the Rust trait `RegexProvider` of R38 section 7, decision 2 (`&mut self`, an error type that passes through: ada #1309); the std regex provider is out. U6c (ep9 code, not in ada): `exec`, `test`, `test_components` and `match` of `pattern/mod.rs` take any provider with the same regex type, and `UrlPattern::with_provider` moves a pattern to another provider type of the same handles, so `ep9_rt` stores a pattern under a tag type while its provider (ep9's RegExp, `crates/ep9_rt/src/web/url_pattern.rs`) holds the engine context of one call |
| `include/ada/url_search_params-inl.h` | 312 | f7dd408bc575d941a196ef913f93190b9c3a41e9 | out | - | - | - | node does not use it; ep9 has the JS port of node |
| `include/ada/url_search_params.h` | 263 | 5ec171fc0fb069ea17d16adf0b28a8f4d9c470c3 | out | - | - | - | as above |
| `include/ada_c.h` | 212 | c3c7c1ad5fb2739617d36b7fb88ff152b9be302a | out | - | - | - | C API |
| `src/CMakeLists.txt` | 90 | c292a87f5c5f3ddb623357f2900037e0e8e15f86 | out | - | - | - | build file |
| `src/ada.cpp` | 24 | 784274734b0b02da2f215ddd47ff2ee55e3479d2 | out | - | - | - | amalgamation unit |
| `src/ada_c.cpp` | 791 | 43232d125b96deaa45c34f90f3b75eea748afa1c | out | - | - | - | C API |
| `src/ada_idna.cpp` | 7012 | ae2774a0d176e3d975f7d4158827ebff30f79327 | part | `idna/*.rs` | U1b; U2 | ported | U1b: the ASCII branch of to_ascii in `host.rs` (is_ascii, from_ascii_to_ascii), with a failure for a host with a byte at or above 0x80 after the decode (R38 sections 3 and 9.6); U2: the logic in `idna/` (the table blob, the inflater and the atomic table init are out; tables are generated in the repo): the tables, `idna/tables.rs` (generated by `data/gen-idna-tables.py` from Unicode 17.0.0 in ada's layout; the layout constants and the 2 value enums of `validity.cpp` are generated with them), and one module per file of the amalgamation: `unicode_transcoding.rs`, `map.rs`, `normalize.rs`, `punycode.rs`, `validity.rs`, `to_ascii.rs` (with the ASCII branch, which left `host.rs`), `to_unicode.rs`, `identifier.rs` (not ported: the copy of contains_forbidden_domain_code_point in to_ascii.cpp, which has no caller, the 1-argument map and the simdutf branches); `host.rs` calls `idna::to_ascii_into` where U1b failed |
| `src/checkers.cpp` | 124 | fc00c213ed636a5489cd629255eba492b3a91b2f | in | `checkers.rs` | U1a | ported | - |
| `src/helpers.cpp` | 1093 | e8c43094604f9184c7574d1cc8dda03efa0a4623 | in | `helpers.rs`; `state.rs`; `url.rs`; `simd/delim.rs` | U1a; U1b; U5b | ported | U1a: the scalar and table bodies; U1b: get_state and to_string(state) with state.rs, strip_trailing_spaces_from_opaque_path with url.rs; U5b: the SIMD bodies of the 2 host-delimiter scans (SSE2, SSSE3, NEON, and a new simd128 body; the table bodies of helpers.rs are their scalar twins); overlaps is not ported |
| `src/implementation.cpp` | 552 | 1a56482ef3176c00861ef5e4ce67aa58f2f06516 | in | `lib.rs`; `fast.rs` | U1c; U3; U5a | ported | parse, can_parse and the limit as Options (U1c); href_from_file (U3); the 2 can_parse fast fronts try_can_parse_clean_http and try_can_parse_absolute_fast with their SWAR host test (U5a, fast.rs; their call in lib.rs) |
| `src/parser.cpp` | 2897 | d69f514d90a09b375b5f345015dff4d545d0cdcf | in | `parser.rs`; `fast.rs`; `simd/scan.rs` | U1c; U5a; U5b | ported | lines 1840-2897 = parse_url_impl (U1c; the call of the fast entries at :1902-1946: U5a); lines 1-1839 = the class tables, the scalar scanners and the 3 fast paths (U5a, fast.rs; the 8-byte scheme compare as SWAR on a u64), their SIMD bodies and nibble tables (U5b, simd/scan.rs: SSE2, SSSE3, NEON, and new simd128 bodies; `trailing_zeroes32/64` are `u64::trailing_zeros`); authority_has_at (:353-402) is not ported any more: section "Where the port leaves ada's form", U1 |
| `src/serializers.cpp` | 136 | b1b207f72df071423ce81d53eed4bb670b415877 | in | `serializers.rs` | U1a | ported | - |
| `src/unicode.cpp` | 717 | 453978abab8bf07816cba29b3dc5606614893839 | in | `unicode.rs`; `host.rs`; `simd/tabs.rs` | U1a; U1b; U5b | ported | U1a: the scalar and SWAR bodies; U1b: to_ascii in `host.rs` (R38 section 3; its IDNA step, `ada::idna::to_ascii`, is the `src/ada_idna.cpp` row: U2 put the call in); U5b: the tab scan SIMD bodies (SSE2, SSSE3, NEON, and a new simd128 body; the SWAR body stays in unicode.rs) |
| `src/unicode_percent_encode.cpp` | 313 | ac98b17bc27f02e1251f38243a205b0e4ec4c12b | in | `simd/pct.rs` | U5b | ported | the scalar percent_encode is in unicode.rs (U1a); encode_mask_window (:59-77) is `spread` (section "Where the port leaves ada's form", S1); U5b: percent_encode_suffix with the SSSE3 and NEON bodies, a new simd128 body and the scalar twin (the RVV body is not ported), called by 2 of the 3 percent_encode forms as in ada |
| `src/url.cpp` | 931 | 3a2d6b9925de59a15451b862918b54d14deeeed0 | out | - | - | - | the ada::url type |
| `src/url_aggregator.cpp` | 1732 | 17dbbac08dda6f329f99031ef869a4d0e105d1bf | in | `host.rs`; `setters.rs`; `url.rs` | U1b; U3 | ported | U1b: the scheme and path edits, the getters, to_string, to_diagram in `url.rs`; parse_host, parse_ipv4, parse_ipv6 (not its AVX-512 block), parse_opaque_host in `host.rs`; U3: the 10 setters, set_host_or_hostname and get_origin in `setters.rs` |
| `src/url_components.cpp` | 50 | c6f95b624a74207ddc1c10cb10a943d561b6d062 | in | `components.rs` | U1a | ported | check_offset_consistency = validate() |
| `src/url_pattern.cpp` | 383 | 9b45c80836d2967aa6598933565afa5b20f4f675 | in | `pattern/init.rs` | U6b | ported | url_pattern_init::process and its 8 process_* steps, the whole file (the 8 optional arguments of process as one array); `init.rs`, the module of the record, where R38's port table says `mod.rs`; the assert of the `#` that process_hash leaves is not ported (an input `##x` breaks it: `init.rs` module docs) |
| `src/url_pattern_helpers.cpp` | 1261 | a6f056019bf110b8b7c471119c211a15f8e5a28a | in | `pattern/tokenizer.rs`; `pattern/parser.rs`; `pattern/canonicalize.rs`; `pattern/component.rs` | U6a; U6b | ported | U6a: tokenize (`tokenizer.rs`), generate_segment_wildcard_regexp and escape_regexp_string (`parser.rs`, the 2 helpers of the pattern parser); U6b: the canonicalizers, process_base_url_string, escape_pattern_string, is_absolute_pathname, is_ipv6_address (`canonicalize.rs`), generate_pattern_string, generate_regular_expression_and_name_list, convert_modifier_to_string (`component.rs`; the first byte of a fixed text or a suffix as a signed `char`, as ada on x86-64 and Apple arm64: `component.rs` module docs) |
| `src/url_pattern_list.cpp` | 1152 | fc6db30ffcd4671e05124f2fb72c72627ac3299d | out | - | - | - | url_pattern_list |
| `src/url_pattern_list_compiler.h` | 141 | d89755d37c30096d92bb3b797722c04e3757ee5e | out | - | - | - | url_pattern_list |
| `src/url_pattern_regex.cpp` | 87 | 42321eb8275f65a66cc4b8ee3154e7533199788a | out | - | - | - | the std regex provider |
| (not in ada) | - | - | new | `transcode.rs`; `simd/mod.rs`; `href.rs`; `pattern/steps.rs` | U1a; U5b | ported | Latin-1 and UTF-16 to UTF-8, for the VM string boundary (U1a); the run-time test, the pick, the force (`EP9_SIMD`), the report and the twin tests of the 4 SIMD body tables (U5b, R38 section 5.2); the href buffer of a `Url`, inline up to 126 bytes (lever UP-29, DL URL-SPEED-HREF; ada: a `std::string`); the URLPattern components with no regular expression (section "Past ada in the URLPattern code") |
