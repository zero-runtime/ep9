#!/bin/bash
# R4 runner: 7 runs of each mode on each runtime; one JSON line per run with max RSS added.
# Usage: run.sh <out.jsonl>
set -u
cd "$(dirname "$0")"
EP9=${EP9:?path of an ep9rt release build of 2e4332f8}
NODE=${NODE:?path of node v26.14.0}
OUT=$1
: > "$OUT"
MODES="ctx:500 ctx_dont:500 ctx_run:500 ctx_lazy:500 run_same:2000 script_same:2000 this:2000 file_new:200 file_script_new:200 file_this:500"
for rt in ep9 node; do
  if [ $rt = ep9 ]; then BIN=$EP9; else BIN=$NODE; fi
  for mn in $MODES; do
    m=${mn%%:*}; n=${mn##*:}
    for i in 1 2 3 4 5 6 7; do
      line=$( { /usr/bin/time -l "$BIN" vmctx.cjs "$m" "$n" 2> time.err; } )
      rss=$(awk '/maximum resident set size/ {print $1}' time.err)
      echo "${line%\}},\"max_rss\":${rss:-0},\"run\":$i}" >> "$OUT"
    done
  done
done
