#!/usr/bin/env bash
# Runs Fuzzilli (the ep9 profile) on `ep9 --reprl` for <minutes> and writes the coverage lines
# to a log. Mutation run: only inside the infra/fuzz image on Cloudflare, never on the Mac
# (plan v9 rule 23, V9-A6).
#
#   infra/fuzz/run.sh <minutes>|finish [<out dir>]     out dir default /work/fuzz-out (made fresh)
#
# Environment: EP9 (default /opt/ep9/bin/ep9; the jitless build is /opt/ep9/bin/ep9-jitless,
# $EP9_JITLESS in the image), FUZZILLI (default /opt/fuzzilli/bin/FuzzilliCli), JOBS (Fuzzilli
# --jobs, default nproc), FUZZ_TAG (Fuzzilli --tag, default ep9-<hostname>). The ep9 profile
# forwards the EP9_REPRL_* settings of crates/ep9_cli/src/reprl.rs (heap, stack, GC stress, lazy
# code, tier, dispatch, and EP9_REPRL_PRESET: jit | jitless) from this environment to the REPRL child.
# The effective preset (the one the child runs): EP9_REPRL_PRESET when set, else the build's
# own (line 2 of `$EP9 --version`). A setting the child would refuse (jit on a jitless build,
# or any value but jit and jitless) is exit 2 before Fuzzilli starts. The record writes it as
# `preset` (none when the build line names no preset and nothing is set).
# The ep9-fuzz/v1 record (fuzz/scripts/record.sh; plan v10 §2.7):
#   FUZZ_BOX      box name in the campaign id (default the hostname)
#   FUZZ_SESSION  session name in the campaign id (default the UTC start time, HHMMSS)
#   COUNTED       true | false (default false); true only for a run pre-registered by a
#                 decisions-log row (plan rule 41)
#   EP9_SOURCE    the source file of the image (default /opt/ep9/SOURCE: commit=, dirty=)
#   FUZZ_CHILD_SAMPLE_S  seconds between two counts of the REPRL children (1..60, default 5;
#                 set but empty is exit 2)
#   FUZZ_CLOCK_FILE  tests only: a file in the /proc/uptime form, read in place of /proc/uptime
# Target: `reprl-jitless` when line 2 of `$EP9 --version` says "preset jitless" (the jitless
# build), else `reprl`.
# Campaign id: fz-<UTC date YYYYMMDD>-<box>-<session>, one per box session (m1-exit counts each
# id once). cpu_hours = the child-seconds / 3600 (plan v21 §8.3: CPU-h from the REPRL children
# seen). While FuzzilliCli runs, a sampler counts the `$EP9 --reprl` processes (the REPRL children)
# every FUZZ_CHILD_SAMPLE_S s. The child-seconds = the sum over the samples of the count (at most
# JOBS) x the sample interval (the measured time to the next sample; for the last sample, the time
# to the FuzzilliCli end), at most 2 x FUZZ_CHILD_SAMPLE_S per sample: a longer gap (the sampler
# stopped, a VM pause) is credited 2 intervals only and prints a WARN line, so a gap can lose
# child-seconds but never add them. The run start, each sample and the run end read one clock:
# the whole seconds since boot (/proc/uptime, which NTP does not step), or `date +%s` where there
# is no /proc/uptime (macOS). `seconds` in the record is end - start on that clock, so the
# child-seconds are at most seconds x JOBS (record.sh's bound) by construction. Fuzzilli starts
# its workers in steps, so the first minutes show fewer children than JOBS (M15-FUZZ-H x64: 12
# of 24 at 300 s, 24 later): the child-seconds count this ramp as it ran, and seconds x JOBS does
# not. The record also writes the max and the mean of the count (`children_max`,
# `children_mean`); `workers` stays JOBS. A max under JOBS prints a WARN line. No child seen at
# all (a stub FuzzilliCli, or no pgrep) writes 0 child-seconds, and a COUNTED=true run is then
# written counted false. Crash ids: the triage group ids of all crash files (triage.sh --ids). A
# FuzzilliCli exit other than 0, or no coverage line, writes counted false. An image with no
# source commit writes commit "unknown" and no `dirty` field: m1-exit does not count it.
#
# <out dir>/fuzzilli.log   everything Fuzzilli prints (it holds program text: keep it on the box)
# <out dir>/storage/       Fuzzilli's storage: crashes/, corpus/, settings.json
# <out dir>/coverage.log   one line per stats print (every 60 s):
#                          <uptime>  coverage <c>%  crashes <n>  execs <n>
# <out dir>/children.tsv   one line per child count: <clock seconds> <REPRL children> (numbers)
# <out dir>/record.json    the ep9-fuzz/v1 record of this session (names, numbers, hashes)
# Prints the coverage lines, the REPRL children line, then the crash count and the SHA-256 of
# each crash file, then the record (no program text, plan v9 rule 14).
#
# Exit 0: FuzzilliCli ended normally and coverage grew from the first coverage line to the last.
# FuzzilliCli ends normally with exit 0 when --maxRuntime is reached (ShutdownReason.finished);
# a fatal error is exit 255 (-1, "Aborting execution after a fatal error."), and the watchdog
# below makes 124 (SIGINT at the limit) or 137 (SIGKILL 60 s later). Exit 1: a nonzero FuzzilliCli
# exit, or coverage did not grow, or fewer than 2 lines. Exit 2: bad usage, or Fuzzilli wrote no
# coverage line (start-up tests failed). A failure prints the exit code, its cause, the coverage
# lines and the crash hashes; the program text stays in fuzzilli.log on the box. A record that
# cannot be written is exit 2.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
record_sh="$here/../../fuzz/scripts/record.sh"

