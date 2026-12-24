#!/usr/bin/env bash
# Scratch (never merged): user and kernel CPU per request of a server, on real sockets with oha, sourced by hhr-job.sh (task cpu.WARM.SECS).
cpu_one() { # name warm secs route cmd...
  local name=$1 warm=$2 secs=$3 route=$4 pid port a b n; shift 4
  port=$((4200 + RANDOM % 1500))
  NODE_ENV=production taskset -c 2 "$@" $port > "$O/cpu.out" 2>&1 &
  pid=$!; sleep 1.5
  local m=(); [ "$route" = HR4 ] && m=(-m POST -d '{"name":"ada"}' -T application/json)
  local p; p=$(node -e 'import(process.argv[1]).then(m=>{const c=m.CASES[process.argv[2]];console.log(c.path)})' "$K/cases.mjs" "$route")
  if [ "$route" = HR4 ]; then m=(-m POST -d "$(node -e 'import(process.argv[1]).then(m=>process.stdout.write(m.CASES.HR4.body))' "$K/cases.mjs")" -T application/json); fi
  taskset -c 8-15 "$K/.bin/oha" --no-tui --output-format json -c 100 -z "${warm}s" -w "${m[@]}" "http://localhost:$port$p" > /dev/null 2>&1
  a=$(awk '{print $14, $15}' /proc/$pid/stat)
  if command -v perf > /dev/null 2>&1; then (perf stat -x, -e instructions:u,instructions:k,cycles:u,cycles:k,context-switches,cpu-migrations -p $pid -- sleep $((secs - 1)) 2> "$O/cpu.perf"; true) & fi
  taskset -c 8-15 "$K/.bin/oha" --no-tui --output-format json -c 100 -z "${secs}s" -w "${m[@]}" "http://localhost:$port$p" > "$O/cpu.json" 2>&1
  b=$(awk '{print $14, $15}' /proc/$pid/stat)
  n=$(node -e 'const s=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8"));let t=0;for(const v of Object.values(s.statusCodeDistribution))t+=v;console.log(t, s.summary.requestsPerSec.toFixed(0), Object.keys(s.statusCodeDistribution).join("/"))' "$O/cpu.json")
  echo "CPU $VAR $name $route $(echo "$a $b $n" | awk '{printf "user_us=%.2f sys_us=%.2f n=%d rps=%d status=%s", ($3-$1)*10000/$5, ($4-$2)*10000/$5, $5, $6, $7}') $(tr '\n' ' ' < "$O/cpu.perf" 2> /dev/null | cut -c1-420)"
  kill -TERM $pid; wait $pid 2> /dev/null
}
