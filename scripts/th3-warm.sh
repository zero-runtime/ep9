#!/usr/bin/env bash
# T1 S6 head 3: the runs with the record window used up. Entry 23 leaves each call in the first 64
# budget units of an isolate to entry 22, and most test programs end in them, so a run of the plain
# corpus seldom takes the direct call of form T. Here each program starts with a loop of 100 steps.
# Run it at the root of a checkout; it writes only under target/.
#
#   bash scripts/th3-warm.sh count     how many programs take the direct call: the e2e corpus and 1 of
#                                      100 test262 tests, plain and with the loop. It needs the
#                                      test262 checkout (scripts/sync-test262.sh)
#   bash scripts/th3-warm.sh diff      t1-diff over the e2e corpus with the loop: T0 against forced T1,
#                                      without and with GC stress
#   bash scripts/th3-warm.sh test262   test262 with forced T1; the loop is in harness/sta.js, so a
#                                      `raw` test does not have it
#
# The exit code is that of the runs; for `count` it is 1 when no program with the loop takes the
# direct call.
set -euo pipefail
cd "$(dirname "$0")/.."
loop='for (let i = 0; i < 100; i++);'
dir=target/th3-warm

# The loop goes on line 1, after a directive there, so no line number moves.
warm() { sed "1{s/^\(['\"]use strict['\"];\)/\1 $loop /;t
s/^/$loop /;}" "$1"; }

warm_e2e() { # a copy of the corpus with the loop
  rm -rf "$dir/e2e"
  (cd crates/ep9_cli/tests/e2e && find . -name '*.js') | while IFS= read -r f; do
    mkdir -p "$dir/e2e/$(dirname "$f")"
    warm "crates/ep9_cli/tests/e2e/$f" > "$dir/e2e/$f"
  done
}

count() { # <name> <programs on stdin>: the counts of entry 23 (a tier-stats build)
  local name=$1 f
  while IFS= read -r f; do
    { timeout 60 target/ts/release/ep9 --force-tier=baseline --tier-report "$f" 2>&1 > /dev/null || true; } \
      | { grep -a '^ep9: t1 calls ' || echo 'none'; } | tail -1
  done | awk -v name="$name" '
    { n++; direct = t0 = slow = 0
      for (i = 1; i <= NF; i++) { split($i, a, "="); if (a[1] == "direct") direct = a[2]; if (a[1] == "t0") t0 = a[2]; if (a[1] == "slow") slow = a[2] }
      programs += direct + t0 > 0; code += direct > 0; D += direct; T += t0; S += slow }
    END { printf "COUNT %s: %d programs, %d take a call of entry 23 (%d to T1 code); calls direct=%d t0=%d slow=%d\n", name, n, programs, code, D, T, S }'
}

case ${1:-} in
  count)
    cargo build --release --locked -p ep9_cli --features ep9_vm/tier-stats --target-dir target/ts
    warm_e2e
    find crates/ep9_cli/tests/e2e -name '*.js' | LC_ALL=C sort | count 'e2e plain'
    find "$dir/e2e" -name '*.js' | LC_ALL=C sort | count 'e2e with the loop' | tee "$dir/count"
    t=third_party/test262
    rm -rf "$dir/sample" && mkdir -p "$dir/sample/plain" "$dir/sample/warm"
    find "$t/test" -name '*.js' ! -name '*_FIXTURE*' | LC_ALL=C sort | awk 'NR % 100 == 0' > "$dir/sample/list"
    n=0
    while IFS= read -r f; do
      n=$((n + 1))
      cat "$t/harness/assert.js" "$t/harness/sta.js" "$f" > "$dir/sample/plain/$n.js"
      { cat "$t/harness/assert.js" "$t/harness/sta.js"; echo "$loop"; cat "$f"; } > "$dir/sample/warm/$n.js"
    done < "$dir/sample/list"
    find "$dir/sample/plain" -name '*.js' | count 'test262 sample plain'
    find "$dir/sample/warm" -name '*.js' | count 'test262 sample with the loop' | tee -a "$dir/count"
    ! grep -q ' 0 take a call' "$dir/count"
    ;;
  diff)
    cargo build --release --locked -p ep9_cli
    warm_e2e
    bash scripts/t1-diff.sh --no-build "--corpus=$dir/e2e" --b=--force-tier=baseline
    bash scripts/t1-diff.sh --no-build "--corpus=$dir/e2e" --a=--gc-stress --b=--gc-stress,--force-tier=baseline
    ;;
  test262)
    # third_party/test262 can be a link to a checkout that other jobs read: copy what is in it, with
    # no link, so that the write below cannot reach it.
    rm -rf "$dir/test262" && mkdir -p "$dir/test262"
    cp -RL third_party/test262/test third_party/test262/harness "$dir/test262"
    [ ! -L "$dir/test262/harness" ] && [ ! -L "$dir/test262/harness/sta.js" ]
    warm third_party/test262/harness/sta.js > "$dir/sta.js"
    mv "$dir/sta.js" "$dir/test262/harness/sta.js"
    git -C third_party/test262 diff --quiet -- harness
    rc=0
    cargo run --release --locked -p ep9_test262 -- exec --force-tier baseline --timeout 60 \
      --test262 "$dir/test262" --json "$dir/test262.json" || rc=$?
    rm -rf "$dir/test262"
    exit "$rc"
    ;;
  *)
    awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0" >&2
    exit 2
    ;;
esac