minutes="${1:-}"
out="${2:-/work/fuzz-out}"
case "$minutes" in finish) ;;
  '' | *[!0-9]* | 0) echo "usage: infra/fuzz/run.sh <minutes>|finish [<out dir>]" >&2; exit 2 ;;
esac
ep9="${EP9:-/opt/ep9/bin/ep9}"
fuzzilli="${FUZZILLI:-/opt/fuzzilli/bin/FuzzilliCli}"
jobs="${JOBS:-$(nproc)}"
tag="${FUZZ_TAG:-ep9-$(hostname)}"
for f in "$ep9" "$fuzzilli"; do
  [ -x "$f" ] || { echo "run.sh: $f is not an executable" >&2; exit 2; }
done
[ -f "$record_sh" ] || { echo "run.sh: $record_sh is missing" >&2; exit 2; }
case "$jobs" in '' | *[!0-9]* | 0) echo "run.sh: JOBS must be a whole number >= 1" >&2; exit 2 ;; esac
sample_s="${FUZZ_CHILD_SAMPLE_S-5}"
# No leading 0 ("00" would make `sleep 00`, no pause), and at most 60 (the gap cap below is 2 x it).
case "$sample_s" in
  '' | *[!0-9]* | 0*) echo "run.sh: FUZZ_CHILD_SAMPLE_S must be a whole number 1..60" >&2; exit 2 ;;
esac
[ "${#sample_s}" -le 2 ] && [ "$sample_s" -le 60 ] ||
  { echo "run.sh: FUZZ_CHILD_SAMPLE_S must be a whole number 1..60" >&2; exit 2; }
command -v pgrep > /dev/null 2>&1 || echo "run.sh: WARN: no pgrep: no REPRL child can be counted"
counted="${COUNTED:-false}"
case "$counted" in true | false) ;; *) echo "run.sh: COUNTED must be true or false" >&2; exit 2 ;; esac
# Campaign id parts: letters, digits, '.' and '-' only (any other character becomes '-').
box="$(printf '%s' "${FUZZ_BOX:-$(hostname)}" | tr -c 'A-Za-z0-9.-' '-')"
session="$(printf '%s' "${FUZZ_SESSION:-$(date -u +%H%M%S)}" | tr -c 'A-Za-z0-9.-' '-')"
campaign="fz-$(date -u +%Y%m%d)-$box-$session"
# The source state that the image was built from (infra/fuzz/Dockerfile writes it).
source_file="${EP9_SOURCE:-/opt/ep9/SOURCE}"
src_commit=unknown src_dirty=unknown
if [ -f "$source_file" ]; then
  src_commit="$(sed -n 's/^commit=//p' "$source_file" | head -1)"
  src_dirty="$(sed -n 's/^dirty=//p' "$source_file" | head -1)"
fi
case "$src_commit" in *[!0-9a-f]* | '') src_commit=unknown ;; esac
[ "${#src_commit}" -eq 40 ] || src_commit=unknown
case "$src_dirty" in true | false) ;; *) src_dirty=unknown ;; esac
[ "$src_commit" = unknown ] && src_dirty=unknown
# The build line of the binary ("features <list>; preset <name>"; ep9_vm::build_info).
build="$("$ep9" --version 2>/dev/null | sed -n 2p)"
case "$build" in
  *"; preset jitless") target=reprl-jitless ;;
  *) target=reprl ;;
