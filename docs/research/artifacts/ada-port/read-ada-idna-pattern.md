# R38 read B: ada IDNA, URLSearchParams and URLPattern, and the test data

Route R38 (port ada-url into Rust; OL M6-ORCH-2809, owner words 2026-12-13: "For URL
implementation, our goal is port ada-url into Rust"). Reader B. Scope: (1) `ada_idna`,
(2) ada's `url_search_params`, (3) ada's `url_pattern` and its regex provider, (4) ada's test,
fuzz and benchmark data. Reader A (`read-ada-core.md`) has the parser, the host parser and the
SIMD paths.

**Marks.** M = read now in the source (or measured now by a script on the source). D = derived
from facts read now. G = guess. In a table, the mark in the last column covers every number in
that row, unless a cell has its own mark.

**Cite keys.** `a400` = ada tag v4.0.0 (b12a893a). `a411` = ada tag v4.1.1 (75f282df).
`n26` = node v26.14.0 (193c052e). `e9` = ep9 069903f5 (worktree of branch m2m16/r38-url-port).
`icu` = the ICU4X checkout of `e9 third_party/icu4x.commit` (031d9e89, ICU4X 2.4.0). A cite is
`key path:line`. All ada reads used `git show <tag>:<path>`. No build, no network.

**Measurements made now.** I inflated the IDNA table blob of both ada tags with Python `zlib`
(raw DEFLATE): the sizes and the CRC-32 match the constants in the source at both tags (M).
Then I compared the decoded tables with the UCD 17.0.0 tables that ep9 already has in
`e9 crates/ep9_rx1/src/unicode_tables.rs` and `unicode_sets.rs` (VERSION "17.0.0",
`unicode_sets.rs:28`). Scripts and outputs stayed in the session scratch folder (not in the repo). Section 1.6
has the results.

---

## 0. The short form

```
 (1) IDNA      ada_idna = one amalgamated file of the separate ada-url/idna project
               logic: map -> NFC -> per label (punycode, validity: combining mark, ContextJ, Bidi)
               data : one raw-DEFLATE blob (62,377 B -> 224,608 B at v4.0.0) (M)
               v4.0.0 data mixes Unicode versions; v4.1.1 data is Unicode 18 (M)
               generator scripts are NOT in the ada repo (M)
          ==>  D: port the v4.1.1 logic; generate the tables in ep9 from pinned Unicode files
               (the ep9_rx1 generator form), at the Unicode version that H26 names (17 today)

 (2) URLSearchParams
               ada::url_search_params is not used by node (M); node's class is JS (M);
               ep9 already ports node's JS (crates/ep9_rt/src/web/lib/url.js) (M)
          ==>  D: do not port ada's url_search_params

 (3) URLPattern
               ada: url_pattern<regex_provider>, a C++20 concept with 3 static functions (M)
               node v26.14.0: provider = V8 RegExp, flags v + s (+ i) (M)
          ==>  D: a Rust trait; ep9's provider = Cx::regexp_create / Cx::regexp_exec of ep9_vm
               (RX0 regress fork today, RX1 later, same API); not in the M4 gate (M)

 (4) Test data: WPT json in ada tests/wpt (15 files), ada gtest suites (208 cases at v4.0.0),
               10 libFuzzer targets, benchmarks with an external URL data set (M/D)
```

---

## 1. `ada_idna`

### 1.1 What and where

| Item | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| File | `src/ada_idna.cpp` + `include/ada/ada_idna.h` (amalgamations; first line "auto-generated ... Do not edit!") | same | M |
| Size of `src/ada_idna.cpp` | 409,832 B, 6,579 lines | 433,874 B, 7,012 lines | M |
| Lines that are blob hex | 3,899 | 4,084 | M |
| Lines of code and comments | about 2,680 | about 2,928 | D |
| ada-idna release in it | after v0.6.0 (commit 013a36e4) plus "compress tables, safety, and perf" (9d633daf) and 2 sync fixes | v0.8.0 (d0b2c9e5); v0.7.0 (473c293e) moved the data to IDNA 18.0.0 | M (`git log`) |
| Header of `ada_idna.h` | 9 public parts: transcoding, map, normalize, punycode, validity, limits, to_ascii, to_unicode, identifier | same | M (`a400 include/ada/ada_idna.h:13-199`) |
| simdutf | optional, `ADA_USE_SIMDUTF` default OFF in ada's CMake (`a400 CMakeLists.txt:23`); node builds with `ADA_USE_SIMDUTF=1` (`n26 deps/ada/ada.gyp`) | same | M |

The rest of ada calls only 4 IDNA functions (M, grep of `idna::` over `a400 src` and
`include`):

| Caller | IDNA call | Use |
|---|---|---|
| `a400 src/unicode.cpp:639` (`unicode::to_ascii`, from `parse_host` when the host has a non-ASCII byte, an upper-case or forbidden byte, or `xn-`) | `idna::to_ascii` | domain to ASCII |
| `a400 src/url_pattern_helpers.cpp` | `idna::valid_name_code_point` (3), `idna::is_ascii` (2) | URLPattern group names |
| `a400 src/ada_c.cpp` | `idna::to_ascii`, `idna::to_unicode` | C API only |

node calls `ada::idna::to_unicode` directly at `n26 src/node_url.cc:269, 400, 719`
(`domainToUnicode`, `format` with unicode, file path text) (M). node's `domainToASCII` runs
`set_hostname` on a parsed `"ws://x"` (`n26 src/node_url.cc:224-249`) (M).

### 1.2 The pipeline (`to_ascii`, `a400 src/ada_idna.cpp:6208`)

```
input UTF-8 (already percent-decoded by the caller)
  |-- size > 16,384 B (max_domain_input_bytes, :6074) ------------------------> fail
  |-- all ASCII --------------------------------------------> lowercase (SWAR), done
  v                       (WPT agrees: toascii.json "xn--a" -> "xn--a"; "xn--a.ß" -> null) (M)
UTF-8 -> UTF-32 (own code or simdutf); invalid UTF-8 -> fail
map()        2-stage table: VALID / DISALLOWED -> fail / IGNORED / UTF-8 mapping   (:5020)
normalize()  skip if is_already_nfc(); else decompose, sort marks by CCC, compose   (:5442)
per label (split on '.'):
  "xn--" label : ASCII only; punycode_to_utf32; must be non-ASCII; map must not change it;
                 NFC must not change it; is_label_valid
  ASCII label  : copy
  other label  : is_label_valid; "xn--" + utf32_to_punycode
```

Validity (`is_label_valid`, `a400 :5804`; `check_label`, `a411 :6189`) (M):

| Check (UTS 46 / RFC) | v4.0.0 | v4.1.1 |
|---|---|---|
| Not empty-label error | empty label is valid | same |
| Must not begin with a combining mark (gc=M) | range table `combining` (290 ranges) | 333 ranges |
| CheckHyphens | off (URL standard) | off |
| ContextJ U+200C / U+200D (RFC 5892 A.1, A.2) | hard-coded `virama[]`, `R[]`, `L[]`, `D[]` lists (`:5852-5900`); the loop **returns** at the first joiner (`:5912-5945`) | `is_contextj_valid` (`:6113`): ccc = 9 from the CCC table, then `Joining_Type` table with T skipped on both sides; checks every joiner |
| CheckBidi (RFC 5893 sec. 2) | only for labels that hold R, AL or AN (`:5984`) | every label once the domain holds an RTL label (`bidi_domain`, commit 91f98a71) |
| NFC quick check | a multi-code-point canonical decomposition counts as NFC (`:5328`) | `decomposition_is_not_nfc` (`:5588`): composition exclusions and the Unicode 16 rule (U+1611E U+16121) count |

Punycode (`a400 :5517-5720`) (M): RFC 3492 with 32-bit overflow checks; decode rejects a label
whose decoded form starts with `xn--` (whatwg/url issue 803); `verify_punycode` keeps only the
first 4 decoded code points (no allocation).

`to_unicode` (`a400 :6407`) (M): never fails for a label; a bad `xn--` label stays as it is.

`valid_name_code_point` (`a400 :6539`) (M): ASCII fast path, then a binary search in the
`id_start` or `id_continue` range table. No special case for U+200C/U+200D: they are in
ID_Continue since Unicode 15.1 (G from UAX 31 memory; the v4.0.0 table equals UCD 17
ID_Continue, section 1.6).

### 1.3 Tables: layout and sizes

Storage (M, `a400 :236-4843`): one `alignas(8) constexpr uint8_t compressed[]` (raw DEFLATE,
little-endian payload). At the first call, `ensure_tables()` (`:4745`) allocates a heap
buffer, inflates with its own RFC 1951 inflater (`inflate_raw`, `:394`), checks CRC-32,
byte-swaps on big-endian hosts, and publishes 18 (v4.1.1: 21) pointers. Init is an atomic
state with a compare-and-swap winner; the others spin with `pause`/`yield` (cap 10^9 spins).
The buffer is never freed.

| Section | Element | v4.0.0 count | v4.0.0 bytes | v4.1.1 count | v4.1.1 bytes |
|---|---|---|---|---|---|
| idna_stage1 (one entry per 64 code points) | u16 | 3,282 | 6,564 | 4,081 | 8,162 |
| idna_stage2 (mixed blocks of 64) | u16 | 11,456 (179 blocks) | 22,912 | 11,712 (183 blocks) | 23,424 |
| idna_bool_blocks (all valid/disallowed blocks) | u64 | 225 | 1,800 | 225 | 1,800 |
| idna_utf8_mappings (NUL-ended UTF-8 strings) | u8 | 17,383 | 17,383 | 17,651 | 17,651 |
| decomposition index / block / data | u8 / u16 / u32 | 4,352 / 17,219 (67 x 257) / 9,102 | 4,352 / 34,438 / 36,408 | 4,352 / 17,990 (70 x 257) / 9,255 | 4,352 / 35,980 / 37,020 |
| ccc index / block | u8 / u8 | 4,352 / 17,152 (67 x 256) | 4,352 / 17,152 | 4,352 / 17,664 (69 x 256) | 4,352 / 17,664 |
| composition index / block / data | u8 / u16 / u32 | 4,352 / 17,219 / 1,883 | 4,352 / 34,438 / 7,532 | 4,352 / 6,939 (27 x 257) / 1,923 | 4,352 / 13,878 / 7,692 |
| id_continue, id_start (raw ranges) | u32 pairs | 1,418, 776 | 11,344, 6,208 | 1,437, 789 | 11,496, 6,312 |
| Bidi: dir_start, dir_final, dir_value | u32, u32, u8 | 1,449 ranges | 5,796 + 5,796 + 1,449 | 1,608 ranges | 6,432 + 6,432 + 1,608 |
| combining (gc=M ranges) | u32 pairs | 290 | 2,320 | 333 | 2,664 |
| Joining_Type: start, final, value | u32, u32, u8 | none | 0 | 533 ranges | 2,132 + 2,132 + 533 |
| **Inflated total** (sections + alignment pad) | | | **224,608** (pad 12, D) | | **216,077** (pad 9, D) |
| **Compressed blob** | | | **62,377** | | **65,331** |
| CRC-32 of the inflated payload | | | 0x6F4A6B2E | | 0xC16EA7DE |

All numbers in this table: M (the source constants, `a400 :532-581`, `a411 :533-589`, and my
inflate). The mapping table covers code points below `IDNA_LOW_RANGE_END`: 0x33480 at v4.0.0
(`:4905`), 0x3FC40 at v4.1.1 (`a411 :5133`); above it, U+E0100..U+E01EF are ignored and
everything else is disallowed (M, `a400 :4932-4950`).

### 1.4 The generator scripts and the Unicode version

- The table comments name `scripts/pack_tables.py` (both tags), `scripts/idna_table.py`,
  `scripts/unicode_data_table.py` and `scripts/derived_table.py` (v4.1.1) (M,
  `a400 :524`, `a411 :5103, :5324, :6074, :6945`).
- None of them is in the ada repo at either tag: `git ls-tree -r` finds no `scripts/` path
  and no such file name; `tools/` holds `cli/`, `release/`, `prepare-doxygen.sh`,
  `run-clangcldocker.sh` and `update-wpt.sh` only (M). No workflow in `.github/` names
  `idna` (M). They live in the ada-url/idna project, which is not in the local clones (M:
  the `engines/` list).
- So ada's IDNA tables cannot be rebuilt from the ada clone (D).
- Versions: v4.0.0 says "IDNA 17.0.0" (`a400 :4873`, `:6513`); v4.1.1 says "IDNA 18.0.0"
  (`a411 :5099`) (M). node v26.14.0's `deps/ada/ada.cpp:5013` says "IDNA 17.0.0" and
  `deps/ada/ada.h:11609` says ADA_VERSION "4.0.0" (M).

### 1.5 What changed in IDNA from v4.0.0 to v4.1.1 (M, `git log v4.0.0..v4.1.1`, 100 commits)

| Commit | Change |
|---|---|
| 473c293e "update ada-idna to v0.7.0" | all tables regenerated at IDNA 18.0.0; Joining_Type table added; ContextJ rewritten; NFC quick check fixed (8,443 changed lines in `src/ada_idna.cpp`) |
| 91f98a71 "apply IDNA CheckBidi to every label in a Bidi domain" | `check_label(label, bidi_domain)`; "1.ا" is now rejected |
| d0b2c9e5 "update ada-idna to v0.8.0" | 3 changed lines (version text) |
| 51db1d3c, 16a57723 | IDNA expansion and the max-length checks around `set_host` and `can_parse` (Reader A) |

There is no ada tag with the fixed logic and Unicode 17 data: v0.7.0 changed both at once (D).

### 1.6 Data check: the v4.0.0 tables mix Unicode versions (measured now)

Method: decode each section of the inflated blob into per-code-point values, then compare with
ep9's UCD 17.0.0 tables (`e9 crates/ep9_rx1/src/unicode_tables.rs` ID_START `:446`,
ID_CONTINUE `:1134`; `unicode_sets.rs` General_Category "M" and "Cn") and with the v4.1.1
blob. "Assigned in 17" = not in UCD 17 gc=Cn.

