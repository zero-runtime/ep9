#!/usr/bin/env bash
# Installs the pinned inputs of the HTTP bench kit tools/bench/http (R40 W4-0, W4-1):
#   npm  hono and @hono/node-server, the 2 lines of third_party/npm-pins.txt: each tarball from
#        registry.npmjs.org, checked by its sha512, unpacked to tools/bench/http/node_modules/<name>
#   oha  the oha release binary of tools/bench/http/pins.txt for this platform, checked by its
#        sha256, installed as tools/bench/http/.bin/oha; `oha --version` must print the pin
# usage: bash scripts/sync-http-bench.sh [npm|oha|all]      (default all)
# Both dirs are git-ignored. Each has a .ep9-stamp; a second run with the same pins does nothing.
# The npm lines are the lock: hono has no dependencies and @hono/node-server has only the peer
# hono, so the run refuses an unpacked package.json with another version or a `dependencies` name
# that has no pin line here.
# Network: registry.npmjs.org (npm) and github.com (oha), only in this script. Needs curl, tar,
# openssl and node.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
kit="$root/tools/bench/http"
pins="$root/third_party/npm-pins.txt"
toml="$kit/pins.txt"
NPM_NAMES="hono @hono/node-server"
what="${1:-all}"
case "$what" in npm | oha | all) ;; *) echo "usage: bash scripts/sync-http-bench.sh [npm|oha|all]" >&2; exit 2 ;; esac
die() { echo "sync-http-bench: $*" >&2; exit 1; }
sha256() { if command -v sha256sum > /dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi | cut -d' ' -f1; }
fetch() { curl -fsSL --retry 3 --connect-timeout 30 --max-time 300 -o "$2" "$1"; } # fetch <url> <file>

# The closure check: node <dir> <lines>; each line "<name> <version> <integrity>".
CLOSURE_JS='
const fs = require("node:fs"), path = require("node:path");
const [dir, text] = process.argv.slice(1);
const pinned = new Map(text.trim().split("\n").map((l) => l.split(" ").slice(0, 2)));
for (const [name, version] of pinned) {
  const pj = JSON.parse(fs.readFileSync(path.join(dir, name, "package.json"), "utf8"));
  if (pj.name !== name || pj.version !== version) throw new Error(`${name}: its package.json says ${pj.name} ${pj.version}`);
  for (const d of Object.keys(pj.dependencies ?? {})) if (!pinned.has(d)) throw new Error(`${name} needs ${d}, which has no pin`);
}'

sync_npm() {
  local lines="" l name version integrity base tgz got dest stamp
  for name in $NPM_NAMES; do
    l="$(awk -v n="$name" '$1 == n { print; c++ } END { exit c == 1 ? 0 : 1 }' "$pins")" \
      || die "$pins must hold exactly one line for $name"
    lines="$lines$l"$'\n'
  done
  dest="$kit/node_modules"
  stamp="$(printf '%s' "$lines" | sha256)"
  if [ "$(cat "$dest/.ep9-stamp" 2> /dev/null || true)" != "$stamp" ]; then
    rm -rf "$dest"
    mkdir -p "$dest"
    while read -r name version integrity; do
      [ -n "$name" ] || continue
      base="${name##*/}"
      tgz="$dest/$base-$version.tgz"
      fetch "https://registry.npmjs.org/$name/-/$base-$version.tgz" "$tgz"
      got="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
      [ "$got" = "$integrity" ] || die "$name $version: sha512 is $got, the pin is $integrity"
      mkdir -p "$dest/$name"
      tar -xzf "$tgz" -C "$dest/$name" --strip-components=1
      rm -f "$tgz"
    done <<< "$lines"
    node -e "$CLOSURE_JS" "$dest" "$lines" || die "the closure check of $dest failed (above)"
    echo "$stamp" > "$dest/.ep9-stamp"
  fi
  while read -r name version integrity; do
    if [ -n "$name" ]; then echo "npm: $name $version ($integrity) in tools/bench/http/node_modules/$name"; fi
  done <<< "$lines"
}

# pin <section> <key>: the string value of `key = "value"` in [section] of pins.txt; empty if absent.
pin() {
  awk -v s="[$1]" -v k="$2" '
    /^\[/ { in_s = ($0 == s); next }
    in_s && $1 == k && $2 == "=" { v = $0; sub(/^[^"]*"/, "", v); sub(/".*$/, "", v); print v; exit }
  ' "$toml"
}
need() { local v; v="$(pin "$1" "$2")"; [ -n "$v" ] || die "no $2 in [$1] of $toml"; echo "$v"; }

sync_oha() {
  local plat version base asset want dir bin got v
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) plat=darwin_arm64 ;;
    Linux-x86_64) plat=linux_x64 ;;
    Linux-aarch64 | Linux-arm64) plat=linux_arm64 ;;
    *) die "no oha pin for $(uname -s)-$(uname -m)" ;;
  esac
  version="$(need oha version)"
  base="$(need oha base_url)"
  asset="$(need oha "asset_$plat")"
  want="$(need oha "sha256_$plat")"
  dir="$kit/.bin"
  bin="$dir/oha"
  if [ "$(cat "$dir/.ep9-stamp" 2> /dev/null || true)" != "$version $want" ] || [ ! -x "$bin" ] || [ "$(sha256 "$bin")" != "$want" ]; then
    rm -rf "$dir"
    mkdir -p "$dir"
    fetch "$base$asset" "$bin.tmp"
    got="$(sha256 "$bin.tmp")"
    [ "$got" = "$want" ] || die "oha $asset: sha256 is $got, the pin is $want"
    chmod 755 "$bin.tmp"
    mv "$bin.tmp" "$bin"
    echo "$version $want" > "$dir/.ep9-stamp"
  fi
  v="$("$bin" --version 2>&1 | head -1)"
  [ "$v" = "oha $version" ] || die "$bin --version printed '$v', want 'oha $version'"
  echo "oha: $v ($asset, sha256 $want) in tools/bench/http/.bin/oha"
}

case "$what" in
  npm) sync_npm ;;
  oha) sync_oha ;;
  all) sync_npm; sync_oha ;;
esac