esac
# The effective preset (as crates/ep9_cli/src/reprl.rs reads EP9_REPRL_PRESET).
case "$build" in
  *"; preset "*) preset="${build##*; preset }" ;;
  *) preset="" ;;
esac
if [ -n "${EP9_REPRL_PRESET+set}" ]; then
  case "$EP9_REPRL_PRESET" in
    jit | jitless) ;;
    *) echo "run.sh: bad EP9_REPRL_PRESET value '$EP9_REPRL_PRESET' (jit, jitless)" >&2; exit 2 ;;
  esac
  if [ "$EP9_REPRL_PRESET" = jit ] && [ "$preset" = jitless ]; then
    echo "run.sh: EP9_REPRL_PRESET=jit needs an ep9 built with the jit feature (this one: $build)" >&2
    exit 2
  fi
  preset="$EP9_REPRL_PRESET"
fi

# Two more settings: FUZZ_WORKER_DELAY = Fuzzilli --workerDelay, the seconds before each of the jobs 2
# to JOBS starts (default: Fuzzilli's own, a random time of 1 to 10 minutes). FUZZ_RUNNER = the field
# `runner` of the record, the name of the host image (default: no field).
worker_delay=()
case "${FUZZ_WORKER_DELAY:-}" in
  '') ;;
  *[!0-9]*) echo "run.sh: FUZZ_WORKER_DELAY must be a whole number" >&2; exit 2 ;;
  *) worker_delay=(--workerDelay="$FUZZ_WORKER_DELAY") ;;
esac
runner="${FUZZ_RUNNER:-}"
kids_pat="^$(printf '%s' "$ep9" | sed 's/[][\\.*^$+?(){}|]/\\&/g') --reprl"

# `run.sh finish`: the record of a cut run (this script was stopped, for example because the job was
# cancelled), from <out dir>/run.state (the settings of the run) and children.tsv. The seconds end at
# the last sample, so the record counts what was seen to run. The crash ids are those of the files
# that are there. A run that has a record is left alone. Exit 2 if a REPRL child still runs.
if [ "$minutes" = finish ]; then
  [ -f "$out/run.state" ] || { echo "run.sh finish: no run was started in $out" >&2; exit 2; }
  [ ! -f "$out/record.json" ] || { echo "run.sh finish: the run has its record"; exit 0; }
  # shellcheck source=/dev/null
  . "$out/run.state"
  ! pgrep -f "$kids_pat" > /dev/null 2>&1 ||
    { echo "run.sh finish: a REPRL child of the run is still there" >&2; exit 2; }
  rc="cut"
  end="$(awk 'END { print $1 + 0 }' "$out/children.tsv")"
  secs=$((end > start ? end - start : 0))
else
rm -rf "$out"
mkdir -p "$out"
echo "run.sh: $minutes min, $jobs jobs, tag $tag, ep9 $(sha256sum "$ep9" | cut -c1-16)"
echo "run.sh: target $target, build ${build:-unknown}, preset ${preset:-unknown} (setting ${EP9_REPRL_PRESET-default})"
echo "run.sh: campaign $campaign, commit $src_commit, dirty $src_dirty, counted $counted"
# The run clock: whole seconds since boot (not stepped by NTP), else the epoch seconds (macOS).
# The source is chosen once; a bad read gives no time (no sample; at the end, no elapsed time).
clock_file="${FUZZ_CLOCK_FILE:-/proc/uptime}"
[ -r "$clock_file" ] || clock_file=""
clock() {
  [ -n "$clock_file" ] || { date +%s; return; }
  local u=""
  read -r u _ < "$clock_file"
  u="${u%%.*}"
  case "$u" in '' | *[!0-9]*) return 1 ;; esac
  printf '%s\n' "$u"
}
start=$(clock) || { echo "run.sh: cannot read the clock $clock_file" >&2; exit 2; }
# The REPRL children seen: Fuzzilli spawns one `$ep9 --reprl` child per job. A sampler counts
# them every $sample_s s while FuzzilliCli runs (numbers only). It stops at the stop file, or
# when this shell is gone.
: > "$out/children.tsv"
for v in minutes ep9 fuzzilli jobs sample_s counted campaign src_commit src_dirty target preset runner start kids_pat; do
  printf '%s=%q\n' "$v" "${!v}"
