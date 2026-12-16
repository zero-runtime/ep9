#!/usr/bin/env bash
# The tests of tools/rolldown-plugin-ep9 (R39 ticket A-4, TC-5 build half; its README "Tests"):
#   T1  node --test tools/rolldown-plugin-ep9/test/unit.test.mjs: the plugin logic with a fake
#       runner (no Rolldown, no ep9c, no network, no cargo)
# usage: bash scripts/rolldown-plugin-test.sh [--release] [--t1-only]
#   --t1-only  T1 only (node only: the Mac form)
# The tests write only below target/ (target/tmp/rolldown-plugin-ep9/<pid>-<n>/).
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
node --test --test-timeout=60000 tools/rolldown-plugin-ep9/test/unit.test.mjs
if [ "$t1only" = 1 ]; then
  echo "rolldown-plugin-test: T1 PASS (--t1-only)"
  exit 0
fi
echo "rolldown-plugin-test: T2 is not here yet (release=$release)" >&2
exit 2