| Section | v4.0.0 against UCD 17 / v4.1.1 | Verdict | Mark |
|---|---|---|---|
| IDNA mapping (status + mapping string, all code points) | 13,007 code points differ from v4.1.1; 0 of them are assigned in UCD 17 | Unicode 17 | M (D for the verdict) |
| ID_Start | 776 raw ranges = 684 merged = **equal** to ep9_rx1 ID_START (684) | Unicode 17 | M |
| ID_Continue | 1,418 raw = 799 merged = **equal** to ep9_rx1 ID_CONTINUE (799) | Unicode 17 | M |
| combining (gc=M) | 2,295 code points; UCD 17 gc=M has 2,543 (327 ranges); 248 missing in 43 ranges, e.g. U+08CA-08D2, U+0C3C, U+1715, U+1E2AE, U+0897-089F, U+1611E-1612F | older than Unicode 14 for this section | M (G for the exact version) |
| Bidi_Class | 15,942 code points assigned in UCD 17 have no entry (find_direction gives NONE), e.g. U+061D, U+0870-088E; v4.1.1 has 0 such code points | older data | M |
| CCC | 46 code points assigned in UCD 17 have ccc 0 in v4.0.0 and a non-zero ccc in v4.1.1 (e.g. U+0897, U+1ACF-1ADD); v4.1.1 adds ccc 9 at U+113CE, U+113CF, U+113D0, U+1612F | older than Unicode 16 | M |
| Canonical decomposition | 20 code points assigned in UCD 17 lack their canonical decomposition, e.g. U+105C9, U+11383, U+16121-16128, U+16D68-16D6A | older than Unicode 16 | M |
| ContextJ virama list | 61 entries; its own CCC table has 65 code points with ccc 9; missing U+1715, U+11070, U+11F41, U+11F42 | incomplete | M |
| ContextJ R / L / D lists | 71 / 1 / 326 code points; v4.1.1 Joining_Type (Unicode 18) has R 153, L 27, D 615, T 2,255, C 7; every list entry is in the matching v4.1.1 set | incomplete; T not handled | M |

