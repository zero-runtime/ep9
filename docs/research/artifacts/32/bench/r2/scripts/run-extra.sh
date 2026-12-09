#!/bin/bash
# Extra runs: bun isolation source cache on/off, bun RSS vs file count, vitest phase sums (5 runs each).
set -u
V=${V:?set V to the r2/v project folder}
OUT=${OUT:?set OUT to the results folder}
cd "$V"
export PHASE_OUT=/dev/null
echo "=== extra start load: $(uptime | sed 's/.*averages: //')"
# 0) bare runtime start
hyperfine -N --warmup 2 --runs 10 --export-json "$OUT/x-start.json" --style none -n "node -e 0" "node -e 0" -n "bun -e 0" "bun -e 0" >/dev/null 2>&1
# 1) bun --isolate with and without the per-VM SourceProvider cache
hyperfine -N --warmup 1 --runs 5 --export-json "$OUT/x-cache.json" --style none \
  -n "bun --isolate (cache on) t-imp" "bun test --isolate ./t-imp" \
  -n "bun --isolate (cache off) t-imp" "env BUN_FEATURE_FLAG_DISABLE_ISOLATION_SOURCE_CACHE=1 bun test --isolate ./t-imp" \
  -n "bun default (cache off env) t-imp" "env BUN_FEATURE_FLAG_DISABLE_ISOLATION_SOURCE_CACHE=1 bun test ./t-imp" >/dev/null 2>&1
# 2) bun peak RSS vs file count (single process, so ru_maxrss is the whole run)
F25=$(ls t-imp/*.test.ts | head -25 | sed 's|^|./|' | tr '\n' ' ')
F50=$(ls t-imp/*.test.ts | head -50 | sed 's|^|./|' | tr '\n' ' ')
hyperfine -N --warmup 1 --runs 5 --export-json "$OUT/x-rss.json" --style none \
  -n "bun default 25" "bun test $F25" -n "bun default 50" "bun test $F50" -n "bun default 100" "bun test ./t-imp" \
  -n "bun --isolate 25" "bun test --isolate $F25" -n "bun --isolate 50" "bun test --isolate $F50" -n "bun --isolate 100" "bun test --isolate ./t-imp" >/dev/null 2>&1
# 3) vitest phase sums, 5 runs per mode, t-full and t-imp
for var in t-imp t-full; do
  for mode in "forks4w:--maxWorkers=4" "forks4w-noiso:--maxWorkers=4 --no-isolate" "vmThreads4w:--maxWorkers=4 --pool=vmThreads" "forks1w:--no-file-parallelism" "forks1w-noiso:--no-file-parallelism --no-isolate"; do
    label=${mode%%:*}; args=${mode#*:}
    for r in 1 2 3 4 5; do
      PHASE_LABEL="$var $label" PHASE_OUT="$OUT/x-phases.jsonl" ./node_modules/.bin/vitest run $args $var/ >/dev/null 2>&1
    done
  done
done
# 4) bun per-file timings (first file vs the rest), 5 runs per mode
mkdir -p "$OUT/timings"
for mode in default isolate; do
  for r in 1 2 3 4 5; do
    f="$OUT/timings/$mode-$r.json"; rm -f "$f"
    if [ $mode = isolate ]; then bun test --isolate --timings="$f" --update-timings ./t-imp >/dev/null 2>&1
    else bun test --timings="$f" --update-timings ./t-imp >/dev/null 2>&1; fi
  done
done
echo "=== extra end load: $(uptime | sed 's/.*averages: //')"
