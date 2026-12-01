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

# The build-made input of hint-typescript (H37 A1h items 4 and 5). TS's build (Herebyfile.mjs,
# task generate-diagnostics) makes src/compiler/diagnosticInformationMap.generated.ts from
# src/compiler/diagnosticMessages.json with scripts/processDiagnosticMessages.mjs (node only:
# it imports fs and path, no package). Without it `ts.Diagnostics` has no export, and 16
# ts-compiler roots get TS2724 errors (the a1h-4 shakedown). The checkout's .gitignore names it,
# so fork_attest does not see it and `git ls-files` (the roots input) does not list it; roots.mjs
# drops .generated.ts too. So it is a program input of ts-compiler (src/compiler/tsconfig.json
# includes "**/*"), never a root. scripts/sync-hint-set.sh makes it; both scripts check its
# sha256 against HINT_TS_GEN_SHA256.
HINT_TS_GEN=src/compiler/diagnosticInformationMap.generated.ts
HINT_TS_GEN_SHA256=unpinned
# hint_ts_gen_check DIR: prints the sha256 of DIR/$HINT_TS_GEN. Returns 1 (with a message on
# stderr) when the file is missing or its sha256 is not HINT_TS_GEN_SHA256.
hint_ts_gen_check() {
  local f=$1/$HINT_TS_GEN got
  [ -f "$f" ] || { echo "hint-set: no $f (run bash scripts/sync-hint-set.sh)" >&2; return 1; }
  got="$(openssl dgst -sha256 -r "$f" | cut -d' ' -f1)" || return 1
  printf '%s\n' "$got"
  [ "$HINT_TS_GEN_SHA256" = unpinned ] && { echo "hint-set: $HINT_TS_GEN sha256 is $got; no pin yet" >&2; return 0; }
  [ "$got" = "$HINT_TS_GEN_SHA256" ] && return 0
  echo "hint-set: $f: sha256 is $got, the pin is $HINT_TS_GEN_SHA256" >&2
  return 1
}
