# oxc patches of the pin 244b7e9c5284e92882db919706cb9ab7bbe4c2ba (oxc_parser 0.165.1)

This folder is the patch set of the oxc pin of the same name (`third_party/oxc.commit`). The
form, the rules and the licence are those of `../README.md`; this file gives the state of this
pin. The folders of the older pins and the 2 patch files of `../` (the set of the 0.158.0 pin)
stay as they are and are not applied.

## State

- Pin: `244b7e9c5284e92882db919706cb9ab7bbe4c2ba` of https://github.com/oxc-project/oxc
  ("release(crates): oxc v0.165.1", the tag `crates_v0.165.1`), the commit that
  `.cargo_vcs_info.json` of the crates.io oxc_parser 0.165.1 package names (`path_in_vcs`
  crates/oxc_parser). Its `crates/oxc_parser/src` equals the package's `src` (`diff -r`: no
  difference).
- `0001-parser-published-manifest.patch`: made again from the 0.165.1 package manifest. Against
  the 0.164.0 one only versions move (the oxc crates, and `rust-version` 1.99).
- `0002-parser-recursion-check.patch`: the 0.164.0 patch moved by a cherry-pick, with no conflict
  and no change. `cargo xtask oxc-sites` finds the same 25 sites (23 checks and 2 loops) and no
  recursion with no check; its `NOT_RUN` list is the same 3 files.
- New in 0.165: the parser notes the parentheses that it leaves out of the AST, for the owner of a
  comment (`record_stripped_parens`). That runs only with `ParseOptions::preserve_parens = false`;
  ep9 keeps the default, `true`. The map that it fills is read only by the walk that 0002 turns off.
- `0003-identifier-byte-scan.patch`: the 0.164.0 patch, no change. Upstream did not touch
  `lexer/identifier.rs` since, and the patch is still needed. Parse alone, 0.165.1 without / with
  it against 0.164.0 with it (linux-arm64, cycles): Octane sources 1.206 / 0.997, JetStream sources
  1.023 / 0.994, 60,000 names like `a_1_1_1` 4.659 / 0.990.
- Recovery: as in the README.md of the pin folder 949033f3.