Effects (D): with v4.0.0 data, a label that starts with one of the 248 marks passes the
"no leading combining mark" check; an Arabic label with a letter from U+0870-088E fails
CheckBidi (NONE is not an allowed class); Unicode 16 sequences such as U+1611E U+1611E do not
compose. The WPT IdnaTestV2 data is generated with `--exclude-bidi: True`
(`a400 tests/wpt/IdnaTestV2.json:2`, M), so WPT does not test the Bidi rule (D). I did not run
ada on WPT (no C++ build on the Mac), so the effect on WPT results is not known (open).

### 1.7 ep9's pinned Unicode data

| Fact | Cite | Mark |
|---|---|---|
| H26 rule: "Unicode 17 everywhere (oxc via unicode-id-start 1.5.0, regress, ICU4X 2.3)" | `e9 docs/adr/H26-toolchain-and-unicode.md:23` | M |
| dep-guards check 2 keeps unicode-id-start >= 1.5.0 (Unicode 17); the lock has 1.5.0 | `e9 .github/scripts/dep-guards.sh:120`; `e9 Cargo.lock` | M |
| ep9_rx1 makes its Unicode tables in the repo: `crates/ep9_rx1/data/gen-tables.py` and `gen-sets.py` read UCD 17.0.0 files (passed as a directory; the files are not in the repo); THIRD-PARTY-LICENSE "Unicode Character Database (Unicode-3.0)" lists the outputs and the sha256 of 13 input files | `e9 crates/ep9_rx1/data/gen-tables.py:1-12`; `e9 THIRD-PARTY-LICENSE:434-460` | M |
| Already pinned UCD 17.0.0 inputs: UnicodeData.txt, DerivedCoreProperties.txt, DerivedNormalizationProps.txt, PropertyValueAliases.txt, CaseFolding.txt and 8 more | `e9 THIRD-PARTY-LICENSE:446-460` | M |
| ICU4X in the lock: all icu crates `=2.4.0` (`compiled_data`); `icu_normalizer` 2.4.0, `icu_normalizer_data` 2.4.0, `icu_properties` 2.4.0, `icu_properties_data` 2.4.0 | `e9 Cargo.toml:61-78`; `e9 Cargo.lock` | M |
| ICU4X 2.4 is **Unicode 18** ("Updated to Unicode 18"); datagen tag `release-79.1rc` | `icu CHANGELOG.md:7`; `icu provider/source/src/lib.rs:132` | M |
| So H26's "ICU4X 2.3 / Unicode 17" text is stale for Intl: the shipped Intl data is Unicode 18 (pre-existing; not in R38 scope) | (the 2 rows above) | D |
| ICU4X 2.4 compiled data has every property that ada's tables hold: UTS 46 map + NFC (`icu_normalizer::uts46::Uts46Mapper`, data `normalizer_uts46_data_v1`, 140,266 B of baked source), NFC, Canonical_Combining_Class, Bidi_Class, Joining_Type, ID_Start, ID_Continue, General_Category | `icu components/normalizer/src/uts46.rs:1-170`; file list of `icu_properties_data-2.4.0/data` and `icu_normalizer_data-2.4.0/data` in the cargo registry | M |
| ICU4X UTS 46 data merges map and NFC; disallowed becomes U+FFFD; no per-code-point status table | `icu components/normalizer/src/uts46.rs:84-110` | M |
| dep-guards check 25: `icu_normalizer` may have only `ep9_intl` as a workspace dependent | `e9 .github/scripts/dep-guards.sh:488-500` | M |
| rt-guards DEPS: `ep9_rt` may depend only on ep9_builtins, ep9_bytecode, ep9_frontend, ep9_heap, ep9_vm and `oxc_resolver = "=11.24.3"`; no feature lists | `e9 .github/scripts/rt-guards.mjs:19-20, 44-46, 405-439` | M |
| No IDNA or punycode code exists in ep9 (`punycode` appears only as a node module name) | grep of `e9 crates` | M |

