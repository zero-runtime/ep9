#!/usr/bin/env bash
# I5 (H38 infra; stage S3): the differential harness. It runs each program of a corpus under
# executor A (T0, the build default dispatch) and under executor B, and compares the exit
# status, stdout and stderr of the 2 runs. A VM job script: the orchestrator VM queue runs it
# as "bash scripts/t1-diff.sh ...", after a cargo build of ep9_cli or with the build here.
#
#   executor A = ep9 <a args> <file>          default: no args = the build default dispatch:
#                                             sibling in release, match in debug
#   executor B = ep9 <b args> <file>          default: --dispatch=match (the other T0 loop in
#                                             release); from S4b: --force-tier=baseline (T1)
#   T0 by name: an executor whose args name no tier gets --tier=interpreter first, because the
#   default tier of ep9 can change (then A would be T1 too). An ep9 from before that value refuses
#   it, and T0 is its default: it gets nothing.
#   A and B must differ: the same args, or 2 lists that give the same dispatch once the build
#   default is filled in (debug: no args = --dispatch=match), is a usage error (exit 2). So a
#   debug run needs --a= and --b=, e.g. --a=--dispatch=sibling or --b=--feedback-threshold=0.
#
#   bash scripts/t1-diff.sh [options]
#     --profile=release|debug   the ep9 build to use (default release)
#     --no-build                use the binary that is there; no cargo build
#     --a=<args> --b=<args>     ep9 options of A and B, comma-separated (no spaces: the VM
#                               queue allows none), e.g. --b=--dispatch=match,--gc-stress
#     --corpus=<dir>            a dir of .js programs, read recursively (repeatable; default
#                               crates/ep9_cli/tests/e2e); a dir that is not there is an error
#     --depth-rule              both runs exit 1 and the first stderr line of each is the
#                               uncaught RangeError "Maximum call stack size exceeded": DEPTH,
#                               not a mismatch, whatever stdout says (T1 through call_any nests
#                               1 native level, so it reaches the native limit at another depth,
#                               H38 Consequences; plan AR B15). A caught RangeError, or another
#                               error with the same message, stays a mismatch
#     --timeout=<s>             per run (default 60); a timeout on both sides is SKIP, on one
#                               side a mismatch
#     --self-test               the negative controls (below); runs no other corpus
#
# Output: one line per program that is not equal (MISMATCH, DEPTH, SKIP, ERROR), then
#   "t1-diff: N programs, E equal, M mismatch, D depth, S skip, R error (A: ..., B: ...)"
# and the first lines of a diff for each mismatch (at most 10). ERROR = an exit status that
# is not a program result (0, 1, or 124 = a timeout) on either side: 2 (usage or I/O, e.g. a
# file that is not UTF-8), 70 (an ep9 panic), a signal. Each compare writes to a new
# run.XXXXXX dir under $T1DIFF_OUT (default target/t1-diff); the files of each mismatch and
# error stay there. Nothing else in $T1DIFF_OUT is removed.
# Exit: 0 = no mismatch; 1 = a mismatch; 2 = usage, build or setup error (an executor that
# refuses its args is a setup error, never a pass), a corpus dir that is not there, an ERROR
# program, or no program compared (every program a SKIP).
#
# --self-test: small corpora made here, each case with A = B (no build-default check):
#   1. base (prints, an uncaught throw, a deep recursion), no plant: 3 equal, exit 0
#   2. a plant (B's stdout of print.js gets 1 more line): exactly 1 MISMATCH, on print.js
#   3. the same plant on deep.js: 1 MISMATCH without --depth-rule, 1 DEPTH with it
#   4. a plant on throw.js with --depth-rule: 1 MISMATCH (the rule covers only the
#      stack-limit error)
#   5. a plant on a TypeError whose message is the stack-limit text, --depth-rule: MISMATCH
#   6. a program that never ends, --timeout=1: 1 SKIP, exit 2 (no program compared)
#   7. a corpus dir that is not there, before or after a good dir: exit 2
#   8. a file that is not UTF-8 (exit 2 on both sides, same text): ERROR, exit 2
#   9. an ep9 panic on both sides (exit 70, same text): ERROR, exit 2
#  10. a file put in $T1DIFF_OUT stays, and each compare has its own run dir
#  11. the A/B check: no args = --dispatch=match in debug, = --dispatch=sibling in release
#  12. an executor that names no tier gets --tier=interpreter
# So the comparer can see a difference: a harness that compares nothing fails case 2.
# The plants are T1DIFF_PLANT=<file name> (one more stdout line in B) and
# T1DIFF_FAULT=<file name> (EP9_CLI_FAULT=panic in A and B), read only in self-test mode.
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

