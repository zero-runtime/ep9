#!/usr/bin/env bash
# SP-tsrs-win smoke tests (docs/plan/08-repo.md section 5 item 7): the built `tsrs` prints its
# version, accepts a correct file and reports TS2322 for a wrong one.
# With an ep9 as well: `ep9 check` gives the output and the status of this tsrs on 3 projects (clean, a
# type error, no tsconfig.json), finds the program in EP9_TSRS and in PATH, and writes no file.
# usage: bash .github/scripts/tsrs-smoke.sh <path to tsrs or tsrs.exe> [<path to ep9 or ep9.exe>]
set -euo pipefail
tsrs="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
ep9="${2:+$(cd "$(dirname "$2")" && pwd)/$(basename "$2")}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"
printf 'const x: number = 1;\nexport {};\n' > ok.ts
printf 'const x: number = "s";\nexport {};\n' > bad.ts
fail=0

v="$("$tsrs" --version)"
if [[ "$v" == Version* ]]; then echo "ok:   --version: $v"; else echo "FAIL: --version printed: $v"; fail=1; fi

if "$tsrs" --noEmit ok.ts; then echo "ok:   ok.ts has no errors"; else echo "FAIL: ok.ts gave exit $?"; fail=1; fi

set +e
out="$("$tsrs" --noEmit bad.ts 2>&1)"; code=$?
set -e
if [ "$code" -ne 0 ] && grep -q "error TS2322" <<< "$out"; then
  echo "ok:   bad.ts gave exit $code and TS2322"
else
  echo "FAIL: bad.ts gave exit $code: $out"; fail=1
fi

[ -n "$ep9" ] || exit "$fail"
# EP9_TSRS is a path of the system: C:\... on Windows.
named="$tsrs"; if command -v cygpath > /dev/null; then named="$(cygpath -w "$tsrs")"; fi
mkdir clean "type error"
printf '{ "compilerOptions": { "strict": true, "noEmit": true } }\n' | tee clean/tsconfig.json > "type error/tsconfig.json"
cp ok.ts clean/; cp bad.ts "type error/"
# project <folder> <want: in the output> <status>
project() {
  local want out via code
  set +e
  want="$("$tsrs" -p "$1" 2>&1)"; want="$want
status $?"
  for via in EP9_TSRS PATH; do
    if [ "$via" = PATH ]; then
      out="$(env -u EP9_TSRS PATH="$(dirname "$tsrs"):$PATH" "$ep9" check -p "$1" 2>&1)"; code=$?
    else
      out="$(EP9_TSRS="$named" "$ep9" check -p "$1" 2>&1)"; code=$?
    fi
    if [ "$out
status $code" = "$want" ] && [ "$code" = "$3" ] && [[ "$out" == *"$2"* ]]; then
      echo "ok:   ep9 check ($via), project '$1': status $code, the output of tsrs ($2)"
    else
      echo "FAIL: ep9 check ($via), project '$1': status $code: $out"; echo "tsrs itself: $want"; fail=1
    fi
  done
  set -e
}
project clean "" 0
project "type error" "error TS2322" 2
project "no such folder" "error TS5058" 1
# A check writes no file. tsrs alone writes a.js beside a.ts here, also over one that is there.
mkdir "by hand"; printf '{ "compilerOptions": { "strict": true } }\n' > "by hand/tsconfig.json"
for want in "ok.ts 0" "bad.ts 2"; do
  cp "${want% *}" "by hand/a.ts"; printf '// by hand\n' > "by hand/a.js"
  set +e; out="$(EP9_TSRS="$named" "$ep9" check -p "by hand" 2>&1)"; code=$?; set -e
  files="$(ls "by hand" | tr '\n' ' ')$(cat "by hand/a.js")"
  if [ "$code" = "${want#* }" ] && [ "$files" = "a.js a.ts tsconfig.json // by hand" ]; then
    echo "ok:   ep9 check with ${want% *} as a.ts: status $code, the a.js beside it stays"
  else
    echo "FAIL: ep9 check with ${want% *} as a.ts: status $code, files: $files: $out"; fail=1
  fi
done
exit "$fail"
