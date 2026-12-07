# oxc patches of the pin 87e38f3270b00341695e02e8aaf681e9e985e4a3 (oxc_parser 0.160.0)

This folder is the patch set of the oxc pin of the same name (`third_party/oxc.commit`). The
form, the rules and the licence are those of `../README.md`; this file gives the state of this
pin. The 2 patch files and the README.md of `../` stay as they are: they are the set of the
0.158.0 pin (74e5e665ab8227c3d43abf3ce0e4383830e80c12), and their `State` section describes that
pin. `scripts/sync-lib.sh` (`patch_dir`) takes `third_party/patches/<name>/<pin>/` when that
folder exists, else `third_party/patches/<name>/`, so only the 2 `.patch` files of this folder
are applied for this pin.

## State

- Pin: `87e38f3270b00341695e02e8aaf681e9e985e4a3` of https://github.com/oxc-project/oxc
  ("release(crates): oxc v0.160.0"), the commit that `.cargo_vcs_info.json` of the crates.io
  oxc_parser 0.160.0 package names (`path_in_vcs` crates/oxc_parser). Its `crates/oxc_parser/src`
  equals the package's `src` (`diff -r`: no difference).
- `0001-parser-published-manifest.patch`: made again from the 0.160.0 package manifest (2 more
  allocator features, `brands` and `buffered_vec`; the authors entry drops the e-mail address).
- `0002-parser-recursion-check.patch`: the 0.158.0 patch moved by a 3-way rebase (conflicts:
  `js/arrow.rs`, where `cover_binding_as_expression` and its site are gone; `jsx/mod.rs`, where
  `parse_jsx_element` now parses the name and calls `parse_jsx_element_rest`, and the site stays
  at its start; `lib.rs`, `ParserImpl::new`), plus 4 new sites in `js/grammar.rs`: the 2 checks of
  a cover list at `=>` (`check_cover_binding`, `check_cover_binding_target`, both `&self`: the
  site returns `Err(self.recursion_stopped_error())`, a new `&self` helper that sets the stop
  flag) and the 2 conversions after them (`cover_expression_to_binding_pattern`,
  `cover_assignment_target_to_binding_pattern`). 25 sites at 0.160.0: 23 checks and 2 loops.
  The test gets one case for the new walks (`a_stop_in_each_cover_walk_stops_the_parse`). Its
  message text has the 2 wordings of the upstream draft (`parse_expression` gives `Err`; the
  lexer error is before the stop).
- Recovery: if a patch of a new pin does not apply, put back `third_party/oxc.commit` and the
  patch folder of the last pin that applied (`git checkout <last good commit> --
  third_party/oxc.commit third_party/patches/oxc`), then run `bash scripts/sync-oxc.sh` again: it
  syncs the checkout to that pin and its set.
