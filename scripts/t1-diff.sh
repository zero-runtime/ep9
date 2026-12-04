#!/usr/bin/env bash
# I5 (H38 infra; stage S3): the differential harness. It runs each program of a corpus under
# executor A (T0, the build default dispatch) and under executor B, and compares the exit
# status, stdout and stderr of the 2 runs. A VM job script: the orchestrator VM queue runs it
# as "bash scripts/t1-diff.sh ...", after a cargo build of ep9_cli or with the build here.
#
#   executor A = ep9 <a args> <file>          default: no args (T0)
#   executor B = ep9 <b args> <file>          default: --dispatch=match (the other T0 loop);
#                                             from S4b: --force-tier=baseline (T1)
#
#   bash scripts/t1-diff.sh [options]
#     --profile=release|debug   the ep9 build to use (default release)
#     --no-build                use the binary that is there; no cargo build
#     --a=<args> --b=<args>     ep9 options of A and B, comma-separated (no spaces: the VM
#                               queue allows none), e.g. --b=--dispatch=match,--gc-stress
#     --corpus=<dir>            a dir of .js programs, read recursively (repeatable; default
#                               crates/ep9_cli/tests/e2e)
#     --depth-rule              both runs end in the uncaught RangeError "Maximum call stack
#                               size exceeded" with the same exit status: DEPTH, not a
#                               mismatch, whatever stdout says (T1 through call_any nests 1
#                               native level, so it reaches the native limit at another depth,
#                               H38 Consequences; plan AR B15). A caught RangeError stays a
#                               mismatch
#     --timeout=<s>             per run (default 60); a timeout on both sides is SKIP, on one
#                               side a mismatch
#     --self-test               the negative controls (below); runs no other corpus
#
# Output: one line per program that is not equal (MISMATCH, DEPTH, SKIP), then
#   "t1-diff: N programs, E equal, M mismatch, D depth, S skip (A: ..., B: ...)"
# and the first lines of a diff for each mismatch (at most 10). The 2 outputs of each
# mismatch stay in $T1DIFF_OUT (default target/t1-diff).
# Exit: 0 = no mismatch; 1 = a mismatch; 2 = usage, build or setup error (an executor that
# refuses its args is a setup error, never a pass).
#
# --self-test: a corpus of 3 programs made here (prints, an uncaught throw, a deep
# recursion), each case with A = B:
#   1. no plant: 3 equal, exit 0
#   2. a plant (B's stdout of print.js gets 1 more line): exactly 1 MISMATCH, on print.js
#   3. the same plant on deep.js: 1 MISMATCH without --depth-rule, 1 DEPTH with it
#   4. a plant on throw.js with --depth-rule: 1 MISMATCH (the rule covers only the
#      stack-limit error)
# So the comparer can see a difference: a harness that compares nothing fails case 2.
# The plant is the variable T1DIFF_PLANT=<file name>, read only in self-test mode.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root" || exit 2
profile=release
build=1
a_args=""
b_args="--dispatch=match"
corpora=()
depth_rule=0
tmo=60
self_test=0

usage() { sed -n '2,43p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }

for arg in "$@"; do
  case "$arg" in
    --profile=release|--profile=debug) profile=${arg#--profile=} ;;
    --no-build) build=0 ;;
    --a=*) a_args=${arg#--a=} ;;
    --b=*) b_args=${arg#--b=} ;;
    --corpus=*) corpora+=("${arg#--corpus=}") ;;
    --depth-rule) depth_rule=1 ;;
    --timeout=*) tmo=${arg#--timeout=} ;;
    --self-test) self_test=1 ;;
    -h|--help) usage ;;
    *) echo "t1-diff: unknown option $arg" >&2; usage ;;
  esac
done
[[ "$tmo" =~ ^[1-9][0-9]*$ ]] || { echo "t1-diff: bad --timeout value $tmo" >&2; exit 2; }

out_dir=${T1DIFF_OUT:-$root/target/t1-diff}
target_dir=${CARGO_TARGET_DIR:-$root/target}
bin=$target_dir/$profile/ep9

if [ "$build" = 1 ]; then
  flag=()
  [ "$profile" = release ] && flag=(--release)
  echo "t1-diff: cargo build --locked -p ep9_cli ${flag[*]}"
  (cd "$root" && cargo build --locked -p ep9_cli "${flag[@]}") || { echo "t1-diff: build failed" >&2; exit 2; }
fi
[ -x "$bin" ] || { echo "t1-diff: no ep9 binary at $bin" >&2; exit 2; }

# The comma list of an executor as words (an empty list gives none).
split() { local IFS=,; read -r -a words <<< "$1"; }

have_timeout=0
command -v timeout > /dev/null && have_timeout=1

# run <args> <file> <stem>: one run; writes <stem>.out, <stem>.err, <stem>.rc.
run() {
  local args=$1 file=$2 stem=$3 rc
  split "$args"
  if [ "$have_timeout" = 1 ]; then
    timeout "$tmo" "$bin" "${words[@]}" "$file" > "$stem.out" 2> "$stem.err"; rc=$?
  else
    "$bin" "${words[@]}" "$file" > "$stem.out" 2> "$stem.err"; rc=$?
  fi
  echo "$rc" > "$stem.rc"
}

# The plant of the self test: B's stdout of the named file gets one more line.
plant() {
  local file=$1 stem=$2
  [ "$self_test" = 1 ] && [ -n "${T1DIFF_PLANT:-}" ] || return 0
  [ "$(basename "$file")" = "${T1DIFF_PLANT}" ] || return 0
  echo "planted line" >> "$stem.out"
}

