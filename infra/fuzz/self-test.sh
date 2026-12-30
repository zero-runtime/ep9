#!/usr/bin/env bash
# The test of infra/fuzz/{plan,shard,summary}.sh with a stub in place of Fuzzilli: no fuzzer runs,
# no cargo. Linux (pgrep -c), jq, openssl; about 40 s. `shard.sh self-test` is the same proof with
# the real programs, on each machine of a campaign.
#
#   infra/fuzz/self-test.sh
#
# It shows: a crash program (with a secret text) leaves only sealed, and the sealed file opens to the
# same bytes with the key of the certificate; no line of it is in the log, the record or the numbers;
# a run that is cut has a record of what ran; a lost shard has 0 hours, and its crash is not lost; a crash
# that nobody planted comes out of the self-test of a shard; bad inputs stop the plan.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail() { echo "infra/fuzz self-test: FAILED: $1" >&2; exit 1; }
commit=0123456789abcdef0123456789abcdef01234567
unset FUZZ_PLANT COUNTED MODE FUZZ_WORKER_DELAY

# ---- the plan ----
plan() { bash "$here/plan.sh" "$commit" "$@" 2> "$work/plan.err"; }
plan 19800 4 "linux-x64=3 linux-arm64=2" "t0-gc t1" false "linux-x64=10" true > "$work/plan.json" || fail "plan.sh exit $?"
jq -e '.seconds == 19800 and .need == {"linux-x64": 10} and ([.shards[] | "\(.system)-\(.shard) \(.mode) \(.plant)"]
  == ["linux-x64-01 t0-gc true", "linux-x64-02 t1 false", "linux-x64-03 t0-gc false", "linux-arm64-01 t0-gc true", "linux-arm64-02 t1 false"])' \
  "$work/plan.json" > /dev/null || fail "plan.sh: $(cat "$work/plan.json")"
bad() { plan "$@" > /dev/null && fail "plan.sh took bad inputs: $*"; [ -s "$work/plan.err" ] || fail "plan.sh: no text for: $*"; }
bad 19860 4 "linux-x64=1" t0 false "" false
bad 7201 4 "linux-x64=1" t0 false "" false
bad 7200 17 "linux-x64=1" t0 false "" false
bad 7200 4 "linux-x64=60 linux-arm64=41" t0 false "" false
bad 7200 4 "linux-x64=0" t0 false "" false
bad 7200 4 "linux-x64=1 linux-x64=2" t0 false "" false
bad 7200 4 "macos=1" t0 false "" false
# shellcheck disable=SC2016 # a text that must not run
bad 7200 4 'linux-x64=$(id)' t0 false "" false
bad 7200 4 "linux-x64=1" "t0 t9" false "" false
bad 7200 4 "linux-x64=1" "" false "" false
bad 7200 4 "linux-x64=1" t0 true "" true
bad 7200 4 "linux-x64=1" t0 yes "" false
echo "infra/fuzz self-test: the plan is ok (12 bad inputs stop it)"

# ---- a shard with a stub ----
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$work/key.pem" -out "$work/cert.pem" -days 2 -subj /CN=fuzz-self-test > /dev/null 2>&1 ||
  fail "no test certificate"
secret=ep9_secret_program_text_4711
mkdir -p "$work/bin"
cat > "$work/bin/FuzzilliCli" <<'STUB'
#!/usr/bin/env bash
# A stub: 2 fake REPRL children, statistics, and STUB_CRASHES crash files. STUB_SLEEP: how long it runs.
# STUB_KINDS: more crash files, as the self-test of a shard gets them. STUB_STRAY: a file it writes there.
for a in "$@"; do case "$a" in --storagePath=*) st="${a#--storagePath=}" ;; esac; done
ep9="${!#}"
mkdir -p "$st/crashes/duplicates"
trap 'kill $(jobs -p) 2> /dev/null' EXIT
for _ in 1 2; do (exec -a "$ep9 --reprl" sleep "$STUB_SLEEP") & done
i=0
while [ "$i" -lt "${STUB_CRASHES:-0}" ]; do
  i=$((i + 1))
  d="$st/crashes"
  [ "$i" -le 2 ] || d="$st/crashes/duplicates"
  printf 'const v%s = "%s";\nfuzzilli("x", v%s);\n// CRASH INFO\n// ==========\n// TERMSIG: 6\n// STDERR:\n// ep9: internal error: bad %s (this is an ep9 bug)\n' \
    "$i" "$STUB_SECRET" "$i" "$([ "$i" -le 2 ] && echo tag || echo state)" > "$d/program_$i.js"
