#!/usr/bin/env bash
# Syncs third_party/node-test to the commit in third_party/node-test.commit: node v24.22.1, the one
# reference node of the M4 gates (DL M4-PINS; research 33 P1 and P2). The sparse form of sync_dep
# (scripts/sync-lib.sh): a node tree is large, so the fetch is depth 1 with no file contents
# (--filter=blob:none), and the checkout writes only these folders (cone mode also writes the files
# at the top of the repo and at the top of test/):
#   test/common      the helpers that each test loads (require('../common')), the WPT runner wpt.js
#   test/fixtures    the fixture files, with node's copy of WPT in test/fixtures/wpt (url, encoding
#                    and the other folders; versions.json names the WPT commit of each)
#   test/parallel    the files of M4 exit 4, with the 29 test-whatwg-url-* files
#   test/sequential  report only (DL M4-PINS)
#   test/wpt         the WPT entry files (test-url.js, test-encoding.js) and node's status files
#                    (status/url.cjs, status/encoding.json)
# The checkout fetches the files of these folders only (about 57 MB at the pin).
# Patches: third_party/patches/node-test/*.patch, as sync_dep applies them. There are none: DL
# M4-PINS puts what test/common needs at load (net, worker_threads) in a harness stub and patches
# no node file. The stamp is the pin plus the patch hash, the sync_dep form.
# A second run with the same pin, patches and folder list does nothing. Another HEAD, an edited,
# extra or missing file, or another folder list makes it sync again.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
name=node-test
url=https://github.com/nodejs/node.git
paths=(test/common test/fixtures test/parallel test/sequential test/wpt)
dir="$root/third_party/$name"
rev="$(tr -d '[:space:]' < "$root/third_party/$name.commit")"
pdir="$(patch_dir "$name" "$rev")"
want="$rev $(patch_hash "$pdir")"
# cone_ok: the checkout is in cone mode and its folders are $paths
cone_ok() {
  [ "$(git -C "$dir" config --bool core.sparseCheckoutCone 2>/dev/null || true)" = true ] &&
    [ "$(git -C "$dir" sparse-checkout list 2>/dev/null | LC_ALL=C sort || true)" = \
      "$(printf '%s\n' "${paths[@]}" | LC_ALL=C sort)" ]
}
# tree_ok: HEAD is $rev and the work tree is $rev's tree plus the patches: pinned_tree of
# scripts/sync-lib.sh with one change. node's .gitignore ignores dot files (".*", so .ep9-stamp
# too), and `git add` fails on an ignored file that a pathspec names (pinned_tree's
# ':(exclude).ep9-stamp'). So the add takes "." and the stamp leaves the scratch index after it.
# The files outside the folders are skip-worktree entries: the add keeps them as they are.
# fork_attest uses pinned_tree, so it reads this checkout as stale.
tree_ok() {
  local idx="$dir/.git/ep9-sync-index.$$" p tree work
  [ "$(git -C "$dir" rev-parse -q --verify 'HEAD^{commit}' 2>/dev/null || true)" = "$rev" ] || return 1
  rm -f "$idx" "$idx.w"
  GIT_INDEX_FILE="$idx" git -C "$dir" read-tree "$rev" || return 1
  for p in "$pdir"/*.patch; do
    [ -e "$p" ] || continue
    GIT_INDEX_FILE="$idx" git -C "$dir" apply --cached --whitespace=nowarn "$p" 2>/dev/null || { rm -f "$idx"; return 1; }
  done
  tree="$(GIT_INDEX_FILE="$idx" git -C "$dir" write-tree)" || return 1
  cp "$dir/.git/index" "$idx.w" 2>/dev/null || true
  { GIT_INDEX_FILE="$idx.w" git -C "$dir" add -A -- . &&
    GIT_INDEX_FILE="$idx.w" git -C "$dir" rm -q --cached --ignore-unmatch -- .ep9-stamp; } ||
    { rm -f "$idx" "$idx.w"; return 1; }
  work="$(GIT_INDEX_FILE="$idx.w" git -C "$dir" write-tree)" || return 1
  rm -f "$idx" "$idx.w"
  [ "$tree" = "$work" ]
}
[ -d "$dir/.git" ] || { git init -q "$dir"; git -C "$dir" remote add origin "$url"; }
git -C "$dir" config core.autocrlf false           # LF on every OS, as sync_dep
if [ "$(cat "$dir/.ep9-stamp" 2>/dev/null || true)" = "$want" ]; then
  if cone_ok && tree_ok; then
    echo "$name: $rev in $dir"
    exit 0
  fi
  echo "sync $name: the checkout is not $rev plus the patches in the folders ${paths[*]} (HEAD, a file or the folder list changed); syncing again" >&2
fi
rm -f "$dir/.ep9-stamp"                            # no stamp while the checkout changes
git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$rev"   # the commit and its trees
git -C "$dir" sparse-checkout set --cone "${paths[@]}"
git -C "$dir" checkout -q -f --detach FETCH_HEAD   # fetches the files of the folders; drops patches from earlier runs
git -C "$dir" clean -q -fd
for p in "$pdir"/*.patch; do [ -e "$p" ] || continue; git -C "$dir" apply --whitespace=nowarn "$p"; done
echo "$want" > "$dir/.ep9-stamp"                   # re-runs when the pin OR the patch set changes
echo "$name: $rev in $dir"
