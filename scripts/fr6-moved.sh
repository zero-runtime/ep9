#!/usr/bin/env bash
# The Fr6 moved list (route FR6-MOVED-LIST): compare the references that resolve unlike oxc in
# 2 runs of the Fr6 probe (`probe::scope_pass_matches_oxc_on_corpus` in ep9_frontend, its
# `fr6-list` lines), for example a run on the old oxc pin and a run on the new one. A
# reference is its file, span start, span end and name. Prints each reference that moved,
# with its class:
#   -  FILE START END NAME  CLASS EP9 OXC              unlike oxc in OLD only
#   +  FILE START END NAME  CLASS EP9 OXC              unlike oxc in NEW only
#   ~  FILE START END NAME  CLASS EP9 OXC -> CLASS EP9 OXC
#                                                      in both, with another class or declaration
# (EP9 and OXC are the declaration starts, `-` for none), then the rows of each class in OLD
# and in NEW. An input is a job log or a saved list: only the lines that start with `fr6-list`
# and a tab are read.
# usage: bash scripts/fr6-moved.sh OLD NEW
# Exit 0, also when references moved (a reviewer reads the list); 2 on a usage error or an
# input that is not a run of the probe (no `fr6-list:` line).
set -euo pipefail
if [ $# -ne 2 ]; then
  echo "usage: bash scripts/fr6-moved.sh OLD NEW" >&2
  exit 2
fi
for f in "$1" "$2"; do
  grep -q '^fr6-list: ' "$f" || {
    echo "fr6-moved: $f has no fr6-list: line (not a run of the Fr6 probe)" >&2
    exit 2
  }
done
tab=$(printf '\t')
old=$(mktemp)
new=$(mktemp)
trap 'rm -f "$old" "$new"' EXIT
rows() { awk -F'\t' '$1 == "fr6-list" && NF == 8' "$1" | cut -f2- | LC_ALL=C sort -u; }
rows "$1" > "$old"
rows "$2" > "$new"
awk -F'\t' -v OFS='\t' '
  NR == FNR { old[$1 OFS $2 OFS $3 OFS $4] = $5 OFS $6 OFS $7; next }
  {
    k = $1 OFS $2 OFS $3 OFS $4
    v = $5 OFS $6 OFS $7
    if (!(k in old)) print "+", k, v
    else {
      if (old[k] != v) print "~", k, old[k], "->", v
      delete old[k]
    }
  }
  END { for (k in old) print "-", k, old[k] }
' "$old" "$new" | LC_ALL=C sort -t "$tab" -k2,2 -k3,3n -k1,1
count() { cut -f5 "$1" | LC_ALL=C sort | uniq -c | awk '{ printf " %s %d", $2, $1 }'; }
echo "fr6-moved: OLD $(wc -l < "$old" | tr -d ' ') rows:$(count "$old"); NEW $(wc -l < "$new" | tr -d ' ') rows:$(count "$new")"