done
for k in ${STUB_KINDS:-}; do
  case "$k" in
    planted) sig=6 err="ep9: internal error: fuzzilli('FUZZILLI_CRASH', 0): injected panic (this is an ep9 bug)" ;;
    fault) sig=11 err="ep9: injected fault 1" ;;
    find) sig=11 err="" ;;
    # Nothing in the first run, the planted crash in the second one.
    late) [ -e "$ep9.again" ] || { : > "$ep9.again"; continue; }
      sig=6 err="ep9: internal error: fuzzilli('FUZZILLI_CRASH', 0): injected panic (this is an ep9 bug)" ;;
  esac
  printf 'const v = "%s";\nfuzzilli("FUZZILLI_CRASH", 0);\n// CRASH INFO\n// ==========\n// TERMSIG: %s\n// STDERR:\n// %s\n' \
    "$STUB_SECRET" "$sig" "$err" > "$st/crashes/$k.js"
done
[ -z "${STUB_STRAY:-}" ] || echo "$STUB_SECRET" > "$STUB_STRAY"
echo "Unique Crash Found: $STUB_SECRET"
# Two blocks that a line of another worker cut: in the value of the coverage, and after the programs label.
printf 'Uptime: 0d 0h 1m 0s\nCrashes Found: 1\nCoverage: \n[Worker 1] text\n9.00%%\nTotal Execs: 50\n'
printf 'Uptime: 0d 0h 1m 0s\nCrashes Found: 1\nCoverage: 0.50%%\nTotal Execs: [Worker 1] text\n'
for c in 1.00 2.50; do
  printf 'Uptime: 0d 0h 1m 0s\nCorpus Size: 12\nTotal Samples: 90\nValid Samples Found: 60\nCorrectness Rate: 70.00%% (overall: 66.67%%)\nTimeout Rate: 1.00%% (overall: 1.25%%)\nCrashes Found: 1\nCoverage: %s%%\nAvg. program execution time: 12ms\nFuzzer Overhead: 9.50%%\nTotal Execs: 100\n' "$c"
done
printf 'Uptime: 0d 0h 2m 0s\nCoverage: 7.00%%\nTimeout Rate: 1.0\nTotal Execs: \n'
wait
STUB
printf '#!/bin/sh\necho "ep9 0.0.0"\necho "features jit; preset jit"\n' > "$work/bin/ep9"
chmod +x "$work/bin/FuzzilliCli" "$work/bin/ep9"
printf 'commit=%s\ndirty=false\n' "$commit" > "$work/bin/SOURCE"
shard() { # <name> <crashes> <seconds> <command and its arguments>
  local name="$1" crashes="$2" secs="$3"
  shift 3
  # An ep9 of its own: a shard counts and stops its REPRL children by this path. The shard `t1` has only
  # the tier-stress build, which mode t1 must take.
  local file=ep9 mode=t1-force
  [ "$name" != t1 ] || { file=ep9-tier-stress mode=t1; }
  mkdir -p "$work/bin/$name" && cp "$work/bin/ep9" "$work/bin/$name/$file"
  STUB_CRASHES="$crashes" STUB_SLEEP="$secs" STUB_SECRET="$secret" EP9="$work/bin/$name/ep9" FUZZILLI="$work/bin/FuzzilliCli" \
    EP9_SOURCE="$work/bin/SOURCE" FUZZ_SEAL_TO="$work/cert.pem" JOBS=2 COUNTED=true FUZZ_CHILD_SAMPLE_S=1 \
    FUZZ_BOX="gh-linux-x64-$name" FUZZ_SESSION=1-1 MODE="$mode" bash "$here/shard.sh" "$@"
}
up() { echo "$work/res/fuzzilli-linux-x64-$1"; }
no_leak() { ! grep -rqaF "$secret" "$@" || fail "the crash program is in: $*"; }

# Read at the end, they run beside the others: the self-test of a shard with the planted crash (and a
# mutation of it), with one that comes only in the second run, with a find beside it, with a find alone; a
# file that may not leave; the build of mode t1.
later() { # <name> <kinds> <stray file or ""> <command and its arguments>
  local name="$1" kinds="$2" stray="$3"
  shift 3
  { STUB_KINDS="$kinds" STUB_STRAY="$stray" shard "$name" 0 5 "$@" > "$work/log-$name" 2>&1; echo $? > "$work/rc-$name"; } &
}
later planted "planted fault" "" self-test "$work/p-planted" "$work/up-planted"
later late "late" "" self-test "$work/p-late" "$work/up-late"
later both "planted fault find" "" self-test "$work/p-both" "$work/up-both"
later find "find" "" self-test "$work/p-find" "$work/up-find"
later stray "" "$work/up-stray/note.txt" run 1 "$work/p-stray" "$work/up-stray"
later t1 "" "" run 1 "$work/p-t1" "$work/up-t1"

