#!/usr/bin/env bash
# job.sh <out folder> [arguments of run.mjs]: builds ep9 (release), gets node's programs at the pin and takes a reading
# with the node of the PATH. One machine of a reading: --part 0/16 ... 15/16, all started together (README.md).
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
out="${1:?job.sh <out folder> [arguments of run.mjs]}"; shift
mkdir -p "$out"
want="v24.22.1"                              # the version of third_party/node-test.commit
[ "$(node --version)" = "$want" ] || { echo "job.sh: node $want is needed, this is $(node --version)" >&2; exit 2; }
ep9="${CARGO_TARGET_DIR:-$root/target}/release/ep9"
# An old program is never measured: it goes away before the build, and the build has to put its own one in the same place.
rm -f "$ep9" || exit 3
( cd "$root" && env -u CARGO_BUILD_TARGET cargo build --release --locked -p ep9_cli 2>&1 | tail -2 ) || { echo "job.sh: the build failed; nothing is measured" >&2; exit 3; }
[ -x "$ep9" ] || { echo "job.sh: the build made no $ep9; nothing is measured" >&2; exit 3; }
src="${NODE_BENCH_SRC:-$root/target/node-bench-src}"
bash "$here/sync.sh" "$src" || { sleep 20; bash "$here/sync.sh" "$src"; } || exit 3
"$ep9" --version | head -3
exec node "$here/run.mjs" --src "$src" --out "$out/rows.json" --ep9 "$ep9" --commit "$(git -C "$root" rev-parse HEAD)" "$@"