### 1.8 Verdict: generate or port as data?

| Option | What | For | Against | Verdict |
|---|---|---|---|---|
| A. Port the v4.0.0 blob as data | copy the 18 sections | node v26.14.0 uses this data | 6 stale or incomplete sections (1.6); no generator to update it | No (D) |
| A'. Port the v4.1.1 blob as data | copy the 21 sections | fixed and complete | Unicode 18, not H26's 17; the WPT IdnaTestV2 that node v26.14.0 ships is the Unicode 17 one (1.9); generator not in the repo, so ep9 could never rebuild it | No (D) |
| C. ICU4X at run time | call icu_normalizer UTS 46 + icu_properties from the URL code | data already in the binary for Intl | blocked by dep-guards check 25 and rt-guards DEPS; Unicode 18; a different structure from ada (the port is "ada into Rust") | No (D) |
| C'. Generate from ICU4X baked data | a `tools/` crate (own workspace, as `tools/cldr-tables`) reads ICU4X 2.4 data and writes ada's layout | uses data pinned in the lock | Unicode 18 only, until ICU4X and H26 meet; the per-code-point IDNA status must be derived by running the UTS 46 normalizer per code point | Only if the owner moves H26 to 18 (D) |
| **B. Generate from pinned Unicode files** | an in-repo generator in the ep9_rx1 form reads IdnaMappingTable.txt + UnicodeData.txt + DerivedNormalizationProps.txt + DerivedBidiClass.txt + DerivedJoiningType.txt + DerivedCoreProperties.txt of one version, with sha256 pins, and writes ada's table layout as Rust statics; port the v4.1.1 logic | one version for all sections; same form and licence entry as ep9_rx1; one re-run for a Unicode bump; the version is an input | 3 new input files (IdnaMappingTable, DerivedBidiClass, DerivedJoiningType) need a one-time fetch by the implementer (the Mac clones do not have them) | **Yes (D)** |

