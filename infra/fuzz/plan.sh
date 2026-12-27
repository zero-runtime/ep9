#!/usr/bin/env bash
# The plan of a Fuzzilli campaign (fuzz.yml, tool fuzzilli): checks the inputs and prints one JSON
# object, which gives the job matrix and which infra/fuzz/summary.sh compares the shards with.
#
#   infra/fuzz/plan.sh <commit> <seconds> <jobs> <shards> <modes> <counted> <need> <plant>
#
#   shards  "linux-x64=9 linux-arm64=5": the number of shards for each system (0 to 100 in all)
#   modes   names of infra/fuzz/shard.sh, in turn for the shards of each system: with
#           "t0-gc t0-gc t1" the shards 1, 2, 4, 5, .. run t0-gc and 3, 6, .. t1
#   need    "" or "linux-x64=192 linux-arm64=96": the CPU hours that a PASS needs for each system
#   plant   true: shard 1 of each system has a planted crash (a test; its record is not counted)
#
# {"commit":..,"seconds":..,"jobs":..,"counted":..,"need":{system: hours},
#  "shards":[{"system":..,"runner":..,"shard":"01","mode":..,"plant":..}, ..]}
# Exit 2 with a text for a bad input.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
die() { echo "plan.sh: $1" >&2; exit 2; }
[ $# -eq 8 ] || die "usage: plan.sh <commit> <seconds> <jobs> <shards> <modes> <counted> <need> <plant>"
commit="$1" seconds="$2" jobs="$3" shards="$4" modes="$5" counted="$6" need="$7" plant="$8"
number() { [[ "$1" =~ ^[0-9]{1,6}$ ]]; }
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || die "the commit is not 40 hex digits"
number "$seconds" && [ "$((10#$seconds % 60))" -eq 0 ] && [ "$((10#$seconds))" -ge 120 ] && [ "$((10#$seconds))" -le 19800 ] ||
  die "seconds must be whole minutes, 120 to 19800 (a job may take 6 hours)"
number "$jobs" && [ "$((10#$jobs))" -ge 1 ] && [ "$((10#$jobs))" -le 16 ] || die "jobs must be 1 to 16"
for b in "$counted" "$plant"; do case "$b" in true | false) ;; *) die "counted and plant are true or false" ;; esac; done
[ "$counted$plant" != truetrue ] || die "a campaign with a planted crash is never counted"
read -r -a mode_list <<< "$modes"
[ "${#mode_list[@]}" -gt 0 ] || die "no mode"
bash "$here/shard.sh" check "${mode_list[@]}" || exit 2
# pairs <text> <what>: "<system> <number>" lines.
pairs() {
  local p list
  read -r -a list <<< "$1"
  for p in ${list[@]+"${list[@]}"}; do
    case "$p" in linux-x64=* | linux-arm64=*) ;; *) die "$2: not <linux-x64 or linux-arm64>=<number>" ;; esac
    number "${p#*=}" || die "$2: not a number for ${p%%=*}"
    printf '%s %s\n' "${p%%=*}" "$((10#${p#*=}))"
  done
}
rows="$(pairs "$shards" shards)"
needs="$(pairs "$need" need)"
for t in "$rows" "$needs"; do
  [ -z "$(printf '%s\n' "$t" | cut -d' ' -f1 | sort | uniq -d)" ] || die "a system is named twice"
done
total="$(printf '%s\n' "$rows" | awk '{ n += $2 } END { print n + 0 }')"
[ "$total" -ge 1 ] && [ "$total" -le 100 ] || die "the campaign has $total shards (1 to 100)"
printf '%s\n' "$rows" | while read -r system n; do
  case "$system" in linux-x64) runner=ubuntu-24.04 ;; *) runner=ubuntu-24.04-arm ;; esac
  for ((i = 1; i <= n; i++)); do
    p=false
    [ "$plant" = true ] && [ "$i" -eq 1 ] && p=true
    jq -cn --arg s "$system" --arg r "$runner" --arg i "$(printf '%02d' "$i")" \
      --arg m "${mode_list[$(((i - 1) % ${#mode_list[@]}))]}" --argjson p "$p" \
      '{system: $s, runner: $r, shard: $i, mode: $m, plant: $p}'
  done
done | jq -cs --arg c "$commit" --argjson s "$((10#$seconds))" --argjson j "$((10#$jobs))" --argjson counted "$counted" \
  --arg need "$needs" '{commit: $c, seconds: $s, jobs: $j, counted: $counted,
    need: ($need | split("\n") | map(select(. != "") | split(" ") | {(.[0]): (.[1] | tonumber)}) | add // {}),
    shards: .}'
