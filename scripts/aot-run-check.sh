#!/usr/bin/env bash
# ep9 code (R40 W3-3, AOT-RUN): the hono bench app, built by Rolldown with tools/rolldown-plugin-ep9,
# runs on "ep9 run --unit-dir" from its bytecode units with no compile, and answers as node does. Then
# the instructions (Ir) of a start with the units and without: counts under cachegrind, no time is
# taken and no bar is read. A VM job script; after the syncs of the 3 forks it needs
# "bash scripts/sync-rolldown.sh" and "bash scripts/sync-http-bench.sh npm".
#
#   bash scripts/aot-run-check.sh [--no-count]
#
#   build   ep9 and ep9c (release) of this tree: one commit, so one engine build id
#   check   tools/bench/http/aot-check.mjs: the 2 chunks, then 26 requests on 7 servers
#           print AOT-RUN <server>: <n> of 26 answers equal; compiles <n>; ...; units <...>; warnings <n>
#   count   (Linux with valgrind) "ep9 run" of the built app under cachegrind --cache-sim=no, 3 runs
#           each, User space only: from the start to the listen line, and to the first answer of HR1
#           print AOT-RUN count <listen|first> <text|units> <median, kIr> (spread <max - min, kIr>)
#           print AOT-RUN sha256 <text|units> <kIr> <function>: the SHA-256 code that ran. valgrind
#           can hide the SHA instructions of the CPU: the share is then bigger than on the hardware
#   last    AOT-RUN DONE rc=<n>   (0 all right; 1 a failed part; 2 refused)
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
kit=$root/tools/bench/http
D=$root/target/aot-run
RC=0
done_rc() { echo "AOT-RUN DONE rc=$1"; exit "$1"; }
refuse() { echo "REFUSED: $*"; done_rc 2; }
fail() { echo "FAILED: $*"; RC=1; }

COUNT=1
case "$#:${1:-}" in 0:) ;; 1:--no-count) COUNT=0 ;; *) refuse "usage: bash scripts/aot-run-check.sh [--no-count]" ;; esac
for t in node cargo git curl; do command -v "$t" > /dev/null || refuse "missing tool: $t"; done
[ -d "$kit/node_modules/hono" ] || refuse "no tools/bench/http/node_modules/hono (run bash scripts/sync-http-bench.sh npm first)"
bash "$root/scripts/sync-rolldown.sh" --check || refuse "no Rolldown (run bash scripts/sync-rolldown.sh first)"
if [ "$COUNT" = 1 ]; then
  [ "$(uname -s)" = Linux ] && command -v valgrind > /dev/null || refuse "the count part needs Linux with valgrind (or --no-count)"
fi
for v in $(compgen -e); do
  case "$v" in RUSTFLAGS | CARGO_ENCODED_RUSTFLAGS | CARGO_TARGET_* | CARGO_PROFILE_* | EP9* | NODE_OPTIONS | PORT) unset "$v" ;; esac
done
export LC_ALL=C CARGO_TERM_COLOR=never
W=$D/work
rm -rf "$D"
mkdir -p "$W"
echo "AOT-RUN: head $(git -C "$root" rev-parse HEAD), $(uname -sm), node $(node --version)"

build() { # name, cargo arguments
  local name=$1; shift
  if ! cargo build --release --locked --target-dir "$root/target" "$@" > "$W/build-$name.log" 2>&1; then
    tail -n 40 "$W/build-$name.log"; refuse "the build of $name failed"
  fi
  echo "  $name: built, $(wc -c < "$root/target/release/$name" | tr -d ' ') bytes"
}
build ep9 --manifest-path "$root/Cargo.toml" -p ep9_cli
build ep9c --manifest-path "$root/crates/ep9c/Cargo.toml"
EP9=$root/target/release/ep9
dist=$D/dist

EP9C=$root/target/release/ep9c EP9_ROLLDOWN=$root/third_party/rolldown-npm \
  timeout 300 node "$kit/aot-check.mjs" build "$dist" || refuse "the Rolldown build failed"
(cd "$dist" && find . -name '*.js' -o -name '*.ep9u' | sort | xargs wc -c)
timeout 900 node "$kit/aot-check.mjs" check "$EP9" "$dist" "$W/check" || fail "the check (above)"
[ "$COUNT" = 1 ] || done_rc "$RC"

# ---- the count part ----
echo "AOT-RUN count: $(valgrind --version), $(uname -m)"
count() { # listen|first text|units i -> $W/<...>.ir and .cg
  local f="$W/$1-$2-$3" pid port="" _ units=()
  [ "$2" = units ] && units=(--unit-dir "$dist/.ep9u")
  PORT=0 timeout -k 10 900 valgrind --tool=cachegrind --cache-sim=no --cachegrind-out-file="$f.cg" --log-file="$f.log" \
    "$EP9" run ${units[@]+"${units[@]}"} "$dist/app.js" > "$f.out" 2> "$f.err" &
  pid=$!
  for _ in $(seq 1 3000); do
    port=$(sed -n 's|^ep9rt: listening on http://127.0.0.1:||p' "$f.err"); [ -n "$port" ] && break
    kill -0 "$pid" 2> /dev/null || break
    sleep 0.1
  done
  if [ -n "$port" ] && [ "$1" = first ]; then
    curl -sS --max-time 300 "http://127.0.0.1:$port/" > "$f.body" 2>> "$f.out"
    [ "$(cat "$f.body")" = Hi ] || port=""
  fi
  # The server waits for the next request: it runs nothing more before the signal.
  sleep 1
  kill -TERM "$pid" 2> /dev/null
  wait "$pid"
  [ -n "$port" ] && sed -n 's/^.*I *refs: *//p' "$f.log" | tr -d ', ' > "$f.ir"
}
JOBS=$(getconf _NPROCESSORS_ONLN)
for at in listen first; do for s in text units; do for i in 1 2 3; do
  while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.2; done
  count "$at" "$s" "$i" &
done; done; done
wait
for at in listen first; do
  med=()
  for s in text units; do
    irs=$(cat "$W/$at-$s"-[123].ir 2> /dev/null | sort -n)
    if [ "$(grep -c '^[0-9][0-9]*$' <<< "$irs")" != 3 ]; then
      fail "count $at $s: no 3 counts"; tail -n 5 "$W/$at-$s"-[123].{err,out,log}; continue
    fi
    med+=("$(sed -n 2p <<< "$irs")")
    awk -v at="$at" -v s="$s" '{ v[NR] = $1 } END { printf "AOT-RUN count %s %s %.0f kIr (spread %.0f kIr)\n", at, s, v[2] / 1000, (v[3] - v[1]) / 1000 }' <<< "$irs"
  done
  [ "${#med[@]}" != 2 ] || awk -v at="$at" -v a="${med[0]}" -v b="${med[1]}" 'BEGIN { printf "AOT-RUN count %s: units - text = %.0f kIr (%.1f %%)\n", at, (b - a) / 1000, 100 * (b - a) / a }'
done
for s in text units; do
  awk -v s="$s" '/^fn=/ { f = substr($0, 4); next } /^[0-9]/ && f ~ /sha256/ { n[f] += $2 }
    END { for (k in n) if (n[k] > 100000) printf "AOT-RUN sha256 %s %.0f kIr %s\n", s, n[k] / 1000, k }' "$W/listen-$s-1.cg" 2> /dev/null | sort -k4nr
done
done_rc "$RC"