shard 01 0 5 run 1 "$work/p1" "$(up 01)" > "$work/log1" 2>&1 || { cat "$work/log1"; fail "a clean shard: exit $?"; }
jq -e '.verdict == "PASS" and .programs == 100 and .samples == 90 and .valid_samples == 60 and .valid_percent == 66.67
  and .timeout_percent == 1.25 and .coverage_first == 1 and .coverage_last == 2.5 and .sealed == [] and .mode == "t1-force"' \
  "$(up 01)/numbers.json" > /dev/null || fail "the numbers of a clean shard: $(cat "$(up 01)/numbers.json")"
jq -e --arg c "$commit" '.commit == $c and .dirty == false and .counted and .child_seconds > 0 and .crashes == []' \
  "$(up 01)/record.json" > /dev/null || fail "the record of a clean shard: $(cat "$(up 01)/record.json")"

shard 02 4 5 run 1 "$work/p2" "$(up 02)" > "$work/log2" 2>&1
rc=$?
[ "$rc" -eq 3 ] || { sed "s/$secret/SECRET/g" "$work/log2"; fail "a shard with crash files: exit $rc, expected 3"; }
no_leak "$work/log2" "$(up 02)"
jq -e '.verdict == "CRASH" and .crash_files == 2 and .crash_files_no_new_edge == 2 and (.sealed | length) == 5' \
  "$(up 02)/numbers.json" > /dev/null || fail "the numbers of a shard with crash files: $(cat "$(up 02)/numbers.json")"
[ "$(jq '.crashes | length' "$(up 02)/record.json")" = 2 ] || fail "the record has not the 2 crash ids (one is of the files with no new edge)"
[ -z "$(find "$work/p2/run/storage/crashes" -name '*.js')" ] || fail "a plain crash program is left"
n=0
for f in "$(up 02)"/sealed/*.p7m; do
  openssl cms -decrypt -inform DER -in "$f" -inkey "$work/key.pem" -out "$work/open" 2> /dev/null || fail "a sealed file does not open"
  case "$f" in
    */triage-*) grep -q '^triage.sh: 4 file(s), 2 group(s)' "$work/open" || fail "the sealed triage text is wrong" ;;
    *) grep -qF "$secret" "$work/open" || fail "a sealed file is not the crash program" ;;
  esac
  h="$(openssl dgst -sha256 -r "$work/open" | cut -d' ' -f1)"
  case "$f" in *"-$h.p7m") n=$((n + 1)) ;; *) fail "the name of a sealed file is not the hash of its content" ;; esac
done
[ "$n" -eq 5 ] || fail "$n sealed files opened, expected 5"
echo "infra/fuzz self-test: a crash program leaves sealed only, and opens to the same bytes"

# A run that is cut: the step is stopped, then `finish` writes the record.
shard 03 1 60 run 1 "$work/p3" "$(up 03)" > "$work/log3" 2>&1 &
pid=$!
sleep 6
pkill -KILL -P "$pid" 2> /dev/null
kill -KILL "$pid" 2> /dev/null
wait "$pid" 2> /dev/null
[ ! -e "$(up 03)/record.json" ] || fail "the cut run has a record before finish"
shard 03 1 60 finish "$work/p3" "$(up 03)" > "$work/log3b" 2>&1
rc=$?
[ "$rc" -eq 3 ] || { sed "s/$secret/SECRET/g" "$work/log3b"; fail "finish of a cut run with a crash: exit $rc, expected 3"; }
no_leak "$work/log3" "$work/log3b" "$(up 03)"
jq -e '.child_seconds >= 2 and .child_seconds <= 2 * .seconds and .seconds <= 12 and (.crashes | length) == 1' "$(up 03)/record.json" > /dev/null ||
  fail "the record of a cut run: $(cat "$(up 03)/record.json")"
jq -e '.verdict == "CRASH" and .run_sh == "cut" and (.sealed | length) == 2' "$(up 03)/numbers.json" > /dev/null ||
  fail "the numbers of a cut run: $(cat "$(up 03)/numbers.json")"
