#!/usr/bin/env bash
# One shard of a Fuzzilli campaign on a GitHub machine (fuzz.yml, tool fuzzilli), and the self-test
# before it. The repository is public, so the rule of fuzz/README.md holds: the log shows counts,
# hashes and numeric statistics; a crash program leaves the machine only sealed; the corpus and the
# Fuzzilli log never leave it.
#
#   infra/fuzz/shard.sh modes                     the names of the modes (the table below)
#   infra/fuzz/shard.sh check <mode>...           exit 2 for a name that is no mode
#   infra/fuzz/shard.sh env <mode>                its settings, to run a crash again (fuzz/README.md)
#   infra/fuzz/shard.sh self-test <plain dir> [<upload dir>]
#                                                 a planted crash through all the steps (about 80 s).
#                                                 A crash that nobody planted is a find: exit 1, and
#                                                 it goes to <upload dir>, sealed
#   infra/fuzz/shard.sh run <minutes> <plain dir> <upload dir>
#   infra/fuzz/shard.sh finish <plain dir> <upload dir>     after a run that was cut
#
# ```text
#   <plain dir>  run/ = infra/fuzz/run.sh's folder: fuzzilli.log, corpus, crash programs.
#                STAYS ON THE MACHINE. No step of fuzz.yml uploads it.
#        │
#        ├─ record.json (names, numbers, hashes) ──────────────┐
#        ├─ numbers out of fuzzilli.log (fixed labels only) ───┼─▶ <upload dir>/  record.json
#        └─ each crash program ─ openssl cms, AES-256, to ─────┘                  numbers.json
#           fuzz/crash-recipient.pem, then the plain one is deleted               sealed/*.p7m
#   last step: check_upload reads every file of <upload dir>; one that is not of these 3 kinds, or
#   that holds a line of a crash program, is deleted and the shard fails.
# ```
#
# Environment: EP9, FUZZILLI (its .resources folder beside it) and EP9_SOURCE as infra/fuzz/run.sh, MODE,
# JOBS (default nproc), FUZZ_BOX, FUZZ_SESSION, FUZZ_RUNNER, COUNTED, FUZZ_SEAL_TO (default
# fuzz/crash-recipient.pem), FUZZ_WORKER_DELAY (default 20), FUZZ_PLANT=1 (a planted crash in the
# campaign: a test of the way out; such a run is never counted).
#
# | Mode | Engine | `EP9_REPRL_*` |
# |---|---|---|
# | `t0-gc` | T0 with all feedback, the match loop, a GC before every 16th allocation and the heap verifier after it: the form of the month-end runs (rows M15-FUZZ-H to FUZZ-H-C4) | `GC_STRESS=16` |
# | `t0` | T0 as `ep9 <file>` runs it | `TIER=interpreter DISPATCH=sibling` |
# | `lazy` | the same; the script, eval code and `Function()` bodies are lazy units, each checked against its eager unit | `+ LAZY_EVAL=force LAZY_FILES=force` |
# | `t1` | sampled T1, form T, in the `tier-stress` build: code from the second sample on, so a function changes from T0 to T1 in the middle of a program; hot RegExp programs get machine code | `TIER=baseline DISPATCH=sibling` |
# | `t1-force` | each function in T1 at its first call, form T; each RegExp program in machine code | `TIER=force DISPATCH=sibling` |
# | `t1-force-gc` | the same with GC stress | `+ GC_STRESS=16` |
# | `t1-nested` | the same with form N, the form of T1 under the match loop | `TIER=force DISPATCH=match GC_STRESS=16` |
#
# All modes run a build of infra/fuzz/build-ep9.sh: debug assertions and overflow checks are on. `t1`
# takes "$EP9-tier-stress" (`build-ep9.sh --tier-stress`), the others "$EP9".
#
# Seeds: Fuzzilli has no seed option. Swift's SystemRandomNumberGenerator asks the kernel
# (getrandom) for each random number, so every shard does other work, and no run can be repeated from
# a number. What can be repeated is a crash: its program is in the sealed file.
#
# Exit: 0 PASS. 3 CRASH: crash files, every one sealed. 1 FAIL: another fault (the verdict names it).
# 2 bad usage.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cert="${FUZZ_SEAL_TO:-$root/fuzz/crash-recipient.pem}"
modes="t0-gc t0 lazy t1 t1-force t1-force-gc t1-nested"

