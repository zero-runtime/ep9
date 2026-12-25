#!/usr/bin/env bash
# Fetches the inputs of STARTUP-SET (expectations/startup-set.txt) for tools/bench/startup/g13.mjs:
#   third_party/startup-set/typescript-js-1-call/   the npm tarball of the row, unpacked
#   third_party/startup-set/tsc-small-project/      the same, and project/<file> from honojs/hono
# Each tarball is checked by its sha512 and each named file by its sha256, both from the row. A second
# run with the same rows changes nothing. Needs curl, tar and openssl.
# usage: bash scripts/sync-startup-set.sh
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
set_file="$root/expectations/startup-set.txt"
die() { echo "sync-startup-set: $*" >&2; exit 1; }
digest() { openssl dgst "-$1" -binary "$2" | if [ "$1" = sha512 ]; then openssl base64 -A; else od -An -v -tx1 | tr -d ' \n'; fi; }
get() { curl -fsSL --retry 3 --connect-timeout 30 --max-time 300 -o "$2" "$1" || die "cannot fetch $1"; }
check() { local got; got="$(digest "$1" "$3")"; [ "$got" = "$2" ] || die "$3: $1 is $got, the pin is $2"; }

for row in typescript-js-1-call tsc/small-project; do
  source="$(awk -v r="$row" '$1 == r && $2 == "pinned" { print $3 }' "$set_file")"
  [ -n "$source" ] || die "no pinned row $row in $set_file"
  dest="$root/third_party/startup-set/${row//\//-}"
  if [ "$(cat "$dest/.ep9-stamp" 2>/dev/null || true)" = "$source" ]; then echo "$row: $dest (there)"; continue; fi
  rm -rf "$dest"
  mkdir -p "$dest"
  IFS=, read -r -a pins <<< "$source"
  for pin in "${pins[@]}"; do
    case "$pin" in
      npm:*)
        spec="${pin#npm:}"; name="${spec%@*}"
        get "https://registry.npmjs.org/$name/-/${name##*/}-${spec##*@}.tgz" "$dest/package.tgz" ;;
      sha512-*)
        check sha512 "${pin#sha512-}" "$dest/package.tgz"
        tar -xzf "$dest/package.tgz" -C "$dest" --strip-components=1
        rm -f "$dest/package.tgz" ;;
      hint-hono:*:sha256:*)
        rest="${pin#hint-hono:}"; file="${rest%%:*}"
        mkdir -p "$dest/project"
        get "https://raw.githubusercontent.com/honojs/hono/$(tr -d '[:space:]' < "$root/third_party/hint-hono.commit")/$file" "$dest/project/${file##*/}"
        check sha256 "${pin##*:}" "$dest/project/${file##*/}" ;;
      *:sha256:*) check sha256 "${pin##*:}" "$dest/${pin%%:*}" ;;
      *) die "$row: a pin in another form: $pin" ;;
    esac
  done
  [ ! -e "$dest/package.tgz" ] || die "$row: the tarball has no sha512 pin"
  echo "$source" > "$dest/.ep9-stamp"
  echo "$row: $dest"
done