shard 03 1 60 finish "$work/p3" "$(up 03)" > /dev/null 2>&1 || fail "a second finish: exit $?"
# The same, but cut after the last crash file was sealed: the sealed files say that there was a crash.
# There are 1,800 of them, more names than one argument of a command takes (128 KiB).
cp -r "$(up 03)" "$work/up-many" && rm "$work/up-many/numbers.json"
for i in $(seq 1799); do cp "$(find "$(up 03)/sealed" -name 'program-*' | head -n 1)" "$work/up-many/sealed/program-$(printf '%064d' "$i").p7m"; done
shard 03 1 60 finish "$work/p3" "$work/up-many" > "$work/log-many" 2>&1
rc=$?
{ [ "$rc" -eq 3 ] && jq -e '.verdict == "CRASH" and .crash_files == 1800 and (.sealed | length) == 1801' "$work/up-many/numbers.json" > /dev/null; } ||
  fail "finish of a run that was cut after the sealing: exit $rc, $(head -c 300 "$work/up-many/numbers.json")"
echo "infra/fuzz self-test: a cut run has a record of what ran"

# ---- the shards that ran beside these ----
wait
is() { [ "$(cat "$work/rc-$1")" -eq "$2" ] || { sed "s/$secret/SECRET/g" "$work/log-$1"; fail "the shard '$1': exit $(cat "$work/rc-$1"), expected $2"; }; }
for s in planted late; do
  is "$s" 0
  [ ! -e "$work/up-$s" ] || fail "the self-test of a shard let a planted crash out ($s)"
done
for s in both find; do
  is "$s" 1
  grep -q 'FAILED: 1 crash file(s) that nobody planted (t1-force)' "$work/log-$s" || fail "the self-test of a shard does not name its find ($s)"
  out="$(find "$work/up-$s" -type f | sed 's|.*/||; s/-.*//' | LC_ALL=C sort | tr '\n' ' ')"
  [ "$out" = "program triage " ] || fail "a find of the self-test did not come out alone ($s): $out"
  openssl cms -decrypt -inform DER -in "$(find "$work/up-$s/sealed" -name 'program-*')" -inkey "$work/key.pem" -out "$work/open" 2> /dev/null || fail "a find does not open"
  { grep -q 'TERMSIG: 11' "$work/open" && ! grep -q 'injected' "$work/open"; } || fail "the sealed file is not the find ($s)"
done
is stray 1
[ ! -e "$work/up-stray/note.txt" ] || fail "a stray file is left in the upload folder"
jq -e '.verdict == "FAIL" and .why == "a file that may not leave was in the upload folder"' "$work/up-stray/numbers.json" > /dev/null ||
  fail "the numbers of a shard with a stray file: $(cat "$work/up-stray/numbers.json")"
is t1 0
{ jq -e '.mode == "t1"' "$work/up-t1/numbers.json" && jq -e '.child_seconds > 0' "$work/up-t1/record.json"; } > /dev/null ||
  fail "mode t1 did not run the tier-stress build: $(cat "$work/up-t1/numbers.json")"
no_leak "$work"/log-* "$work"/up-*
echo "infra/fuzz self-test: a crash that nobody planted comes out of the self-test of a shard"

# ---- the summary ----
# The jobs of the run as GitHub lists them. A shard whose machine went away: its running step has failed, and
# the later steps are skipped, also the upload with always() (run 52039442717). The names are those of fuzz.yml.
yml="$here/../../.github/workflows/fuzz.yml"
# shellcheck disable=SC2016 # the text of fuzz.yml
for n in 'fuzzilli ${{ matrix.system }}-${{ matrix.shard }} ${{ matrix.mode }}' 'Output rule self-test (a planted crash comes out sealed only)' \
  Campaign 'Finish a cut run' 'The record and the numbers'; do
  [ "$(sed -n '/^  fuzzilli-shard:/,/^  fuzzilli-summary:/p' "$yml" | grep -cF "name: $n")" -ge 1 ] || fail "fuzz.yml has no name '$n', which summary.sh reads"