die() { echo "shard.sh: $1" >&2; exit 2; }
sha256() { if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

# The settings of a mode, for the REPRL child (the ep9 profile forwards them).
set_mode() {
  unset EP9_REPRL_GC_STRESS EP9_REPRL_PRESET EP9_REPRL_HEAP_MB EP9_REPRL_STACK_MB EP9_REPRL_GENERATIONAL
  unset EP9_REPRL_TIER EP9_REPRL_DISPATCH EP9_REPRL_LAZY_EVAL EP9_REPRL_LAZY_FILES
  case "$1" in
    t0-gc) export EP9_REPRL_GC_STRESS=16 ;;
    t0) export EP9_REPRL_TIER=interpreter EP9_REPRL_DISPATCH=sibling ;;
    lazy)
      export EP9_REPRL_TIER=interpreter EP9_REPRL_DISPATCH=sibling
      export EP9_REPRL_LAZY_EVAL=force EP9_REPRL_LAZY_FILES=force
      ;;
    t1) export EP9_REPRL_TIER=baseline EP9_REPRL_DISPATCH=sibling ;;
    t1-force) export EP9_REPRL_TIER=force EP9_REPRL_DISPATCH=sibling ;;
    t1-force-gc) export EP9_REPRL_TIER=force EP9_REPRL_DISPATCH=sibling EP9_REPRL_GC_STRESS=16 ;;
    t1-nested) export EP9_REPRL_TIER=force EP9_REPRL_DISPATCH=match EP9_REPRL_GC_STRESS=16 ;;
    *) return 1 ;;
  esac
}

settings() { compgen -A export EP9_REPRL_ | while read -r v; do printf '%s=%s ' "$v" "${!v}"; done; }

# The lines of infra/fuzz/run.sh that may be seen: its own lines, the coverage lines, the hash and the
# name of a crash file, and the record.
run_lines='^(run\.sh: .*|[0-9dhms ]+  coverage [0-9]+(\.[0-9]+)?%  crashes [0-9]+  execs [0-9]+|  [0-9a-f]{64}  [A-Za-z0-9._-]+|\{"schema":"ep9-fuzz/v1".*)$'

# The line of a crash file whose crash was asked for by `fuzzilli('FUZZILLI_CRASH', n)` (reprl.rs).
planted="^// ep9: (internal error: fuzzilli\\('FUZZILLI_CRASH', 0\\): injected panic|injected fault [12]\$)"

# seal <plain file> <kind>: <sealed dir>/<kind>-<sha256>.p7m, then the plain file is deleted (the form
# of fuzz/scripts/run.sh). A file that does not seal stays where it is, and the shard fails.
seal() {
  local h t
  h="$(sha256 "$1")"
  t="$sealed/.$2-$h.part"
  if openssl cms -encrypt -binary -aes256 -outform DER -in "$1" -out "$t" "$cert" > /dev/null 2>&1 &&
    mv -f "$t" "$sealed/$2-$h.p7m"; then
    rm -f "$1"
    return 0
  fi
  rm -f "$t"
  echo "  seal failed: $2 sha256:$h (the plain file stays on the machine)"
  return 1
}

# One number of the statistics in fuzzilli.log: the first number behind a fixed label, in the last line
# that has one (a log line of another worker can cut a line of the block).
stat() {
  local v
  v="$(awk -v l="$1" 'index($0, l) == 1 && substr($0, length(l) + 1) ~ /^ *[0-9]/ { v = substr($0, length(l) + 1) } END { print v }' "$plain/run/fuzzilli.log" 2> /dev/null |
    grep -oE '[0-9]+(\.[0-9]+)?' | head -n 1)"
  printf '%s' "${v:-null}"
}
overall() { # the share of all samples since the start: "<label> x% (overall: y%)"
  local v
  v="$(grep -aE "^$1 .*overall: [0-9]" "$plain/run/fuzzilli.log" 2> /dev/null | tail -n 1 | grep -oE 'overall: [0-9]+(\.[0-9]+)?' | grep -oE '[0-9.]+$')"
  printf '%s' "${v:-null}"
}

cpu_now() { awk '/^cpu / { b = $2 + $3 + $4 + $7 + $8 + $9; print b, b + $5 + $6 }' /proc/stat 2> /dev/null; }
mem_used() { awk '/^MemTotal:/ { t = $2 } /^MemAvailable:/ { a = $2 } END { print int((t - a) / 1024) }' /proc/meminfo 2> /dev/null; }

