# R38 read A: the ada core at v4.0.0 and v4.1.1

Route R38 (port ada-url into Rust; OL M6-ORCH-2809). Reader A. Scope: the URL core of ada:
the parser, `url_aggregator`, the host parser, IDNA, percent-encoding, the SIMD and bit-trick
paths, memory, errors, and the API that node uses. Named only, not mapped: URLPattern,
`url_pattern_list`, ada's own `url_search_params`, the C API.

**Marks.** M = read now in the source. D = derived from facts read now. G = guess. In a
table, the mark in the last column covers every number in that row.

**Cite keys.** `a400` = ada tag v4.0.0 (b12a893a). `a411` = ada tag v4.1.1 (75f282df).
`n26` = node v26.14.0 (193c052e). `e9` = ep9 069903f5 (branch m2m16/r38-url-port). A cite is
`key path:line`. All reads used `git show` or `git archive` at the tag (no worktree, no build).

---

## 0. The short form

```
 node v26.14.0 ships ada 4.0.0 (amalgamation, ADA_USE_SIMDUTF=1)
        |
        |  JS URL object = { href string, 8 offsets, scheme type }   (getters slice href)
        v
 C++ binding url.*  ->  ada::parse<url_aggregator> / setters / can_parse / idna
        |
        v
 url_aggregator = ONE std::string (the href, always ASCII) + 8 x uint32 offsets
        |
 parse_url_impl<T, store_values>  (one state machine, 19 live states)
   +-- fast path: canonical http(s) URL -> memcpy
   +-- host: IPv6 | opaque | IPv4 | ASCII domain copy | IDNA (ada_idna, tables in a deflate blob)
   +-- path / query / fragment: 7 percent-encode bitmaps
```

1. node v26.14.0 vendors ada 4.0.0 (M, `n26 deps/ada/ada.h:11609`). The latest tag is
   v4.1.1 (M). The public URL API is the same in both (D, header diff in section 1).
2. v4.1.1 fixes four behaviours that v4.0.0 has (M commit texts, D presence): IDNA Bidi rule
   on ASCII labels, IDNA ContextJ and the 16,384-byte ASCII limit, the NFC quick check, and
   `has_opaque_path` for a drive letter against a `file:` base.
3. The href is always ASCII (D). So the 8 byte offsets are also valid JS string indexes. node
   relies on this (M, `n26 lib/internal/url.js:1122-1129`).
4. SIMD at v4.0.0 is compile-time only (M). v4.1.1 adds the first run-time CPU check (SSSE3)
   (M). ep9 rule 116 asks for run-time detection on every SIMD path (M, `e9
   crates/ep9_platform/src/simd.rs:1-3`).

---

## 1. Versions and the diff v4.0.0 to v4.1.1

| Item | Value | Mark |
|---|---|---|
| v4.0.0 | b12a893a, 2026-07-27 | M |
| v4.1.0 | 48327a97, 2026-11-19 | M |
| v4.1.1 | 75f282df, 2026-11-19 | M |
| node v26.14.0 ada | `ADA_VERSION "4.0.0"` (`n26 deps/ada/ada.h:11609`); amalgamation 11,654 + 15,486 lines | M |
| node build flag | `ADA_USE_SIMDUTF=1` (`n26 deps/ada/ada.gyp:16`): ada_idna uses simdutf for UTF-8 to UTF-32 | M |
| node calls `set_max_input_length` | no hit in `n26 src/` | M |
| commits v4.0.0..v4.1.1 | 100 | M |
| include/ + src/ | 57 files, +10,615 / -4,762 lines | M |
| whole tree | 108 files, +15,972 / -4,940 lines | M |

**Public API.** The header diff of `implementation.h`, `url_aggregator.h`, `url.h`,
`parser.h`, `url_components.h`, `url_base.h`, `scheme.h` adds only: new `#include`s, friends for
two new fast paths, one private helper `needs_rollback_snapshot`, and the new
`parse_url_pattern_list` (D, from the diff). `parse`, `can_parse`, `href_from_file`, the
getters, the setters, `url_components` and `scheme::type` do not change (D).

### 1.1 Fixes of behaviour that v4.0.0 has

