#!/usr/bin/env bash
# Syncs third_party/v8-mjsunit to the commit in third_party/v8-mjsunit.commit: the V8 commit of the
# RX1 port (crates/ep9_rx1/src/lib.rs, the "Ported from" column). The L4 corpus checks of RX1 step 5
# read it: crates/ep9_builtins/tests/rx_mjsunit.rs runs its RegExp files with RX0 and with RX1, and
# the ep9_vm test differential_test262 takes their regexps as input. The sparse form of
# scripts/sync-node-test.sh: a V8 tree is large, so the fetch is depth 1 with no file contents
# (--filter=blob:none), and the checkout writes only the files under test/mjsunit whose path has
# "regexp" in it (129 at the pin: 128 .js files and the LICENSE of third_party/regexp-pcre). Cone
# mode takes whole folders only, so the sparse checkout is in non-cone mode (patterns).
# Patches: third_party/patches/v8-mjsunit/*.patch, as sync_dep applies them. There are none. The
# stamp is the pin plus the patch hash, the sync_dep form.
# A second run with the same pin, patches and pattern list does nothing. Another HEAD, an edited,
# extra or missing file (an ignored one too), or another pattern list makes it sync again.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
name=v8-mjsunit
url=https://github.com/v8/v8.git
# patterns: the sparse-checkout patterns (non-cone mode, the .gitignore form): a file or folder
# under test/mjsunit with "regexp" in its name, and the files below such a folder
patterns=('/test/mjsunit/**/*regexp*' '/test/mjsunit/**/*regexp*/**')
# spec: the same files as pathspecs (glob magic: '*' stops at '/', '**/' is any folder depth)
spec=(':(glob)test/mjsunit/**/*regexp*' ':(glob)test/mjsunit/**/*regexp*/**')
dir="$root/third_party/$name"
rev="$(tr -d '[:space:]' < "$root/third_party/$name.commit")"
pdir="$(patch_dir "$name" "$rev")"
want="$rev $(patch_hash "$pdir")"
# sparse_ok: the checkout is in non-cone sparse mode and its patterns are $patterns
sparse_ok() {
  [ "$(git -C "$dir" config --bool core.sparseCheckout 2>/dev/null || true)" = true ] &&
    [ "$(git -C "$dir" config --bool core.sparseCheckoutCone 2>/dev/null || true)" != true ] &&
    [ "$(git -C "$dir" sparse-checkout list 2>/dev/null || true)" = "$(printf '%s\n' "${patterns[@]}")" ]
}
# ix IDX ARGS: git in the checkout on the scratch index file IDX, with the sparse checkout off
ix() { local f=$1; shift; GIT_INDEX_FILE="$f" git -C "$dir" -c core.sparseCheckout=false "$@"; }
# tree_ok: HEAD is $rev, and the files on disk are the files of $spec in $rev's tree plus the
# patches: the same paths, modes and contents (ls-files -s of two scratch index files), the form
# of scripts/sync-node-test.sh. The work tree side reads no ignore rule and no skip-worktree bit
# (`add -A -f` from a copy of the checkout's index with every skip-worktree bit cleared), so an
# ignored or extra file counts. The one file that does not count is the stamp at the top.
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
  { sum="$(ix "$idx" ls-files -s -z -- "${spec[@]}" | git -C "$dir" hash-object --stdin)" &&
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
  if sparse_ok && tree_ok; then
    echo "$name: $rev in $dir"
    exit 0
  fi
  echo "sync $name: the checkout is not $rev plus the patches in the paths ${patterns[*]} (HEAD, a file or the pattern list changed); syncing again" >&2
fi
rm -f "$dir/.ep9-stamp"                            # no stamp while the checkout changes
git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$rev"   # the commit and its trees
git -C "$dir" sparse-checkout set --no-cone "${patterns[@]}"
# The pin by its id, not FETCH_HEAD: another fetch in this checkout can move FETCH_HEAD.
git -C "$dir" checkout -q -f --detach "$rev"       # fetches the files of the patterns; drops patches from earlier runs
git -C "$dir" clean -q -ffdx                       # untracked and ignored files go (the stamp is gone already)
for p in "$pdir"/*.patch; do [ -e "$p" ] || continue; git -C "$dir" apply --whitespace=nowarn "$p"; done
# The stamp only when the checkout passes the checks of a second run, and last, in one rename.
if ! { sparse_ok && tree_ok; }; then
  echo "sync $name: after the sync the checkout is not $rev plus the patches in the paths ${patterns[*]}; no stamp" >&2
  exit 1
fi
printf '%s\n' "$want" > "$dir/.git/ep9-stamp.$$"
mv -f "$dir/.git/ep9-stamp.$$" "$dir/.ep9-stamp"   # re-runs when the pin OR the patch set changes
echo "$name: $rev in $dir ($(git -C "$dir" ls-files -- "${spec[@]}" | wc -l | tr -d ' ') files)"