Answer to the brief: the tables **can** be generated from data that ep9 pins. The UCD 17.0.0
pins of ep9_rx1 already cover 3 of the 6 inputs, and ICU4X 2.4 holds every property but at
Unicode 18. They **should not** be ported as data from ada (D). Check for the generator (D, no
C++ build needed): at Unicode 17, its mapping and ID sections must equal the v4.0.0 blob, and
its combining, Bidi, Joining_Type, CCC and decomposition values must equal the v4.1.1 blob on
every code point assigned in UCD 17. That holds unless Unicode 18 changed a value of an
assigned code point (G: rare by the stability policy). The Python decoders of this read do
this.

### 1.9 Port notes for Rust (D)

- Logic: port `a411` `to_ascii`, `to_unicode`, `map`, `normalize`, punycode (3 functions),
  `check_label` with `is_contextj_valid` and the `bidi_domain` rule, and
  `valid_name_code_point`. Use `char` (a Unicode scalar value) where ada uses `char32_t`; the
  surrogate checks of ada fall away. Lone surrogates from JS strings become U+FFFD before the
  parser (USVString; Reader A).
- Tables: Rust `static` arrays in ada's layout. No DEFLATE, no heap buffer, no atomic init,
  no big-endian swap, no corrupt-blob clamps: the data is fixed at compile time. Cost:
  about 216-225 KB of read-only data (D, from the inflated sizes) against about 62-65 KB
  compressed (M). If the binary size budget needs it, port `inflate_raw` (about 125 lines,
  `a400 :394-519`) and a `OnceLock` (open).
- `ep9_rt` has `#![forbid(unsafe_code)]` (M, `e9 crates/ep9_rt/Cargo.toml` comment); all
  table reads are bounds-checked indexing (D).
- SIMD: the IDNA code has 8- and 16-byte SWAR ASCII checks only; simdutf only converts
  UTF-8 to UTF-32 (M). The ep9 SIMD rules (runtime detect and dispatch) do not apply to the
  IDNA port; Rust `str` gives the UTF-8 decode (D).
- Keep the 16,384 B input cap (`a400 :6074`; non-ASCII only at v4.1.1 per Reader A) (M).
- Licence: ada is MIT OR Apache-2.0 (M, `a400 README.md:384`); the port gets an ada entry in
  THIRD-PARTY-LICENSE with ada's copyright line (12-governance 1.3 form, M `:20, :37-52`);
  the generated tables get lines in the existing "Unicode Character Database (Unicode-3.0)"
  entry, as ep9_rx1 did (M, `e9 THIRD-PARTY-LICENSE:434-460`).

---

## 2. ada `url_search_params`

| Fact | Cite | Mark |
|---|---|---|
| Header-only: `url_search_params.h` 261 lines + `url_search_params-inl.h` 300 lines at v4.0.0 (263 + 312 at v4.1.1) | `a400 include/ada/` | M |
| Model: `std::vector<std::pair<std::string, std::string>>` in UTF-8; `initialize` splits on `&` and `=` and runs `form_urlencoded_decode`; `to_string` percent-encodes with the www-form set and maps space to `+`; `sort` is a stable sort that compares UTF-16 code units decoded from the UTF-8 keys | `a400 include/ada/url_search_params-inl.h:35-200` | M |
| Users in ada: the C API (`ada_search_params_*`, 85 mentions in `src/ada_c.cpp`), 37 gtest cases, 1 fuzz target | `a400 src/ada_c.cpp:480-520`; `tests/url_search_params.cpp`; `fuzz/url_search_params.cc` | M |
| node v26.14.0 does not use it: no `url_search_params` or `ada_search_params` in `src/` or `lib/`; `deps/ada/ada.gyp` builds `ada.cpp` only | grep of `n26`; `n26 deps/ada/ada.gyp:3` | M |
| node's URLSearchParams is JS: `class URLSearchParams` (`lib/internal/url.js:349`), `parseParams` (`:1358`), `serializeParams` (`:1411`); the URL `search` setter calls `bindingUrl.update(.., kSearch, ..)` and the JS re-parses | `n26 lib/internal/url.js` | M |
| ep9 already has the JS port of node v24.22.1's URLSearchParams (W7 P4a): `crates/ep9_rt/src/web/lib/url.js`, 1,262 lines, and `web/url.rs`, 45 lines; the URL class (P4b) gets the hooks of node's static blocks inside the same file | `e9 crates/ep9_rt/src/web/url.rs:1-18`; `lib/url.js:1-80` | M |

Verdict (D): do not port ada's `url_search_params`. The reference is plain node (DL M4-PINS,
`e9 docs/decisions-log.md:7056`, M), and node does not use ada for this class. P4b wires the
URL class to the existing JS port. If the owner wants a Rust-side copy anyway, it is 561
lines and 37 tests (M).

---

## 3. URLPattern

### 3.1 ada's implementation

| Item | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| Files (lines) | `url_pattern.h` 418, `url_pattern-inl.h` 612, `url_pattern_helpers.h` 354, `url_pattern_helpers-inl.h` 1,150, `url_pattern_init.h` 136, `url_pattern_regex.h` 61; `src/url_pattern.cpp` 381, `src/url_pattern_helpers.cpp` 1,254, `src/url_pattern_regex.cpp` 78 | 452, 737, 364, 1,156, 138, 89; 383, 1,261, 87 | M |
| Total | 4,444 lines | 4,667 lines | D |
| `url_pattern_list` (a route-set matcher; not a web standard) | none | 487 + 663 + 1,152 + 141 = 2,443 lines, 55 tests, 1 fuzz target | M (D for the sum) |
| On by default | `ADA_INCLUDE_URL_PATTERN 1` | same | M (`a400 include/ada/common_defs.h:288-290`) |

