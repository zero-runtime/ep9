#!/usr/bin/env bash
# Scratch (never merged), sourced by hhn-job.sh (task pmu): why an instruction costs more in the server than in process.
# Neoverse N2 raw events: r01 L1I refill, r02 L1I TLB refill, r03 L1D refill, r05 L1D TLB refill, r10 branch miss, r17 L2D refill,
# r23 stall frontend, r24 stall backend. One group at a time, so the counters are not shared.
G1="instructions:%,cycles:%,r01:%,r03:%,r17:%,r10:%"
G2="instructions:%,cycles:%,r23:%,r24:%,r02:%,r05:%"
pmu_line() { awk -F, '$3 != "" {printf "%s=%s(%s) ", $3, $1, $5}' "$O/pmu.p"; }
pmu_in() { # route calls
  local g; for g in "$G1" "$G2"; do
    taskset -c 2 perf stat -x, -D 1000 -o "$O/pmu.p" -e "${g//%/u}" "$E" "$K/hhn/lad.mjs" serve "$1.take" "$2" > /dev/null 2>&1
    echo "PMU $VAR in $1 1 u $(pmu_line)"; done
}
pmu_srv() { # name route conns cmd...
  local name=$1 route=$2 conns=$3 port pid p g m=() x oh; shift 3
  port=$((4200 + RANDOM % 1500))
  NODE_ENV=production taskset -c 2 "$@" $port > "$O/pmu.out" 2>&1 & pid=$!; sleep 1.5
  p=$(node -e 'import(process.argv[1]).then(m=>console.log(m.CASES[process.argv[2]].path))' "$K/cases.mjs" "$route")
  if [ "$route" = HR4 ]; then m=(-m POST -d "$(node -e 'import(process.argv[1]).then(m=>process.stdout.write(m.CASES.HR4.body))' "$K/cases.mjs")" -T application/json); fi
  taskset -c 8-15 "$K/.bin/oha" --no-tui -c "$conns" -z 18s -w "${m[@]}" "http://localhost:$port$p" > "$O/pmu.oha" 2>&1 & oh=$!
  sleep 6
  for x in u k; do for g in "$G1" "$G2"; do
    perf stat -x, -o "$O/pmu.p" -e "${g//%/$x}" -p $pid -- sleep 2 > /dev/null 2>&1
    echo "PMU $VAR $name $route $conns $x $(pmu_line)"; done; done
  wait $oh; echo "PMUR $VAR $name $route $conns $(sed -n 's/^ *Requests\/sec: *//p' "$O/pmu.oha")"
  kill -TERM $pid; wait $pid 2> /dev/null
}
pmu_all() {
  local c n
  cargo build --manifest-path "$K/hello/Cargo.toml" --locked --release --target-dir "$root/target/hhn-hello" > "$O/hello.log" 2>&1 || tail -5 "$O/hello.log"
  uptime
  for c in HR1 HR2 HR3 HR4 HR5; do case $c in HR1) n=900000 ;; HR2) n=500000 ;; HR3) n=400000 ;; HR4) n=300000 ;; *) n=90000 ;; esac; pmu_in $c $n; done
  for n in 100 8; do
    pmu_srv hello HR1 $n "$root/target/hhn-hello/release/ep9-http-hello"
    for c in HR1 HR2 HR3 HR4 HR5; do pmu_srv ep9 $c $n "$E" "$K/serve-ep9.mjs"; done
  done
  pmu_srv node HR1 100 "$NODE" "$K/serve-node.mjs"; uptime
}