stack_limit() { grep -q "Maximum call stack size exceeded" "$1"; }

# compare <dir...>: sets n eq mm dp sk and prints the lines of the programs that are not equal.
compare() {
  n=0; eq=0; mm=0; dp=0; sk=0
  local shown=0 files f rel stem ra rb
  rm -rf "$out_dir"; mkdir -p "$out_dir"
  # Each executor must accept its args: a run of "0" exits 0.
  for side in A B; do
    local args=$a_args
    [ "$side" = B ] && args=$b_args
    split "$args"
    if ! "$bin" "${words[@]}" -e 0 > "$out_dir/probe.out" 2>&1; then
      echo "t1-diff: executor $side refuses its args ($args): $(head -c 300 "$out_dir/probe.out")" >&2
      return 2
    fi
  done
  files=$(for d in "$@"; do find "$d" -type f -name '*.js'; done | LC_ALL=C sort)
  [ -n "$files" ] || { echo "t1-diff: no .js program in: $*" >&2; return 2; }
  while IFS= read -r f; do
    n=$((n + 1))
    rel=${f#"$root"/}
    stem=$out_dir/$n
    run "$a_args" "$f" "$stem.a"
    run "$b_args" "$f" "$stem.b"
    plant "$f" "$stem.b"
    ra=$(cat "$stem.a.rc"); rb=$(cat "$stem.b.rc")
    if [ "$have_timeout" = 1 ] && [ "$ra" = 124 ] && [ "$rb" = 124 ]; then
      sk=$((sk + 1)); echo "SKIP $rel (timeout ${tmo} s in A and B)"; continue
    fi
    if [ "$ra" = "$rb" ] && cmp -s "$stem.a.out" "$stem.b.out" && cmp -s "$stem.a.err" "$stem.b.err"; then
      eq=$((eq + 1)); rm -f "$stem".*; continue
    fi
    if [ "$depth_rule" = 1 ] && [ "$ra" = "$rb" ] && [ "$ra" != 0 ] \
      && stack_limit "$stem.a.err" && stack_limit "$stem.b.err"; then
      dp=$((dp + 1)); echo "DEPTH $rel (both end at the stack limit, exit $ra)"; continue
    fi
    mm=$((mm + 1))
    echo "MISMATCH $rel (exit A $ra, B $rb; files $stem.a.* $stem.b.*)"
    if [ "$shown" -lt 10 ]; then
      shown=$((shown + 1))
      diff "$stem.a.out" "$stem.b.out" | head -8 | sed 's/^/    out /'
      diff "$stem.a.err" "$stem.b.err" | head -8 | sed 's/^/    err /'
    fi
  done <<< "$files"
  echo "t1-diff: $n programs, $eq equal, $mm mismatch, $dp depth, $sk skip (A: ep9 ${a_args:-(no args)}, B: ep9 ${b_args:-(no args)}; profile $profile)"
  return 0
}

if [ "$self_test" = 0 ]; then
  [ "${#corpora[@]}" -gt 0 ] || corpora=("$root/crates/ep9_cli/tests/e2e")
  compare "${corpora[@]}" || exit 2
  [ "$mm" = 0 ] || exit 1
  exit 0
fi

# --self-test
st=$(mktemp -d "${TMPDIR:-/tmp}/t1-diff-self.XXXXXX")
trap 'rm -rf "$st"' EXIT
cat > "$st/print.js" << 'EOF'
print("a", 1 + 2);
for (let i = 0; i < 3; i++) print(i * i);
EOF
cat > "$st/throw.js" << 'EOF'
print("before");
throw new TypeError("planned");
EOF
cat > "$st/deep.js" << 'EOF'
function f(n) { return f(n + 1) + 1; }
print("start");
f(0);
EOF
b_args=$a_args
fails=0
# case <name> <plant> <depth rule> <want mm> <want dp> <want eq> [<mismatch file>]
case_() {
  local name=$1 want_mm=$4 want_dp=$5 want_eq=$6 file=${7:-} log
  depth_rule=$3
  log=$(T1DIFF_PLANT=$2 compare "$st"; echo "counts $n $eq $mm $dp $sk")
  local got
  got=$(echo "$log" | tail -1)
  if [ "$got" = "counts 3 $want_eq $want_mm $want_dp 0" ] \
    && { [ -z "$file" ] || echo "$log" | grep -q "^MISMATCH .*/$file "; }; then
    echo "self-test $name: PASS ($got)"
  else
    echo "self-test $name: FAIL (want counts 3 $want_eq $want_mm $want_dp 0${file:+, a MISMATCH on $file})"
    while IFS= read -r line; do echo "    $line"; done <<< "$log"
    fails=$((fails + 1))
  fi
}
case_ "1 no plant" "" 0 0 0 3
case_ "2 plant on print.js" print.js 0 1 0 2 print.js
case_ "3a plant on deep.js, no depth rule" deep.js 0 1 0 2 deep.js
case_ "3b plant on deep.js, depth rule" deep.js 1 0 1 2
case_ "4 plant on throw.js, depth rule" throw.js 1 1 0 2 throw.js
if [ "$fails" = 0 ]; then echo "t1-diff self-test: PASS (5 cases, profile $profile)"; exit 0; fi
echo "t1-diff self-test: FAIL ($fails of 5 cases)"
exit 1
