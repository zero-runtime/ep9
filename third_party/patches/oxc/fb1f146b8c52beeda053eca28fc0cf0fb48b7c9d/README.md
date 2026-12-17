# oxc patches of the pin fb1f146b8c52beeda053eca28fc0cf0fb48b7c9d (oxc_parser 0.163.0)

This folder is the patch set of the oxc pin of the same name (`third_party/oxc.commit`). The
form, the rules and the licence are those of `../README.md`; this file gives the state of this
pin. The 2 patch files and the README.md of `../` (the set of the 0.158.0 pin) and the folder
`../87e38f3270b00341695e02e8aaf681e9e985e4a3/` (the set of the 0.160.0 pin) stay as they are.
`scripts/sync-lib.sh` (`patch_dir`) takes `third_party/patches/<name>/<pin>/` when that folder
exists, else `third_party/patches/<name>/`, so only the 2 `.patch` files of this folder are
applied for this pin.

## State

- Pin: `fb1f146b8c52beeda053eca28fc0cf0fb48b7c9d` of https://github.com/oxc-project/oxc
  ("release(crates): oxc v0.163.0"), the commit that `.cargo_vcs_info.json` of the crates.io
  oxc_parser 0.163.0 package names (`path_in_vcs` crates/oxc_parser). Its `crates/oxc_parser/src`
  equals the package's `src` (`diff -r`: no difference).
- `0001-parser-published-manifest.patch`: made again from the 0.163.0 package manifest. Against
  the 0.160.0 one it moves the versions and adds `simdutf8` 0.1.5 (features `aarch64_neon`; the
  UTF-8 check of the new `src/source/`); the authors entry drops the e-mail address, and
  `autotests = false` stays.
- `0002-parser-recursion-check.patch`: the 0.160.0 patch moved by a 3-way rebase. Conflicts:
  `js/expression.rs` (a new helper `apply_no_side_effects_comments` above the loop
  `set_pure_on_call_or_new_expr`); `lib.rs` (`ParserImpl::parse` and `parse_expression` now take
  a `ValidSource` and build the parser in `parse_impl` and `parse_expression_impl`; the too-long
  source check moved into `ValidSource`, so the stop no longer competes with it, and the parse
  exits read the stop flag as before; `invalid_parser_return` gives `stack_limit_hit: false`);
  `ts/statement.rs` (`parse_module_or_namespace_declaration` now gets its name from the caller:
  the site stays its first statement); `ts/types.rs` (`parse_ts_type` now runs in
  `context_remove`: the site is before it; `parse_type_operator` now gets the operator span from
  its caller, which bumps the operator token before the call: the site is its first statement,
  at the same stack depth, so a stop there labels the token after the operator, not the
  operator; `is_start_of_type` has no parameter). The 4 sites
  of `js/grammar.rs` apply as they are (the walks now take `Elision` elements and methods as
  their own kind). New in 0.163.0: `parse_decorator` checks the decorator grammar outside TS
  (`check_decorator_expression`) by the oxc_ast fn `Expression::is_decorator_member_expression`,
  which recurses once per member of the chain; oxc_ast is not patched and T-SITES does not read
  it, so the port adds a third loop, `ParserImpl::is_decorator_member_chain` (the same test as a
  loop), and the check calls it. Sites at 0.163.0: the 23 checks of 0.160.0 and 3 loops. The
  third loop is not in the `LOOPS` list of `cargo xtask oxc-sites` (that run still prints 25 =
  23 + 2); the suite test `chains_use_no_stack_per_member` guards it (2 decorator chains of
  200,000 members on a 1 MiB thread). The test gets 2 more arrow heads in
  `a_stop_in_each_cover_walk_stops_the_parse`: an assignment in the list (the 2 walks of its
  target) and a TS head with a return type (`is_cover_parameter_list` drops the error of its
  first check; the flag still stops the parse).
- Recovery: if a patch of a new pin does not apply, put back `third_party/oxc.commit` and the
  patch folder of the last pin that applied (`git checkout <last good commit> --
  third_party/oxc.commit third_party/patches/oxc`), then run `bash scripts/sync-oxc.sh` again: it
  syncs the checkout to that pin and its set.
