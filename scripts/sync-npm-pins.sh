#!/usr/bin/env bash
# Gets the pinned inputs of one gate.
# bash scripts/sync-npm-pins.sh                 M4 exit 3 (tools/m4-tools/run.mjs; research 33, P3 and P4):
#   npm   the lines of third_party/npm-pins.txt whose names stand in NAMES: each tarball from
#         registry.npmjs.org, checked by its sha512 BEFORE it is unpacked, to
#         third_party/npm/<name>-<version> (`/` of a scope becomes `-`)
#   hono  honojs/hono at third_party/hint-hono.commit, in third_party/hint-hono (the same checkout as
#         scripts/sync-hint-set.sh makes)
# bash scripts/sync-npm-pins.sh rolldown-gate   tools/rolldown-gate/run.mjs:
#   npm   the packages of tools/rolldown-gate/tree.txt that this system needs, 6 at a time, the same way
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

# One package by its pin line: the tarball, its hash, the folder, the stamp.
get() {
  local name="$1" version="$2" integrity="$3" base flat dir tgz got
  base="${name##*/}"
  flat="${name#@}"
  dir="$root/third_party/npm/${flat//\//-}-$version"
  if [ "$(cat "$dir/.ep9-stamp" 2> /dev/null || true)" != "$name $version $integrity" ]; then
    rm -rf "$dir"
    mkdir -p "$dir"
    tgz="$dir.tgz"
    curl -fsSL --retry 3 --connect-timeout 30 --max-time 300 -o "$tgz" "https://registry.npmjs.org/$name/-/$base-$version.tgz" ||
      die "$name $version: the registry gives no tarball"
    got="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
    [ "$got" = "$integrity" ] || die "$name $version: sha512 is $got, the pin is $integrity"
    # (the root folder of a tarball is not always "package")
    tar -xzf "$tgz" -C "$dir" --strip-components=1
    rm -f "$tgz"
    echo "$name $version $integrity" > "$dir/.ep9-stamp"
  fi
  echo "npm: $name $version ($integrity) in ${dir#"$root/"}"
}

if [ "${1:-}" = rolldown-gate ]; then
  case "$(uname -s) $(uname -m)" in
    Linux\ x86_64) system=linux-x64 ;;
    Linux\ aarch64) system=linux-arm64 ;;
    Darwin\ arm64) system=macos-arm64 ;;
    MINGW*\ x86_64 | MSYS*\ x86_64) system=windows-x64 ;;
    *) die "no library of Rolldown is pinned for $(uname -s) $(uname -m)" ;;
  esac
  running=()
  # wait gives the status of a job that failed, so one bad package ends the script. But first every job
  # ends: the CI runs the script again, and a job of the first run would write the same files.
  settle() {
    local job bad=0
    [ "${#running[@]}" -gt 0 ] || return 0 # (an empty list is unbound for the bash of macOS)
    for job in "${running[@]}"; do wait "$job" || bad=1; done
    [ "$bad" = 0 ] || die "a package is missing"
    running=()
  }
  # The whole list first: a job that runs beside `read` shares the place in the open file, and on Windows
  # it moved that place (one name came out as `heelper-..`).
  wanted=()
  done_=" "
  while read -r place version only; do
    only="${only%$'\r'}"
    version="${version%$'\r'}"
    case "$place" in '' | '#'*) continue ;; esac
    [ -z "$only" ] || [ "$only" = "$system" ] || continue
    name="${place##*node_modules/}"
    case "$done_" in *" $name@$version "*) continue ;; esac
    done_="$done_$name@$version "
    integrity="$(awk -v n="$name" -v v="$version" '$1 == n && $2 == v { print $3 }' "$pins" | tr -d '\r')"
    [ -n "$integrity" ] || die "$pins has no line for $name $version"
    wanted+=("$name $version $integrity")
  done < "$root/tools/rolldown-gate/tree.txt"
  for line in "${wanted[@]}"; do
    read -r name version integrity <<< "$line"
    get "$name" "$version" "$integrity" < /dev/null &
    running+=($!)
    [ "${#running[@]}" -lt 6 ] || settle
  done
  settle
  exit 0
fi
[ "$#" = 0 ] || die "unknown gate $1"

for want in "${NAMES[@]}"; do
  found=0
  while read -r name version integrity; do
    integrity="${integrity%$'\r'}"
    [ "$name" = "$want" ] || continue
    found=1
    get "$name" "$version" "$integrity"
  done < "$pins"
  [ "$found" = 1 ] || die "$pins has no line for $want"
done

sync_dep hint-hono https://github.com/honojs/hono.git
echo "hint-hono: $(tr -d '[:space:]' < "$root/third_party/hint-hono.commit") in third_party/hint-hono"