# After run.sh ended or was cut: numbers.json, record.json, the sealed crash programs, the verdict.
post() { # <exit code of run.sh, or "cut">
  local rc="$1" f n=0 dup=0 bad=0 first=null last=null half=null lines=0 verdict why="" busy=null peak=null
  local left kids=0 record=no names was
  mkdir -p "$up"
  sealed="$up/sealed"
  mkdir -p "$sealed"
  # The crash files that a first try sealed before it was cut (`finish`): the plain ones are gone.
  was="$(find "$sealed" -name 'program-*.p7m' -o -name 'double-*.p7m' | wc -l | tr -d ' ')"
  [ -f "$plain/run/coverage.log" ] && lines="$(wc -l < "$plain/run/coverage.log" | tr -d ' ')"
  if [ "$lines" -gt 0 ]; then
    first="$(head -n 1 "$plain/run/coverage.log" | awk '{ print $6 + 0 }')"
    last="$(tail -n 1 "$plain/run/coverage.log" | awk '{ print $6 + 0 }')"
    half="$(grep -m 1 '^0d 0h 30m ' "$plain/run/coverage.log" | awk '{ print $6 + 0 }')"
  fi
  if [ -s "$plain/cpu.start" ] && [ -s "$plain/cpu.last" ]; then
    busy="$(cat "$plain/cpu.start" "$plain/cpu.last" | awk 'NR == 1 { b = $1; t = $2 } NR == 2 && $2 > t { printf "%.1f", 100 * ($1 - b) / ($2 - t) }')"
  fi
  [ -s "$plain/mem" ] && peak="$(sort -n "$plain/mem" | tail -n 1)"
  if [ -f "$plain/run/record.json" ]; then
    record=yes
    cp "$plain/run/record.json" "$up/record.json"
    kids="$(jq -r '.children_max' "$up/record.json")"
  fi
  # The crash programs, with their text of the triage (it holds panic texts, which can quote a
  # program). Of the files with no new edge the first 200 leave the machine, their number is exact.
  if [ -d "$plain/run/storage/crashes" ]; then
    n="$(find "$plain/run/storage/crashes" -maxdepth 1 -name '*.js' | wc -l | tr -d ' ')"
    dup="$(find "$plain/run/storage/crashes" -mindepth 2 -name '*.js' | wc -l | tr -d ' ')"
    if [ "$((n + dup))" -gt 0 ]; then
      find "$plain/run/storage/crashes" -name '*.js' -exec grep -ahE '.{12,}' {} + | LC_ALL=C sort -u | head -n 20000 >> "$plain/crash-lines"
      if [ "$cmd" = self-test ]; then
        find "$plain/run/storage/crashes" -name '*.js' -exec grep -LaE "$planted" {} + | while IFS= read -r f; do sha256 "$f"; done > "$plain/finds"
      fi
      bash "$here/triage.sh" "$plain/run/storage/crashes" "$plain/run/storage/crashes/duplicates" > "$plain/triage.txt" 2>&1
      seal "$plain/triage.txt" triage || bad=$((bad + 1))
      while IFS= read -r f; do seal "$f" program || bad=$((bad + 1)); done \
        < <(find "$plain/run/storage/crashes" -maxdepth 1 -name '*.js' | LC_ALL=C sort)
      while IFS= read -r f; do seal "$f" double || bad=$((bad + 1)); done \
        < <(find "$plain/run/storage/crashes" -mindepth 2 -name '*.js' | LC_ALL=C sort | head -n 200)
    fi
  fi
  left="$(find "$plain/run/storage/crashes" -maxdepth 1 -name '*.js' 2> /dev/null | wc -l | tr -d ' ')"
  if [ "$bad" -gt 0 ] || [ "$left" -gt 0 ]; then verdict=FAIL why="a crash program is not sealed"
  elif [ "$((n + dup + was))" -gt 0 ]; then verdict=CRASH
  elif [ "$record" = no ]; then verdict=FAIL why="no record"
  elif [ "$rc" = cut ]; then verdict=FAIL why="the run was cut"
  elif [ "$kids" = 0 ]; then verdict=FAIL why="no REPRL child"
  elif [ "$rc" != 0 ]; then verdict=FAIL why="run.sh exit $rc"
  else verdict=PASS; fi
  # The names go to jq as a file: one argument of a command takes at most 128 KiB (about 1,700 names).
  names="$(find "$sealed" -name '*.p7m' | sed 's|.*/||; s|\.p7m$||' | LC_ALL=C sort | jq -R . | jq -cs .)"
  jq -cn --arg box "${FUZZ_BOX:-local}" --arg session "${FUZZ_SESSION:-}" --arg mode "$mode" --arg verdict "$verdict" --arg why "$why" --arg rc "$rc" \
    --argjson files "$((n + was))" --argjson doubles "$dup" --slurpfile sealed <(printf '%s' "$names") \
    --argjson execs "$(stat 'Total Execs:')" --argjson samples "$(stat 'Total Samples:')" --argjson valid "$(stat 'Valid Samples Found:')" \
    --argjson vr "$(overall 'Correctness Rate:')" --argjson tr "$(overall 'Timeout Rate:')" --argjson corpus "$(stat 'Corpus Size:')" \
    --argjson ov "$(stat 'Fuzzer Overhead:')" --argjson ms "$(stat 'Avg. program execution time:')" \
    --argjson c1 "$first" --argjson c30 "${half:-null}" --argjson c2 "$last" --argjson busy "${busy:-null}" --argjson peak "${peak:-null}" '
    {schema: "ep9-fuzzilli-shard/v1", box: $box, session: $session, mode: $mode, verdict: $verdict, why: $why, run_sh: $rc,
     crash_files: $files, crash_files_no_new_edge: $doubles, sealed: $sealed[0],
     programs: $execs, samples: $samples, valid_samples: $valid, valid_percent: $vr, timeout_percent: $tr,
     corpus: $corpus, fuzzilli_overhead_percent: $ov, program_ms: $ms,
     coverage_first: $c1, coverage_30_min: $c30, coverage_last: $c2, cpu_busy_percent: $busy, memory_peak_mb: $peak}' \
    > "$up/numbers.json" || { echo "shard.sh: numbers.json was not written"; verdict=FAIL why="no numbers"; }
  if ! check_upload; then
    verdict=FAIL why="a file that may not leave was in the upload folder"
    # numbers.json is older than this check, and the summary reads it.
    [ ! -f "$up/numbers.json" ] || { jq -c --arg why "$why" '.verdict = "FAIL" | .why = $why' "$up/numbers.json" > "$plain/numbers" && mv -f "$plain/numbers" "$up/numbers.json"; }
  fi
  echo "shard: mode=$mode crash_files=$((n + was)) more_with_no_new_edge=$dup sealed=$(find "$sealed" -name '*.p7m' | wc -l | tr -d ' ')"
  [ ! -f "$up/numbers.json" ] || cat "$up/numbers.json"
  echo "shard: verdict=$verdict${why:+ ($why)}"
  case "$verdict" in PASS) return 0 ;; CRASH) return 3 ;; *) return 1 ;; esac
}