done
jobs() { # <conclusion of the campaign> <conclusion of the upload>
  jq -n --arg c "$1" --arg u "$2" '[range(1; 4) as $i | {name: "fuzzilli linux-x64-0\($i) t1-force", url: "https://example.org/job/\($i)",
    steps: [{name: "Set up job", conclusion: "success"}, {name: "Campaign", conclusion: $c}, {name: "The record and the numbers", conclusion: $u}]}]' > "$work/jobs.json"
}
jobs failure skipped
sum() { # <shards> <need> <expected exit> <expected text>
  bash "$here/plan.sh" "$commit" 120 2 "$1" t1-force true "$2" false > "$work/sum.json" || fail "plan.sh for the summary"
  bash "$here/summary.sh" "$work/sum.json" "$work/res" "$work/records" "$work/jobs.json" > "$work/sum.md"
  local rc=$?
  [ "$rc" -eq "$3" ] || { cat "$work/sum.md"; fail "summary.sh ($1, need '$2'): exit $rc, expected $3"; }
  grep -qE "$4" "$work/sum.md" || { cat "$work/sum.md"; fail "summary.sh ($1, need '$2'): no '$4'"; }
  no_leak "$work/sum.md"
}
sum "linux-x64=1" "" 0 'verdict=PASS linux-x64=PASS$'
sum "linux-x64=1" "" 0 '^SEALED FILES: 0 \(\)$'
sum "linux-x64=1" "linux-x64=1" 1 'verdict=FAIL linux-x64=FAIL$'
sum "linux-x64=3" "" 3 'verdict=CRASH linux-x64=CRASH$'
sum "linux-x64=3" "" 3 '^Crash ids: 2$'
sum "linux-x64=1 linux-arm64=1" "" 1 '\| linux-arm64 \| FAIL \| 1 \| 0 \| - \| 0 \| 0 \| 0 \| 01: no numbers, and its job is not in the list of the run \|'
sum "linux-x64=1" "" 0 '^\| \[linux-x64-01\]\(https://example\.org/job/1\) \| t1-force \| PASS \| 0 \| [0-9.]+ \| 1\.3 \| 0 \|$'
[ "$(find "$work/records" -name '*.json' | wc -l | tr -d ' ')" = 3 ] || fail "summary.sh: not 3 records"
# A lost shard is no fault when the hours are there; a record of a changed tree has no hours.
jq -c '.cpu_hours = 5' "$(up 01)/record.json" > "$work/r" && mv "$work/r" "$(up 01)/record.json"
mv "$(up 02)" "$work/away2"
mv "$(up 03)" "$work/away3"
sum "linux-x64=3" "linux-x64=4" 0 '\| linux-x64 \| PASS \| 3 \| 5 \| 4 \| 100 \| 0 \| 02, 03 \| 0 \|'
sum "linux-x64=3" "linux-x64=4" 0 '^Lost shards: 2 \(\[linux-x64-02\]\(https://example\.org/job/2\), \[linux-x64-03\]\(https://example\.org/job/3\)\)'
# A clean shard whose upload failed is lost too. One that failed and whose files did not come out is not, and
# neither is one that nothing explains.
jobs success failure
sum "linux-x64=3" "linux-x64=4" 0 '^Lost shards: 2 '
jobs failure failure
sum "linux-x64=3" "linux-x64=4" 1 '02: a step failed, and its numbers did not come out; 03: a step failed'
echo '[]' > "$work/jobs.json"
sum "linux-x64=3" "linux-x64=4" 1 '02: no numbers, and its job is not in the list of the run'
rm "$work/jobs.json"
sum "linux-x64=3" "linux-x64=4" 1 'verdict=FAIL linux-x64=FAIL$'
jobs failure skipped
sum "linux-x64=1" "" 0 '^Lost shards: 0$'
sum "linux-x64=1" "" 0 '^Shards with more than 6% timeouts: 0$'
# But a lost shard with a crash is a CRASH: by its record, or by its sealed files alone.
mkdir -p "$(up 02)" && cp "$work/away2/record.json" "$(up 02)/"
sum "linux-x64=3" "linux-x64=4" 3 'verdict=CRASH linux-x64=CRASH$'
cp "$work/up-many/numbers.json" "$(up 02)/"
sum "linux-x64=3" "linux-x64=4" 3 '^SEALED FILES: 1801 '
rm -rf "$(up 02)" && cp -r "$work/away2/sealed" "$work/res/fuzzilli-sealed-linux-x64-02"
sum "linux-x64=3" "linux-x64=4" 3 'verdict=CRASH linux-x64=CRASH$'
rm -rf "$work/res/fuzzilli-sealed-linux-x64-02"
jq -c '.dirty = true' "$(up 01)/record.json" > "$work/r" && mv "$work/r" "$(up 01)/record.json"
sum "linux-x64=3" "linux-x64=4" 1 'total_cpu_h=0 verdict=FAIL'
sum "linux-x64=1" "" 1 '01: the record is of another commit or a changed tree'
jq -c '.timeout_percent = 6.4' "$(up 01)/numbers.json" > "$work/n" && mv "$work/n" "$(up 01)/numbers.json"
sum "linux-x64=1" "" 1 '^Shards with more than 6% timeouts: 1 \(linux-x64-01 t1-force 6\.4%\)$'
rm "$(up 01)/record.json"
sum "linux-x64=1" "" 1 '01: no record came out'
echo "infra/fuzz self-test: ok (plan, shard, cut run, summary)"
