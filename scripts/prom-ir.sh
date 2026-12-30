#!/usr/bin/env bash
# ep9 code (route L1-B, the promise set of R40 W1-12): instructions, bytes and cells of promise and
# async code in T0. Counts only: no time is read. A VM job script.
#
#   bash scripts/prom-ir.sh <label> [--top N] [--no-node] [--no-hr] [--no-doxbee]
#
#   needs   Linux, valgrind, node; target/release/ep9 (cargo build --release -p ep9_cli) and
#           target/release/ep9rt (cargo build --manifest-path crates/ep9_rt/Cargo.toml --target-dir
#           target --release --bin ep9rt); third_party/bench-jetstream (scripts/sync-bench.sh) for
#           doxbee; hono in tools/bench/http/node_modules (scripts/sync-http-bench.sh npm) for HR
#   units   each operation of scripts/prom-ir/unit.mjs under callgrind, n and 2n times, on ep9rt and
#           on node --jitless --single-threaded; per call = the difference / n (the loop is in it)
#   bytes   the same operation on ep9 --gc-stats, n and 2n: allocated bytes and freed cells per call
#   doxbee  doxbee-promise and doxbee-async: tools/bench/jetstream/ep9-host.mjs --keep writes the
#           script of the realm for k and 2k iterations; callgrind and --gc-stats of ep9 on it, per
#           iteration
#   hr      HR1 to HR5 of tools/bench/http/b0.mjs (one hono request in the process) on ep9rt, under
#           callgrind, with c and 2c calls: per request
#   env     EP9_HASH_SEED=1 and EP9_GC_HELPERS=0: the same count at each run
#   print   PROM <label> <row> ir=<n> node=<n|-> bytes=<n|-> cells=<n|->     one line per row
#           TOP <label> <row> <ir> <share> <function>                        the N top functions
#   fail    a run that fails prints FAILED, its failure lines and the tail of its log
#   last    PROM-IR DONE rc=<n>      (0 all rows; 1 a row failed; 2 refused)
set -uo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
finish() { echo "PROM-IR DONE rc=$1"; exit "$1"; }
refuse() { echo "REFUSED: $*"; finish 2; }
[ $# -ge 1 ] || refuse "usage: bash scripts/prom-ir.sh <label> [--top N] [--no-node] [--no-hr] [--no-doxbee]"
label=$1
shift
top=0 with_node=1 with_hr=1 with_doxbee=1
while [ $# -gt 0 ]; do
  case "$1" in
    --top) [ $# -ge 2 ] || refuse "--top needs a value"; top=$2; shift ;;
    --no-node) with_node=0 ;;
    --no-hr) with_hr=0 ;;
    --no-doxbee) with_doxbee=0 ;;
    *) refuse "unknown argument $1" ;;
  esac
  shift
done
case "$label$top" in *[!A-Za-z0-9._-]*) refuse "label and --top: letters, digits, . _ - only" ;; esac
case "$top" in '' | *[!0-9]*) refuse "--top wants a whole number, got $top" ;; esac
[ "$(uname -s)" = Linux ] || refuse "valgrind runs on the Linux VMs"
for t in valgrind node; do command -v "$t" > /dev/null || refuse "missing tool: $t"; done
ep9=$root/target/release/ep9 ep9rt=$root/target/release/ep9rt node=$(command -v node)
for b in "$ep9" "$ep9rt"; do [ -x "$b" ] || refuse "no binary $b"; done
# T0 by name: the default tier of ep9 can change (ep9rt has no T1). An older ep9 refuses the flag.
t0=(--tier=interpreter)
"$ep9" "${t0[@]}" --version > /dev/null 2>&1 || t0=()
jetstream=$root/third_party/bench-jetstream http=$root/tools/bench/http
[ "$with_doxbee" = 0 ] || [ -f "$jetstream/cli.js" ] || refuse "no $jetstream (bash scripts/sync-bench.sh bench-jetstream)"
[ "$with_hr" = 0 ] || [ -d "$http/node_modules/hono" ] || refuse "no hono (bash scripts/sync-http-bench.sh npm)"

tools=$root/scripts/prom-ir unit=$root/scripts/prom-ir/unit.mjs
out=$root/target/prom-ir/$label
rm -rf "$out"
mkdir -p "$out"
export LC_ALL=C EP9_HASH_SEED=1 EP9_GC_HELPERS=0
jobs_max=${CARGO_BUILD_JOBS:-4}
unit_n=50000 all_n=5000 hr_n=2000 doxbee_k=5
echo "PROM-IR: $label, head $(git -C "$root" rev-parse HEAD 2> /dev/null || echo unknown), $(uname -m), $(valgrind --version), node $(node --version)"
echo "  ep9 $(sha256sum "$ep9" | cut -c1-16), ep9rt $(sha256sum "$ep9rt" | cut -c1-16); n $unit_n (all10 $all_n), HR $hr_n calls, doxbee $doxbee_k iterations"

slot() { while [ "$(jobs -rp | wc -l)" -ge "$jobs_max" ]; do sleep 0.2; done; }
# run <name> <command...>: its output in <name>.out and .err, its exit status in <name>.rc.
run() {
  local f=$out/$1
  shift
  timeout -k 10 2400 "$@" > "$f.out" 2> "$f.err" < /dev/null
  echo $? > "$f.rc"
}
cg() { # cg <name> <command...>: run under callgrind, the counts in <name>.cg
  local name=$1
  shift
  run "$name" valgrind --tool=callgrind --callgrind-out-file="$out/$name.cg" --compress-strings=yes --compress-pos=yes "$@"
}
count_of() { if [ "$1" = all10 ]; then echo $all_n; else echo $unit_n; fi; }