# check_upload: every file of the upload folder is a record or numbers (JSON, each string a name, a
# hash or a fixed text) or a CMS envelope, and no file holds a line of a crash program. Another file
# is deleted (status 1), so the upload step cannot take it.
check_upload() {
  local f ok bad=0
  while IFS= read -r f; do
    ok=no
    case "${f#"$up"/}" in
      record.json | numbers.json)
        jq -e '[.. | strings | select(test("^[A-Za-z0-9 ._:,()/-]*$") | not)] | length == 0' "$f" > /dev/null 2>&1 && ok=yes ;;
      sealed/*.p7m)
        [[ "${f##*/}" =~ ^(program|double|triage)-[0-9a-f]{64}\.p7m$ ]] &&
          openssl asn1parse -inform DER -in "$f" 2> /dev/null | head -n 2 | grep -q 'pkcs7-envelopedData' && ok=yes ;;
    esac
    if [ "$ok" = yes ] && [ -s "$plain/crash-lines" ] && grep -qaF -f "$plain/crash-lines" "$f"; then ok=no; fi
    [ "$ok" = yes ] || { rm -f "$f"; bad=$((bad + 1)); }
  done < <(find "$up" -type f -o -type l)
  [ "$bad" -eq 0 ] || echo "shard.sh: $bad file(s) of the upload folder deleted: not a record, numbers or a sealed file"
  [ "$bad" -eq 0 ]
}