Structure (M, `a400 include/ada/url_pattern.h:170-408`):

```
url_pattern<regex_provider>                     8 x url_pattern_component<regex_provider>
  exec(input, base) / test / match                protocol username password hostname
  has_regexp_groups                               port pathname search hash
                                                each: pattern string, regexp (provider type),
                                                group_name_list, has_regexp_groups, type
url_pattern_component.type:  FULL_WILDCARD | EXACT_MATCH | EMPTY | REGEXP
  fast_test / fast_match skip the regex for the first 3 types   (url_pattern-inl.h:219-260)
compile: tokenizer -> part list -> generate_regular_expression_and_name_list
         ("^" ... "$", unnamed groups; names in group_name_list) (src/url_pattern_helpers.cpp:20)
canonicalize: each component through the URL parser (url_aggregator on dummy URLs)
names: idna::valid_name_code_point (ID_Start / ID_Continue tables of 1.3)
```

All strings are UTF-8 `std::string` (M).

### 3.2 The regex provider interface

`a400 include/ada/url_pattern_regex.h` (M):

```cpp
template <typename T>
concept regex_concept = requires(T t, std::string_view pattern,
                                 bool ignore_case, std::string_view input) {
  typename T::regex_type;
  { T::create_instance(pattern, ignore_case) }
      -> std::same_as<std::optional<typename T::regex_type>>;
  { T::regex_search(input, std::declval<typename T::regex_type&>()) }
      -> std::same_as<std::optional<std::vector<std::optional<std::string>>>>;
  { T::regex_match(input, std::declval<typename T::regex_type&>()) }
      -> std::same_as<bool>;
  // + copy and move constructors
};
```

- Default: no provider. `std_regex_provider` exists only with
  `ADA_USE_UNSAFE_STD_REGEX_PROVIDER` (std::regex, `ECMAScript` grammar, `icase`; it has no
  `v` flag) (M, `a400 src/url_pattern_regex.cpp:1-78`). ada's CMake turns it on for tests
  (`a400 CMakeLists.txt:72, 106-113`) and the fuzz build (`a400 fuzz/build.sh:42-55`) (M).
- `regex_search` returns the captures from group 1; an unmatched group is `nullopt`, not
  absent (M, `:46-66`, `:57`).
- v4.1.1: the same 3 functions plus a doc comment and an "exception contract": provider errors
  may propagate out of `exec`, `test`, `fast_test` (M, `a411 include/ada/url_pattern_regex.h`;
  commit f03d21c0 removed `noexcept` from `fast_test`).
- ada's WPT URLPattern tests use `std_regex_provider` and skip a case when the pattern uses
  `--` or `&&` inside a class, a named group, or an escape that `v` rejects
  (`uses_unsupported_regex_syntax`, `a400 tests/wpt_urlpattern_tests.cpp:40-80, 1152-1160`)
  (M). So ada's CI does not test URLPattern under ECMAScript `v` semantics (D).

### 3.3 What node v26.14.0 plugs in

| Fact | Cite | Mark |
|---|---|---|
| `URLPatternRegexProvider`, `regex_type = v8::Global<v8::RegExp>`; comment: ada's std::regex provider "is considered unsafe and does not have a fully compliant ecmascript syntax support" | `n26 src/node_url_pattern.h:27-41` | M |
| `create_instance`: flags `kUnicodeSets \| kDotAll`, plus `kIgnoreCase` for `ignoreCase`; `String::NewFromUtf8` of the pattern; `RegExp::New`; failure gives `nullopt` | `n26 src/node_url_pattern.cc:76-99` | M |
| `regex_match`: UTF-8 to a V8 string, `RegExp::Exec`, true unless null | `:101-120` | M |
| `regex_search`: UTF-8 to a V8 string, `Exec`, each capture from index 1 back to UTF-8; `undefined` gives `nullopt` | `:122-160` | M |
| The JS class is the C++ BaseObject: constructor, `exec`, `test`, 8 getters, `hasRegExpGroups`; 731 + 118 lines | `:705-724`; `wc -l` | M |
| `URLPattern` is a global in node v26.14.0 | `n26 lib/internal/bootstrap/web/exposed-window-or-worker.js:69-71` | M |
| node's WPT status skips the `generate` and `compareComponent` tentative files | `n26 test/wpt/status/urlpattern.json` | M |
| The spec's flags are "v" or "vi" (the ada std provider comment quotes the same steps) | `a400 src/url_pattern_regex.cpp:10-12` | M (comment); G (spec text not read) |

node adds dotAll (`s`) to the spec's flags (D, from the 2 rows above). The effect is small
because canonicalization percent-encodes line terminators in most components (G).

### 3.4 How ep9 supplies the regex

```
 ep9_rt (URLPattern port)                         may not depend on ep9_regexp / ep9_rx1 /
   trait RegexProvider (Rust form of 3.2)         regress: dep-guards 14, 22; rt-guards DEPS
        |
        |  Cx::regexp_create(proto, pattern, flags)    -> JsResult<Local<JsObject>>
        |  Cx::regexp_exec(re, s, index)               -> JsResult<Option<MatchRecord>>
        v
 ep9_vm public API (H20 part-2 methods)
        v
 ep9_regexp Backend: RX0 = regress 0.12.0 fork + 7 patches (today)
                     RX1 = the irregexp port (later, same API)
```