ops=$(node "$unit" list)
[ -n "$ops" ] || refuse "unit.mjs lists no operation"
for op in $ops; do
  n=$(count_of "$op")
  for k in 1 2; do
    m=$((k * n))
    { echo "globalThis.PROM_ARGS = [\"$op\", $m];"; cat "$unit"; } > "$out/$op-$k.mjs"
    slot; cg "ep9-$op-$k" "$ep9rt" "$unit" "$op" "$m" &
    slot; run "bytes-$op-$k" "$ep9" ${t0[@]+"${t0[@]}"} --module --gc-stats "$out/$op-$k.mjs" &
    [ "$with_node" = 0 ] || { slot; cg "node-$op-$k" "$node" --jitless --single-threaded "$unit" "$op" "$m" & }
  done
done
doxbee=""
if [ "$with_doxbee" = 1 ]; then
  doxbee="doxbee-promise doxbee-async"
  for d in $doxbee; do
    for k in 1 2; do
      i=$((k * doxbee_k))
      mkdir -p "$out/$d-$k"
      slot
      {
        run "host-$d-$k" node "$root/tools/bench/jetstream/ep9-host.mjs" --ep9 "$ep9" --keep "$out/$d-$k" "$jetstream" "--test=$d" "--iteration-count=$i"
        cg "ep9-$d-$k" "$ep9" ${t0[@]+"${t0[@]}"} "$out/$d-$k/realm-1.js"
        run "bytes-$d-$k" "$ep9" ${t0[@]+"${t0[@]}"} --gc-stats "$out/$d-$k/realm-1.js"
      } &
    done
  done
fi
hr=""
if [ "$with_hr" = 1 ]; then
  hr="HR1 HR2 HR3 HR4 HR5"
  for c in $hr; do for k in 1 2; do slot; cg "ep9-$c-$k" "$ep9rt" "$http/b0.mjs" "$c" native 0 $((k * hr_n)) & done; done
fi
wait

rc=0
failed() { # failed <run name> <why>
  rc=1
  echo "FAILED: $1: $2 (exit $(cat "$out/$1.rc" 2> /dev/null || echo none))"
  grep -hE 'FAILED|panicked|assert|Uncaught|Error' "$out/$1.err" "$out/$1.out" 2> /dev/null | head -20
  tail -40 "$out/$1.err" 2> /dev/null
}
# ok <run name> <text>: the run ended with 0 and its output has the text.
ok() {
  [ "$(cat "$out/$1.rc" 2> /dev/null)" = 0 ] && cat "$out/$1.out" "$out/$1.err" | grep -qF -- "$2" && return 0
  failed "$1" "no good end (want: $2)"
  return 1
}
both() { ok "$1-1" "$2" && ok "$1-2" "$3"; }
stat_of() { sed -n "s/^ep9: gc .*$2=\([0-9]*\).*/\1/p" "$out/$1.err" | tail -1; } # stat_of <run> <field>
per() { awk -v a="$(stat_of "$1-1" "$2")" -v b="$(stat_of "$1-2" "$2")" -v n="$3" 'BEGIN { if (a == "" || b == "") print "-"; else printf "%.1f\n", (b - a) / n }'; }
row() { # row <name> <units of a difference> <node=...> <bytes run or ->
  local ir bytes=- cells=-
  node "$tools/delta.mjs" top "$label" "$1" "$2" "$out/ep9-$1-1.cg" "$out/ep9-$1-2.cg" "$top" > "$out/$1.top" 2> "$out/$1.top.err" || { rc=1; echo "FAILED: delta of $1"; cat "$out/$1.top.err"; return; }
  ir=$(head -1 "$out/$1.top")
  if [ "$4" != - ]; then bytes=$(per "$4" allocated_bytes "$2"); cells=$(per "$4" freed_cells "$2"); fi
  echo "PROM $label $1 $ir node=$3 bytes=$bytes cells=$cells"
}
for op in $ops; do
  n=$(count_of "$op")
  both "ep9-$op" "unit $op $n ok" "unit $op $((2 * n)) ok" && both "bytes-$op" "unit $op $n ok" "unit $op $((2 * n)) ok" || continue
  nd=-
  if [ "$with_node" = 1 ]; then
    both "node-$op" "unit $op $n ok" "unit $op $((2 * n)) ok" || continue
    nd=$(node "$tools/delta.mjs" total "$n" "$out/node-$op-1.cg" "$out/node-$op-2.cg")
    nd=${nd#ir=}
  fi
  row "$op" "$n" "$nd" "bytes-$op"
done
# "resolve": the marker line of ep9-host.mjs with the iteration times.
for d in $doxbee; do
  both "ep9-$d" '"resolve":[' '"resolve":[' && both "bytes-$d" '"resolve":[' '"resolve":[' || continue
  row "$d" "$doxbee_k" - "bytes-$d"
done
for c in $hr; do both "ep9-$c" "bad=0" "bad=0" && row "$c" "$hr_n" - -; done
if [ "$top" != 0 ]; then for r in $ops $doxbee $hr; do sed 1d "$out/$r.top" 2> /dev/null; done; fi
finish $rc