run() { # <minutes>
  local rc sampler
  rm -rf "$plain" "$up"
  mkdir -p "$plain" "$up"
  # No core dump program: it would write the memory of a process with a crash program to the disk. (The
  # REPRL child asks for none itself; this is for Fuzzilli.)
  case "$(cat /proc/sys/kernel/core_pattern 2> /dev/null)" in
    '|/bin/false') ;;
    '|'*) sudo -n sysctl -q -w 'kernel.core_pattern=|/bin/false' 2> /dev/null || echo "shard.sh: WARN: core_pattern is a program" ;;
  esac
  ulimit -c 0 2> /dev/null
  cpu_now > "$plain/cpu.start"
  (while [ ! -e "$plain/.stop" ] && kill -0 "$$" 2> /dev/null; do
    cpu_now > "$plain/cpu.new" && mv -f "$plain/cpu.new" "$plain/cpu.last"
    mem_used >> "$plain/mem"
    sleep 15
  done) > /dev/null 2>&1 &
  sampler=$!
  echo "shard: mode=$mode, settings: $(settings)"
  # nice: the 4 jobs fill the 4 cores, and a runner that gets no time to answer GitHub is lost.
  FUZZ_TAG="ep9-${FUZZ_BOX:-local}" FUZZ_WORKER_DELAY="${FUZZ_WORKER_DELAY-20}" nice -n 5 bash "$here/run.sh" "$1" "$plain/run" > "$plain/run.out" 2>&1
  rc=$?
  touch "$plain/.stop"
  kill "$sampler" 2> /dev/null
  wait "$sampler" 2> /dev/null
  # Where Fuzzilli itself stopped, when it did: file and line of its own source, no text.
  grep -aoE '[A-Za-z_]+/[A-Za-z0-9_+]+\.swift:[0-9]+: Fatal error' "$plain/run/fuzzilli.log" 2> /dev/null | tail -n 1 | sed 's/^/  Fuzzilli stopped at /'
  # The coverage lines come each minute: the first 5, then one in 10.
  grep -aE "$run_lines" "$plain/run.out" | awk '/  coverage / { if (++n > 5 && n % 10) next } { print "  " $0 }'
  post "$rc"
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
case "$cmd" in
  modes) echo "$modes"; exit 0 ;;
  check)
    [ $# -gt 0 ] || die "check needs a mode"
    for m in "$@"; do set_mode "$m" || die "no mode '$(printf '%s' "$m" | tr -c 'A-Za-z0-9._-' '?')' (one of: $modes)"; done
    exit 0
    ;;
  env)
    [ $# -eq 1 ] || die "env needs one mode"
    set_mode "$1" || die "no such mode (one of: $modes)"
    settings
    echo
    exit 0
    ;;
  self-test | run | finish) ;;
  *) die "usage: shard.sh modes | check <mode>... | env <mode> | self-test <plain dir> [<upload dir>] | run <minutes> <plain dir> <upload dir> | finish <plain dir> <upload dir>" ;;
esac
mode="${MODE:-t0-gc}"
set_mode "$mode" || die "MODE is no mode (one of: $modes)"
for c in jq openssl awk pgrep; do command -v "$c" > /dev/null 2>&1 || die "no $c"; done
openssl x509 -in "$cert" -noout > /dev/null 2>&1 || die "FUZZ_SEAL_TO is not a certificate"
unset EP9_FUZZ_PLANT
if [ "$mode" = t1 ]; then
  export EP9="${EP9:-/opt/ep9/bin/ep9}-tier-stress"
