#!/usr/bin/env bash
# The ep9_masm encoder golden files (H38 R8, infra item I1). For each
# crates/ep9_masm/tests/golden/<arch>-enc.s (arch a64 or x64) this script makes
# <arch>-enc.txt with llvm-mc and llvm-objdump, never with ep9 code: each .txt data line is
# "<encoding> ; <llvm-objdump text>" for the instruction line of the .s file with the same
# number. Instruction lines are the lines that are not empty, not a comment (// or #) and
# not a directive (.). The encoder tests check that case i has the text of .s line i and the
# encoding of .txt line i. A golden line is never edited by hand: change the .s file, then
# run this script.
#
#   bash scripts/masm-golden.sh           write the .txt files
#   bash scripts/masm-golden.sh --check   make them in a temp dir and compare the data lines
#                                         with the files in the tree (exit 1 on a difference)
#
# Needs llvm-mc and llvm-objdump (the files say which LLVM version made them): from $LLVM_BIN
# if it is set, else from PATH, else from the Homebrew llvm prefix.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
dir=$root/crates/ep9_masm/tests/golden
check=0
case "${1:-}" in
  "") ;;
  --check) check=1 ;;
  *) echo "usage: bash scripts/masm-golden.sh [--check]" >&2; exit 2 ;;
esac

tool() {
  if [ -n "${LLVM_BIN:-}" ]; then
    echo "$LLVM_BIN/$1"
  elif command -v "$1" > /dev/null 2>&1; then
    command -v "$1"
  elif command -v brew > /dev/null 2>&1 && [ -x "$(brew --prefix llvm 2> /dev/null)/bin/$1" ]; then
    echo "$(brew --prefix llvm)/bin/$1"
  else
    echo "masm-golden: $1 not found (set LLVM_BIN)" >&2
    exit 2
  fi
}
MC=$(tool llvm-mc)
OD=$(tool llvm-objdump)
version=$("$MC" --version | sed -n 's/.*LLVM version \([0-9][0-9.]*\).*/\1/p' | head -1)

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# make <arch> <out>: the .txt of <arch>-enc.s into <out>.
make_txt() {
  local arch=$1 out=$2 s=$dir/$1-enc.s
  local -a mc od
  case $arch in
    a64) mc=(-triple=aarch64-unknown-linux-gnu -mattr=+bti); od=(-d) ;;
    x64) mc=(-triple=x86_64-unknown-linux-gnu); od=(-d -M intel) ;;
    *) echo "masm-golden: unknown arch $arch" >&2; exit 2 ;;
  esac
  "$MC" "${mc[@]}" -filetype=obj "$s" -o "$tmp/$arch.o"
  {
    echo "# The ep9_masm encoder golden of $arch-enc.s (H38 R8). Made by scripts/masm-golden.sh; do not edit."
    echo "# llvm-mc $version ${mc[*]} -filetype=obj, then llvm-objdump ${od[*]}."
    echo "# One line per instruction line of $arch-enc.s, in order: \"<encoding> ; <llvm-objdump text>\"."
    "$OD" "${od[@]}" "$tmp/$arch.o" | awk -F'\t' '
      /^ *[0-9a-f]+: / {
        enc = $1; sub(/^ *[0-9a-f]+: +/, "", enc); sub(/ +$/, "", enc)
        txt = $2; for (i = 3; i <= NF; i++) txt = txt " " $i
        gsub(/ +/, " ", txt); sub(/ +$/, "", txt)
        print enc " ; " txt
      }'
  } > "$out"
  local n_s n_t
  n_s=$(grep -cvE '^[[:space:]]*($|//|#|\.)' "$s")
  n_t=$(grep -cvE '^(#|$)' "$out")
  if [ "$n_s" != "$n_t" ]; then
    echo "masm-golden: $arch: $n_s instruction lines in the .s file, $n_t in the llvm-objdump output" >&2
    exit 1
  fi
  echo "masm-golden: $arch: $n_t lines (llvm-mc $version)"
}

fail=0
for s in "$dir"/*-enc.s; do
  arch=$(basename "$s" -enc.s)
  if [ "$check" = 1 ]; then
    make_txt "$arch" "$tmp/$arch.txt"
    if diff <(grep -vE '^(#|$)' "$dir/$arch-enc.txt") <(grep -vE '^(#|$)' "$tmp/$arch.txt"); then
      echo "masm-golden: $arch-enc.txt OK ($(sed -n 2p "$dir/$arch-enc.txt" | cut -d' ' -f2-3) in the file)"
    else
      echo "masm-golden: $arch-enc.txt differs from llvm-mc $version" >&2
      fail=1
    fi
  else
    make_txt "$arch" "$dir/$arch-enc.txt"
  fi
done
exit "$fail"