| Fact | Cite | Mark |
|---|---|---|
| `Cx::regexp_create(proto, pattern, flags)`: RegExpAlloc + RegExpInitialize; `proto` may be null; SyntaxError for bad flags or a bad pattern | `e9 crates/ep9_vm/src/abi/regexp.rs:83-101` | M |
| `Cx::regexp_exec(re, s, index)`: the matcher step only; no `lastIndex` read or write, no result object; returns `MatchRecord` (capture spans in UTF-16 code units, `None` for a group that did not take part, group names); errors: TypeError, SyntaxError, the termination of an interrupt | `:103-117`, `:1-60` | M |
| RX0 knows `v` (`Flags::UNICODE_SETS`) and passes `unicode_sets` to regress; `u` with `v` is a SyntaxError | `e9 crates/ep9_regexp/src/lib.rs:59, 629-647` | M |
| Only ep9_vm may depend on ep9_regexp (check 14) and ep9_rx1 (check 22) | `e9 .github/scripts/dep-guards.sh:280-298, 458-468` | M |
| RX1 is not the engine backend yet: "Nothing in the engine calls this crate yet" | `e9 crates/ep9_rx1/src/lib.rs:1-25` | M |

Design notes for the port (D):

1. `RegexProvider` in Rust takes the context and returns `JsResult`, so an interrupt or a stack
   overflow in a match ends `exec`/`test` with the engine's error (the v4.1.1 contract).
2. Flags: follow node (the reference): `"vs"`, or `"vis"` with `ignoreCase`. Check node
   v24.22.1 first (open).
3. The 8 RegExp objects are made with a null prototype. They never reach user code: URLPattern
   exposes only the pattern strings (D). They must stay alive as long as the URLPattern: keep
   them in internal slots of the URLPattern object (or the private fields of a JS wrapper, the
   P4a form).
4. node converts UTF-8 to a V8 string at every match. ep9 can keep the component strings as
   `JsString` and build the capture strings from `MatchRecord` spans, with no UTF-8 round
   trip (D).
5. `regex_match` can be `regexp_exec(re, s, 0).is_some()`: the generated source is anchored with
   `^` ... `$` (M, `a400 src/url_pattern_helpers.cpp:23-24`; D for the end anchor).
6. Do not port `std_regex_provider` or `url_pattern_list` (D): node v26.14.0 uses neither, and
   ada 4.0.0 has no `url_pattern_list`.

### 3.5 Scope

URLPattern is not in M4 exit 4 ("WPT url and encoding >= 90%", `e9 docs/plan/09-milestones.md:132`;
DL M4-PINS: WPT `url` + `encoding`, 52 files, at most 5 fail) (M). WPT `urlpattern` is a
separate directory (M, `n26 test/fixtures/wpt/urlpattern`). So URLPattern can be a later piece
than the URL class (D). Whether node v24.22.1 has it as a global is not read (open).

---

## 4. ada's test, fuzz and benchmark data

### 4.1 `tests/wpt/*.json` (counts by a JSON script; comment strings not counted)

| File | v4.0.0 | v4.1.1 | node v26.14.0 fixture | Mark |
|---|---|---|---|---|
| urltestdata.json | 891 cases (267 `failure`), 228,373 B | 904 (270), 232,081 B | 896 (269); differs from both tags | M |
| urltestdata-javascript-only.json | 1 | 2 | 1 (= v4.0.0) | M |
| setters_tests.json | 278 cases (protocol 35, username 13, password 12, host 67, hostname 48, port 27, pathname 33, search 16, hash 26, href 1) | 284 (host 70, hostname 49, port 28, pathname 34) | = v4.0.0 (byte equal) | M |
| IdnaTestV2.json | 2,671 cases (1,117 `output: null`); header "--exclude-ipv4-like: True; --exclude-std3: True; --exclude-bidi: True" | 2,676 (1,115 null); Unicode 18 changes (cases that were V7 now valid) | = v4.0.0 (byte equal) | M |
| IdnaTestV2-removed.json | 20 (all null) | 20 | = | M |
| toascii.json | 87 (19 null) | 87 | = | M |
| percent-encoding.json | 7 (big5, euc-kr, utf-8, windows-1252 outputs) | 7 | = | M |
| urlpatterntestdata.json | 369 cases (44 `expected_obj: "error"`, 70 with `exactly_empty_components`) | 369 | = | M |
| urlpattern-compare-test-data.json | 25 | 25 | = | M |
| urlpattern-generate-test-data.json | 19 | 19 | = | M |
| ada_extra_urltestdata.json ("Additional tests designed by the ada team") | 28 (12 failure) | 28 | not in WPT | M |
| ada_extra_setters_tests.json | 18 | 18 | not in WPT | M |
| ada_long_urltestdata.json | 1 | 1 | not in WPT | M |
| verifydnslength_tests.json (RFC 1035 sec. 2.3.4 label and name lengths) | 17 | 17 | not in WPT | M |

- `tools/update-wpt.sh` copies `url/resources/*.json` or `urlpattern/resources/*.json` from a
  sparse WPT clone (M).
- The M4 gate runs WPT from node v24.22.1's fixtures (DL M4-PINS, M). The local node clone has
  only tag v26.14.0 (M), so the gate's IdnaTestV2.json version is not read (open). The "unit =
  file" rule means one IDNA mismatch fails all of IdnaTestV2.any.js (2,671 cases at v4.0.0)
  (D).
