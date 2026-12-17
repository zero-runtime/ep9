#!/usr/bin/env bash
# The x86-64 run of T1 S6 head 2. The CI and VM boxes with aarch64 only compare the x86-64 goldens;
# this script executes the x86-64 text. Run it at the root of a checkout on an x86-64 Linux host.
#
#   bash scripts/th2-x64.sh <output file> [<log directory>]
#
# 1 line per step in the output file: STEP <name> rc=<rc> passed=<n> failed=<n>, and the report
# line of t1-diff, test262 or the mutant run. For a failed step the file also gets its failure
# lines (FAILED, panicked, the assert text) and the last 40 lines of its log: the logs stay on the
# host. The mutant run is the last step, because it changes source files (and puts them back); 2 of
# its mutants are for x86-64 only. Last line: "TH2 DONE failed=<steps>". The exit code is 0 when no
# step failed.
set -uo pipefail
out=${1:?usage: th2-x64.sh <output file> [<log directory>]}
logs=${2:-$(mktemp -d)}
mkdir -p "$logs"
: > "$out"
bad=0
run() {
  local name=$1 limit=$2 log=$logs/th2-$1.log rc
  shift 2
  timeout "$limit" "$@" > "$log" 2>&1
  rc=$?
  {
    echo "STEP $name rc=$rc" \
      "$(awk '/^test result/ {p += $4; f += $6} END {print "passed=" p + 0 " failed=" f + 0}' "$log")" \
      "$(grep -hE '^ep9-test262 exec:|^  failures:|^t1-diff:|^TH2 MUTANTS' "$log" | tr '\n' ' ' | cut -c1-400)"
    if [ "$rc" != 0 ]; then
      echo "--- $name: failure lines"
      grep -hE -A 3 'FAILED|panicked|assertion|left:|right:|^error|time guard|NEW FAILURE|MISMATCH|mismatch|SURVIVED|NOT APPLIED|NO BUILD' "$log" | head -80
      echo "--- $name: the last 40 lines"
      tail -40 "$log"
      echo "--- $name: end"
    fi
  } >> "$out"
  [ "$rc" = 0 ] || bad=$((bad + 1))
}
echo "HEAD $(git rev-parse HEAD) $(uname -m)" >> "$out"
for p in dev release; do
  run "masm-$p" 2400 cargo test --locked --profile "$p" -p ep9_masm
  run "baseline-$p" 2400 cargo test --locked --profile "$p" --no-fail-fast -p ep9_baseline
  run "tier-$p" 2400 cargo test --locked --profile "$p" --no-fail-fast -p ep9_tier
  run "tier-nojit-$p" 2400 cargo test --locked --profile "$p" -p ep9_tier --no-default-features --lib
  run "cli-$p" 2400 cargo test --locked --profile "$p" -p ep9_cli --bin ep9 --test cli
  run "vm-$p" 2400 cargo test --locked --profile "$p" -p ep9_vm --features jit --lib -- \
    t1_entries t1_step t1_lean t1_call native_entry tier layout
done
run vm-lib 3600 cargo test --locked --release -p ep9_vm --tests
run e2e 2400 cargo test --locked --release -p ep9_cli --test e2e
run build 2400 cargo build --locked --release -p ep9_cli
run diff-forced 2400 bash scripts/t1-diff.sh --no-build --b=--force-tier=baseline
run diff-tier 2400 bash scripts/t1-diff.sh --no-build --b=--tier=baseline
run diff-gc 3600 bash scripts/t1-diff.sh --no-build --a=--gc-stress --b=--gc-stress,--force-tier=baseline
run sync-test262 1200 bash scripts/sync-test262.sh
run test262-forced 7200 cargo run --locked --release -p ep9_test262 -- exec --force-tier baseline --timeout 60 \
  --json "$logs/th2-test262.json"
run mutants 7200 bash scripts/th2-mutants.sh
echo "TH2 DONE failed=$bad" >> "$out"
[ "$bad" = 0 ]