done > "$out/run.state"
(
  while [ ! -e "$out/.children.stop" ] && kill -0 "$$" 2> /dev/null; do
    k="$(pgrep -c -f "$kids_pat" 2> /dev/null)"
    t="$(clock)" && printf '%s %s\n' "$t" "${k:-0}" >> "$out/children.tsv"
    sleep "$sample_s"
  done
) > /dev/null 2>&1 &
sampler=$!
# --maxRuntime stops Fuzzilli; timeout is only a guard (start-up tests, shutdown).
timeout --signal=INT --kill-after=60 "$((minutes * 60 + 300))" \
  "$fuzzilli" --profile=ep9 --jobs="$jobs" --maxRuntime="${minutes}m" --tag="$tag" \
  ${worker_delay[@]+"${worker_delay[@]}"} \
  --storagePath="$out/storage" "$ep9" > "$out/fuzzilli.log" 2>&1
rc=$?
end=$(clock) || end=$start
secs=$((end - start))
touch "$out/.children.stop"
kill "$sampler" 2> /dev/null
wait "$sampler" 2> /dev/null
rm -f "$out/.children.stop"
fi
case "$rc" in
  0) why="finished: --maxRuntime reached" ;;
  cut) why="the run was cut after $secs s" ;;
  124) why="the watchdog sent SIGINT after $((minutes * 60 + 300)) s: --maxRuntime did not end it" ;;
  137) why="killed by SIGKILL (the watchdog 60 s after its SIGINT, or the kernel)" ;;
  255) why="a Fuzzilli fatal error" ;;
  *) why="an abnormal end" ;;
esac
echo "run.sh: FuzzilliCli exit $rc ($why)"

# A log line of another worker can cut the block: a block with a broken value gives no line.
awk '/^Uptime:/ { u = $2 " " $3 " " $4 " " $5; c = k = "" }
     /^Coverage:/ { c = $2 }
     /^Crashes Found:/ { k = $3 }
     /^Total Execs:/ && u " " c " " k " " $3 ~ /^[0-9]+d [0-9]+h [0-9]+m [0-9]+s [0-9.]+% [0-9]+ [0-9]+$/ {
       printf "%s  coverage %s  crashes %s  execs %s\n", u, c, k, $3 }' \
  "$out/fuzzilli.log" > "$out/coverage.log"
cat "$out/coverage.log"

# The child-seconds of the record: each sample before the FuzzilliCli end holds its count (cut to
# JOBS) until the next sample, the last one until that end, but never more than 2 sample
# intervals (a longer gap is cut to that and counted). Also: the max count, the mean count over
# the sampled time, the first sample with all JOBS (seconds after the start), the number of
# samples, the highest count before the cut and the number of cut gaps.
gap_s=$((2 * sample_s))
read -r kmax kfull kmean kcs ksamples kraw kgaps < <(awk -v s0="$start" -v e="$((start + secs))" \
  -v j="$jobs" -v g="$gap_s" '
  BEGIN { n = 0 }
  $1 + 0 < e { t[n] = $1 + 0; v = $2 + 0; if (v > raw) raw = v; if (v > j) v = j; k[n] = v
               if (v > mx) mx = v; if (full == "" && v >= j) full = $1 - s0; n++ }
  END { for (i = 0; i < n; i++) {
          d = (i + 1 < n ? t[i + 1] : e) - t[i]
          if (d > g) { d = g; gaps++ }
          if (d > 0) { cs += k[i] * d; span += d }
        }
        if (full == "") full = "never"
        printf "%d %s %.2f %.0f %d %d %d\n", mx, full, (span > 0 ? cs / span : 0), cs, n, raw,
          gaps }' \
  "$out/children.tsv")
case "$kmax" in '' | *[!0-9]*) kmax=0 ;; esac
case "$kcs" in '' | *[!0-9]*) kcs=0 ;; esac
case "$kraw" in '' | *[!0-9]*) kraw=0 ;; esac
case "$kmean" in '' | *[!0-9.]*) kmean=0.00 ;; esac
case "$kgaps" in '' | *[!0-9]*) kgaps=0 ;; esac
kcpu="$(awk -v c="$kcs" 'BEGIN { printf "%.4f", c / 3600 }')"
if [ "$kfull" = never ]; then full_txt="never all $jobs"; else full_txt="all $jobs from $kfull s"; fi
echo "run.sh: REPRL children: max $kmax of JOBS $jobs, $full_txt, mean $kmean," \
  "child-seconds $kcs = $kcpu CPU-h ($ksamples samples, every $sample_s s)"
