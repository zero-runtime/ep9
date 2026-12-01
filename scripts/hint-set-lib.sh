#!/usr/bin/env bash
# Shared by scripts/sync-hint-set.sh and scripts/hint-set-run.sh. Source it; do not run it.
# types_stamp TYPES DEST: the stamp of the npm type packages of one HINT-SET group (H37 A1h
# items 4 and 5): the git blob hash of its types.txt (the pins) and one hash of every file under
# DEST/node_modules (the blob hash and the path of each file, in C order). sync-hint-set.sh writes
# it after the extract and keeps the packages only while it still holds; hint-set-run.sh refuses
# to count when it does not hold. So a file that is added, removed or changed after the sync gives
# another stamp. Returns 1 and prints nothing when DEST/node_modules is not there.
types_stamp() {
  local types=$1 nm=$2/node_modules pins tree
  [ -d "$nm" ] || return 1
  pins="$(git hash-object --no-filters -- "$types")" || return 1
  tree="$(cd "$nm" && find . -type f | LC_ALL=C sort | while IFS= read -r f; do
    printf '%s %s\n' "$(git hash-object --no-filters -- "$f")" "$f"
  done | git hash-object --no-filters --stdin)" || return 1
  printf '%s %s\n' "$pins" "$tree"
}