usage() { awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0" >&2; exit 2; }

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

# The build default dispatch (ep9_vm Dispatch::DEFAULT: match under debug_assertions, else
# Dispatch::RELEASE = sibling).
default_dispatch=sibling
[ "$profile" = debug ] && default_dispatch=match
t0=--tier=interpreter
# with_tier <args>: the args with T0 filled in when they name no tier.
with_tier() {
  case ",$1," in
    *,--tier=* | *,--tier,* | *,--force-tier=* | *,--force-tier,*) echo "$1" ;;
    *) echo "$t0${t0:+${1:+,}}$1" ;;
  esac
}
# with_default <args>: the args with the build default dispatch filled in when they name none.
with_default() {
  case ",$1," in
    *,--dispatch=*) echo "$1" ;;
    *) echo "${1:+$1,}--dispatch=$default_dispatch" ;;
  esac
}
if [ "$self_test" = 0 ]; then
  if [ "$a_args" = "$b_args" ]; then
    echo "t1-diff: A and B have the same args (${a_args:-no args}); pass --a= and --b= with 2 different executors" >&2
    exit 2
  fi
  if [ "$(with_default "$(with_tier "$a_args")")" = "$(with_default "$(with_tier "$b_args")")" ]; then
    echo "t1-diff: A (${a_args:-no args}) and B (${b_args:-no args}) run the same executor: in a $profile build A's default dispatch is $default_dispatch too; pass --a= and --b= with 2 different executors" >&2
    exit 2
  fi
fi

out_dir=${T1DIFF_OUT:-$root/target/t1-diff}
target_dir=${CARGO_TARGET_DIR:-$root/target}
bin=$target_dir/$profile/ep9

if [ "$build" = 1 ]; then
  flag=()
  [ "$profile" = release ] && flag=(--release)
  echo "t1-diff: cargo build --locked -p ep9_cli ${flag[*]:-}"
  (cd "$root" && cargo build --locked -p ep9_cli ${flag[@]+"${flag[@]}"}) || { echo "t1-diff: build failed" >&2; exit 2; }
fi
[ -x "$bin" ] || { echo "t1-diff: no ep9 binary at $bin" >&2; exit 2; }
said=$("$bin" "$t0" --version 2>&1 > /dev/null)
case "$? $said" in
  "0 "*) ;;
  "2 "*"bad --tier value"* | "2 "*'unknown flag "--tier'*) t0="" ;;
  *) echo "t1-diff: $bin $t0 --version failed: $said" >&2; exit 2 ;;
esac
a_args=$(with_tier "$a_args")
b_args=$(with_tier "$b_args")

# The comma list of an executor as words (an empty list gives none).
split() { local IFS=,; read -r -a words <<< "$1"; }

have_timeout=0
command -v timeout > /dev/null && have_timeout=1

