# m4-exit fixtures

`tests/m4_exit.rs` copies `tree/` into a scratch git repo, adds the producer paths of
`src/m4_exit.rs` as 1-line files and the live `expectations/a1-invalidation.txt`, commits, and runs `cargo xtask m4-exit --root <repo> --out
<file>` with no input flag. The report must equal `golden.md` (`<HEAD>` stands for the scratch
commit). `EP9_BLESS=1` rewrites `golden.md` after a review. The unit tests of `src/m4_exit.rs`
start from the same tree and change one file per case; those of `src/m4_exit/reader_tests.rs` write
the logs and JSON files that the readers get (the report of tools/m4-tools is the example of its README). A change of the JSON changes its sha256,
so a case that reads another run also puts the new sha256 in AOT-MERGE and the report.

The tree is small and made by hand. It is not a live file of the repo.

| File | What |
|---|---|
| `tree/docs/decisions-log.md` | the 4 rows that parts 8c, 8d and 8e read: A1H-D7-REGION-FACTS, A1H-HINTSET-PREREG-2 (its `Head:` names `0123456789abcdef0123456789abcdef01234567`), A1H-HINTSET-READ-2 and AOT-MERGE (it records the sha256 of the JSON below) |
| `tree/docs/measurements/2026-12-03-hint-set.json` | a HINT-SET run in the form of the `hint_set` tool: 3 pinned groups (ts-compiler 1000 / 1000, vscode-base-editor 1990 / 2000 = 99.5%, the line, hono 300 / 300), each with its 5 precision shares, and the off-ramp lines |
| `tree/docs/measurements/2026-12-03-sp-hint-precision.md` | a report with the SP-HintPrecision title that names the sha256 of the JSON (part 8d) |
| `tree/expectations/startup-set.txt` | the 3 STARTUP-SET rows, all TBD (parts 1, 2b, 8a) |
| `tree/expectations/hint-set.txt` | 3 pinned groups and 1 TBD group (parts 8c, 8d) |
| `golden.md` | the report of the tree: 8c and 8d PASS; 3, 5, 6, 7, 8b and 8e NOT-RUN; the other parts OPEN |
