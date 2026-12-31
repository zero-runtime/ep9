#!/usr/bin/env bash
# sync.sh <folder>: node's benchmark programs and the files that they read, at the commit in third_party/node-test.commit.
# The folder is a sparse checkout of its own (about 150 MB): run.mjs changes benchmark/common.js in it, so it is not
# third_party/node-test. A second call puts all files back as node has them and removes all others. So the folder must be
# empty (or not there), or one that this script made: in any other folder it changes nothing and stops.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dir="${1:?sync.sh <folder>}"
rev="$(tr -d '[:space:]' < "$here/../../third_party/node-test.commit")"
mark="$dir/.git/made-by-node-bench"
if [ ! -e "$mark" ]; then
  [ -z "$(ls -A "$dir" 2> /dev/null)" ] || { echo "sync.sh: $dir is not empty and sync.sh did not make it; nothing is changed" >&2; exit 1; }
  git init -q "$dir"
  git -C "$dir" remote add origin https://github.com/nodejs/node.git
  : > "$mark"
fi
git -C "$dir" config core.autocrlf false
# lib/ and test/parallel/ are folders that programs of fs read; npm and corepack are programs that misc starts.
git -C "$dir" sparse-checkout set --no-cone /benchmark/ /lib/ /test/common/ /test/fixtures/ /test/parallel/ /deps/npm/ /deps/corepack/
for i in 1 2 3; do
  [ "$(git -C "$dir" rev-parse -q --verify "$rev^{commit}" 2> /dev/null)" = "$rev" ] && break
  git -C "$dir" fetch -q --depth 1 --filter=blob:none origin "$rev" || { [ "$i" -lt 3 ] && sleep 20; }
done
git -C "$dir" checkout -q -f --detach "$rev"
git -C "$dir" clean -q -ffdx
[ "$(git -C "$dir" rev-parse HEAD)" = "$rev" ] || { echo "sync.sh: $dir is not $rev" >&2; exit 1; }
echo "node's benchmark programs: $rev in $dir"
