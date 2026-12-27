#!/usr/bin/env bash
# The result of a Fuzzilli campaign: reads the plan (infra/fuzz/plan.sh) and what each shard uploaded
# (record.json, numbers.json; infra/fuzz/shard.sh), prints one Markdown text, and says PASS or not.
#
#   infra/fuzz/summary.sh <plan.json> <dir> [<records dir> [<jobs.json>]]
#
#   <dir>/fuzzilli-<system>-<shard>/{record.json,numbers.json}
#   <dir>/fuzzilli-sealed-<system>-<shard>/*.p7m: its sealed crash files, if it has some.
#   <records dir>: gets each record as <campaign>.json, the input of `cargo xtask m3-exit --fuzz`.
#   <jobs.json>: [{name, url, steps: [{name, conclusion}]}], the jobs of the run as GitHub lists them.
#
# | Verdict | When |
# |---|---|
# | CRASH | a shard has a crash file: by its numbers, by the crash ids of its record or by its sealed files, so a lost shard too. Fuzzilli keeps a file of a crash only: a program that reaches the time limit is a number (the share of timeouts), because most of them are endless loops of their own |
# | FAIL | else: a shard failed (its line says why); or its record is missing, of another commit or of a changed tree; or it has no numbers and nothing says why; or a system has fewer CPU hours than the plan needs; or a shard is lost and the plan names no hours for its system |
# | PASS | else: 0 crash files, every shard that came back is clean, and the hours are there |
#
# A shard with no numbers is lost, with 0 hours, when <jobs.json> says that nothing is hidden there: its
# machine went away (then GitHub skips the later steps, also those with `always()`), or its own steps did
# not fail. When one failed and the machine still uploaded, the files did not come out: FAIL. The hours are
# the child-seconds of the records of the commit of the plan, made with no changed file. They count
# children that exist, not children that work. So the last table has the programs per second of each
# shard, and a shard where more than 6% of the programs reached the time limit has a line of its own: a
# hang of the engine looks like that. Exit 0 PASS, 3 CRASH, 1 FAIL, 2 bad input.
set -euo pipefail
[ $# -ge 2 ] || { echo "usage: summary.sh <plan.json> <dir> [<records dir> [<jobs.json>]]" >&2; exit 2; }
plan="$1" dir="$2" records="${3:-}"
# No list of jobs: then nothing explains a shard with no numbers.
jobs="$(jq -ce 'if type == "array" then . else error end' "${4:-/dev/null}" 2> /dev/null)" || jobs='[]'
jq -e '.shards | length > 0' "$plan" > /dev/null 2>&1 || { echo "summary.sh: no plan" >&2; exit 2; }
[ -z "$records" ] || mkdir -p "$records"
all="$(
  jq -r '.shards[] | "\(.system) \(.shard)"' "$plan" | while read -r system shard; do
    d="$dir/fuzzilli-$system-$shard"
    r=null n=null
    [ ! -s "$d/record.json" ] || r="$(jq -c . "$d/record.json" 2> /dev/null)" || r=null
    [ ! -s "$d/numbers.json" ] || n="$(jq -c . "$d/numbers.json" 2> /dev/null)" || n=null
    if [ -n "$records" ] && [ "$r" != null ]; then
      printf '%s\n' "$r" > "$records/$(jq -r '.campaign' <<< "$r" | tr -c 'A-Za-z0-9.\n-' '-').json"
    fi
    p="$({ find "$dir/fuzzilli-sealed-$system-$shard" -name '*.p7m' 2> /dev/null || true; } | sed 's|.*/||; s|\.p7m$||' | LC_ALL=C sort | jq -R . | jq -cs .)"
    printf '{"record":%s,"numbers":%s,"files_out":%s}\n' "${r:-null}" "${n:-null}" "$p"
  done | jq -cs .
)"
# Files, not arguments: one argument of a command takes at most 128 KiB.
result="$(jq -c --slurpfile all <(printf '%s' "$all") --slurpfile jobs <(printf '%s' "$jobs") '
  # Why a shard with no numbers is not simply lost. The step names are those of fuzz.yml.
  def hidden: if . == null then "no numbers, and its job is not in the list of the run"
    elif any(.steps[]; .name == "The record and the numbers" and (.conclusion == "success" or .conclusion == "failure"))
      and any(.steps[]; (.name | test("^(Output rule self-test|Campaign$|Finish a cut run$)")) and .conclusion == "failure")
    then "a step failed, and its numbers did not come out" else "" end;
  . as $plan
  | [range(.shards | length) as $i | .shards[$i] + $all[0][$i]] as $s
  | [$s[] | "fuzzilli \(.system)-\(.shard) \(.mode)" as $name | (first($jobs[0][] | select(.name == $name)) // null) as $job | . + {
      job: $job.url,
      hours: (if .record != null and .record.commit == $plan.commit and .record.dirty == false then .record.cpu_hours else 0 end),
      files: ([(.numbers.crash_files // 0) + (.numbers.crash_files_no_new_edge // 0), (.record.crashes // [] | length),
        (.files_out | map(select(startswith("triage-") | not)) | length)] | max),
      why: (if .numbers == null then ($job | hidden) elif (.numbers.why // "") != "" then .numbers.why
        elif .record == null then "no record came out"
        elif .record.commit != $plan.commit or .record.dirty != false then "the record is of another commit or a changed tree"
        else "" end)}
      | . + {state: (if .why != "" then "FAIL" elif .numbers == null then "LOST" else .numbers.verdict end)}] as $s
  | [$s | group_by(.system)[] | {
      system: .[0].system, shards: length,
      hours: (map(.hours) | add), need: ($plan.need[.[0].system] // 0),
      programs: (map(.numbers.programs // 0) | add), files: (map(.files) | add),
      lost: [.[] | select(.state == "LOST") | .shard],
      failed: [.[] | select(.state == "FAIL") | "\(.shard): \(.why)"]}
      | . + {verdict: (if .files > 0 then "CRASH"
          elif (.failed | length) > 0 or .hours < .need or ((.lost | length) > 0 and .need == 0) then "FAIL"
          else "PASS" end)}] as $sys
  | {plan: ($plan | del(.shards)), shards: $s, systems: $sys,
     ids: [$s[] | . as $x | (.record.crashes // [])[] | {id, at: "\($x.system)-\($x.shard) \($x.mode)"}] | group_by(.id) | map({id: .[0].id, at: map(.at)}),
     verdict: (if any($sys[]; .verdict == "CRASH") then "CRASH" elif any($sys[]; .verdict == "FAIL") then "FAIL" else "PASS" end)}' "$plan")"
jq -r '
  def r1: if . == null then "-" else (. * 10 | round / 10 | tostring) end;
  def mid: map(select(. != null)) | sort | if length == 0 then null else .[(length - 1) / 2 | floor] end;
  def low: map(select(. != null)) | min;
  def high: map(select(. != null)) | max;
  def link: "\(.system)-\(.shard)" as $n | if .job == null then $n else "[\($n)](\(.job))" end;
  "## Fuzzilli: verdict=\(.verdict)",
  "",
  "commit \(.plan.commit), \(.plan.seconds) s for each shard, \(.plan.jobs) jobs, counted \(.plan.counted)",
  "",
  "| System | Verdict | Shards | CPU hours | Needed | Programs | Crash files | Lost | Failed |",
  "|---|---|---|---|---|---|---|---|---|",
  (.systems[] | "| \(.system) | \(.verdict) | \(.shards) | \(.hours | r1) | \(if .need > 0 then .need else "-" end) | \(.programs) | \(.files) | \(if .lost == [] then "0" else (.lost | join(", ")) end) | \(if .failed == [] then "0" else (.failed | join("; ")) end) |"),
  "",
  "| System | Mode | Shards | CPU hours | Programs/s for each machine | Valid % | Timeouts % middle, high | Coverage % low, middle, high | after 30 min | CPU busy % | Memory MB |",
  "|---|---|---|---|---|---|---|---|---|---|---|",
  (.shards | map(select(.numbers != null)) | group_by([.system, .mode])[] | "| \(.[0].system) | \(.[0].mode) | \(length) | \(map(.hours) | add | r1) | \((map(.numbers.programs // 0) | add) / ([map(.record.seconds // 0) | add, 1] | max) | r1) | \(map(.numbers.valid_percent) | mid | r1) | \(map(.numbers.timeout_percent) | "\(mid | r1), \(high | r1)") | \(map(.numbers.coverage_last) | "\(low | r1), \(mid | r1), \(high | r1)") | \(map(.numbers.coverage_30_min) | mid | r1) | \(map(.numbers.cpu_busy_percent) | mid | r1) | \(map(.numbers.memory_peak_mb) | high // "-") |"),
  "",
  ([.shards[] | select(.state == "LOST") | link] | "Lost shards: \(length)" + (if . == [] then "" else " (\(join(", "))): no files, 0 hours" end)),
  ([.shards[] | select((.numbers.timeout_percent // 0) > 6) | "\(.system)-\(.shard) \(.mode) \(.numbers.timeout_percent | r1)%"] | "Shards with more than 6% timeouts: \(length)" + (if . == [] then "" else " (\(join(", ")))" end)),
  "",
  "Crash ids: \(.ids | length)",
  (.ids[] | "- `\(.id)`: \(.at | length) shard(s): \(.at[0:6] | join(", "))\(if (.at | length) > 6 then ", .." else "" end)"),
  "",
  ([.shards[] | (.numbers.sealed // []) + .files_out | .[]] | unique as $n | "SEALED FILES: \($n | length) (\($n[0:200] | join(" ")))"),
  "",
  "| Shard | Mode | Result | CPU hours | Programs/s | Timeouts % | Crash files |",
  "|---|---|---|---|---|---|---|",
  (.shards[] | "| \(link) | \(.mode) | \(.state)\(if .why == "" then "" else ": \(.why)" end) | \(.hours | r1) | \(if (.record.seconds // 0) > 0 then (.numbers.programs // 0) / .record.seconds | r1 else "-" end) | \(.numbers.timeout_percent | r1) | \(.files) |"),
  "",
  "total_cpu_h=\([.systems[].hours] | add | . * 10000 | round / 10000) verdict=\(.verdict) " + ([.systems[] | "\(.system)=\(.verdict)"] | join(" "))' <<< "$result"
case "$(jq -r .verdict <<< "$result")" in PASS) exit 0 ;; CRASH) exit 3 ;; *) exit 1 ;; esac
