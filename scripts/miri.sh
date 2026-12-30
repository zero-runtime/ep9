#!/usr/bin/env bash
# scripts/miri.sh: the Miri runs of the CI job "Miri (linux-x64)", side by side (CI-TIME).
#
#   bash scripts/miri.sh               run every lane; exit 0 when all pass, else 1
#   bash scripts/miri.sh --only <text> run the lanes with this text in the name; --skip <text>: the
#                                      other lanes. CI runs both forms with 1 text as 2 jobs, so a
#                                      new lane is in one of them
#   bash scripts/miri.sh --self-test   the lane runner with made-up lanes (no cargo); exit 0 or 1
#
# One after another these runs took 43 min, and Miri uses 1 CPU. So each lane is 1 process with its
# own target dir, and the commands of a lane run in order (a failed command ends its lane only).
# The log of a lane is printed in one group when the lane ends. The toolchain is MIRI_TOOLCHAIN, or
# the nightly pin of fuzz/rust-toolchain.toml.
set -euo pipefail
cd "$(dirname "$0")/.."
SELF="scripts/$(basename "$0")"

# ---- the lanes: 1 function each ----------------------------------------------------------------

miri() { cargo "+$MIRI_TOOLCHAIN" miri test --locked --target-dir "$LANE_TARGET" "$@"; }

# ep9_heap takes 35 to 45 min on 1 CPU, 3 times the next lane, so its unit tests go in 4 lanes. A new
# test is in one of them without a change here: each lane lists the tests and takes every 4th.
# every_nth <k> <n>: the lines k, k + n, k + 2n, .. of the input (k from 1).
every_nth() { awk -v k="$1" -v n="$2" 'NR % n == k % n'; }
heap_part() {
  local list names
  list="$(miri -q -p ep9_heap --lib -- --list --format terse)"
  names="$(sed -n 's/: test$//p' <<< "$list" | every_nth "$1" 4)"
  [ -n "$names" ] || { echo "miri.sh: no unit test of ep9_heap for part $1"; return 1; }
  # shellcheck disable=SC2086 # one word per test name
  miri -p ep9_heap --lib -- --exact $names
}
# Part 1 also has what is no unit test.
lane_heap_1() {
  miri -p ep9_heap --doc
  if [ -d crates/ep9_heap/tests ]; then miri -p ep9_heap --test '*'; fi
  heap_part 1
}
lane_heap_2() { heap_part 2; }
lane_heap_3() { heap_part 3; }
lane_heap_4() { heap_part 4; }
lane_value_math() { miri -p ep9_value -p ep9_math; }

# R38 section 9.5: plain = SSE2 arms without SSSE3; +ssse3 = SSSE3 arms; aarch64 = NEON arms.
lane_url_plain_neon() {
  miri --manifest-path crates/ep9_url/Cargo.toml --lib -- 'simd::'
  miri --manifest-path crates/ep9_url/Cargo.toml --target aarch64-unknown-linux-gnu --lib -- 'simd::'
}
lane_url_ssse3() {
  export RUSTFLAGS="-C target-feature=+ssse3"
  miri --manifest-path crates/ep9_url/Cargo.toml --lib -- 'simd::'
}

# The shared-memory accessors and the waiter list of ep9_platform (TypedArray TA-4, V13-D8): their
# cfg(miri) path is the Rust atomics; the asm path and the mixed-width test run in the other jobs.
# The filter keeps the OS tests of the crate out (mmap, signals).
# Then the S2a loom test (plan v12 rule 8; M7-P1 GCPAR1): 2 markers on the shared work structure.
# Miri does not cover the parallel mark (helpers() is 0 under Miri).
lane_platform_loom() {
  miri -p ep9_platform --lib -- shared_mem waiters
  RUSTFLAGS="--cfg loom" cargo "+$MIRI_TOOLCHAIN" test --locked --release \
    --target-dir "$LANE_TARGET/loom" -p ep9_heap --lib parallel::loom_tests
}

# ep9_mem: here each block of its types is one block of the global allocator, so Miri sees the bounds and the end
# of each. The logic of the pool and of the arena runs too, over a system that the tests make.
lane_mem() { miri -p ep9_mem; }

# The forms of the system (names of a folder, times, paths) that ep9_os reads and writes; its tests that
# call the system are ignored.
lane_os() { miri -p ep9_os --lib; }

# The tables of ids and the reader of an import table of ep9_napi. (The FP state is asm; a call of an addon needs
# a library.)
lane_napi() { miri -p ep9_napi --lib -- slab pe::; }

LANES="heap_1 heap_2 heap_3 heap_4 value_math url_plain_neon url_ssse3 platform_loom mem os napi"

# ---- the runner --------------------------------------------------------------------------------

