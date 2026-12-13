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
# extra or missing file (an ignored one too: node's .gitignore hides the dot files outside
# test/fixtures, Debug/ folders and more), or another folder list makes it sync again. So does a
# file that a test run leaves in the checkout (test/common/tmpdir.js makes test/.tmp.<n> unless
# NODE_TEST_DIR names another folder).
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
name=node-test
url=https://github.com/nodejs/node.git
paths=(test/common test/fixtures test/parallel test/sequential test/wpt)
# cone: the pathspecs of the files that cone mode writes for $paths: the files at the top of the
# repo and at the top of each folder above a path (with glob magic, '*' stops at '/'), and all
# the files of each path
cone=(':(glob)*')
for p in "${paths[@]}"; do
  q=$p
  while [ "${q%/*}" != "$q" ]; do q=${q%/*}; cone+=(":(glob)$q/*"); done
  cone+=("$p")
done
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
# ix IDX ARGS: git in the checkout on the scratch index file IDX, with the sparse checkout off
ix() { local f=$1; shift; GIT_INDEX_FILE="$f" git -C "$dir" -c core.sparseCheckout=false "$@"; }
# tree_ok: HEAD is $rev, and the files on disk are the files of the cone of $rev's tree plus the
# patches: the same paths, modes and contents (ls-files -s of two scratch index files). The
# checkout's ignore rules and skip-worktree bits can hide a file, so the work tree side reads
# neither. It starts from a copy of the checkout's index (its stat data skips the files that did
# not change since the last sync, and it keeps the modes where the file system has no exec bit or
# symlink), clears every skip-worktree bit, and stages with `add -A -f` (ignored files too). The
# one file that does not count is the stamp at the top. pinned_tree of scripts/sync-lib.sh reads
# the ignore rules and the skip-worktree bits, and it fails on node's ".*" rule (that rule ignores
# .ep9-stamp, and `git add` fails on an ignored path that a pathspec names), so fork_attest reads
# this checkout as stale.
tree_ok() {
  local idx="$dir/.git/ep9-sync-index.$$" p sum got
  [ "$(git -C "$dir" rev-parse -q --verify 'HEAD^{commit}' 2>/dev/null || true)" = "$rev" ] || return 1
  rm -f "$idx" "$idx.w"
  ix "$idx" read-tree "$rev" || return 1
  for p in "$pdir"/*.patch; do
    [ -e "$p" ] || continue
    ix "$idx" apply --cached --whitespace=nowarn "$p" 2>/dev/null || { rm -f "$idx"; return 1; }
  done
  cp "$dir/.git/index" "$idx.w" 2>/dev/null || true
  { sum="$(ix "$idx" ls-files -s -z -- "${cone[@]}" | git -C "$dir" hash-object --stdin)" &&
    ix "$idx.w" ls-files -z | ix "$idx.w" update-index -z --no-skip-worktree --stdin &&
    ix "$idx.w" add -A -f -- . &&
    ix "$idx.w" rm -q --cached --ignore-unmatch -- .ep9-stamp &&
    got="$(ix "$idx.w" ls-files -s -z | git -C "$dir" hash-object --stdin)"; } ||
    { rm -f "$idx" "$idx.w"; return 1; }
  rm -f "$idx" "$idx.w"
  [ "$sum" = "$got" ]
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
# The pin by its id, not FETCH_HEAD: another fetch in this checkout can move FETCH_HEAD.
git -C "$dir" checkout -q -f --detach "$rev"       # fetches the files of the folders; drops patches from earlier runs
git -C "$dir" clean -q -ffdx                       # untracked and ignored files go (the stamp is gone already)
for p in "$pdir"/*.patch; do [ -e "$p" ] || continue; git -C "$dir" apply --whitespace=nowarn "$p"; done
# The stamp only when the checkout passes the checks of a second run, and last, in one rename.
if ! { cone_ok && tree_ok; }; then
  echo "sync $name: after the sync the checkout is not $rev plus the patches in the folders ${paths[*]}; no stamp" >&2
  exit 1
fi
printf '%s\n' "$want" > "$dir/.git/ep9-stamp.$$"
mv -f "$dir/.git/ep9-stamp.$$" "$dir/.ep9-stamp"   # re-runs when the pin OR the patch set changes
echo "$name: $rev in $dir"
