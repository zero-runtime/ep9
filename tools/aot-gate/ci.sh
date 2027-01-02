#!/usr/bin/env bash
# The gate in the CI (.github/workflows/ci.yml): the job `aot-gate` on both Linux systems, and a step of the job `rt`
# on macOS and Windows. It needs the release ep9 in target/release and node 24.22.1, builds the rest and runs all of it.
#   PROGRAMS   short or all (run.mjs)          COUNT   the number of random programs (random.mjs)
#   STRICT     --strict, or nothing: then a line of known.txt whose program passes is only said
# Writes out/aot-gate.json and out/aot-gate.md.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
exe=""
[ "${RUNNER_OS:-}" != Windows ] || exe=.exe
# The downloads: one retry, because they are the network steps.
again() {
  "$@" && return
  echo "::warning::$* failed; one retry in 20 s"
  sleep 20
  "$@"
}
node tools/aot-gate/selftest.mjs # does the gate see a wrong engine? (stand-ins, no build)
again bash scripts/sync-npm-pins.sh        # tsc, prettier
again bash scripts/sync-http-bench.sh npm  # hono
again bash scripts/sync-rolldown.sh
cargo build --release --locked --manifest-path crates/ep9c/Cargo.toml --target-dir target/ep9ct
cargo build --release --locked -p ep9_opt --example random_programs
cargo build --release --locked -p ep9_facts --example wrong_facts
engines=(--ep9 "target/release/ep9$exe" --ep9c "target/ep9ct/release/ep9c$exe")
# A mode that --must names fails when it is not built; each other one is only said.
modes=t1,t2,bytecode,bytecode-t1,baseline,baseline-facts,opt-facts,opt-link,opt-both,hybrid,hybrid-t1
rc=0
node tools/aot-gate/run.mjs "${engines[@]}" --programs "${PROGRAMS:-short}" --must "$modes" ${STRICT:+"$STRICT"} \
  --out out/aot-gate.json --table out/aot-gate.md || rc=1
[ ! -f out/aot-gate.md ] || cat out/aot-gate.md >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
node tools/aot-gate/random.mjs "${engines[@]}" --programs-tool "target/release/examples/random_programs$exe" \
  --facts-tool "target/release/examples/wrong_facts$exe" --count "${COUNT:-40}" --must t1,t2,units,native,optimized,hybrid || rc=1
# A debug client comes while a loop in the code of a unit runs.
node tools/aot-gate/debugger.mjs "${engines[@]}" || rc=1
exit "$rc"
