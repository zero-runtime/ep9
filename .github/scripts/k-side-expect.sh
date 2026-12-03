#!/usr/bin/env bash
# k-side-expect.sh <output of disasm-check --expect 290> <its exit code>: the handler count step of the ep9_vm
# disasm job on the car 3 read head (M17-P2 CI3; car 3 design 2.3). The read head has 6 K side expansions besides sib
# and ics: sibM and icsM (4 fast handlers + 2 _cold each), sibN, icsN, sibMN and icsMN (4 fast each). --expect is one
# count for every expansion, so their 6 count lines fail it. This script passes when:
#   - the expansion lines are exactly: ics 290, sib 290, and either no other expansion (then the check must have
#     passed: exit code 0) or the 6 side expansions with the counts above;
#   - every line with FAIL is one of the 6 side count lines ("FAIL expansion <side>: expected 290 handlers, found
#     <its count>"), a "RESULT <abi>: FAIL" line or the "disasm-check FAIL: <target>" summary line.
# Any other FAIL line (a tail exit, a handler argument, a missing IR definition) or a build failure fails it.
set -euo pipefail
f=$1; rc=$2
[ -s "$f" ] || { echo "k-side-expect: no output in $f (exit code $rc)"; exit 1; }
side="icsM=6 icsMN=4 icsN=4 sibM=6 sibMN=4 sibN=4"
rk="ics=290 icsM=6 icsMN=4 icsN=4 sib=290 sibM=6 sibMN=4 sibN=4"   # sorted (LC_ALL=C)
got=$(sed -n 's/^   expansion \([A-Za-z0-9]*\): \([0-9]*\) handlers .*/\1=\2/p' "$f" | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')
case "$got" in
  "ics=290 sib=290")
    [ "$rc" = 0 ] || { echo "k-side-expect: FAIL: no side expansion, and disasm-check exited $rc"; exit 1; }
    echo "k-side-expect: PASS (sib and ics 290, no side expansion: --expect 290 passed)"; exit 0 ;;
  "$rk") ;;
  *) echo "k-side-expect: FAIL: the expansions and counts are '$got'; want 'ics=290 sib=290' (a merge head) or '$rk' (the car 3 read head)"; exit 1 ;;
esac
bad=0
while IFS= read -r l; do
  case "$l" in
    "   RESULT "*": FAIL" | "disasm-check FAIL: "*) continue ;;
  esac
  ok=0
  for e in $side; do
    [ "$l" = "   FAIL expansion ${e%=*}: expected 290 handlers, found ${e#*=}" ] && ok=1
  done
  [ "$ok" = 1 ] || { echo "k-side-expect: a FAIL line that is not a side count line: $l"; bad=1; }
done < <(grep 'FAIL' "$f" || true)
[ "$bad" = 0 ] || exit 1
[ "$(grep -c '^   FAIL expansion ' "$f" || true)" = 6 ] || { echo "k-side-expect: FAIL: want exactly 6 side count lines"; exit 1; }
echo "k-side-expect: PASS (sib and ics 290; the 6 side expansions $side; no other FAIL line)"