| Commit (PR) | What changes | Present in v4.0.0 | Matters to node default | Mark |
|---|---|---|---|---|
| 91f98a71 (#1352) | IDNA CheckBidi applies to every label of a Bidi domain. At v4.0.0 an ASCII label (example "1" in "1.ا") skips the rule, so such hosts parse. | yes: ASCII labels are appended with no validity check (`a400 src/ada_idna.cpp:6314`) | yes (host parse) | M text, D presence |
| 473c293e (#1288) | ada-idna v0.7.0: IDNA tables 17.0.0 to 18.0.0; a Joining_Type table for ContextJ; ASCII `to_ascii` input of any length is accepted | yes: v4.0.0 rejects any `to_ascii` input over 16,384 bytes (`a400 src/ada_idna.cpp:6210`); ContextJ returns true for the whole label at the first ZWNJ/ZWJ after a virama, and the ZWNJ rule looks for any L/D before and any R/D after (`a400 src/ada_idna.cpp:5910-5944`) | yes | M |
| 5642b525 (#1226) | `is_already_nfc` was wrong for a composite starter before a lower-class mark (the NFC skip check) | yes | yes (wrong punycode for some non-NFC input) | M text, D |
| f887a87f (#1351, issue #1278) | a Windows drive letter against a `file:` base no longer sets `has_opaque_path = true` | yes (`a400 src/parser.cpp:1269`) | yes (later setters refuse) | M |
| f887a87f (#1282) | `set_host("h:port")` rolls back host and port together at the length limit | yes | no (limit not set) | M |
| 51db1d3c (#1328), e6754478 (#1235) | max length holes: IDNA growth in `set_host`; early `return url` states skip the final length check | yes | no (limit not set) | M |
| 48e97775 (#1320) | setters copy an input view that aliases the buffer | yes (C++ hazard) | no in Rust: the borrow rules forbid the alias (D) | M |
| 839f8872 (#1244) | `ada::url::get_components` host_end one byte short | yes | no: node reads components from `url_aggregator` (D) | M |
| 62daadd7 (#1335) | IPv6 serializer allocation size | yes | no (size only) | M |

### 1.2 Fixes of bugs born inside the v4.1 cycle (not in v4.0.0)

| Commit (PR) | Bug | Born in | Mark |
|---|---|---|---|
| 87fe6127 (#1225) | the new fast path kept tab/newline and a trailing space (encoded them) | 0b88932f (#1214) | M |
| e92d0cdd (#1289), 1d3f31f5 (#1311) | NEON "any match" test read the mask as a double; under flush-to-zero a denormal mask reads as 0, so tabs stay and host delimiters are missed | 30f3f302 (#1195) | M |
| 91dea86d (#1321) | `pshufb` compiled into generic x86-64 builds with no CPU check (SIGILL on a CPU without SSSE3) | the new scanners (#1214/#1216) | M |

D: 3 of the v4.1 SIMD or fast-path changes shipped a wrong result before a fix. ada found
them with differential tests (fuzz `parse.cc` compares `ada::url` and `url_aggregator`, M) and
issue reports. A port needs a scalar-vs-SIMD differential test for every SIMD body (D).

### 1.3 The rest of the 100 commits (groups)

| Group | Commits (PR) | Mark |
|---|---|---|
| Parse speed | #1214 SIMD scanners + host-preserving absolute fast path; #1216 nibble-table classification; #1221/#1222 8-byte scheme match + SWAR; #1213 skip IPv4 work; #1336 tail searches; #1197 `can_parse` for clean http | M |
| Encode/decode speed | #1230 SIMD `percent_encode`; #1202 `percent_decode` run copy; #1334 no temp buffer per path segment | M |
| IP speed | #1232 AVX-512VL IPv4; #1233 AVX-512 IPv6; #1212 IPv4 group check | M |
| Setter speed | #1203, af50c9f9, a9951070 (skip rollback copy); #1227, #1228, #1229 (one buffer edit); #1261, #1262, #1263, #1271 (no copy when input is clean) | M |
| New ada-only feature | f8416787 (#1234) `url_pattern_list` (route-set matcher; not WHATWG) | M |
| URLPattern fixes | #1215, #1290, #1309, #1312, #1313, #1315, #1317, #1324, #1325, #1329, #1331, #1358, #1360 | M |
| ada-idna updates | 473c293e (v0.7.0), 91f98a71 (CheckBidi vendored), d0b2c9e5 (v0.8.0; timestamp-only diff) | M |
| C API, search params | 2071d86a (#1310), 8f4b05c9 (#1353), 34e6c077 (#1293), fc8544b6/104be7e1 (#1323/#1354) | M |
| Tests, CI, deps, docs | WPT updates (#1238, #1253, #1274, #1345, #1346, #1347), bumps, CI | M |

---

## 2. Line counts (`wc -l`)

### 2.1 Per file, URL core

| File | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| src/parser.cpp | 1,331 | 2,897 | M |
| src/url_aggregator.cpp | 1,574 | 1,732 | M |
| include/ada/url_aggregator-inl.h | 1,140 | 1,143 | M |
| include/ada/url_aggregator.h | 442 | 465 | M |
| src/helpers.cpp | 1,067 | 1,093 | M |
| include/ada/helpers.h | 233 | 237 | M |
| src/unicode.cpp | 664 | 717 | M |
| src/unicode_percent_encode.cpp | (none) | 313 | M |
| include/ada/unicode.h / unicode-inl.h | 251 / 50 | 253 / 55 | M |
| include/ada/character_sets-inl.h / .h | 521 / 24 | 523 / 24 | M |
| src/implementation.cpp | 416 | 552 | M |
| include/ada/implementation.h / -inl.h | 185 / 30 | 234 / 124 | M |
| include/ada/checkers-inl.h / .h | 206 / 132 | 252 / 132 | M |
| src/checkers.cpp | 134 | 124 | M |
| include/ada/url_ip-inl.h | 192 | 294 | M |
| src/serializers.cpp / include/ada/serializers.h | 137 / 56 | 136 / 58 | M |
| include/ada/scheme-inl.h / scheme.h | 124 / 84 | 128 / 86 | M |
| include/ada/url_components.h / -inl.h | 92 / 84 | 95 / 86 | M |
| src/url_components.cpp | 50 | 50 | M |
| include/ada/url_base.h / -inl.h | 146 / 35 | 148 / 36 | M |
| include/ada/state.h | 138 | 138 | M |
| include/ada/parser.h | 88 | 104 | M |
| include/ada/common_defs.h | 292 | 300 | M |
| include/ada/log.h, errors.h, encoding_type.h, ada_version.h | 45, 20, 40, 20 | 45, 20, 41, 20 | M |
| include/ada.h, src/ada.cpp | 67, 18 | 69, 24 | M |
| include/ada/url.h / url-inl.h / src/url.cpp (`ada::url`) | 502 / 351 / 887 | 518 / 359 / 931 | M |
| include/ada/ada_idna.h / src/ada_idna.cpp | 207 / 6,579 | 209 / 7,012 | M |
| include/ada/expected.h (`tl::expected`, CC0) | 2,509 | 2,511 | M |

### 2.2 Per group

| Group | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| `url_aggregator` path (all core files above, no `ada::url`, no IDNA, no expected.h) | 10,128 | 12,748 | M (sum of wc -l) |
| `ada::url` | 1,740 | 1,808 | M |
| ada_idna (h + cpp) | 6,786 | 7,221 | M |
| of which the compressed table bytes | about 3,904 (`a400 src/ada_idna.cpp:582-4485`) | | M |
| URLPattern (+ list at v4.1.1) | 4,718 | 7,392 | M |
| `url_search_params` | 561 | 575 | M |
| C API | 981 | 1,003 | M |
| all of include/ + src/ | 27,423 | 33,258 | M |

---

## 3. Module graph

```
implementation.cpp   ada::parse<T>, can_parse, href_from_file, set/get_max_input_length
   |                 try_can_parse_absolute_fast (no object, one scan)          [a400 :44-271]
   v
parser.cpp           parse_url_impl<T, store_values>                            [a400 :324]
   |                 try_parse_simple_absolute<T> (canonical http/https)        [a400 :69]
   |                 (a411 adds try_parse_simple_relative, finish_simple_absolute_with_port,
   |                  16-byte scanners)                                          [a411 :1010,1284,1659]
   v
url_aggregator.cpp + url_aggregator-inl.h        (or url.cpp + url-inl.h for ada::url)
   |  parse_scheme_with_colon, parse_host, parse_ipv4, parse_ipv6, parse_opaque_host,
   |  consume_prepared_path, update_base_* (buffer edits), the setters, get_origin
   |
   +--> helpers.cpp      get_host_delimiter_location (+SIMD), parse_prepared_path, shorten_path,
   |                     prune_hash, trim_c0_whitespace, remove_ascii_tab_or_newline,
   |                     find_authority_delimiter(_special)
   +--> unicode.cpp      has_tabs_or_newline (+SIMD), to_lower_ascii (SWAR), percent_encode*,
   |                     percent_decode, form_urlencoded_decode, to_ascii (-> ada_idna),
   |                     forbidden host/domain tables, dot-segment checks
   |      #include "ada_idna.cpp"  (the IDNA amalgamation is compiled inside unicode.cpp) [a400 :9]
   +--> checkers.cpp/-inl.h  is_ipv4 (ends in a number), path_signature, verify_dns_length,
   |                     try_parse_ipv4_fast (+AVX-512), drive-letter checks
   +--> url_ip-inl.h     parse_ipv4_number, parse_hex_piece, ipv6_structure_plausible (AVX-512)
   +--> serializers.cpp  ipv4(), ipv6(), find_longest_sequence_of_ipv6_pieces
   +--> scheme-inl.h     perfect hash of the 6 special schemes, default ports
   +--> character_sets-inl.h  7 percent-encode bitmaps + hex "%XX\0" table
   +--> url_components   the 8 offsets, check_offset_consistency, to_string
log.h (ada_log: compiled out unless ADA_LOGGING=1), errors.h (one error), expected.h
```

All of it is in namespace `ada` (M). `parser-inl.h` (274 lines at v4.0.0) holds only
`parse_url_pattern_impl` (M, `a400 include/ada/parser-inl.h:18`). URLPattern sits on top of
the core and calls the same parser for its canonicalize steps (M, friend list in
`url_aggregator.h`).

---

## 4. Data model

### 4.1 `url_aggregator` (what node uses)

```
 url_base (virtual):  bool is_valid | bool has_opaque_path | uint8 host_type {DEFAULT, IPV4, IPV6}
                      | uint8 type (scheme::type)
 url_aggregator:      url_components components   (8 x uint32)
                      std::string    buffer       (the href)

 https://user:pass@example.com:1234/foo/bar?baz#quux
       |     |    |          | ^^^^|       |   |
       |     |    |          | |   |       |   `- hash_start      ('#' index, or omitted)
       |     |    |          | |   |       `----- search_start    ('?' index, or omitted)
       |     |    |          | |   `------------- pathname_start
       |     |    |          | `----------------- port            (the NUMBER, or omitted)
       |     |    |          `------------------- host_end
       |     |    `------------------------------ host_start      (points AT '@' when there are credentials)
       |     `----------------------------------- username_end
       `----------------------------------------- protocol_end    (index after ':')
 omitted = 0xFFFFFFFF
```

Facts (all M unless marked; `a400 include/ada/url_components.h`, `url_base.h`,
`url_aggregator-inl.h`):

- `scheme::type`: HTTP 0, NOT_SPECIAL 1, HTTPS 2, WS 3, FTP 4, WSS 5, FILE 6 (M,
  `a400 include/ada/scheme.h:41-48`). The odd order comes from the perfect hash
  `(2*len + first_char) & 7` (M, `scheme-inl.h`).
- `username_end` starts at 0, not omitted. Username = `[protocol_end+2, username_end)`.
  Password = `[username_end+1, host_start)`. Host = `[host_start(+1 if '@'), host_end)`. Port
  text = `[host_end+1, pathname_start)` (M, `a400 src/url_aggregator.cpp:773-849`).
- `has_authority()` = `buffer[protocol_end..+2] == "//"` (M, `url_aggregator-inl.h:736`).
- `has_dash_dot()`: a non-special URL with a null host and a path that starts with `//` stores
  `/.` between `host_end` and `pathname_start`. The pathname getter skips it (M,
  `url_aggregator-inl.h:817`, `:262-299`).
- `get_search()` and `get_hash()` return "" when the component is only `?` or `#` (M).
- Every edit is "replace a range of the buffer, then shift the later offsets"
  (`replace_and_resize`, `apply_shifted_non_scheme_offsets`) (M,
  `url_aggregator-inl.h:104`, `url_aggregator.cpp:23`).
- Invariant: offsets ascend; `port` fits 16 bits; `buffer[protocol_end-1] == ':'`
  (`check_offset_consistency`, `validate()`, M). The library calls `validate()` only inside
  `ADA_ASSERT_TRUE`, which is empty unless `ADA_DEVELOPMENT_CHECKS` (M). The fuzzers call it
  directly (M, `a400 fuzz/parse.cc`).
- 32-bit offsets cap a URL at 4 GiB (M, `url_components.h`). Default max length =
  `uint32_t` max, an atomic global (M, `a400 src/implementation.cpp:19`).
- Size: vtable pointer + 4 flag bytes + 32 offset bytes + one `std::string` = about 72 to 80
  bytes plus the heap buffer (D; G for the ABI layout). A Rust struct with `String` + 8 `u32` +
  4 bytes is 64 bytes (D).

### 4.2 `ada::url` (the other type)

Separate fields: `std::optional<std::string> host`, `std::string path`,
`std::optional<std::string> query`, `std::optional<std::string> hash`,
`std::optional<uint16_t> port`, `std::string username`, `std::string password`, and
`non_special_scheme` (M, `a400 include/ada/url.h`). `get_href()` builds a new string (M). The
parser is one template for both types: `if constexpr` picks the field code or the buffer
code (M, `a400 src/parser.cpp:331-336`). node uses `ada::url` only in `format` and in
`domainToASCII`/`domainToUnicode` (M, section 12).

---

## 5. The parser

### 5.1 Entry flow (`parse_url_impl`, `a400 src/parser.cpp:324-1313`)

```
input.size() > max_length or base invalid  -> invalid
store_values && no base && not digit-led host:
    try_parse_simple_absolute -> done (memcpy into buffer)            [a400 :365-386]
has_tabs_or_newline? -> copy and erase \t \n \r                         [:390]
trim C0 control or space (both ends)                                     [:402]
aggregator: reserve(smallest power of two above the input size)          [:416-420]
prune_hash: cut at the first '#'; keep the fragment for the end          [:424]
state loop (input_position never moves back)                             [:439]
append the fragment (FRAGMENT percent-encode set)                        [:1291]
final href length check                                                  [:1299]
```

- `state` has 20 values (M, `a400 include/ada/state.h`). The loop handles 19 (M: 19
  `case state::`). `FRAGMENT` is never entered: the fragment is cut first and appended last
  (M).
- No "state override" inside the loop. The setters do that logic themselves (M,
  `parse_scheme_with_colon<has_state_override>`, `set_host_or_hostname<override_hostname>`).
- One HOST state covers the spec's host and hostname states (M).
- Most states scan a run, not one code point: `find('@')`, `find('?')`,
  `get_host_delimiter_location`, `find_first_of("/\\?")` (M).
- `store_values = false` is the `can_parse` mode: PATH_START, PATH and OPAQUE_PATH return at
  once; the host is still fully checked (M, `:977-980`, `:1023-1025`, `:1077-1079`).
- Template instances: `parse_url_impl<url,true>`, `<url_aggregator,true>`,
  `<url_aggregator,false>` (M, `:1315-1320`).

### 5.2 Fast paths

| Path | Version | Shape | Mark |
|---|---|---|---|
| `try_parse_simple_absolute` | v4.0.0 | lowercase `http://` or `https://`, no extra slash, host not digit-led, host bytes 0x21-0x7E minus `# / : < > ? @ [ \ ] ^ \| %`, host <= 253 bytes, no `xn-`, not IPv4; path/query/hash bytes need no encoding; no dot segment. Two 256-entry class tables (`k_host_class`, `k_rest`). Copies the input, lowercases the host, adds `/` if no path | M (`a400 src/parser.cpp:25-321`) |
| `try_can_parse_absolute_fast` | v4.0.0 | `can_parse` with no base: one scan of the authority; returns true / false / "use the full parser" | M (`a400 src/implementation.cpp:44-271`) |
| `try_can_parse_clean_http` | v4.1.1 | a cheaper first check for clean http URLs | M (`a411 src/implementation.cpp:88`) |
| `try_parse_simple_absolute` (new) | v4.1.1 | special schemes with an 8-byte scheme match; keeps a plain host and finishes path/query/hash with the normal helpers | M (`a411 src/parser.cpp:1284`) |
| `finish_simple_absolute_with_port` | v4.1.1 | the same with a port | M (`a411 :1010`) |
| `try_parse_simple_relative` | v4.1.1 | `/path`, `foo`, `?q`, `#f` against a special base | M (`a411 :1659`) |
| `authority_has_at` | v4.1.1 | one 16-byte window: `@` before `/ ? #` sends userinfo URLs to the slow path | M (`a411 :357`) |

### 5.3 Path

`parse_prepared_path` (`a400 src/helpers.cpp:830`) and its buffer twin
`consume_prepared_path` (`a400 src/url_aggregator.cpp:1397`) are the same logic (M). One
pass of `path_signature` ORs a 256-entry table: bit 1 needs encoding, 2 backslash, 4 dot, 8
percent (M, `a400 src/checkers.cpp:65-109`). Then:

- trivial (special: no bit; non-special: no 1/4/8): append `/` + input (M);
- only dots and no `./` `../` segment: still trivial (M);
- special, no 1/2/8, not file: split on `/`, handle `.` and `..` (M);
- else the general loop: percent-encode each segment (PATH set), `%2e` forms of dot segments
  (`is_double_dot_path_segment` uses a 4-entry hash on length and first byte), Windows drive
  letters for `file` (M, `a400 src/unicode.cpp:385-440`).

### 5.4 Port

`parse_port`: reject a leading `-`; `std::from_chars` into `uint16_t` (out of range fails);
in the parse state the next byte must be end, `/`, `?`, or `\` if special; the default port of
the scheme clears the port (M, `a400 include/ada/url_aggregator-inl.h:859-896`).

---

## 6. The host parser (`url_aggregator::parse_host`, `a400 src/url_aggregator.cpp:484-590`)

```
input empty                         -> fail
starts '['  (must end ']')          -> parse_ipv6(inside)
not special                         -> parse_opaque_host
try_parse_ipv4_fast(input) ok       -> write a.b.c.d (drop one trailing '.'), host_type IPV4
no forbidden domain byte, no A-Z,   -> copy as is; if is_ipv4(host) ("ends in a number")
  and no "xn-"                          then parse_ipv4(host, in_place)
else                                -> unicode::to_ascii: percent_decode (from the first '%'),
                                       ada::idna::to_ascii, reject empty or a forbidden
                                       domain byte; if ends in a number -> parse_ipv4
                                       else write the ASCII domain
```

- **Ends in a number** (`checkers::is_ipv4`, `a400 src/checkers.cpp:12-61`): drop one trailing
  dot; the last byte must be a digit, `a-f` or `x`; the last label is all digits, or `0x` +
  lowercase hex (M). The input is lowercase here (D: both callers pass lowercased text).
- **IPv4 general** (`a400 src/url_aggregator.cpp:982-1055`, `include/ada/url_ip-inl.h:40-111`):
  up to 4 parts; each part is `0x` hex, `0`-led octal, or decimal; overflow checks per part;
  a non-last part > 255 fails; the last part must be < 2^(32 - 8*(parts-1)) (M). It keeps the
  buffer when the text is already canonical (4 pure decimal parts, no trailing dot) (M).
- **IPv4 fast** (`a400 include/ada/checkers-inl.h:63-202`): 7 to 16 bytes, pure decimal, at
  most one trailing dot; unrolled scalar code; an AVX-512BW+VL masked-load kernel only when
  the build enables those flags (M). Returns the address or `ipv4_fast_fail = 1 << 32` (M).
- **IPv6** (`a400 src/url_aggregator.cpp:1057-1199`): input 1 to 45 bytes (45 = the longest
  valid form, D); the spec's piece loop with `::` compress and an embedded dotted IPv4; hex
  pieces via a 256-entry nibble table (M). Serialize once, skip the write if the text is
  already canonical (M). Serializer: the longest zero run longer than 1 becomes `::`,
  lowercase hex, `[` `]` (M, `a400 src/serializers.cpp:60-121`).
- **Opaque host** (`:1201-1222`): fail on a forbidden host code point (17 bytes:
  NUL, TAB, LF, CR, space, `# / : < > ? @ [ \ ] ^ |`), then C0 percent-encode (M).
- **Forbidden domain code point** = forbidden host + `%` + all of 0x00-0x20 + 0x7F-0xFF
  (M, `a400 src/unicode.cpp:263-277`).
- **Setters** reach the same code: `set_host_or_hostname` finds the host end with
  `get_host_delimiter_location`, applies the state-override rules, and for `file` maps
  `localhost` to "" (M, `:593-730`). At v4.0.0 `parse_host` can change the buffer before it
  fails, so each setter copies the whole URL first and restores it (M, `:601`). At v4.1.1
  `parse_host` does not change the buffer on failure (M, comment `a411
  src/url_aggregator.cpp:694-700`).

---

## 7. IDNA (`ada_idna`, the amalgamation of the separate ada-url/idna project)

| Item | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| Unicode IDNA data | IDNA 17.0.0 (`a400 src/ada_idna.cpp:4873`) | IDNA 18.0.0 (`a411 :5099`) | M |
| compressed blob (raw deflate) | 62,377 bytes | 65,331 bytes | M |
| inflated tables | 224,608 bytes | 216,077 bytes | M |
| table sections | 18 (map stage1/stage2/bool blocks/UTF-8 mappings; NFD index/block/data; CCC index/block; NFC index/block/data; ID_Start; ID_Continue; Bidi start/end/value; combining ranges) | 21 (+ Joining_Type start/end/value) | M |
| input limit `max_domain_input_bytes` | 16,384, ASCII included | 16,384 for non-ASCII only | M |

Flow of `to_ascii` (`a400 src/ada_idna.cpp:6209-6334`, M):

```
size > 16384 -> fail            all ASCII -> lowercase copy, done
UTF-8 -> UTF-32 (own code, or simdutf when ADA_USE_SIMDUTF)   invalid UTF-8 -> fail
map (UTS 46 mapping, 2-stage table)
NFC unless is_already_nfc
per label (split on '.'):
   "xn--" label: must be ASCII; punycode decode; must be non-ASCII; map must not change it;
                 NFC must not change it; is_label_valid
   ASCII label : append as is
   other       : is_label_valid; append "xn--" + punycode
```

- `is_label_valid` checks: no leading combining mark, ContextJ (`CheckJoiners`), Bidi
  (`CheckBidi`) (M, `a400 :5804`, `:5849-5990`). NFC and the valid code point set are done by
  the map and NFC steps, as the comments in that function say (M).
- `to_unicode` never fails for a label: it decodes `xn--` labels that re-validate, else keeps
  the label (M, `a400 :6407-6501`).
- Tables load once per process: an atomic state (uninit, in progress, ready, failed), a
  compare-and-swap winner inflates and checks CRC-32, the others spin with a pause
  instruction (cap 10^9 spins); the buffer is never freed (M, `a400 :4709-4843`).
- No generator for these tables is in the ada repo: `tools/` holds a CLI, release scripts and
  `update-wpt.sh` only (M). The generator lives in the ada-url/idna project, which is not in
  the local clones (M: `engines/` list).
- `identifier.cpp` (ID_Start/ID_Continue) serves URLPattern group names, not URL parsing (M,
  `a400 :6505-6578`).

---

## 8. Percent-encode sets (`a400 include/ada/character_sets-inl.h`)

Each set is a 32-byte bitmap; `bit_at(set, c) = set[c >> 3] & (1 << (c & 7))` (M, `:515`).
Output uses `hex[1024]`: `"%00\0%01\0..."`, 4 bytes per value, so `hex + c*4` gives 3 bytes
(M, `:19`). Decoded with a script over the source (M):

| Set | C0 (0x00-0x1F) | 0x7F-0xFF | Printable members | Mark |
|---|---|---|---|---|
| C0_CONTROL | all | all | none | M |
| FRAGMENT | all | all | space `" < > \`` | M |
| QUERY | all | all | space `" # < >` | M |
| SPECIAL_QUERY | all | all | space `" # ' < >` | M |
| PATH | all | all | space `" # < > ? ^ \` { }` | M |
| USERINFO | all | all | space `" # / : ; < = > ? @ [ \ ] ^ \` { \| }` | M |
| WWW_FORM_URLENCODED | all | all | `! " # $ % & ' ( ) + , / : ; < = > ? @ [ \ ] ^ \` { \| } ~` (space is not in the set: the caller writes `+`) | M |

The sets are the same at v4.1.1 (M). Functions (M, `a400 src/unicode.cpp`, `unicode-inl.h`):
`percent_encode_index` (first byte to encode; 8-byte unrolled), `percent_encode(view, set)`
(returns a new string), `percent_encode<append>(view, set, out)` (returns false and writes
nothing when no byte needs encoding: the caller then appends the raw view), `percent_decode`
(from a known first `%`), `form_urlencoded_decode` (`+` to space; runs of `%XX` via a
256-entry unhex table).

---

## 9. SIMD and bit tricks

### 9.1 v4.0.0 (all chosen at compile time by `common_defs.h` macros)

| Function | What it finds | Bodies | Fallback | Mark |
|---|---|---|---|---|
| `has_tabs_or_newline` (`a400 src/unicode.cpp:64-242`) | any `\t` `\n` `\r` | SSSE3 `pshufb` lookup (table with 9,10,13 at their own index); NEON `tbl` same idea + `vmaxvq_u32`; SSE2 3 compares; LSX 3 compares; RVV `vmseq` + `vfirst` | SWAR: 8 bytes, has-zero-byte trick on `word ^ broadcast(c)` | M |
| `find_next_host_delimiter_special` (`a400 src/helpers.cpp:186-477`) | first `: / \ ? [` | SSSE3 and NEON nibble tables (low/high 16-byte tables, AND); SSE2 and LSX 5 compares; RVV 5 compares | 256-entry table loop | M |
| `find_next_host_delimiter` (`:482-738`) | first `: / ? [` | same 5 kinds | table loop | M |
| (16-byte bodies) | inputs under 16 bytes use a plain loop; the last partial block re-reads the final 16 bytes | | | M |
| `to_lower_ascii` (`a400 src/unicode.cpp:39-63`) | lowercase A-Z, report non-ASCII | SWAR only: `((w + (128-'A')) ^ (w + (128-'Z'-1))) & 0x80..` `>> 2` | | M |
| `path_signature`, `contains_forbidden_domain_code_point(_or_upper)` | OR of table values | 8-way / 4-way unrolled table ORs | | M |
| `try_parse_ipv4_fast` (`checkers-inl.h:148-202`) | pure decimal IPv4 | AVX-512BW+VL masked load, digit/dot masks, popcount of dots | unrolled scalar | M |
| `ipv6_structure_plausible` (`url_ip-inl.h:159-187`) | impossible colon shape | AVX-512 64-byte masked load, popcount, `colons & (colons << 1)` for `::` | none (prefilter only) | M |
| `scheme::get_scheme_type` (`scheme-inl.h`) | special scheme | perfect hash `(2*len + c0) & 7` + `branchless_load5` 64-bit key compare | | M |
| `is_double_dot_path_segment` | `..`, `.%2e`, `%2e.`, `%2e%2e` | length/2 range check, 2-bit hash, 16-bit prefix compare | | M |
| `try_parse_simple_absolute`, `try_can_parse_absolute_fast` | URL shape | 256-entry class tables, scalar | | M |

- Macros: `ADA_SSSE3` if `__SSSE3__`; `ADA_SSE2` on any x86-64; `ADA_AVX512` if
  `__AVX512BW__` and `__AVX512VL__`; `ADA_NEON` on aarch64; `ADA_LSX` if `__loongarch_sx`;
  `ADA_RVV` if RVV intrinsics >= 0.11 (M, `a400 include/ada/common_defs.h:240-267`).
- No LASX code at either tag (M: no match).
- D: a generic x86-64 build (node's default) gets the SSE2 bodies and the scalar IPv4 path; an
  aarch64 build gets NEON.

### 9.2 Added in v4.1.1

| Item | What | Mark |
|---|---|---|
| Nibble-table scanners (`a411 src/parser.cpp:144-197`, `421-979`) | host, path, query, hash runs, 16 bytes at a time; the low/high tables are built at compile time from the scalar class tables, so scalar and vector cannot disagree; `static_assert(fits)` | M |
| Run-time SSSE3 check (`a411 src/parser.cpp:27-55`, `:408-415`) | on GCC/Clang x86-64 without `-mssse3`: `pshufb` lives in `target("ssse3"), noinline` functions; a cached `__builtin_cpu_supports("ssse3")` picks them; else SSE2 code. MSVC and clang-cl stay SSE2 | M |
| SIMD `percent_encode` (`a411 src/unicode_percent_encode.cpp`) | look up the 32-byte set bitmap with two `pshufb` (or one NEON `tbl2`, or RVV indexed load); 32-byte steps; used only for a suffix of 48+ bytes (`kPercentEncodeSimdMin`, `:276`); the same cached SSSE3 check (`:296-310`) | M |
| NEON zero test (`a411 src/helpers.cpp:194-235`) | `vshrn` to a 64-bit nibble mask; `ADA_NEON_SAFE_ZERO_CHECK = 1` (default) uses an integer compare; `0` uses a double compare that is wrong under flush-to-zero | M |
| AVX-512 IPv4 | now needs VBMI2 too (`a411 include/ada/checkers-inl.h:127`) | M |
| AVX-512 IPv6 kernel | full parse with VBMI + VBMI2 (`ADA_AVX512_IPV6`, `a411 include/ada/url_ip-inl.h:17-21`) | M |

### 9.3 Against ep9's SIMD rules (D)

- ep9 has one dispatch module: a feature bitset detected once, one body table per hot loop,
  an `EP9_SIMD=` force (M, `e9 crates/ep9_platform/src/simd.rs:1-46`).
- Its bits: AVX2, SHA_NI (needs SHA + SSE4.1 + SSSE3), AVX512_POPCNT (F + VL + VPOPCNTDQ),
  NEON, SHA2, SIMD128; READY is bit 7; the type is `AtomicU8` (M, `:53-77`). There is no bit
  for SSSE3 alone or for AVX-512BW/VBMI/VBMI2. One bit (bit 6) is free (D).
- SSE2 on x86-64 and NEON on aarch64 are baseline for those targets (D), so the SSE2 and NEON
  bodies need no detection; wasm needs a SIMD128 build form (M, `simd.rs:8-10`).
- Toolchain is Rust 1.99.1 (M, `e9 rust-toolchain.toml`). `std::arch` has the SSE2, SSSE3 and
  NEON intrinsics; AVX-512 intrinsics are stable since Rust 1.89 (G).

---

## 10. Memory and allocation

| Step | Allocation | Mark |
|---|---|---|
| `url_aggregator` default | empty `std::string` (small-string buffer) | M |
| fast path | one `resize` of the buffer to the input length (+1 if `/` is added) | M |
| tab/newline in input | one copy of the whole input | M (`a400 src/parser.cpp:390-395`) |
| slow path reserve | `(0xFFFFFFFF >> clz(1 \| size)) + 1`: the smallest power of two above the input size (a 16-byte input reserves 32) (comment: "should not be removed hastily") | M (`:404-421`); D for the example |
| userinfo | `percent_encode` returns a new string per part | M |
| path, non-trivial | copy of the current path, a temp string per encoded segment, then one buffer edit | M |
| query, fragment | encoded straight into the buffer (`percent_encode<true>`) | M |
| IDNA host | a copy of the host, a decoded copy if `%`, then UTF-32 `working`, `mapped`, `post_map`, the output string | M |
| setters v4.0.0 | a full copy of the `url_aggregator` for rollback on every call except `set_href` | M (`a400 src/url_aggregator.cpp:234,253,278,328,350,430,455,601`) |
| setters v4.1.1 | the copy only when `buffer + 3*input + 16 > max_length`, or for a non-ASCII host | M (`a411 src/url_aggregator.cpp:216-220`, `:707-722`) |
| `set_href` | parses a new URL, then copies it in (v4.1.1 moves it) | M |
| IDNA tables | one 216 KiB to 225 KiB heap block per process, never freed | M |

D: node's `update` parses the href again on every setter call (section 12), so one JS setter
costs one parse + one setter + one new JS string.

---

## 11. Error model

- No exceptions in the parser (M). `url_base::is_valid` is the flag; host/IP/port parsers
  set it and return false (M).
- `ada::result<T> = tl::expected<T, ada::errors>`; `errors` has one value, `type_error` (M,
  `a400 include/ada/errors.h`, `implementation.h`).
- `parse` returns `tl::unexpected(type_error)` when `!is_valid` (M,
  `a400 src/implementation.cpp:276-283`). `can_parse` returns bool (M).
- Setters return bool; `set_search` and `set_hash` return void (they cannot fail) (M).
- Not handled: `std::bad_alloc` from `std::string` (D). `helpers::substring(a, b)` with
  `b < a` prints and calls `abort()`, but only under `ADA_DEVELOPMENT_CHECKS` (M,
  `a400 include/ada/helpers.h:107-118`). That macro is on by default in builds without
  `NDEBUG` and without optimization (M, `common_defs.h:181-192`). In a release build the
  call goes to `std::string_view::substr`, which throws `std::out_of_range` if the start is
  past the end (D; it cannot happen while the offsets are valid).
- Logging: `ada_log(...)` is empty unless `ADA_LOGGING=1` (M, `log.h`). Asserts:
  `ADA_ASSERT_TRUE` only with `ADA_DEVELOPMENT_CHECKS` (M, `common_defs.h:185-226`).
- Input contract: valid UTF-8 (M, doc of `parse`). The fuzzer compares the two URL types only
  for valid UTF-8 input (M, `a400 fuzz/parse.cc`).

---

## 12. The API node uses

### 12.1 The `url` binding (`n26 src/node_url.cc`)

| JS binding | Lines | ada calls | Mark |
|---|---|---|---|
| `parse(input, base, raise)` | 421-480 | `ParseUrlFromV8String` -> `ada::parse<url_aggregator>(input, base)`; writes components; returns href (or the input string itself when they are equal) | M |
| `canParse(input[, base])` | 303-324; V8 fast calls 326-365 | `ada::can_parse(input[, &base])` | M |
| `update(href, action, value)` | 482-565 | parse href; then by action 0-9: `set_protocol`, `set_host`, `set_hostname`, `set_port`, `set_username`, `set_password`, `set_pathname`, `set_search`, `set_hash`, `set_href`; false on failure | M (`n26 src/node_url.h:23-34`) |
| `format(href, hash, unicode, search, auth)` | 370-419 | `ada::parse<ada::url>`; clears `hash` / `query` / credentials by field; `host = ada::idna::to_unicode(hostname)`; `get_href()` | M |
| `getOrigin(input)` | 278-301 | `parse<url_aggregator>` + `get_origin()` | M |
| `domainToASCII(s)` / `domainToUnicode(s)` | 224-276 | `ada::parse<ada::url>("ws://x")` + `set_hostname(s)` + `get_hostname()` (+ `ada::idna::to_unicode`); "" on failure | M |
| `pathToFileURL(path, windows[, host])` | 162-222 | node's own `EncodePathChars` table, then `parse<url_aggregator>`; `set_hostname` for a UNC host | M |
| components | 567-579 | 9-slot `Uint32Array`: the 8 offsets + `type` (`kURLComponentsLength = 9`) | M |

- `ParseUrlFromV8String` (`n26 src/node_url.cc:46-69`): a one-byte V8 string that
  `simdutf::validate_ascii` accepts is parsed in place with no copy; others go through
  `Utf8Value` (lone surrogate becomes U+FFFD) (M).
- The JS `URLContext` keeps `href` + the 8 values + `scheme_type`; getters slice the JS string
  (M, `n26 lib/internal/url.js:177-189`, `:963`, `:1122-1129`). Example: `hostname` skips one
  `@` at `host_start` (M).

### 12.2 Other node C++ callers (M, `n26 src/`)

| Caller | ada call |
|---|---|
| `encoding_binding.cc:498, 511` (`toASCII`/`toUnicode`; `lib/url.js:39` legacy `url.parse`) | `ada::idna::to_ascii`, `ada::idna::to_unicode` (raw, no forbidden-code-point step) |
| `cares_wrap.cc:1806, 1989` (dns) | `ada::idna::to_ascii` |
| `module_wrap.cc:1294`, `node_modules.cc:115, 563, 569, 615`, `path.cc:361`, `node_file.cc:5545`, `node_blob.cc:493` | `ada::parse` |
| `node_sqlite.cc:1894` | `ada::can_parse` |
| `node_url.cc:647-768` (`FromFilePath`, `FileURLToPath`) | `ada::href_from_file`, `ada::unicode::percent_decode`, `ada::idna::to_unicode` |
| `node_url_pattern.cc` / `.h` (global `URLPattern`) | `ada::url_pattern` with node's V8 `RegExp` regex provider |

node does not use ada's `url_search_params` (M: no hit in `n26 src/`); its URLSearchParams is
JS, which ep9 already ports (M, `e9 crates/ep9_rt/src/web/url.rs:1-18`).

---

## 13. Facts for the Rust port (D unless marked)

1. The href is pure ASCII: every encode set covers C0 and 0x7F-0xFF, hosts are ASCII after
   domain to ASCII or C0-encode, schemes are `[a-z0-9+.-]`. So the href fits a Latin-1 JS
   string, and UTF-8 byte offsets equal UTF-16 indexes. ep9 strings have a Latin-1 form
   (M, `e9 crates/ep9_vm/src/atoms.rs:381` `JsStr::Latin1`, `string::new_string_latin1`).
2. ada reads UTF-8 only. ep9 inputs are Latin-1 or UTF-16 strings. An ASCII Latin-1 string can
   go in with no copy (as node does). Others need UTF-8 (lone surrogate to U+FFFD) or a second
   front end.
3. One `String` + 8 `u32` + flags maps 1:1 to Rust; no `virtual` is needed (the parser is a
   template on the type, M).
4. `ada::url` is needed by node only for `format` and the `domainTo*` calls; both can be done
   on `url_aggregator` with setters and clears.
5. The C++ alias hazard of #1320 does not exist in safe Rust; the setter must copy or borrow
   the input before it edits the buffer.
6. v4.1.1's `parse_host` "no buffer change on failure" removes the need for a full rollback
   copy in most setters.
7. The IDNA part is about 2,700 lines of logic plus about 220 KiB of tables (from section 2.2:
   6,579 - 3,904 lines, M inputs).
8. ada's scalar fallbacks are complete for every SIMD body (M, section 9.1), so a scalar-first
   port is possible and SIMD bodies can come one table at a time.

---

## 14. Open

1. **Port base.** v4.0.0 gives node v26.14.0's exact output, bugs included. v4.1.1 has the
   IDNA (Bidi, ContextJ, NFC), file-drive and IDNA 18.0.0 fixes. Which one do the WPT url
   files of DL 7056 and node's 29 `test-whatwg-url-*` tests expect? Check the WPT and node
   fixture versions against section 1.1.
2. **IDNA data source.** Port ada_idna's tables (deflate blob; IDNA 17.0.0 or 18.0.0), or build
   the tables from Unicode data with an ep9 tool, or use `icu_normalizer` 2.4.0, which is
   already in ep9's graph (M, `e9 Cargo.toml:67`). The Unicode version of each source must
   match the IdnaTestV2 data the tests use. Not checked here.
3. **ada_idna licence.** The amalgamated `ada_idna.cpp` has no licence header (M: no match).
   ada's repo is MIT OR Apache-2.0 (M, `README.md` "License", `LICENSE-MIT`,
   `LICENSE-APACHE`). The idna project's own licence is not in the local clones. Confirm
   before porting the tables. The table in `character_sets-inl.h` credits node's
   `node_url_tables.cc` (M, file header).
4. **SIMD order.** Which kernels first (host delimiter and tab scan are on every parse; the
   v4.1.1 scanners and `percent_encode` help long URLs). ep9's `AtomicU8` bitset has one free
   bit; SSSE3 alone and AVX-512BW/VBMI2 need bits or a wider type.
5. **Input front end.** Parse Latin-1 bytes directly (0x80-0xFF as U+0080-U+00FF, encoded as 2
   UTF-8 bytes) or transcode first like node. Decide with the other readers.
6. **URLPattern.** node 26 exposes a global `URLPattern` built on `ada::url_pattern` + V8
   `RegExp` (M). In or out of this port, and on which ep9 RegExp entry point, is not decided
   here.
7. **`can_parse` speed paths.** v4.0.0 `try_can_parse_absolute_fast` and v4.1.1
   `try_can_parse_clean_http` are extra code to port and test; their value for ep9 is not
   measured.
8. **Fuzz.** ada's 10 fuzz targets at v4.0.0 (`fuzz/*.cc`, 2,915 lines, M) include a
   differential `ada::url` vs `url_aggregator` check. If ep9 ports only one type, the
   differential needs another reference (the C++ ada build on a VM, or WPT only).

No text here proposes any post to the ada project (its AI policy asks for a human in the loop,
M, `AI_USAGE_POLICY.md`).
