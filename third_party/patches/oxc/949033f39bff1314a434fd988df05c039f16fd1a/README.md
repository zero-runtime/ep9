# oxc patches of the pin 949033f39bff1314a434fd988df05c039f16fd1a (oxc_parser 0.164.0)

This folder is the patch set of the oxc pin of the same name (`third_party/oxc.commit`). The
form, the rules and the licence are those of `../README.md`; this file gives the state of this
pin. The 2 patch files and the README.md of `../` (the set of the 0.158.0 pin) and the folders of
the 0.160.0 and 0.163.0 pins stay as they are. `scripts/sync-lib.sh` (`patch_dir`) takes
`third_party/patches/<name>/<pin>/` when that folder exists, so only the 3 `.patch` files of this
folder are applied for this pin.

## State

- Pin: `949033f39bff1314a434fd988df05c039f16fd1a` of https://github.com/oxc-project/oxc
  ("release(crates): oxc v0.164.0", the tag `crates_v0.164.0`), the commit that
  `.cargo_vcs_info.json` of the crates.io oxc_parser 0.164.0 package names (`path_in_vcs`
  crates/oxc_parser). Its `crates/oxc_parser/src` equals the package's `src` (`diff -r`: no
  difference).
- `0001-parser-published-manifest.patch`: made again from the 0.164.0 package manifest. Against
  the 0.163.0 one it moves the versions and adds the dependency `oxc_ast_visit` (the 2 new walks
  below) and the dev-dependency `insta`; the authors entry drops the e-mail address, and
  `autotests = false` stays.
- `0002-parser-recursion-check.patch`: the 0.163.0 patch moved by a cherry-pick. Conflicts:
  - `js/expression.rs`: upstream made `set_pure_on_call_or_new_expr` a loop itself, so that part
    of the patch is gone (2 loops are left: `jsx_member_expression_eq` and
    `is_decorator_member_chain`). The loop is still checked: it is in the `LOOPS` list of
    `cargo xtask oxc-sites`.
  - `lib.rs`: the parse exit now gives the comments their nodes; the stop of the recursion check
    is before it.
- The 23 check sites are those of 0.163.0. Upstream now parses member accesses and calls in one
  loop (`parse_member_expression_rest`), and a type that starts with an identifier takes a short
  way in `parse_ts_type`, behind its site.
- New in 0.164.0: 2 walks over the built AST that recurse once per level with no check, so 0002
  does not run them with `CHECKS_RECURSION = true`:
  - `comment_attachment/walker.rs` (all builds): it finds the node that owns a comment
    (`Comment::node_id`, `Comment::placement`). A member, call or binary chain is built by a loop,
    so `a/* c */` and a long chain after it gives a walk as deep as the chain is long. With the
    check on, `ParserImpl::ASSIGNS_COMMENTS` is `false`: no code of the parse assigns a comment,
    and `Comment::node_id` stays `None`. ep9 reads no comment.
  - `check_pointers.rs` (debug assertions only): it checks every pointer of the AST.

  The suite test `chains_use_no_stack_per_member` guards both (4 chains of 200,000 links with a
  comment at their end, on a 1 MiB thread; it now runs with a config that checks), and
  `a_config_that_checks_assigns_no_comment` holds the contract of `ASSIGNS_COMMENTS`.
  `cargo xtask oxc-sites` does not read the 3 files (its `NOT_RUN` list).
- `0003-identifier-byte-scan.patch` (new; source change 2 of at most 3, H01 D1): the scan of an
  identifier is the byte loop of 0.163.0 again; `lexer/identifier.rs` is byte for byte the file of
  0.163.0. The scan of 0.164.0 reads 16 bytes at a time and stops at each digit, `_` and `$`. With
  it the parse of the Octane sources alone takes 1.05 (x86-64) to 1.23 times (Apple M1) the time of
  0.163.0, and that of 60,000 names like `a_1_1_1` 3.7 to 7.4 times; with the patch both are level
  (the table is in the head of the patch). At the next pin: measure without it first, and drop it
  if upstream scans digits, `_` and `$` in the same piece and aarch64 is level.
- Recovery: if a patch of a new pin does not apply, put back `third_party/oxc.commit` and the
  patch folder of the last pin that applied (`git checkout <last good commit> --
  third_party/oxc.commit third_party/patches/oxc`), then run `bash scripts/sync-oxc.sh` again: it
  syncs the checkout to that pin and its set.
