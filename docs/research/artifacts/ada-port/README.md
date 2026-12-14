# The ada-url port round: the 3 reader notes and the port table

- These are the files behind [R38](../../38-ada-url-port.md). Round of 2026-12-13; ep9 at 069903f5.
- The ada tags read: v4.0.0 (b12a893a45809da8103bb4f1e2f6f5ee13f9100b, the ada in node) and v4.1.1
  (75f282df6bdc87dcb8c1e0b25065915cbe1b4a28, the port base). The node read: v26.14.0 (193c052e).
- The readers read the ada and node clones at the tags (`git show`, `git archive`) and the ep9 tree at 069903f5.
  No build ran (the head of each note).
- Marks in the notes: **M** = read now in the source, or measured now by a script; **D** = derived from M; **G** =
  a guess. "Now" is the day of the round.
- Keys in the notes: `S/` = the orchestrator scratch root (not in the repo); `E:` = a local clone (not in the repo);
  OL = the orchestrator log (not in the repo). A file under `S/` is not in the repo.
- The notes are copies. Each edit is inside one line, so each copy keeps the line count and the line numbers of its
  original, and the "RA 5.1" cites of R38 stay true. The edits:
  - `read-ep9.md` line 8: the key `E:` is defined as "a local clone (not in the repo)".
  - `read-ada-idna-pattern.md` line 22: "(not in the repo)" after "the session scratch folder".
  - `read-ada-idna-pattern.md` line 350: the `|` inside a code span is written `\|` (the repo table rule).
  - `port-table.tsv`: the 20 empty `note` cells hold `-`, so no line ends in a tab (the repo whitespace rule).
  - `read-ada-core.md`: no edit.

## Files

| File | R38 label | What it holds |
|---|---|---|
| `read-ada-core.md` | RA | Reader A, the ada core at v4.0.0 and v4.1.1: the diff of the 2 tags, line counts, the module graph, the data model, the parser and its fast paths, the host parser, IDNA in short, the encode sets, SIMD and bit tricks, memory, the error model, and the API that node uses (620 lines, M) |
| `read-ada-idna-pattern.md` | RB | Reader B: ada's IDNA (the pipeline, the table layout and sizes, a check of the Unicode version of each table section), ada's `url_search_params`, URLPattern and its regex provider, and ada's test, fuzz and benchmark data (517 lines, M) |
| `read-ep9.md` | RC | Reader C, the ep9 side: what `ep9_rt` has, what node's `internalBinding('url')` gives, the string forms, the repo rules for a new crate, the SIMD and licence rules, the gates and tests, the ADR and records, the roadmap draft (267 lines, M) |
| `port-table.tsv` | PT | Every file of `include/` and `src/` of ada at v4.1.1: path, line count, git blob hash at the pin, state (in, part, out), Rust module, phase, note. 1 comment line, 1 header line, 62 file rows, 1 "not in ada" row (M) |
| `u2-table-check.txt` | - | Phase U2, not of the round: the output of `crates/ep9_url/data/check-against-ada.py` (R38 section 6.2). The generated IDNA tables (Unicode 17.0.0) against ada's table blobs: v4.0.0 equal in the mapping and identifier sections; v4.1.1 differs in 3 Bidi_Class values, where the generated value is the UCD 17 value (M) |

## Reader lines that R38 changes

These notes are not edited where the final design overrides them. R38 holds the decision.

| Note line | Reader text | R38 |
|---|---|---|
| RB line 36 (section 0) | "at the Unicode version that H26 names" | rule R-UCD: the Unicode version of IdnaTestV2.json at the WPT pin, not the H26 version (R38 section 6.3) |
| RC line 169 (section 2.4) | the new entry "ada-url (MIT OR Apache-2.0)" ... "and the Apache-2.0 text" | ep9 takes the MIT side: the entry "ada-url (MIT)" with the MIT text only (R38 section 11) |
| RB line 244 (section 1.9) | "Use `char`" | a code point inside `idna/` is a `u32` (R38 section 4.5) |
| RC line 191 (section 3.2) | "18 `test-url-*`" | 15 `test-url-*` and 3 `test-urlpattern*` (M now; R38 section 9.3) |

## Not in the repo

- The first draft of the design, the 2 critic files and the final design of the round: R38 is their repo form.
- The scripts and outputs of the readers (RB line 22) and of the revision (R38 Appendix B).
- The route file of the round (`S/m2/m16/r38/routes-new.tsv`): R38 section 13.4 holds its rows.
