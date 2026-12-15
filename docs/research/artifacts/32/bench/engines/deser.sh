#!/bin/sh
# V8's own timer for context deserialization (node --profile-deserialization), 200 contexts per kind.
for kind in ctx dont; do
  for rep in 1 2 3 4 5; do
    node --profile-deserialization -e "
      const vm = require('vm'); const k = process.argv[1];
      for (let i = 0; i < 200; i++) k === 'ctx' ? vm.createContext({}) : vm.createContext(vm.constants.DONT_CONTEXTIFY);" $kind 2>&1 \
    | grep 'Deserializing context #[01]' | sed -E 's/.*#([01]) \(([0-9]+) bytes\) took ([0-9.]+) ms.*/\1 \2 \3/' \
    | sort -k3 -n | awk -v k=$kind -v r=$rep '{a[NR]=$3; b=$2; idx=$1} END {printf "%s rep%d snapshot_index=%s bytes=%s n=%d median_ms=%s min=%s max=%s\n", k, r, idx, b, NR, a[int((NR+1)/2)], a[1], a[NR]}'
  done
done
