#!/usr/bin/env bash
# The profile step: every program of $ROWS, one realm file per program.
set -u
J="$PWD/third_party/bench-jetstream"; H="$PWD/tools/bench/jetstream/ep9-host.mjs"; X="$PWD/target/release/ep9"; N=$(which node); mkdir -p out keep
cat /sys/kernel/mm/transparent_hugepage/enabled > out/thp.txt; lscpu > out/cpu.txt
now(){ date +%s%N; }
for r in $ROWS; do
  mkdir -p "keep/$r"
  (cd "$J" && node "$H" --ep9 "$X" --keep "$OLDPWD/keep/$r" "$J" "--test=$r" --dump-json-results 2>&1 | cut -c1-300 | tail -3) > "out/$r.host.txt"
  f=$(ls keep/$r/realm-*.js 2>/dev/null | tail -1); [ -n "$f" ] || { echo "no realm for $r"; continue; }
  if [ "$(uname -m)" = aarch64 ]; then
    perf stat -o "out/$r.stat.txt" -e instructions,cycles,branches,branch-misses,L1-dcache-load-misses,LLC-load-misses,stalled-cycles-frontend,stalled-cycles-backend,page-faults,task-clock -- "$X" "$f" > /dev/null 2>&1
    (cd "$J" && perf stat -o "$OLDPWD/out/$r.node.stat.txt" -e instructions,cycles,branches,branch-misses,L1-dcache-load-misses,LLC-load-misses,stalled-cycles-frontend,stalled-cycles-backend,page-faults,task-clock -- "$N" --jitless "$OLDPWD/tools/bench/jetstream/node-host.mjs" "$J" "--test=$r" > /dev/null 2>&1)
    E=cycles
  else
    perf stat -o "out/$r.stat.txt" -e page-faults,context-switches,task-clock -- "$X" "$f" > /dev/null 2>&1; E=cpu-clock
  fi
  perf record -q -e $E -F 2999 -o p.data -- "$X" "$f" > /dev/null 2>&1
  perf report -i p.data --stdio --sort symbol --percent-limit 0.2 2>/dev/null | grep -v '^#' | grep -v '^$' > "out/$r.sym.txt"
  perf script -i p.data -F ip,sym,symoff 2>/dev/null | awk '{print $2}' | sort | uniq -c | sort -rn | head -4000 > "out/$r.ip.txt"
  rm -f p.data
done
echo "== huge pages: time of the process in ms, mode by mode, 5 rounds" > out/thp-times.txt
for i in 1 2 3 4 5; do for m in madvise always; do
  echo $m | sudo tee /sys/kernel/mm/transparent_hugepage/enabled > /dev/null
  for r in $ROWS; do f=$(ls keep/$r/realm-*.js 2>/dev/null | tail -1); [ -n "$f" ] || continue; a=$(now); "$X" "$f" > /dev/null 2>&1; b=$(now); echo "$i $m $r $(( (b-a)/1000000 ))" >> out/thp-times.txt; done
done; done
cp "$X" out/ep9; ls out | head -80
