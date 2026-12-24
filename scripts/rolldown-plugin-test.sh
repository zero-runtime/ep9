#!/usr/bin/env bash
# The tests of tools/rolldown-plugin-ep9 (R39 ticket A-4, TC-5 build half; its README "Tests"):
#   T1  node --test tools/rolldown-plugin-ep9/test/unit.test.mjs: the plugin logic with a fake
#       runner (no Rolldown, no ep9c, no network, no cargo)
#   T2  node --test tools/rolldown-plugin-ep9/test/e2e.test.mjs: the pinned app of test/app built by
#       the pinned Rolldown (third_party/rolldown-npm) with the ep9c of this tree, built here
#       (debug; --release: the release build): 4 chunks, 4 units, ep9c inspect reads each one
#   T3  node --test tools/rolldown-plugin-ep9/test/run.test.mjs: the same app on "ep9 run --unit-dir"
#       with the ep9 of this tree, built here: node's output from the units, 0 compiles
# usage: bash scripts/rolldown-plugin-test.sh [--release] [--t1-only]
#   --t1-only  T1 only (node only: the Mac form)
#   --release  T2 and T3 with the release ep9c and ep9
# No npm fetch here: run bash scripts/sync-rolldown.sh first (T2 refuses when its stamp does not hold).
# The builds need bash scripts/sync-oxc.sh, scripts/sync-regress.sh and scripts/sync-icu4x.sh first.
# The tests write only below target/ (target/tmp/rolldown-plugin-ep9/<pid>-<n>/), nothing below
# crates/ (the freshness line of ep9 and ep9c counts files there).
# Time guards: --test-timeout is for each test; --test-force-exit ends a file whose tests are
# done but whose handles are not; fileGuard in each test file stops the whole file (T1 60 s,
# T2 and T3 180 s each), also a hang outside a test.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
usage="usage: bash scripts/rolldown-plugin-test.sh [--release] [--t1-only]"
release=0 t1only=0
for a in "$@"; do
  case "$a" in
    --release) release=1 ;;
    --t1-only) t1only=1 ;;
    *) echo "rolldown-plugin-test: unknown argument $a ($usage)" >&2; exit 2 ;;
  esac
done

echo "== T1: tools/rolldown-plugin-ep9/test/unit.test.mjs (node $(node --version))"
node --test --test-force-exit --test-timeout=60000 tools/rolldown-plugin-ep9/test/unit.test.mjs
if [ "$t1only" = 1 ]; then
  echo "rolldown-plugin-test: T1 PASS (--t1-only)"
  exit 0
fi

echo "== the Rolldown pin: third_party/rolldown-npm"
bash scripts/sync-rolldown.sh --check || {
  echo "rolldown-plugin-test: run bash scripts/sync-rolldown.sh first (no npm fetch here)" >&2
  exit 2
}

mode=debug
flags=()
if [ "$release" = 1 ]; then
  mode=release
  flags=(--release)
fi
echo "== ep9c ($mode)"
cargo build --manifest-path crates/ep9c/Cargo.toml --locked --target-dir target ${flags[@]+"${flags[@]}"}
exe="" nroot="$root"
case "$(uname -s)" in
  # node on Windows reads no MSYS path: give it the Windows form of the root.
  MINGW* | MSYS* | CYGWIN*) exe=.exe nroot="$(pwd -W)" ;;
esac
bin="target/$mode/ep9c$exe"
[ -x "$bin" ] || { echo "rolldown-plugin-test: no $bin after the build" >&2; exit 1; }
export EP9C="$nroot/$bin" EP9_ROLLDOWN="$nroot/third_party/rolldown-npm"

echo "== T2: tools/rolldown-plugin-ep9/test/e2e.test.mjs ($bin)"
node --test --test-force-exit --test-timeout=180000 tools/rolldown-plugin-ep9/test/e2e.test.mjs

echo "== ep9 ($mode)"
cargo build --locked -p ep9_cli --target-dir target ${flags[@]+"${flags[@]}"}
bin="target/$mode/ep9$exe"
[ -x "$bin" ] || { echo "rolldown-plugin-test: no $bin after the build" >&2; exit 1; }
export EP9="$nroot/$bin"

echo "== T3: tools/rolldown-plugin-ep9/test/run.test.mjs ($bin)"
node --test --test-force-exit --test-timeout=180000 tools/rolldown-plugin-ep9/test/run.test.mjs
echo "rolldown-plugin-test: PASS (T1, and T2 and T3 with the $mode ep9c and ep9)"