# run <args> <file> <stem>: one run; writes <stem>.out, <stem>.err, <stem>.rc.
run() {
  local args=$1 file=$2 stem=$3 rc fault=""
  split "$args"
  # The self-test fault plant: an ep9 panic (exit 70) in A and B.
  if [ "$self_test" = 1 ] && [ -n "${T1DIFF_FAULT:-}" ] && [ "$(basename "$file")" = "$T1DIFF_FAULT" ]; then
    fault=panic
  fi
  if [ "$have_timeout" = 1 ]; then
    EP9_CLI_FAULT=$fault timeout "$tmo" "$bin" ${words[@]+"${words[@]}"} "$file" > "$stem.out" 2> "$stem.err"; rc=$?
  else
    EP9_CLI_FAULT=$fault "$bin" ${words[@]+"${words[@]}"} "$file" > "$stem.out" 2> "$stem.err"; rc=$?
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

# The CLI's uncaught form (crates/ep9_cli/src/run.rs uncaught_text): "<loc>: Uncaught <message>"
# on the first stderr line.
stack_limit() { head -n 1 "$1" | grep -Eq '(^|: )Uncaught RangeError: Maximum call stack size exceeded$'; }

# A program result: 0, 1 (a JS error), or 124 (a timeout). Anything else is the harness's or
# ep9's failure, never a pass.
ok_rc() { [ "$1" = 0 ] || [ "$1" = 1 ] || { [ "$have_timeout" = 1 ] && [ "$1" = 124 ]; }; }

# compare <dir...>: sets n eq mm dp sk er run_dir and prints the lines of the programs that
# are not equal. Returns 2 on a setup error, else 0.
compare() {
  n=0; eq=0; mm=0; dp=0; sk=0; er=0; run_dir=""
  local shown=0 files f rel stem ra rb side args
  mkdir -p "$out_dir" && run_dir=$(mktemp -d "$out_dir/run.XXXXXX") || return 2
  # Each executor must accept its args: a run of "0" exits 0.
  for side in A B; do
    args=$a_args
    [ "$side" = B ] && args=$b_args
    split "$args"
    if ! "$bin" ${words[@]+"${words[@]}"} -e 0 > "$run_dir/probe.out" 2>&1; then
      echo "t1-diff: executor $side refuses its args ($args): $(head -c 300 "$run_dir/probe.out")" >&2
      return 2
    fi
  done
  # Each root must be a dir and each find must succeed (the exit leaves the loop's subshell;
  # pipefail carries it).
  files=$(for d in "$@"; do
      [ -d "$d" ] || { echo "t1-diff: no corpus dir $d" >&2; exit 1; }
      find "$d" -type f -name '*.js' || exit 1
    done | LC_ALL=C sort) || { echo "t1-diff: corpus discovery failed: $*" >&2; return 2; }
  [ -n "$files" ] || { echo "t1-diff: no .js program in: $*" >&2; return 2; }
  while IFS= read -r f; do
    n=$((n + 1))
    rel=${f#"$root"/}
    stem=$run_dir/$n
    run "$a_args" "$f" "$stem.a"
    run "$b_args" "$f" "$stem.b"
    plant "$f" "$stem.b"
    ra=$(cat "$stem.a.rc"); rb=$(cat "$stem.b.rc")
    if [ "$have_timeout" = 1 ] && [ "$ra" = 124 ] && [ "$rb" = 124 ]; then
      sk=$((sk + 1)); echo "SKIP $rel (timeout ${tmo} s in A and B)"; continue
    fi
    if ! ok_rc "$ra" || ! ok_rc "$rb"; then
      er=$((er + 1)); echo "ERROR $rel (exit A $ra, B $rb; files $stem.a.* $stem.b.*)"; continue
    fi
    if [ "$ra" = "$rb" ] && cmp -s "$stem.a.out" "$stem.b.out" && cmp -s "$stem.a.err" "$stem.b.err"; then
      eq=$((eq + 1)); rm -f "$stem".*; continue
    fi
    if [ "$depth_rule" = 1 ] && [ "$ra" = "$rb" ] && [ "$ra" = 1 ] \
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
  echo "t1-diff: $n programs, $eq equal, $mm mismatch, $dp depth, $sk skip, $er error (A: ep9 ${a_args:-(no args)}, B: ep9 ${b_args:-(no args)}; profile $profile; files in $run_dir)"
  return 0
}

# verdict: the exit status of a compare that returned 0.
verdict() {
  [ "$er" = 0 ] || { echo "t1-diff: $er program(s) ended in an exit status that is not a program result" >&2; return 2; }
  [ $((eq + dp + mm)) -gt 0 ] || { echo "t1-diff: no program was compared" >&2; return 2; }
  [ "$mm" = 0 ] || return 1
  return 0
}

if [ "$self_test" = 0 ]; then
  [ "${#corpora[@]}" -gt 0 ] || corpora=("$root/crates/ep9_cli/tests/e2e")
  compare "${corpora[@]}" || exit 2
  verdict
  exit $?
fi

# --self-test
st=$(mktemp -d "${TMPDIR:-/tmp}/t1-diff-self.XXXXXX")
trap 'rm -rf "$st"' EXIT
out_dir=$st/out
mkdir -p "$st/base" "$st/phrase" "$st/hang" "$st/bad" "$st/fault" "$out_dir"
cat > "$st/base/print.js" << 'EOF'
print("a", 1 + 2);
for (let i = 0; i < 3; i++) print(i * i);
EOF
cat > "$st/base/throw.js" << 'EOF'
print("before");
throw new TypeError("planned");
EOF
cat > "$st/base/deep.js" << 'EOF'
function f(n) { return f(n + 1) + 1; }
print("start");
f(0);
EOF
cat > "$st/phrase/phrase.js" << 'EOF'
print("before");
throw new TypeError("Maximum call stack size exceeded");
EOF
cat > "$st/hang/hang.js" << 'EOF'
for (;;) {}
EOF
printf 'print("\377");\n' > "$st/bad/bad.js"
cat > "$st/fault/fault.js" << 'EOF'
print("never");
EOF
echo "a file of the caller" > "$out_dir/keep.txt"
b_args=$a_args
fails=0
cases=0
skipped=""
# case_ <name> <dirs, colon-separated> <plant> <depth rule> <timeout> <want "n eq mm dp sk er">
#       <want exit> [<file of a MISMATCH or ERROR line>]
# <plant>: "" (none), <file> (T1DIFF_PLANT) or fault=<file> (T1DIFF_FAULT).
case_() {
  local name=$1 dirs=$2 pl=$3 want=$6 want_rc=$7 file=${8:-} log got
  cases=$((cases + 1))
  log=$(
    depth_rule=$4; tmo=$5
    if [ "${pl#fault=}" != "$pl" ]; then export T1DIFF_FAULT=${pl#fault=}
    elif [ -n "$pl" ]; then export T1DIFF_PLANT=$pl; fi
    IFS=: read -r -a ds <<< "$dirs"
    if compare "${ds[@]}" 2>&1; then verdict 2>&1; rc=$?; else rc=$?; fi
    echo "counts $n $eq $mm $dp $sk $er exit $rc"
  )
  got=$(echo "$log" | tail -1)
  if [ "$got" = "counts $want exit $want_rc" ] \
    && { [ -z "$file" ] || echo "$log" | grep -Eq "^(MISMATCH|ERROR) .*/$file "; }; then
    echo "self-test $name: PASS ($got)"
  else
    echo "self-test $name: FAIL (want counts $want exit $want_rc${file:+, a line on $file})"
    while IFS= read -r line; do echo "    $line"; done <<< "$log"
    fails=$((fails + 1))
  fi
}
case_ "1 no plant" "$st/base" "" 0 60 "3 3 0 0 0 0" 0
case_ "2 plant on print.js" "$st/base" print.js 0 60 "3 2 1 0 0 0" 1 print.js
case_ "3a plant on deep.js, no depth rule" "$st/base" deep.js 0 60 "3 2 1 0 0 0" 1 deep.js
case_ "3b plant on deep.js, depth rule" "$st/base" deep.js 1 60 "3 2 0 1 0 0" 0
case_ "4 plant on throw.js, depth rule" "$st/base" throw.js 1 60 "3 2 1 0 0 0" 1 throw.js
case_ "5 plant on a TypeError with the stack-limit text, depth rule" "$st/phrase" phrase.js 1 60 "1 0 1 0 0 0" 1 phrase.js
if [ "$have_timeout" = 1 ]; then
  case_ "6 a program that never ends (all SKIP)" "$st/hang" "" 0 1 "1 0 0 0 1 0" 2
else
  skipped="$skipped 6"
fi
case_ "7a corpus dir not there, then a good dir" "$st/none:$st/base" "" 0 60 "0 0 0 0 0 0" 2
case_ "7b a good dir, then a corpus dir not there" "$st/base:$st/none" "" 0 60 "0 0 0 0 0 0" 2
case_ "8 a file that is not UTF-8 (exit 2 on both sides)" "$st/bad" "" 0 60 "1 0 0 0 0 1" 2 bad.js
case_ "9 an ep9 panic on both sides (exit 70)" "$st/fault" fault=fault.js 0 60 "1 0 0 0 0 1" 2 fault.js
# 10: the caller's file in T1DIFF_OUT stays, and each compare above made its own run dir.
cases=$((cases + 1))
runs=$(find "$out_dir" -mindepth 1 -maxdepth 1 -type d -name 'run.*' | wc -l | tr -d ' ')
want_runs=$((cases - 1))
if [ -f "$out_dir/keep.txt" ] && [ "$runs" = "$want_runs" ]; then
  echo "self-test 10 out dir: PASS (keep.txt stays; $runs run dirs for $want_runs compares)"
else
  echo "self-test 10 out dir: FAIL (keep.txt there: $([ -f "$out_dir/keep.txt" ] && echo yes || echo no); $runs run dirs, want $want_runs)"
  fails=$((fails + 1))
fi
# 11: the A/B check (a unit check of with_default; the check itself runs outside self-test).
cases=$((cases + 1))
ab=$(
  default_dispatch=match
  [ "$(with_default "")" = "$(with_default --dispatch=match)" ] && echo -n "debug-same "
  [ "$(with_default --dispatch=sibling)" = "$(with_default --dispatch=match)" ] || echo -n "debug-differ "
  [ "$(with_default --feedback-threshold=0)" = "$(with_default "")" ] || echo -n "debug-threshold-differ "
  default_dispatch=sibling
  [ "$(with_default "")" = "$(with_default --dispatch=match)" ] || echo -n "release-differ "
  [ "$(with_default "")" = "$(with_default --dispatch=sibling)" ] && echo -n "release-same"
)
if [ "$ab" = "debug-same debug-differ debug-threshold-differ release-differ release-same" ]; then
  echo "self-test 11 A/B check: PASS ($ab)"
else
  echo "self-test 11 A/B check: FAIL (got: $ab)"
  fails=$((fails + 1))
fi
# 12: T0 by name (a unit check of with_tier), also for an ep9 from before --tier=interpreter.
cases=$((cases + 1))
ti=$(
  t0=--tier=interpreter
  for a in "" --gc-stress --gc-stress,--force-tier=baseline --tier,baseline; do echo -n "$(with_tier "$a") "; done
  t0=""
  for a in "" --gc-stress; do echo -n "[$(with_tier "$a")]"; done
)
if [ "$ti" = "--tier=interpreter --tier=interpreter,--gc-stress --gc-stress,--force-tier=baseline --tier,baseline [][--gc-stress]" ]; then
  echo "self-test 12 T0 by name: PASS"
else
  echo "self-test 12 T0 by name: FAIL (got: $ti)"
  fails=$((fails + 1))
fi
[ -z "$skipped" ] || echo "self-test: case$skipped not run (no timeout command)"
if [ "$fails" = 0 ]; then echo "t1-diff self-test: PASS ($cases cases, profile $profile)"; exit 0; fi
echo "t1-diff self-test: FAIL ($fails of $cases cases)"
exit 1