[ "$kraw" -le "$jobs" ] ||
  echo "run.sh: WARN: a count of $kraw REPRL children is over JOBS=$jobs (another ep9 --reprl" \
    "on this box?): each count is cut to JOBS"
[ "$kgaps" -eq 0 ] ||
  echo "run.sh: WARN: $kgaps sample gap(s) over $gap_s s (sampler stopped, VM pause or" \
    "clock step): each credited $gap_s s only"
unc=""
if [ "$kmax" -ge 1 ] && [ "$kmax" -lt "$jobs" ]; then
  echo "run.sh: WARN: at most $kmax REPRL children ran, under JOBS=$jobs (the CPU-h counts the child-seconds)"
elif [ "$kmax" -eq 0 ]; then
  echo "run.sh: WARN: no REPRL child seen: the record has 0 child-seconds"
  [ "$counted" = false ] || unc="no REPRL child seen by the sampler"
fi

crashes=() doubles=0
if [ -d "$out/storage/crashes" ]; then
  while IFS= read -r f; do crashes+=("$f"); done \
    < <(find "$out/storage/crashes" -maxdepth 1 -name '*.js' | sort)
  # Fuzzilli calls a crash with no new edge a duplicate; its cause can be another one.
  doubles="$(find "$out/storage/crashes" -mindepth 2 -name '*.js' | wc -l | tr -d ' ')"
fi
echo "run.sh: ${#crashes[@]} unique crash file(s)"
[ "$doubles" -eq 0 ] || echo "run.sh: $doubles more crash file(s) with no new edge"
for f in ${crashes[@]+"${crashes[@]}"}; do
  echo "  $(sha256sum "$f" | cut -d' ' -f1)  $(basename "$f")"
done

n="$(wc -l < "$out/coverage.log" | tr -d ' ')"

# The ep9-fuzz/v1 record: crash ids are the triage group ids (never a program text).
rec=(--tool fuzzilli --campaign "$campaign" --target "$target" --commit "$src_commit"
  --dirty "$src_dirty" --counted "$counted" --seconds "$secs" --workers "$jobs" --binary "$ep9"
  --child-seconds "$kcs" --children-max "$kmax" --children-mean "$kmean")
[ -z "$preset" ] || rec+=(--preset "$preset")
[ -z "$runner" ] || rec+=(--runner "$runner")
if [ "$((${#crashes[@]} + doubles))" -gt 0 ]; then
  # Folders, not files: a crash that comes again and again can leave more names than a command takes.
  ids="$(bash "$here/triage.sh" --ids "$out/storage/crashes" "$out/storage/crashes/duplicates")" ||
    { echo "run.sh: FAIL: triage.sh --ids failed; no record written"; exit 2; }
  for id in $ids; do rec+=(--crash-id "$id"); done
fi
if [ "$rc" != 0 ] && [ "$rc" != cut ]; then
  rec+=(--uncounted "FuzzilliCli exit $rc")
elif [ "$n" -eq 0 ]; then
  rec+=(--uncounted "no coverage line")
elif [ -n "$unc" ]; then
  rec+=(--uncounted "$unc")
fi
bash "$record_sh" "${rec[@]}" --out "$out/record.json" ||
  { echo "run.sh: FAIL: record.sh failed; no record written"; exit 2; }
echo "run.sh: record $out/record.json"
cat "$out/record.json"

if [ "$rc" != 0 ]; then
  fatal=no
  grep -q 'Aborting execution after a fatal error' "$out/fuzzilli.log" && fatal=yes
  echo "run.sh: FAIL: FuzzilliCli exit $rc ($why); $n coverage line(s), fatal-error line: $fatal (see $out/fuzzilli.log)"
  [ "$n" -eq 0 ] && exit 2
  exit 1
fi
if [ "$n" -eq 0 ]; then
  echo "run.sh: FAIL: no coverage line (see $out/fuzzilli.log)"
  exit 2
fi
first="$(head -1 "$out/coverage.log" | awk '{ print $6 }' | tr -d '%')"
last="$(tail -1 "$out/coverage.log" | awk '{ print $6 }' | tr -d '%')"
if [ "$n" -ge 2 ] && awk -v a="$first" -v b="$last" 'BEGIN { exit !(b > a) }'; then
  echo "run.sh: PASS: coverage grew from $first% to $last% ($n lines)"
  exit 0
fi
echo "run.sh: FAIL: coverage did not grow ($first% to $last%, $n lines)"
exit 1
