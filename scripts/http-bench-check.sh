#!/usr/bin/env bash
# The check of the HTTP bench kit tools/bench/http (R40 W4-0, W4-1) for the VM queue and the Mac.
# A check run, not a read: every size is tiny and the numbers are information only.
#   bash scripts/http-bench-check.sh b0 <ep9rt path | none> [<gc n>]
#     1 the kit tests (node --test shim.test.mjs b0.test.mjs)
#     2 shim-check: node native (the expected text) = node shim = ep9rt shim
#     3 per case HR1-HR5, b0.mjs check: node native (expected) = node shim = node --jitless shim
#       = ep9rt shim
#     3g ep9rt --gc-stress=<gc n> (default 100: a collection before every n-th allocation and the
#       heap verifier after each): shim-check = node native; per case a b0.mjs run of 100 calls =
#       node native's run (the texts and the b0 line but its time)
#     4 b0-run.mjs cells with 5 cells (4 with no ep9rt): rounds 6, warm 100, iters 1000; summary
#   bash scripts/http-bench-check.sh tiers <calls>
#     per case HR1-HR5, node with its JIT and node's classes, then the shim: b0-tiers.mjs (the B0
#     loop <calls> times under --trace-opt --trace-deopt), the tier changes that fall in the timed
#     calls (20,000) for some warm counts. Information for the B0 warm count (review finding A3)
#   bash scripts/http-bench-check.sh n0 <hello path> [<capacity measure s>]
#     1 the kit tests (node --test n0.test.mjs)
#     2 n0.mjs check: the node server (NODE_ENV=production) on HR1-HR5; then node and the hello
#       server on HR1, with 1 runtime and with 6 workers (both answers must be node's HR1 answer)
#     3 n0.mjs rounds: node against node-aa, routes HR1,HR4, row 1core=2 (no pin with no
#       taskset), client 8-15 (none below 16 cpus), warm 1, measure 1, rounds 6; the 2 hello runs,
#       rounds 3 and warm 1 each: n0.mjs kfloor (cpu 2, measure 1) and n0.mjs capacity (6 workers
#       on cpus 2-7, none below 16 cpus; measure 2, so that the CPU use has 7 samples; 15 = the
#       size of the read: oha works on every request record after the -z time, inside the 30 s
#       slack); summary; on a pinned host the summary must say which side was the limit, and the
#       capacity file must show the right server: 6 workers, the CPU numbers of both sides, more
#       than 1 busy server core (else the limit of the server has the name "client-limited")
#   bash scripts/http-bench-check.sh serve <ep9rt path>      (R40 W4-4)
#     1 n0.mjs check: the node server and ep9rt serve-ep9.mjs (Ep9.serve) on HR1-HR5
#     2 serve-check.mjs: node, ep9rt serve-ep9.mjs and ep9rt --port <n> app.mjs on /health, the 20
#       routes and HR1-HR5; each = crates/ep9_rt/tests/hono/serve/bench-app.expect
#   bash scripts/http-bench-check.sh serve-expect
#     serve-check.mjs --write: that file from the node server (node v24.22.1 only), printed
#     between 2 marker lines
# Each line names node's binary and its sha256 (the pin check of the VM jobs). Each step has a
# time limit (timeout). The run goes on after a failed step and prints each
# result; the exit is 0 only when every step passed (every text equal, no cell REFUSED or FAILED).
# Needs node and the npm packages (bash scripts/sync-http-bench.sh npm; n0: all, for oha) first.
set -uo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
kit="$root/tools/bench/http"
usage() { echo "usage: bash scripts/http-bench-check.sh b0 <ep9rt path | none> [<gc n>] | n0 <hello path> [<capacity measure s>] | tiers <calls> | serve <ep9rt path> | serve-expect" >&2; exit 2; }
part="${1:-}"
case "$part:$#" in b0:2 | b0:3 | n0:2 | n0:3 | tiers:2 | serve:2 | serve-expect:1) ;; *) usage ;; esac
case "${3:-1}" in '' | 0 | *[!0-9]*) usage ;; esac
bad=0
step() { echo "HTTP-CHECK $part: $*"; }
pass() { step "PASS $*"; }
failstep() { step "FAIL $*"; bad=$((bad + 1)); }
abspath() { case "$1" in /*) echo "$1" ;; *) echo "$root/$1" ;; esac; }

[ -d "$kit/node_modules/hono" ] || { step "FAIL no tools/bench/http/node_modules/hono: run bash scripts/sync-http-bench.sh npm first"; exit 1; }
NODE="$(command -v node)" || { step "FAIL no node on PATH"; exit 1; }
node_real="$(readlink -f "$NODE" 2> /dev/null || echo "$NODE")"
if command -v sha256sum > /dev/null; then node_sha="$(sha256sum "$node_real" | cut -c1-64)"; else node_sha="$(shasum -a 256 "$node_real" | cut -c1-64)"; fi
step "node $("$NODE" --version) ($NODE -> $node_real, sha256 $node_sha), v8 $("$NODE" -p process.versions.v8)"
work="$(mktemp -d "${TMPDIR:-/tmp}/http-check.XXXXXX")"
trap 'rm -rf "$work"' EXIT

check_b0() {
  local ep9rt="$1" gcn="${2:-100}" e9="" c t
  if [ "$ep9rt" != none ]; then
    e9="$(abspath "$ep9rt")"
    [ -x "$e9" ] || { failstep "ep9rt $e9 is not an executable file"; return; }
    step "ep9rt $e9"
  else
    step "NOTE no ep9rt: the ep9rt parts are skipped"
  fi

  if timeout -k 10 300 "$NODE" --test "$kit/shim.test.mjs" "$kit/b0.test.mjs" > "$work/test.log" 2>&1; then
    pass "1 node --test shim.test.mjs b0.test.mjs ($(grep -E '^# pass|^ℹ pass' "$work/test.log" | head -1))"
  else
    tail -40 "$work/test.log"; failstep "1 node --test shim.test.mjs b0.test.mjs"
  fi

  if timeout -k 10 60 "$NODE" "$kit/shim-check.mjs" native > "$work/sc-native.txt" 2> "$work/sc-native.err"; then
    local ok=1 lines
    lines="$(wc -l < "$work/sc-native.txt" | tr -d ' ')"
    for c in node${e9:+ ep9rt}; do
      if [ "$c" = node ]; then t=("$NODE"); else t=("$e9"); fi
      if ! timeout -k 10 60 "${t[@]}" "$kit/shim-check.mjs" shim > "$work/sc-$c.txt" 2> "$work/sc-$c.err"; then
        tail -5 "$work/sc-$c.err"; failstep "2 shim-check: $c shim exited not 0"; ok=0
      elif ! diff -u "$work/sc-native.txt" "$work/sc-$c.txt" > "$work/sc-$c.diff"; then
        head -40 "$work/sc-$c.diff"; failstep "2 shim-check: $c shim differs from node native"; ok=0
      fi
    done
    [ "$ok" = 1 ] && pass "2 shim-check: node shim${e9:+ and ep9rt shim} = node native ($lines lines)"
  else
    tail -5 "$work/sc-native.err"; failstep "2 shim-check: node native exited not 0"
  fi

  local k ok
  for k in HR1 HR2 HR3 HR4 HR5; do
    ok=1
    if ! timeout -k 10 120 "$NODE" "$kit/b0.mjs" "$k" native check > "$work/$k-native.txt" 2> "$work/$k-native.err"; then
      tail -5 "$work/$k-native.err"; failstep "3 $k: node native check exited not 0"; continue
    fi
    for c in node-shim node-jitless-shim${e9:+ ep9rt-shim}; do
      case "$c" in
        node-shim) t=("$NODE") ;;
        node-jitless-shim) t=("$NODE" --jitless) ;;
        ep9rt-shim) t=("$e9") ;;
      esac
      if ! timeout -k 10 120 "${t[@]}" "$kit/b0.mjs" "$k" shim check > "$work/$k-$c.txt" 2> "$work/$k-$c.err"; then
        tail -5 "$work/$k-$c.err"; failstep "3 $k: $c check exited not 0"; ok=0
      elif ! diff -u "$work/$k-native.txt" "$work/$k-$c.txt" > "$work/$k-$c.diff"; then
        head -30 "$work/$k-$c.diff"; failstep "3 $k: $c check text differs from node native"; ok=0
      fi
    done
    [ "$ok" = 1 ] && pass "3 $k: the check text of node-shim, node-jitless-shim${e9:+, ep9rt-shim} = node native ($(head -1 "$work/$k-native.txt"))"
  done

  if [ -n "$e9" ]; then
    # 3g: the kit JS on ep9rt under --gc-stress; each output = node native's (the time aside).
    if [ ! -f "$work/sc-native.txt" ]; then
      failstep "3g shim-check under --gc-stress=$gcn: no node native text (step 2)"
    elif ! timeout -k 10 600 "$e9" --gc-stress="$gcn" "$kit/shim-check.mjs" shim > "$work/sc-gc.txt" 2> "$work/sc-gc.err"; then
      tail -5 "$work/sc-gc.err"; failstep "3g shim-check: ep9rt --gc-stress=$gcn exited not 0"
    elif ! diff -u "$work/sc-native.txt" "$work/sc-gc.txt" > "$work/sc-gc.diff"; then
      head -40 "$work/sc-gc.diff"; failstep "3g shim-check: ep9rt --gc-stress=$gcn differs from node native"
    else
      pass "3g shim-check: ep9rt --gc-stress=$gcn = node native"
    fi
    local nb gb
    for k in HR1 HR2 HR3 HR4 HR5; do
      if ! timeout -k 10 120 "$NODE" "$kit/b0.mjs" "$k" native 0 100 > "$work/$k-nt.txt" 2> "$work/$k-nt.err"; then
        tail -5 "$work/$k-nt.err"; failstep "3g $k: node native b0.mjs 0 100 exited not 0"; continue
      fi
      if ! timeout -k 10 600 "$e9" --gc-stress="$gcn" "$kit/b0.mjs" "$k" shim 0 100 > "$work/$k-gc.txt" 2> "$work/$k-gc.err"; then
        tail -5 "$work/$k-gc.err"; failstep "3g $k: ep9rt --gc-stress=$gcn b0.mjs 0 100 exited not 0"; continue
      fi
      nb="$(sed -n 's/^b0 ns=[0-9]* //p' "$work/$k-nt.err")"
      gb="$(sed -n 's/^b0 ns=[0-9]* //p' "$work/$k-gc.err")"
      if ! diff -u "$work/$k-nt.txt" "$work/$k-gc.txt" > "$work/$k-gc.diff"; then
        head -30 "$work/$k-gc.diff"; failstep "3g $k: ep9rt --gc-stress=$gcn b0.mjs text differs from node native"
      elif [ -z "$nb" ] || [ "$nb" != "$gb" ]; then
        failstep "3g $k: ep9rt --gc-stress=$gcn b0 line '$gb', node native '$nb'"
      else
        pass "3g $k: ep9rt --gc-stress=$gcn b0.mjs 0 100 = node native (text and '$gb')"
      fi
    done
  fi

  local cells=(--cell "node=native:$NODE" --cell "node-jitless=native:$NODE,--jitless" --cell "node-shim=shim:$NODE" --cell "node-jitless-shim=shim:$NODE,--jitless")
  [ -n "$e9" ] && cells+=(--cell "ep9rt-shim=shim:$e9")
  if timeout -k 10 900 "$NODE" "$kit/b0-run.mjs" cells "${cells[@]}" --cases HR1,HR2,HR3,HR4,HR5 --expect-from node \
    --rounds 6 --warm 100 --iters 1000 --run-timeout 120 --work "$work/cells" --out "$work/b0.json" 2> "$work/cells.err"; then
    pass "4 b0-run.mjs cells: $((${#cells[@]} / 2)) cells, 0 REFUSED, 0 FAILED"
  else
    tail -20 "$work/cells.err"; failstep "4 b0-run.mjs cells: exit not 0 (a REFUSED or FAILED cell, or an error)"
  fi
  if [ -f "$work/b0.json" ]; then
    echo "HTTP-CHECK b0: CHECK RUN, NOT A READ (tiny sizes on a shared host; the numbers are information only)"
    timeout -k 10 60 "$NODE" "$kit/b0-run.mjs" summary --b0 "$work/b0.json" --txt "$work/summary.txt" --json "$work/summary.json" \
      || failstep "4 b0-run.mjs summary"
  fi
}

# The wiring of the capacity runs on a pinned host (hello with 6 workers on 6 cpus), from the JSON
# of n0.mjs capacity. The limit word calls a server that is not full "client-limited", so a server
# with 1 busy worker, or the CPU number of the wrong side, must not pass here. 1 busy worker uses at
# most 1.02 cores; 6 workers used 5.4 to 5.7, and 3.1 to 3.2 beside a job of the other VM lane, so
# the busiest run must be above 1.5. Over 6.3 (6 cpus + 5%) it is not a number of this server.
# The spread over the workers has its own test (hello/tests/hello.rs).
capacity_wiring() {
  "$NODE" -e '
    const c = JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8"));
    const s = c.samples;
    const bad = [];
    if (c.workers !== 6) bad.push(`workers ${c.workers}, not 6`);
    if (!s.length) bad.push("no runs");
    for (const x of s) {
      const at = `run ${x.round + 1}: CPU use server ${x.cpu_use}, client ${x.client_cpu_use}`;
      if (!Number.isFinite(x.cpu_use) || !Number.isFinite(x.client_cpu_use)) bad.push(`${at}: a number is missing`);
      else if (x.cpu_use > 6.3) bad.push(`${at}: the server has only 6 cpus`);
    }
    if (s.length && !(Math.max(...s.map((x) => x.cpu_use ?? 0)) > 1.5)) bad.push(`CPU use of the server ${s.map((x) => x.cpu_use).join(" ")}: at most 1 worker was busy`);
    if (s.length && s.every((x) => x.cpu_use === x.client_cpu_use)) bad.push("the CPU use of the client is the number of the server");
    console.log(bad.length ? bad.join("; ") : `6 workers, server CPU use ${s.map((x) => x.cpu_use.toFixed(2)).join(" ")}, client ${s.map((x) => x.client_cpu_use.toFixed(2)).join(" ")}`);
    process.exitCode = bad.length ? 1 : 0;
  ' "$1"
}

check_n0() {
  local hello oha="$kit/.bin/oha" row client cap cpus cap_s="${2:-2}" w
  hello="$(abspath "$1")"
  [ -x "$hello" ] || { failstep "the hello server $hello is not an executable file"; return; }
  [ -x "$oha" ] || { failstep "no $oha: run bash scripts/sync-http-bench.sh all first"; return; }
  step "hello $hello; $("$oha" --version)"
  if timeout -k 10 300 "$NODE" --test "$kit/n0.test.mjs" > "$work/n0-test.log" 2>&1; then
    pass "1 node --test n0.test.mjs ($(grep -E '^# pass|^ℹ pass' "$work/n0-test.log" | head -1))"
  else
    tail -40 "$work/n0-test.log"; failstep "1 node --test n0.test.mjs"
  fi
  local srv=(--server "node=$NODE,$kit/serve-node.mjs")
  if timeout -k 10 120 "$NODE" "$kit/n0.mjs" check "${srv[@]}" --routes HR1,HR2,HR3,HR4,HR5 --env NODE_ENV=production \
    --work "$work/check1" > "$work/check1.txt" 2>&1; then
    cat "$work/check1.txt"; pass "2 n0.mjs check: the node server on HR1-HR5"
  else
    cat "$work/check1.txt"; failstep "2 n0.mjs check: the node server on HR1-HR5"
  fi
  if timeout -k 10 120 "$NODE" "$kit/n0.mjs" check "${srv[@]}" --server "hello=$hello" --server "hello-6=$hello,--workers=6" --routes HR1 \
    --env NODE_ENV=production --work "$work/check2" > "$work/check2.txt" 2>&1; then
    cat "$work/check2.txt"; pass "2 n0.mjs check: the hello server (1 runtime, 6 workers) answers HR1 as node does"
  else
    cat "$work/check2.txt"; failstep "2 n0.mjs check: the hello server (1 runtime, 6 workers) answers HR1 as node does"
  fi
  cpus="$(getconf _NPROCESSORS_ONLN 2> /dev/null || echo 1)"
  if command -v taskset > /dev/null; then row=1core=2; else row=1core=none; step "NOTE no taskset: no cpu pin"; fi
  if [ "$cpus" -ge 16 ] && command -v taskset > /dev/null; then client=8-15 cap=2-7; else client=none cap=none; step "NOTE $cpus cpus: no client pin"; fi
  if timeout -k 10 600 "$NODE" "$kit/n0.mjs" rounds "${srv[@]}" --server "node-aa=$NODE,$kit/serve-node.mjs" --routes HR1,HR4 \
    --row "$row" --client-cpus "$client" --oha "$oha" --warm 1 --measure 1 --rounds 6 --env NODE_ENV=production \
    --work "$work/rounds" --out "$work/n0.json" 2> "$work/rounds.err"; then
    pass "3 n0.mjs rounds: 0 REFUSED, 0 FAILED"
  else
    tail -20 "$work/rounds.err"; failstep "3 n0.mjs rounds: exit not 0 (a REFUSED server, a FAILED run, or an error)"
  fi
  if timeout -k 10 300 "$NODE" "$kit/n0.mjs" kfloor --hello "$hello" --cpus "${row#1core=}" --client-cpus "$client" --oha "$oha" \
    --warm 1 --measure 1 --rounds 3 --work "$work/kfloor" --out "$work/kfloor.json" 2> "$work/kfloor.err"; then
    pass "3 n0.mjs kfloor: 3 runs (hello on 1 core)"
  else
    tail -20 "$work/kfloor.err"; failstep "3 n0.mjs kfloor"
  fi
  if timeout -k 10 300 "$NODE" "$kit/n0.mjs" capacity --hello "$hello" --cpus "$cap" --client-cpus "$client" --oha "$oha" \
    --warm 1 --measure "$cap_s" --rounds 3 --work "$work/capacity" --out "$work/capacity.json" 2> "$work/capacity.err"; then
    pass "3 n0.mjs capacity: 3 runs of $cap_s s (hello workers on cpus $cap)"
  else
    tail -20 "$work/capacity.err"; failstep "3 n0.mjs capacity"
  fi
  if [ "$cap" != none ] && [ -f "$work/capacity.json" ]; then
    if w="$(capacity_wiring "$work/capacity.json" 2>&1)"; then
      pass "3 the capacity runs had the right server ($w)"
    else
      failstep "3 the capacity runs did not have the right server: $w"
    fi
  fi
  if [ -f "$work/n0.json" ]; then
    local hr=()
    [ -f "$work/kfloor.json" ] && hr+=(--kfloor "$work/kfloor.json")
    [ -f "$work/capacity.json" ] && hr+=(--capacity "$work/capacity.json")
    echo "HTTP-CHECK n0: CHECK RUN, NOT A READ (tiny sizes on a shared host; the numbers and words are information only)"
    timeout -k 10 60 "$NODE" "$kit/n0.mjs" summary --n0 "$work/n0.json" ${hr[@]+"${hr[@]}"} --a node --b node-aa \
      --txt "$work/n0-summary.txt" --json "$work/n0-summary.json" || failstep "3 n0.mjs summary"
    if [ "$cap" != none ]; then
      if grep -E '(client|server)-limited' "$work/n0-summary.txt" > /dev/null 2>&1; then
        pass "3 the summary says which side was the limit of the capacity runs"
      else
        failstep "3 the summary does not say which side was the limit of the capacity runs (no CPU numbers)"
      fi
    fi
  fi
}

check_tiers() {
  local calls="$1" k m name r
  case "$calls" in '' | 0 | *[!0-9]*) usage ;; esac
  for k in HR1 HR2 HR3 HR4 HR5; do
    for m in native shim; do
      name=node; [ "$m" = shim ] && name=node-shim
      if ! timeout -k 10 900 "$NODE" --allow-natives-syntax --trace-opt --trace-deopt "$kit/b0-tiers.mjs" run "$k" "$m" "$calls" 1000 \
        > "$work/tiers-$k-$m.txt" 2> "$work/tiers-$k-$m.err"; then
        tail -5 "$work/tiers-$k-$m.err"; failstep "tiers $k $name: b0-tiers.mjs run exited not 0"; continue
      fi
      if r="$("$NODE" "$kit/b0-tiers.mjs" read "$work/tiers-$k-$m.txt" 20000 5000,10000,20000,30000,50000,100000 2>&1)"; then
        step "INFO $k $name: $r"
      else
        failstep "tiers $k $name: $r"
      fi
    done
  done
  echo "HTTP-CHECK tiers: A TRACE, NOT A READ (information for the B0 warm count)"
}

check_serve() {
  local e9
  e9="$(abspath "$1")"
  [ -x "$e9" ] || { failstep "ep9rt $e9 is not an executable file"; return; }
  step "ep9rt $e9"
  if timeout -k 10 120 "$NODE" "$kit/n0.mjs" check --server "node=$NODE,$kit/serve-node.mjs" --server "ep9=$e9,$kit/serve-ep9.mjs" \
    --routes HR1,HR2,HR3,HR4,HR5 --env NODE_ENV=production --work "$work/serve1" > "$work/serve1.txt" 2>&1; then
    cat "$work/serve1.txt"; pass "1 n0.mjs check: ep9rt (Ep9.serve) answers HR1-HR5 as the node server"
  else
    tail -40 "$work/serve1.txt"; failstep "1 n0.mjs check: ep9rt (Ep9.serve) against the node server on HR1-HR5"
  fi
  if timeout -k 10 120 "$NODE" "$kit/serve-check.mjs" --ep9rt "$e9" --work "$work/serve2" > "$work/serve2.txt" 2>&1; then
    cat "$work/serve2.txt"; pass "2 serve-check.mjs: node, Ep9.serve and ep9rt --port give the expect file"
  else
    tail -40 "$work/serve2.txt"; failstep "2 serve-check.mjs"
  fi
}

check_serve_expect() {
  local f="$root/crates/ep9_rt/tests/hono/serve/bench-app.expect"
  if timeout -k 10 120 "$NODE" "$kit/serve-check.mjs" --write --work "$work/expect" > "$work/expect.txt" 2>&1; then
    cat "$work/expect.txt"
    echo "----- BEGIN bench-app.expect -----"
    cat "$f"
    echo "----- END bench-app.expect -----"
    pass "serve-check.mjs --write"
  else
    tail -40 "$work/expect.txt"; failstep "serve-check.mjs --write"
  fi
}

case "$part" in
  b0) check_b0 "$2" "${3:-100}" ;;
  n0) check_n0 "$2" "${3:-2}" ;;
  tiers) check_tiers "$2" ;;
  serve) check_serve "$2" ;;
  serve-expect) check_serve_expect ;;
esac
step "END bad=$bad"
[ "$bad" = 0 ]
