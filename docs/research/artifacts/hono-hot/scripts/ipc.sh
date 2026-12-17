#!/usr/bin/env bash
# Scratch (never merged), sourced by hhc-job.sh (task ipc.ROUNDS): instructions, cycles and us per call IN PROCESS on cpu 2,
# for the B0 loop (b0 native) and the server path (lad serve .take): the difference of 2 run lengths.
ps1() { # label n cmd...
  local l=$1 n=$2; shift 2
  taskset -c 2 perf stat -x, -o "$O/ipc.p" -e instructions:u,cycles:u,instructions:k,cycles:k,task-clock "$@" > /dev/null 2>&1
  echo "IPC $VAR $l $n $(awk -F, '$3 ~ /instructions|cycles|task-clock/ {printf "%s=%s ", $3, $1}' "$O/ipc.p")"
}
ipc_all() {
  local r c a b s
  for r in $(seq 1 "$1"); do for c in HR1 HR2 HR3 HR4 HR5; do
    a=20000; b=120000; [ $c = HR5 ] && { a=5000; b=30000; }
    s=take
    for n in $a $b; do ps1 "lad.$c" $n "$E" "$K/hhr/lad.mjs" serve "$c.$s" $n; ps1 "b0.$c" $n "$E" "$K/b0.mjs" $c native 0 $n; done
  done; done
}
