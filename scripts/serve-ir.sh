#!/usr/bin/env bash
# ep9 code (route HONO-MVP, the dev loop): the instructions (Ir) that ep9rt runs for one request of
# the HTTP bench kit, over real sockets. A count under cachegrind: no time is taken, no bar is read
# and no row is judged here. A VM job script: the orchestrator VM queue runs it as
# "bash scripts/serve-ir.sh ..." after "bash scripts/sync-http-bench.sh npm".
#
#   bash scripts/serve-ir.sh [--base <commit>]
#
#   needs   Linux, valgrind, node, cargo, git; the npm packages of tools/bench/http
#   build   ep9rt of this tree (release) in target/serve-ir/head. With --base also ep9rt of
#           <commit> (git archive to target/serve-ir/base-src, third_party linked from this tree,
#           so a <commit> with another pin or patch of oxc, regress or icu4x is refused)
#           in target/serve-ir/base: the 2 sides then run in 1 job on 1 machine
#   count   per side, case HR1-HR5 and n = 400 and 2,400: "ep9rt serve-ep9.mjs 0" of this tree's kit
#           under cachegrind --cache-sim=no, a node client with 8 keep-alive connections, SIGTERM.
#           Per request = (Ir at 2,400 - Ir at 400) / 2,000: the start and the warm-up fall out.
#           User space only. 2 runs of 1 binary differ by up to 1.4%, 2 builds by up to 3% (HR5)
#   print   SERVE-IR <side> HRn <kIr per request> bytes <size of one answer>
#           SERVE-IR saving HRn <base - head, kIr> (<share of base> %)          (with --base)
#   fails   an answer that is no 200, a size that changes in a run, between the runs or between the
#           sides, a run with no count
#   last    SERVE-IR DONE rc=<n>   (0 all printed; 1 a part missing; 2 refused)
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
kit=$root/tools/bench/http
D=$root/target/serve-ir
RC=0
done_rc() { echo "SERVE-IR DONE rc=$1"; exit "$1"; }
refuse() { echo "REFUSED: $*"; done_rc 2; }
fail() { echo "FAILED: $*"; RC=1; }

BASE=""
case "$#:${1:-}" in 0:) ;; 2:--base) BASE=$2 ;; *) refuse "usage: bash scripts/serve-ir.sh [--base <commit>]" ;; esac
[ "$(uname -s)" = Linux ] || refuse "valgrind runs on the Linux VMs (this host: $(uname -s))"
for t in valgrind node cargo git; do command -v "$t" > /dev/null || refuse "missing tool: $t"; done
[ -d "$kit/node_modules/hono" ] || refuse "no tools/bench/http/node_modules/hono (run bash scripts/sync-http-bench.sh npm first)"
if [ -n "$BASE" ]; then
  BASE=$(git -C "$root" rev-parse --verify --quiet "$BASE^{commit}") || refuse "--base is no commit here"
  # The base is built with the checkouts of this tree ([patch] in crates/ep9_rt/Cargo.toml).
  other=$(git -C "$root" diff --name-only "$BASE" -- third_party/{oxc,regress,icu4x}.commit third_party/patches/{oxc,regress,icu4x} ':!*.md') || refuse "git diff $BASE failed"
  [ -z "$other" ] || refuse "--base has other third_party checkouts than this tree: ${other//$'\n'/ }"
fi
for v in $(compgen -e); do
  case "$v" in RUSTFLAGS | CARGO_ENCODED_RUSTFLAGS | CARGO_TARGET_* | CARGO_PROFILE_* | EP9_* | NODE_OPTIONS) unset "$v" ;; esac
done
export LC_ALL=C CARGO_TERM_COLOR=never
JOBS=${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN)}
W=$D/work
rm -rf "$W" "$D/base-src"
mkdir -p "$W"
echo "SERVE-IR: head $(git -C "$root" rev-parse HEAD), base ${BASE:-none}, $(uname -m), $(valgrind --version), node $(node --version)"

