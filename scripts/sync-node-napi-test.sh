#!/usr/bin/env bash
# Syncs third_party/node-napi-test to the commit in third_party/node-test.commit (node v24.22.1): the
# Node-API suites of node for tools/napi-gate, in a checkout of their own beside scripts/sync-node-test.sh:
#   test/js-native-api, test/node-api   the addons and their tests
#   test/common, test/fixtures/keys     what the tests load
# The fetch is depth 1 with no file contents (--filter=blob:none), and the checkout writes only these
# folders. The gate builds in a copy, so a checkout with another file in it is synced again.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dir="$root/third_party/node-napi-test"
rev="$(tr -d '[:space:]' < "$root/third_party/node-test.commit")"
paths=(test/common test/fixtures/keys test/js-native-api test/node-api)
clean() {
  [ "$(git -C "$dir" rev-parse -q --verify HEAD 2>/dev/null || true)" = "$rev" ] &&
    [ "$(git -C "$dir" sparse-checkout list 2>/dev/null | sort)" = "$(printf '%s\n' "${paths[@]}" | sort)" ] &&
    [ -z "$(git -C "$dir" status --porcelain --ignored)" ]
}
[ -d "$dir/.git" ] || { git init -q "$dir"; git -C "$dir" remote add origin https://github.com/nodejs/node.git; }
if ! clean; then
  git -C "$dir" config core.autocrlf false
  git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$rev"
  git -C "$dir" sparse-checkout set --cone "${paths[@]}"
  git -C "$dir" checkout -q -f --detach "$rev"
  git -C "$dir" clean -q -ffdx
  clean || { echo "node-napi-test: the checkout is not $rev after the sync" >&2; exit 1; }
fi
echo "node-napi-test: $rev in $dir"
