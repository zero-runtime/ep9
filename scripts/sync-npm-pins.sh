#!/usr/bin/env bash
# Gets the pinned inputs of the gate of M4 exit 3 (tools/m4-tools/run.mjs; research 33, P3 and P4):
#   npm   the lines of third_party/npm-pins.txt whose names stand in NAMES: each tarball from
#         registry.npmjs.org, checked by its sha512 BEFORE it is unpacked, to
#         third_party/npm/<name>-<version> (`/` of a scope becomes `-`)
#   hono  honojs/hono at third_party/hint-hono.commit, in third_party/hint-hono (the same checkout as
#         scripts/sync-hint-set.sh makes)
# usage: bash scripts/sync-npm-pins.sh
# Both places are git-ignored. A package has a .ep9-stamp (its pin line) that is written last; a
# second run with the same pins gets nothing. No package runs a script here (no npm is used).
# Network: registry.npmjs.org and github.com, only in this script. Needs git, curl, tar and openssl.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/sync-lib.sh
. "$root/scripts/sync-lib.sh"
NAMES=(typescript prettier @types/node undici-types)
pins="$root/third_party/npm-pins.txt"
die() { echo "sync-npm-pins: $*" >&2; exit 1; }

for want in "${NAMES[@]}"; do
  found=0
  while read -r name version integrity; do
    integrity="${integrity%$'\r'}"
    [ "$name" = "$want" ] || continue
    found=1
    base="${name##*/}"
    flat="${name#@}"
    dir="$root/third_party/npm/${flat//\//-}-$version"
    if [ "$(cat "$dir/.ep9-stamp" 2> /dev/null || true)" != "$name $version $integrity" ]; then
      rm -rf "$dir"
      mkdir -p "$dir"
      tgz="$dir.tgz"
      curl -fsSL --retry 3 --connect-timeout 30 --max-time 300 -o "$tgz" "https://registry.npmjs.org/$name/-/$base-$version.tgz"
      got="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
      [ "$got" = "$integrity" ] || die "$name $version: sha512 is $got, the pin is $integrity"
      # (the root folder of a tarball is not always "package")
      tar -xzf "$tgz" -C "$dir" --strip-components=1
      rm -f "$tgz"
      echo "$name $version $integrity" > "$dir/.ep9-stamp"
    fi
    echo "npm: $name $version ($integrity) in ${dir#"$root/"}"
  done < "$pins"
  [ "$found" = 1 ] || die "$pins has no line for $want"
done

sync_dep hint-hono https://github.com/honojs/hono.git
echo "hint-hono: $(tr -d '[:space:]' < "$root/third_party/hint-hono.commit") in third_party/hint-hono"
