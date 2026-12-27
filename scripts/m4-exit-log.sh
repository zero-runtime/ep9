#!/usr/bin/env bash
# The M4 exit log of one target: the input of `cargo xtask m4-exit --log <target>=<log>` for exits
# 5 (debugger), 6 (recursion) and 8b (the invalidation list of the code cache). CI writes it on the 4
# targets (job test262, step "M4 exit log").
#
# Each part runs between a line "m0-exit start: <label>" and a line "m0-exit status: <code>", so a
# run that was killed cannot pass. The first part names the source (commit, tree ids, forks), the CI
# target and the build line of the tested ep9.
#
#   label                  what runs                                                          exit
#   ep9                    the build of ep9, then `ep9 --version`
#   recursion              tests/recursion.rs, and the 2 tests of cli.rs                      6
#   invalidation <where>   the tests of expectations/a1-invalidation.txt: ep9_unit, ep9_cli,
#                          ep9c, and guard (the lock guard of rt-guards.mjs)                  8b
#   cdp T0, cdp T1         the sessions of tools/cdp against ep9, when it has a debugger      5
#
# usage: bash scripts/m4-exit-log.sh <target> <log>     status 1 if a part failed
#        bash scripts/m4-exit-log.sh --paths            the paths whose tree ids the log names
# shellcheck disable=SC2317  # `part` runs the functions
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 2
# What the log, and the JSON files of the other M4 tools, are made of: `input_paths` of
# tools/xtask/src/m4_exit.rs (a test there compares them).
PATHS="crates Cargo.toml Cargo.lock rust-toolchain.toml third_party/regress.commit third_party/patches/regress third_party/icu4x.commit third_party/patches/icu4x third_party/oxc.commit third_party/patches/oxc .cargo .github/workflows/ci.yml scripts/m4-exit-log.sh .github/scripts/rt-guards.mjs tools/cdp tools/m4-tools tools/bench/startup/g13.mjs tools/bench/startup/starts.rs"
[ "${1:-}" != --paths ] || { echo "$PATHS" | tr ' ' '\n'; exit 0; }
[ $# -eq 2 ] || { echo "usage: bash scripts/m4-exit-log.sh <target> <log> | --paths" >&2; exit 2; }
target=$1 log=$2 bad=0
export CARGO_TERM_COLOR=never
ep9=target/debug/ep9
case "$(uname -s)" in MINGW* | MSYS*) ep9=$ep9.exe ;; esac
: > "$log"
say() { printf '%s\n' "$*" | tee -a "$log"; }
part() { # LABEL COMMAND...
  local label=$1 rc=0
  shift
  say "m0-exit start: $label"
  "$@" 2>&1 | tee -a "$log" || rc=$?
  say "m0-exit status: $rc"
  [ "$rc" = 0 ] || bad=1
}

source_lines() {
  local by=local
  [ -z "${GITHUB_RUN_ID:-}" ] || by="gh-run:$GITHUB_RUN_ID/${GITHUB_JOB:-}"
  echo "m1-exit source: commit $(git rev-parse HEAD) dirty $(git status --porcelain --untracked-files=no | wc -l | tr -d ' ') made-by $by"
  echo "m1-exit trees:$(for p in $PATHS; do printf ' %s=%s' "$p" "$(git rev-parse --verify --quiet "HEAD:$p")"; done)"
  # shellcheck disable=SC2016  # the inner shell reads $1
  echo "m1-exit forks: $(sh -c '. "$1/scripts/sync-lib.sh"; root=$1; fork_attest regress icu4x oxc' sh "$PWD")"
  echo "m4-exit target: $target"
}
the_build() { source_lines && cargo build --locked -p ep9_cli && "$ep9" --version; }
recursion() { cargo test --locked -p ep9_cli --test recursion && cargo test --locked -p ep9_cli --test cli deep_recursion_100k; }
sessions() { # FLAGS...: the scripts of exit 5; one that attaches to a running loop has another launch line
  local rc=0 s
  for s in session r18-local-write r18-interrupt-eval; do
    node tools/cdp/cdp.mjs run --launch "$ep9 $* --inspect-brk=0 {target}" "tools/cdp/scripts/$s.json" || rc=1
  done
  node tools/cdp/cdp.mjs run --launch "$ep9 $* --inspect=0 {target}" --variant written tools/cdp/scripts/attach-running.json || rc=1
  return "$rc"
}

part ep9 the_build
part recursion recursion
# (a test that needs the code cache fails with this variable when the cache is off: a1-design.md 6)
export EP9_A1_NEED_CACHE=1
part "invalidation ep9_unit" cargo test --locked -p ep9_unit --test invalidation --test bunit inv_
part "invalidation ep9_cli" cargo test --locked -p ep9_cli --test a1 --test code_cache inv_
part "invalidation ep9c" cargo test --locked --manifest-path crates/ep9c/Cargo.toml --target-dir target --test cli inv_
part "invalidation guard" node .github/scripts/rt-guards.mjs --self-test
if [ -f crates/ep9_cli/tests/cdp.rs ]; then
  part "cdp T0" sessions --tier=interpreter
  part "cdp T1" sessions --force-tier=baseline
else
  echo "m4-exit-log: this ep9 has no debugger yet, so the log has no part for exit 5"
fi
exit "$bad"