fi
case "$cmd" in
  run)
    [ $# -eq 3 ] || die "run needs <minutes> <plain dir> <upload dir>"
    plain="$2" up="$3"
    if [ "${FUZZ_PLANT:-}" = 1 ]; then
      echo "shard: a planted crash is in this campaign: it is a test and is not counted"
      export EP9_FUZZ_PLANT=5 COUNTED=false
    fi
    run "$1"
    exit
    ;;
  finish)
    [ $# -eq 2 ] || die "finish needs <plain dir> <upload dir>"
    plain="$1" up="$2"
    [ ! -f "$up/numbers.json" ] || { echo "shard: the run ended before; nothing to finish"; exit 0; }
    [ -f "$plain/run/run.state" ] || { echo "shard: no run was started"; exit 0; }
    # A cut step can leave Fuzzilli and its children for a moment; Fuzzilli first, it starts new ones.
    for p in fuzzilli ep9; do
      b="$(sed -n "s/^$p=//p" "$plain/run/run.state")"
      pgrep -f "^$(printf '%s' "$b" | sed 's/[][\\.*^$+?(){}|]/\\&/g') --" | while read -r pid; do kill -KILL "$pid" 2> /dev/null; done
      sleep 1
    done
    bash "$here/run.sh" finish "$plain/run" 2>&1 | grep -aE "$run_lines" | grep -v '  coverage '
    post cut
    exit
    ;;
  self-test)
    [ $# -eq 1 ] || [ $# -eq 2 ] || die "self-test needs <plain dir> [<upload dir>]"
    # The real Fuzzilli and the real ep9, with a generator that calls fuzzilli('FUZZILLI_CRASH', 0).
    # The mode is the one of the campaign, so this also shows that its settings start.
    base="$1"
    rm -rf "$base"
    mkdir -p "$base"
    plain="$base/plain" up="$base/up"
    fail() { echo "shard self-test: FAILED: $1"; exit 1; }
    # A heavy generator and no delay: with GC stress a minute has only some hundred programs. In 45 trials
    # a minute gave 1 to 13 crash files, so in a campaign of 100 machines some get none: then once more.
    for min in 1 3; do
      (EP9_FUZZ_PLANT=500 FUZZ_WORKER_DELAY=1 COUNTED=true FUZZ_SESSION=self-test run "$min") > "$base/log" 2>&1
      rc=$?
      [ ! -s "$plain/crash-lines" ] || break
    done
    # A copy of the way out with the crash program in 3 places where it must not get.
    [ -s "$plain/crash-lines" ] || { grep -aE '^(shard|run\.sh|  run\.sh)' "$base/log" | tail -n 12; fail "the planted crash was not found in 1 minute, nor in 3 more"; }
    [ "$rc" -eq 3 ] || fail "exit $rc for a run with a crash, expected 3"
    ! grep -qaF -f "$plain/crash-lines" "$base/log" || fail "the log holds a line of the crash program"
    # A find goes out, with the text of the triage. (Of more than 200 files with no new edge one can
    # have no sealed file: then all go out.)
    if [ -s "$plain/finds" ]; then
      if [ $# -eq 2 ]; then
        mkdir -p "$2/sealed" && cp "$up/sealed/triage-"*.p7m "$2/sealed/"
        while IFS= read -r h; do cp "$up/sealed/"*"-$h.p7m" "$2/sealed/" 2> /dev/null || cp "$up/sealed/"*.p7m "$2/sealed/"; done < "$plain/finds"
      fi
      fail "$(wc -l < "$plain/finds" | tr -d ' ') crash file(s) that nobody planted ($mode): a find, sealed in the artifact of this shard"
    fi
    grep -qaF 'FUZZILLI_CRASH' "$plain/crash-lines" || fail "the crash files do not hold the planted crash"
    ! grep -rqaF 'FUZZILLI_CRASH' "$up" || fail "the upload folder holds the crash program"
    [ -z "$(find "$plain/run/storage/crashes" -maxdepth 1 -name '*.js')" ] || fail "a plain crash program is left"
    n="$(find "$up/sealed" -name 'program-*.p7m' | wc -l | tr -d ' ')"
    [ "$n" -ge 1 ] || fail "no sealed crash program"
    f="$(find "$up/sealed" -name 'program-*.p7m' | head -n 1)"
    openssl asn1parse -inform DER -in "$f" 2> /dev/null | grep -q 'aes-256-cbc' || fail "the sealed file is not AES-256"
    jq -e '(.crashes | length) >= 1 and .tool == "fuzzilli" and .child_seconds > 0' "$up/record.json" > /dev/null || fail "the record has no crash id or no child"
    printf 'fuzzilli("FUZZILLI_CRASH", 0)\n' > "$up/sealed/program-$(printf '%064d' 0).p7m"
    printf '{"schema":"x","note":"a\\"b"}\n' > "$up/numbers.json"
    printf 'x\n' > "$up/fuzzilli.log"
    if check_upload > /dev/null; then fail "check_upload let a plain file through"; fi
    [ ! -e "$up/fuzzilli.log" ] && [ ! -e "$up/numbers.json" ] && [ ! -e "$up/sealed/program-$(printf '%064d' 0).p7m" ] ||
      fail "check_upload left a plain file"
    echo "shard self-test: ok ($mode): a planted crash came out sealed only ($n file(s)); no line of it in the log or the upload folder; $(jq -r '.children_max' "$up/record.json") REPRL children"
    rm -rf "$base"
    ;;
esac
