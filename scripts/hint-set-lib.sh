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
HINT_TS_GEN_SHA256=db31feaecdf5a3187a475787ce5f59e36b6390fd297f6a01111e121a2cce3b86
# hint_ts_gen_check DIR: prints the sha256 of DIR/$HINT_TS_GEN. Returns 1 (with a message on
# stderr) when the file is missing or its sha256 is not HINT_TS_GEN_SHA256.
hint_ts_gen_check() {
  local f=$1/$HINT_TS_GEN got
  [ -f "$f" ] || { echo "hint-set: no $f (run bash scripts/sync-hint-set.sh)" >&2; return 1; }
  got="$(openssl dgst -sha256 -r "$f" | cut -d' ' -f1)" || return 1
  printf '%s\n' "$got"
  [ "$got" = "$HINT_TS_GEN_SHA256" ] && return 0
  echo "hint-set: $f: sha256 is $got, the pin is $HINT_TS_GEN_SHA256" >&2
  return 1
}

# hint_nm_check ROOT PIN GROUP: the module-resolution check of a HINT-SET group (H37 A1h items 4
# and 5; Codex r2 finding 1 on the a1h-5 records). The pinned tsrs resolver (as tsc) looks for a
# bare import in DIR/node_modules and DIR/node_modules/@types of every ancestor DIR of the
# importing file, up to /, before the typeRoots. A node_modules that no pin names could so
# resolve an import that has a type error now (a1h-5: TS2307 in sys.ts), and change the roots of
# the product view while every pin prints the same. The attested trees are the tracked files of
# the checkout (fork_attest) and ROOT/third_party/hint-types/GROUP/node_modules (types_stamp). It
# fails on:
#   - a file or symlink in a node_modules of the checkout that git does not track (untracked or
#     ignored: fork_attest stages with `git add -A`, which skips ignored files);
#   - a node_modules (also a symlink) in ROOT/third_party or any dir above it, up to /, in
#     ROOT/third_party/hint-types, and in the group dir ROOT/tools/hint-set/groups/GROUP (its
#     tsconfig.json dir) or any dir above it: both on the path as given and on the physical path
#     of the checkout, of hint-types/GROUP and of the group dir (pwd -P; a dir can be a symlink).
#     A tsconfig without typeRoots (vscode-base-editor) reads node_modules/@types in its own dir
#     and in every dir above it (tsrs compileroptions.rs:313-334).
# Prints one line and returns 0 when none is found; else returns 1 and names each on stderr.
# It reads only; it adds a refusal before any count and changes no count.
hint_nm_check() {
  local root=$1 pin=$2 g=$3 co=$1/third_party/$2 ty=$1/third_party/hint-types/$3 bad=0 f d s hits=
  local gd=$1/tools/hint-set/groups/$3
  [ -d "$co" ] || { echo "hint-set: no $co" >&2; return 1; }
  f="$(git -C "$co" ls-files -o -- ':(glob)**/node_modules' ':(glob)**/node_modules/**')" || return 1
  if [ -n "$f" ]; then
    printf 'hint-set: third_party/%s: not in the pin, in a node_modules: %s\n' "$pin" "$f" >&2
    bad=1
  fi
  # the parent dir of the checkout and of hint-types/GROUP, and the group dir itself: the lexical
  # one and the physical one
  for s in "$root/third_party" "$(dirname "$(cd "$co" && pwd -P)")" "$root/third_party/hint-types" \
    "$([ -d "$ty" ] && dirname "$(cd "$ty" && pwd -P)")" \
    "$gd" "$([ -d "$gd" ] && cd "$gd" && pwd -P)"; do
    d=$s
    while [ -n "$d" ]; do
      if [ -e "$d/node_modules" ] || [ -L "$d/node_modules" ]; then
        hits="$hits$d/node_modules"$'\n'
      fi
      [ "$d" = / ] && break
      d="$(dirname "$d")"
    done
  done
  if [ -n "$hits" ]; then
    printf '%s' "$hits" | LC_ALL=C sort -u | while IFS= read -r f; do
      echo "hint-set: $f is on a module path of $g (third_party/$pin) and not pinned" >&2
    done
    bad=1
  fi
  [ "$bad" = 0 ] || return 1
  echo "no node_modules outside the checkout's tracked files and third_party/hint-types/$g"
}
