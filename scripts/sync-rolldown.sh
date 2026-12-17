#!/usr/bin/env bash
# Syncs the Rolldown pin of tools/rolldown-plugin-ep9 (its T2 test; R39 ticket A-4) from
# tools/rolldown-plugin-ep9/pins.txt to third_party/rolldown-npm/node_modules/<name>: each tarball
# from registry.npmjs.org, checked by its sha512 first (the form of the type packages of
# scripts/sync-hint-set.sh). A pin line with a host column is fetched only on that host (node:
# process.platform-process.arch); the host must have one such line (its Rolldown binding).
# The stamp (third_party/rolldown-npm/.ep9-stamp) is types_stamp of scripts/hint-set-lib.sh (the
# git blob hash of pins.txt and one hash of every extracted file) and the host: a changed pin, a
# changed file or another host syncs again.
# usage: bash scripts/sync-rolldown.sh            sync (the only network step of the plugin tests)
#        bash scripts/sync-rolldown.sh --check    no fetch: exit 0 when the stamp holds, else 1
# A second run with the same pins changes nothing. Needs git, curl, tar, openssl and node.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/hint-set-lib.sh"
pins="$root/tools/rolldown-plugin-ep9/pins.txt"
dest="$root/third_party/rolldown-npm"
check=0
case "${1:-}" in
  '') ;;
  --check) check=1 ;;
  *) echo "sync-rolldown: unknown argument ${1} (usage: bash scripts/sync-rolldown.sh [--check])" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "sync-rolldown: one argument at most" >&2; exit 2; }
host="$(node -p 'process.platform + "-" + process.arch')"

# The pin lines for this host: "<name> <version> <integrity>", one per line. A line with another
# column count is an error, never a guess.
lines="$(awk -v host="$host" '
  /^[ \t]*(#|$)/ { next }
  NF < 3 || NF > 4 { printf "sync-rolldown: pins.txt line %d: %d columns (want 3 or 4)\n", NR, NF > "/dev/stderr"; bad = 1; next }
  NF == 4 && $4 != host { next }
  { print $1, $2, $3; if (NF == 4) hosted++ }
  END { if (bad) exit 2; if (hosted != 1) { printf "sync-rolldown: pins.txt has %d binding lines for host %s (want 1)\n", hosted + 0, host > "/dev/stderr"; exit 2 } }
' "$pins")"

stamp() { local s; s="$(types_stamp "$pins" "$dest")" || return 1; printf '%s %s\n' "$s" "$host"; }
holds() {
  local have
  have="$(stamp || true)"
  [ -n "$have" ] && [ "$(cat "$dest/.ep9-stamp" 2>/dev/null || true)" = "$have" ]
}

if [ "$check" = 1 ]; then
  holds && { echo "sync-rolldown: third_party/rolldown-npm holds the pins (host $host)"; exit 0; }
  echo "sync-rolldown: third_party/rolldown-npm is not what pins.txt pins for host $host (run bash scripts/sync-rolldown.sh)" >&2
  exit 1
fi

if holds; then
  echo "sync-rolldown: the stamp holds; nothing fetched"
else
  rm -rf "$dest"                                     # a link is removed, never its target
  mkdir -p "$dest/node_modules"
  while read -r name version integrity; do
    base="${name##*/}"
    url="https://registry.npmjs.org/$name/-/$base-$version.tgz"
    tgz="$dest/$base-$version.tgz"
    curl -fsSL --retry 3 -o "$tgz" "$url"
    got="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
    if [ "$got" != "$integrity" ]; then
      echo "sync-rolldown: $name $version: sha512 is $got, the pin is $integrity" >&2
      exit 1
    fi
    mkdir -p "$dest/node_modules/$name"
    tar -xzf "$tgz" -C "$dest/node_modules/$name" --strip-components=1
    rm -f "$tgz"
  done <<< "$lines"
  stamp > "$dest/.ep9-stamp"
fi

# Each package says the version of its pin (a relative require: node on Windows reads no MSYS path).
while read -r name version integrity; do
  v="$(cd "$dest" && node -p "require('./node_modules/$name/package.json').version")"
  [ "$v" = "$version" ] || { echo "sync-rolldown: node_modules/$name says version $v, the pin is $version" >&2; exit 1; }
  echo "rolldown-npm: $name $version"
done <<< "$lines"
echo "rolldown-npm: host $host, third_party/rolldown-npm"