# not_done <log dir>: the job was cancelled; say where each lane that still runs is.
not_done() {
  local pid
  for pid in "$1"/*.pid; do
    if [ -f "$pid" ]; then
      echo "== not done: $(basename "$pid" .pid)"
      tail -n 20 "${pid%.pid}.log"
    fi
  done
}

# run_lanes <lane>...: start every lane, print each log when its lane ends; 1 when a lane failed.
run_lanes() {
  local logs failed=0 left lane rc
  logs="$(mktemp -d)"
  left=$# # each lane has its own name: the pid file of a lane has that name
  for lane in "$@"; do
    # A process of its own, so that set -e holds in the lane (it does not in a tested subshell).
    LANE_TARGET="target/miri-$lane" bash "$SELF" --lane "$lane" \
      > "$logs/$lane.log" 2>&1 &
    echo "$!" > "$logs/$lane.pid"
  done
  trap 'not_done "$logs"; exit 1' INT TERM
  while [ "$left" -gt 0 ]; do
    for lane in "$@"; do
      [ -f "$logs/$lane.pid" ] || continue
      ! kill -0 "$(cat "$logs/$lane.pid")" 2> /dev/null || continue
      rc=0
      wait "$(cat "$logs/$lane.pid")" || rc=$?
      rm "$logs/$lane.pid"
      left=$((left - 1))
      echo "::group::miri lane $lane: exit $rc after $SECONDS s"
      cat "$logs/$lane.log"
      echo "::endgroup::"
      if [ "$rc" -ne 0 ]; then
        echo "::error::miri lane $lane failed (exit $rc)"
        failed=1
      fi
    done
    sleep 1
  done
  trap - INT TERM
  rm -r "$logs"
  return "$failed"
}

# The self-test lanes: 2 pass, one fails, one fails in its first command and then passes.
lane_test_ok() { echo "the ok lane ran"; }
lane_test_slow() { sleep 2; echo "the slow lane ran"; }
lane_test_bad() { echo "the bad lane ran"; return 7; }
lane_test_first_bad() { false; echo "the lane went on after a failed command"; }

# self_test_case <want exit> <want text> <lane>...
self_test_case() {
  local want="$1" text="$2" out rc=0
  shift 2
  out="$(run_lanes "$@")" || rc=$?
  if [ "$rc" -ne "$want" ] || ! grep -qF "$text" <<< "$out" || grep -qF "went on after" <<< "$out"; then
    echo "miri.sh self-test: FAIL: lanes $*: exit $rc, want $want and \"$text\"; output:"
    echo "$out"
    return 1
  fi
}

case "${1:-}" in
  --lane)
    "lane_$2"
    ;;
  --self-test)
    self_test_case 0 "the slow lane ran" test_slow test_ok
    self_test_case 1 "the bad lane ran" test_ok test_bad
    self_test_case 1 "miri lane test_first_bad failed (exit 1)" test_first_bad test_ok
    all="$(printf 'a\nb\nc\nd\ne\nf\ng\n')"
    parts="$(for k in 1 2 3 4; do every_nth "$k" 4 <<< "$all"; done)"
    if [ "$(sort <<< "$parts")" != "$all" ] || [ "$(every_nth 4 4 <<< "$all")" != d ]; then
      echo "miri.sh self-test: FAIL: the 4 parts of 7 lines: $parts"
      exit 1
    fi
    echo "miri.sh self-test: ok"
    ;;
  "" | --only | --skip)
    lanes="$LANES"
    if [ -n "${1:-}" ]; then
      lanes="" others=""
      for l in $LANES; do
        case "$l" in *"${2:?miri.sh: $1 needs a text}"*) lanes="$lanes $l" ;; *) others="$others $l" ;; esac
      done
      # A text that names no lane, or all, is a mistake: one of the 2 jobs would run nothing.
      if [ -z "$lanes" ] || [ -z "$others" ]; then
        echo "miri.sh: '$2' must name some lanes and not all of: $LANES" >&2
        exit 2
      fi
      if [ "$1" = --skip ]; then lanes="$others"; fi
      echo "miri.sh $1 $2:$lanes"
    fi
    if [ -z "${MIRI_TOOLCHAIN:-}" ]; then
      MIRI_TOOLCHAIN="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' fuzz/rust-toolchain.toml)"
    fi
    export MIRI_TOOLCHAIN
    # The host sysroot once, before the lanes ask for it at the same time.
    cargo "+$MIRI_TOOLCHAIN" miri setup
    # shellcheck disable=SC2086 # one word per lane
    run_lanes $lanes
    ;;
  *)
    echo "usage: miri.sh [--self-test | --only <text> | --skip <text>]" >&2
    exit 2
    ;;
esac
