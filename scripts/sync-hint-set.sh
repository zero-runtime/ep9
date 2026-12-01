#!/usr/bin/env bash
# Syncs the HINT-SET sources to their pins (expectations/hint-set.txt; H37 A1h items 4 and 5):
#   hint-typescript  microsoft/TypeScript (src/compiler)                  third_party/hint-typescript
#   hint-vscode      microsoft/vscode (src/vs/base/common, editor/common) third_party/hint-vscode
#   hint-hono        honojs/hono (src)                                    third_party/hint-hono
# and the npm type packages of tools/hint-set/groups/<group>/types.txt to
# third_party/hint-types/<group>/node_modules/<name> (each tarball checked by its sha512 first).
# usage: bash scripts/sync-hint-set.sh
# A second run with the same pins does nothing. Needs git, curl, tar and openssl.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
. "$root/scripts/sync-lib.sh"
. "$root/scripts/hint-set-lib.sh"
sync_dep hint-typescript https://github.com/microsoft/TypeScript.git
sync_dep hint-vscode https://github.com/microsoft/vscode.git
sync_dep hint-hono https://github.com/honojs/hono.git

# The type packages. The stamp of a group is the hash of its types.txt and of the extracted files
# (types_stamp, scripts/hint-set-lib.sh): a changed pin or a changed file syncs again.
for types in "$root"/tools/hint-set/groups/*/types.txt; do
  group="$(basename "$(dirname "$types")")"
  dest="$root/third_party/hint-types/$group"
  have="$(types_stamp "$types" "$dest" || true)"
  [ -n "$have" ] && [ "$(cat "$dest/.ep9-stamp" 2>/dev/null || true)" = "$have" ] && continue
  rm -rf "$dest"
  mkdir -p "$dest/node_modules"
  while read -r name version integrity; do
    case "$name" in '' | '#'*) continue ;; esac
    base="${name##*/}"
    url="https://registry.npmjs.org/$name/-/$base-$version.tgz"
    tgz="$dest/$base-$version.tgz"
    curl -fsSL --retry 3 -o "$tgz" "$url"
    got="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
    if [ "$got" != "$integrity" ]; then
      echo "sync-hint-set: $name $version: sha512 is $got, the pin is $integrity" >&2
      exit 1
    fi
    mkdir -p "$dest/node_modules/$name"
    tar -xzf "$tgz" -C "$dest/node_modules/$name" --strip-components=1
    rm -f "$tgz"
  done < "$types"
  types_stamp "$types" "$dest" > "$dest/.ep9-stamp"
done

for n in hint-typescript hint-vscode hint-hono; do
  echo "$n: $(tr -d '[:space:]' < "$root/third_party/$n.commit") in $root/third_party/$n"
done
for d in "$root"/third_party/hint-types/*/; do
  echo "hint-types/$(basename "$d"): $(cd "$d/node_modules" && find . -maxdepth 3 -name package.json | sort | tr '\n' ' ')"
done