build() { # side tree
  if ! cargo build --manifest-path "$2/crates/ep9_rt/Cargo.toml" --locked --release --bin ep9rt --target-dir "$D/$1" > "$W/build-$1.log" 2>&1; then
    tail -40 "$W/build-$1.log"; refuse "the $1 build failed"
  fi
  echo "  $1: built, sha256 $(sha256sum "$D/$1/release/ep9rt" | cut -c1-16)"
}
if [ -n "$BASE" ]; then
  mkdir -p "$D/base-src"
  git -C "$root" archive "$BASE" | tar -xf - -C "$D/base-src" || refuse "git archive $BASE failed"
  for d in "$root"/third_party/*/; do
    d=${d%/}; [ -e "$D/base-src/third_party/${d##*/}" ] || ln -s "$d" "$D/base-src/third_party/${d##*/}"
  done
  build base "$D/base-src"
fi
build head "$root"

# client <port> <HRn> <n>: n requests on 8 connections, each sends its next request after its
# answer. Prints the size of one answer; exits 1 on an answer that is no 200 or a size that changes.
cat > "$W/client.mjs" << 'JS'
import net from 'node:net';
import { pathToFileURL } from 'node:url';
const [kit, port, id, nArg] = process.argv.slice(2);
const { CASES } = await import(pathToFileURL(`${kit}/cases.mjs`));
const spec = CASES[id], total = Number(nArg), body = spec.body ?? '';
const entity = spec.body === null ? '' : `content-type: ${spec.contentType}\r\ncontent-length: ${body.length}\r\n`;
const req = `${spec.method} ${spec.path} HTTP/1.1\r\nhost: localhost:${port}\r\nuser-agent: oha/1.17.0\r\naccept: */*\r\naccept-encoding: gzip, compress, deflate, br\r\n${entity}\r\n${body}`;
const stop = (text) => { console.error(text); process.exit(1); };
let sent = 0, got = 0, size = 0;
for (let i = 0; i < 8; i++) {
  const s = net.connect(Number(port), '127.0.0.1');
  s.setNoDelay(true);
  let buf = '', waits = false;
  const next = () => { waits = sent < total; if (waits) { sent++; s.write(req); } else s.end(); };
  s.on('connect', next);
  s.on('error', (e) => stop(String(e)));
  s.on('close', () => { if (waits) stop(`the server closed a connection after ${got} answers`); });
  s.on('data', (d) => {
    buf += d.toString('latin1');
    const head = buf.indexOf('\r\n\r\n');
    if (head < 0) return;
    const len = head + 4 + Number(/content-length: (\d+)/i.exec(buf.slice(0, head + 2))?.[1] ?? stop(`no length: ${buf}`));
    if (buf.length < len) return;
    if (!buf.startsWith('HTTP/1.1 200')) stop(`not a 200: ${buf}`);
    if (size !== 0 && size !== len) stop(`the size changed from ${size} to ${len}: ${buf}`);
    size = len; buf = buf.slice(len);
    if (++got === total) { console.log(size); process.exit(0); }
    next();
  });
}
JS

count() { # side case n -> <side>-<case>-<n>.ir and .size
  local f="$W/$1-$2-$3" pid port="" _
  timeout -k 10 900 valgrind --tool=cachegrind --cache-sim=no --cachegrind-out-file=/dev/null --log-file="$f.log" \
    "$D/$1/release/ep9rt" "$kit/serve-ep9.mjs" 0 > "$f.out" 2> "$f.err" &
  pid=$!
  for _ in $(seq 1 900); do
    port=$(sed -n 's/^listening //p' "$f.out"); [ -n "$port" ] && break
    kill -0 "$pid" 2> /dev/null || break
    sleep 0.1
  done
  if [ -n "$port" ]; then timeout -k 10 800 node "$W/client.mjs" "$kit" "$port" "$2" "$3" > "$f.size" 2> "$f.client" || rm -f "$f.size"; fi
  kill -TERM "$pid" 2> /dev/null
  wait "$pid"
  sed -n 's/^.*I *refs: *//p' "$f.log" | tr -d ', ' > "$f.ir"
}
SIDES="${BASE:+base }head"
for s in $SIDES; do for c in HR1 HR2 HR3 HR4 HR5; do for n in 400 2400; do
  while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.2; done
  count "$s" "$c" "$n" &
done; done; done
wait

declare -A IR SIZE
for s in $SIDES; do for c in HR1 HR2 HR3 HR4 HR5; do
  a=$(cat "$W/$s-$c-400.ir") b=$(cat "$W/$s-$c-2400.ir") x=$(cat "$W/$s-$c-400.size" 2> /dev/null) y=$(cat "$W/$s-$c-2400.size" 2> /dev/null)
  if [ -z "$a" ] || [ -z "$b" ] || [ -z "$x" ] || [ "$x" != "$y" ]; then
    fail "$s $c: Ir ${a:-none} and ${b:-none}, sizes ${x:-none} and ${y:-none}"
    tail -n 5 "$W/$s-$c"-*.err "$W/$s-$c"-*.client "$W/$s-$c"-*.log 2> /dev/null
    continue
  fi
  IR[$s$c]=$(awk -v a="$a" -v b="$b" 'BEGIN { printf "%.2f", (b - a) / 2000 / 1000 }')
  SIZE[$s$c]=$x
  echo "SERVE-IR $s $c ${IR[$s$c]} bytes $x"
done; done
[ -z "$BASE" ] || for c in HR1 HR2 HR3 HR4 HR5; do
  [ -n "${IR[base$c]:-}" ] && [ -n "${IR[head$c]:-}" ] || continue
  [ "${SIZE[base$c]}" = "${SIZE[head$c]}" ] || fail "$c: the answer is ${SIZE[base$c]} bytes on base and ${SIZE[head$c]} on head"
  awk -v c="$c" -v a="${IR[base$c]}" -v b="${IR[head$c]}" 'BEGIN { printf "SERVE-IR saving %s %.2f (%.1f %%)\n", c, a - b, 100 * (a - b) / a }'
done
done_rc "$RC"
