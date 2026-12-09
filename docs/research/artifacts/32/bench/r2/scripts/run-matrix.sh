#!/bin/bash
# Usage: run-matrix.sh <variant...>   (variants: t-start t-empty t-imp t-full t-hot t-one)
# Runs every runner mode on each variant with hyperfine (warmup 1, runs 5), JSON per variant.
set -u
V=${V:?set V to the r2/v project folder}
OUT=${OUT:?set OUT to the results folder}
RUNS=${RUNS:-5}
cd "$V"
export PHASE_OUT=/dev/null
VT=./node_modules/.bin/vitest
JE=./node_modules/.bin/jest
for var in "$@"; do
  echo "=== $var  load: $(uptime | sed 's/.*averages: //')"
  hyperfine -N --warmup 1 --runs "$RUNS" --export-json "$OUT/$var.json" --style basic \
    -n "bun default"              "bun test ./$var" \
    -n "bun --isolate"            "bun test --isolate ./$var" \
    -n "bun --parallel=4"         "bun test --parallel=4 ./$var" \
    -n "bun --parallel=4 --no-isolate" "bun test --parallel=4 --no-isolate ./$var" \
    -n "vitest forks 4w"          "$VT run --maxWorkers=4 $var/" \
    -n "vitest forks 4w --no-isolate" "$VT run --maxWorkers=4 --no-isolate $var/" \
    -n "vitest threads 4w"        "$VT run --maxWorkers=4 --pool=threads $var/" \
    -n "vitest vmThreads 4w"      "$VT run --maxWorkers=4 --pool=vmThreads $var/" \
    -n "vitest 1w"                "$VT run --no-file-parallelism $var/" \
    -n "vitest 1w --no-isolate"   "$VT run --no-file-parallelism --no-isolate $var/" \
    -n "jest -w 4"                "$JE -w 4 $var" \
    -n "jest --runInBand"         "$JE --runInBand $var" \
    2>&1 | grep -E "^Benchmark|Time \(mean|Range|Warning"
  echo "=== end $var load: $(uptime | sed 's/.*averages: //')"
done
