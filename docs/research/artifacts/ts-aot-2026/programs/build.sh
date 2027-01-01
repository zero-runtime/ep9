#!/bin/sh
# Builds what the harness needs. Run it on the machine that measures.
#   CC=clang (default; gcc does not know the flags of bin/c-novec and checks/); NODE=/path/to/node (24 or later)
#
#   bin/measure     runs one command: wall time, peak memory, cores
#   bin/c           -O3, JS number rules kept (no fused multiply-add); whole numbers are 64-bit integers
#   bin/c-native    bin/c with the vector code of this machine (-march=native); bin/c-novec: with no vector code
#   bin/f1 to f8    the forms of checks in checks/ (each file says what its forms are)
#   bin/c-double    the same, but each JS number is a double: loopsum, nested, fib only
#   bin/c-fast      -ffast-math -march=native: breaks the JS number rules on purpose; its results may differ
#   bin/c-arena     alloc only: memory from one moving pointer in place of malloc and free
#   js              the programs with the types removed (by node itself): for engines without TypeScript, and
#                   for "node --jitless", which cannot read .ts files (node removes types with WebAssembly)
#   js-declare      the same with no class fields: "x: number;" becomes "declare x: number;", which node removes whole.
#                   With plain "x: number;" the line "x;" stays, and V8 then runs classes with number fields much
#                   slower (nbody: 8 times). tsc with "useDefineForClassFields": false gives this form too.
set -eu
cd "$(dirname "$0")"
CC=${CC:-clang}
NODE=${NODE:-node}
mkdir -p bin/c bin/c-native bin/c-novec bin/c-double bin/c-fast bin/c-arena js js-declare
KEEP="-std=gnu11 -O3 -ffp-contract=off"
$CC -std=gnu11 -O2 measure.c -o bin/measure
for f in c/*.c; do
  n=$(basename "$f" .c)
  $CC $KEEP "$f" -o "bin/c/$n" -lm
  $CC $KEEP -march=native "$f" -o "bin/c-native/$n" -lm
  $CC $KEEP -fno-vectorize -fno-slp-vectorize "$f" -o "bin/c-novec/$n" -lm
  $CC -std=gnu11 -O3 -ffast-math -march=native "$f" -o "bin/c-fast/$n" -lm
done
for n in loopsum nested fib; do $CC $KEEP -DNUM_DOUBLE "c/$n.c" -o "bin/c-double/$n" -lm; done
for d in c c-native c-novec; do cp bin/$d/bigint64 bin/$d/bigint64w; cp bin/$d/popcount-loop bin/$d/popswar; done  # the same work in C
for p in "nbody 1 2 3 4 5 6 7 8" "polymorph 1 2 3 4 5 6 7" "saxpy 1 2" "u8 1 2" "fib 1 2 3" "matmul 2 3 5"; do
  set -- $p; n=$1; shift
  for f in "$@"; do
    mkdir -p "bin/f$f"
    $CC $KEEP -DFORM="$f" "checks/$n.c" -o "bin/f$f/$n" -lm
  done
done
$CC $KEEP -DARENA c/alloc.c -o bin/c-arena/alloc -lm
"$NODE" --no-warnings strip.mjs
$CC --version | head -1
echo "built in $(pwd)"