- The WPT files that use the IDNA code: IdnaTestV2.any.js, IdnaTestV2-removed.any.js,
  toascii.window.js (node skips its `<a>`/`<area>` cases) (M, `n26 test/fixtures/wpt/url/`,
  `n26 test/wpt/status/url.cjs`). node skips percent-encoding.window.js ("requires
  document.body reference") (M).

### 4.2 ada's own tests (GoogleTest; count of `TEST`, `TYPED_TEST`, `TEST_F`, `TEST_P` macros)

| File | v4.0.0 | v4.1.1 | Mark |
|---|---|---|---|
| basic_tests.cpp | 96 | 123 | M |
| url_search_params.cpp | 37 | 38 | M |
| wpt_urlpattern_tests.cpp | 23 | 36 | M |
| max_input_length.cpp | 27 | 31 | M |
| ada_c.cpp | 17 | 20 | M |
| wpt_url_tests.cpp (drives the WPT json above; `idna_test_v2_to_ascii` at `:73`) | 6 | 6 | M |
| url_components.cpp, from_file_tests.cpp | 1, 1 | 1, 1 | M |
| url_pattern_list_tests.cpp | none | 55 | M |
| **Total** | **208** | **311** | D |

`TYPED_TEST` cases run for both `ada::url` and `ada::url_aggregator`, so the run count is
higher (D). The JSON tests use simdjson (M, `a400 tests/CMakeLists.txt:54`).

### 4.3 Fuzz targets (libFuzzer, `fuzz/build.sh`)

| Tag | Targets | Mark |
|---|---|---|
| v4.0.0 | 10: `ada_c`, `can_parse`, `idna`, `max_length`, `parse`, `serializers`, `simple_absolute`, `unicode`, `url_pattern` (std regex provider), `url_search_params`; dictionary `url.dict` | M |
| v4.1.1 | 11: + `url_pattern_list` | M |

`fuzz/idna.cc` (M) runs `to_ascii`, `to_unicode`, punycode decode, verify and encode,
transcoding, `map`, `normalize` and `is_label_valid`, and aborts on a broken round trip
(`to_ascii` of an ASCII result must give the same result; punycode encode then decode must
give the input). These checks map to Rust property tests or cargo-fuzz targets. ep9 runs
mutation fuzzing on GitHub and the monthly campaigns, not on the Mac (M,
`e9 docs/plan/10-quality.md:166-168`).

### 4.4 Benchmarks

| Item | Mark |
|---|---|
| v4.0.0 targets: `wpt_bench`, `bench`, `benchdata`, `bbc_bench`, `bench_ipv4`, `percent_encode`, `bench_search_params`, `urlpattern`, `model_bench` (v4.1.1 adds `bench_setters`, `percent_decode`, `urlpattern_list`) | M (`a400 benchmarks/CMakeLists.txt:84`; `a411` file list) |
| The large data set is the external `ada-url/url-dataset` repo at commit 9749b92c (file `out.txt`), fetched by CPM at configure time; it is not in the clone | M (`a400 benchmarks/CMakeLists.txt:35-40`) |
| The "top100" style lists are in that external repo, not here | G |
| Inline data: `urlpattern.cpp` 8 (URL, pattern) pairs; `bench.cpp` and `bbc_bench.cpp` short inline URL lists; `wpt_bench` reads the WPT json | M |
| Competitors: servo-url (Rust `url` crate through cbindgen), curl, boost.url, whatwg url | M (`a400 benchmarks/competitors/`, `CMakeLists.txt:135-268`) |

---

## 5. Open

1. node v24.22.1, the ep9 reference (DL M4-PINS), is not in the local node clone (only tag
   v26.14.0). Not read: its ada version, the Unicode version of its WPT IdnaTestV2.json, its
   urltestdata.json, whether `URLPattern` is a global, and its regex flags.
2. The Unicode version of the URL tables: H26 says 17. ICU4X 2.4 in the lock is 18, and H26's
   text says ICU4X 2.3 (stale). The generator takes the version as an input, but the first
   pick needs the item 1 read (match the gate's IdnaTestV2.json) or an owner/H26 decision.
3. Static tables (about 216-225 KB) or DEFLATE with a lazy inflate (about 62-65 KB): there is
   no binary size budget for URL in the docs read.
4. Where the port lives: inside `ep9_rt` (no rule change), or a new crate (needs an rt-guards
   ALLOWED_DEPS change and a dep-guards row).
5. The generator needs IdnaMappingTable.txt, DerivedBidiClass.txt and DerivedJoiningType.txt
   at the chosen version. They are not in any local clone. Their exact Unicode URL paths were
   not read (G: `Public/idna/<ver>/` and `Public/<ver>/ucd/extracted/`).
6. The effect of ada v4.0.0's stale sections on WPT results was not run (no C++ build on the
   Mac). The Python decoders can run IdnaTestV2 against both blobs if a reader needs the
   number.
7. URLPattern scope: P4b (with the URL class) or a later piece. It is not in the M4 gate.
8. Confirm that ada's `url_search_params` stays out (section 2).

## 6. Method

- ada: `git show <tag>:<path>` for every file; `git log v4.0.0..v4.1.1`; `git ls-tree -r -l`.
- node: the working tree at v26.14.0 (`git describe` = v26.14.0), fixed file reads and grep
  in `src/`, `lib/`, `deps/ada/`, `test/wpt/`, `test/fixtures/wpt/`.
- ep9: fixed file reads in the r38 worktree; grep inside `crates/` only.
- ICU4X: the `third_party/icu4x` checkout and the cargo registry copies of
  `icu_normalizer_data-2.4.0` and `icu_properties_data-2.4.0` (file lists only).
- Scripts (session scratch, Python with `-I`): JSON case counts; blob inflate + CRC; per-code-
  point decode of the mapping, CCC, decomposition, Bidi, combining, identifier and
  Joining_Type sections; set comparisons with ep9_rx1's UCD 17.0.0 tables.
