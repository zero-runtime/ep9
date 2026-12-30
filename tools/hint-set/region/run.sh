#!/usr/bin/env bash
# The SP-RegionCoverage run (README steps 3 to 7) on the work tree of setup.sh: the facts, the
# finder, the bundles, 3 CPU profiles of each workload in V8's default mode and 3 under --jitless,
# and the hot map. The last lines are the tables for the report (summary.py).
# usage: bash tools/hint-set/region/run.sh <work>     (Linux; node 24.22.1 on PATH; about 5 min)
# It fetches esbuild and the library files of typescript 6.0.3 from npm, each checked by its sha512.
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: bash tools/hint-set/region/run.sh <work>" >&2; exit 2; }
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
work="$(cd "$1" && pwd)"
sr="$work/sr"
hot="$sr/hot"
[ -d "$hot/drivers" ] || { echo "run: no work tree in $work (run setup.sh)" >&2; exit 1; }
[ "$(node --version)" = v24.22.1 ] || { echo "run: node is $(node --version), not v24.22.1" >&2; exit 1; }
unset NODE_ENV NODE_OPTIONS
ROUNDS=3

# fetch NAME VERSION SHA512 DIR: the npm tarball, checked, unpacked into DIR.
fetch() {
  local tgz="$work/${1##*/}-$2.tgz" got
  curl -fsSL --retry 3 -o "$tgz" "https://registry.npmjs.org/$1/-/${1##*/}-$2.tgz"
  got="$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
  [ "$got" = "$3" ] || { echo "run: $1 $2: sha512 is $got, not $3" >&2; exit 1; }
  mkdir -p "$4"
  tar -xzf "$tgz" -C "$4" --strip-components=1
  rm -f "$tgz"
}
case "$(uname -m)" in
  x86_64) fetch @esbuild/linux-x64 0.28.2 '4xTZr1FUmSoQW4XIWmit3tzQrUTZM+N3P0XV8xROKYF50XfI7xeO90+1bZvNwxIufQ9hDQVRJH5YhgPVF8A/HQ==' "$work/esbuild" ;;
  aarch64) fetch @esbuild/linux-arm64 0.28.2 'pW4AC0P3it8c7do9MVM4p51FzHzdM/TZrerurgRcHJ2WTa1VQ1CIq18xncfpBJw4ojkiZZrKW2yIBWBP92j6Ug==' "$work/esbuild" ;;
  *) echo "run: no esbuild pin for $(uname -m)" >&2; exit 1 ;;
esac
fetch typescript 6.0.3 'y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw==' "$work/typescript"

# 3: the facts, with the toolchain of tsrs.
chan="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$work/tsrs/rust-toolchain.toml")"
(cd "$sr/region-facts" && RUSTFLAGS="" cargo "+$chan" build --release)
for g in ts-compiler:typescript vscode-base-editor:vscode hono:hono; do
  "$sr/region-facts/target/release/region_facts" "$root/tools/hint-set/groups/${g%%:*}/tsconfig.json" "$sr/finder/out/${g#*:}.jsonl"
done

# 4: the finder.
python3 -I "$sr/finder/analyze.py" typescript vscode hono > "$work/finder.log"
python3 -I "$hot/analyze_all.py" typescript vscode hono > "$work/allfuncs.log"

# 5: the bundles, each with a linked source map.
bundle() { "$work/esbuild/bin/esbuild" "$1" --bundle --platform=node --sourcemap --log-level=warning "--outfile=$hot/bundles/$2" "${@:3}"; }
bundle "$hot/drivers/hono/fetch.ts" hono-fetch.mjs --format=esm
bundle "$hot/drivers/hono/routers.ts" hono-routers.mjs --format=esm
bundle "$hot/drivers/vscode/diff.ts" vscode-diff.mjs --format=esm
bundle "$root/third_party/hint-typescript/src/tsc/tsc.ts" tsc.cjs --format=cjs --target=es2020
cp "$work"/typescript/lib/lib*.d.ts "$hot/bundles/"

# 6: the profiles. The two modes take turns, so a slow phase of the machine meets both.
mkdir -p "$hot/prof/v8" "$hot/prof/jitless"
profile() { # NAME ROUND INTERVAL-V8 INTERVAL-JITLESS PROGRAM...
  node --cpu-prof --cpu-prof-interval "$3" "--cpu-prof-dir=$hot/prof/v8" "--cpu-prof-name=$1.$2.cpuprofile" "${@:5}"
  node --jitless --cpu-prof --cpu-prof-interval "$4" "--cpu-prof-dir=$hot/prof/jitless" "--cpu-prof-name=$1.$2.cpuprofile" "${@:5}"
}
for ((r = 1; r <= ROUNDS; r++)); do
  profile tsc "$r" 250 1000 "$hot/bundles/tsc.cjs" -p "$root/tools/hint-set/groups/hono/tsconfig.json"
  for w in hono-fetch hono-routers vscode-diff; do profile "$w" "$r" 250 250 "$hot/bundles/$w.mjs" 4000; done
done

# 7: the hot map, of all rounds together and of each round alone (the spread).
mkdir -p "$hot/res/rounds"
cd "$hot"
for w in tsc:typescript hono-fetch:hono hono-routers:hono vscode-diff:vscode; do
  n="${w%%:*}"
  for m in v8 jitless; do
    python3 -I hotmap.py "$n-$m" "${w#*:}" "res/$n.$m.json" "prof/$m/$n".*.cpuprofile > "res/$n.$m.txt"
    for ((r = 1; r <= ROUNDS; r++)); do
      python3 -I hotmap.py "$n-$m-$r" "${w#*:}" "res/rounds/$n.$m.$r.json" "prof/$m/$n.$r.cpuprofile" > /dev/null
    done
  done
done
python3 -I "$root/tools/hint-set/region/summary.py" "$sr"
