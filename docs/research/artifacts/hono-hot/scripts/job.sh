#!/usr/bin/env bash
# Scratch (m3m17/hono-hot, never merged), the note's copy of hhc-job.sh: one more task (pmu) and the ladder hhn/lad.mjs (2 more HR5 steps). For each variant (patches joined with +, or base): a build of ep9rt from a copy of
# this tree with scripts/hhr|hhe/v-NAME.patch (or a js-variant.mjs edit), then the tasks.
#   bash scripts/hhr-job.sh <variants a,b+c,base | none> <task>...
# tasks: lad.MODE[.steps,..]   ladder Ir on ep9rt (MODE native | lib | shim | serve)      ladn.MODE  the same on node --jitless
#        b0[.mode]             b0.mjs Ir per call HR1-HR5      srv   Ep9.serve, user-space Ir per request, real sockets
#        n0.ROUNDS             oha rounds against node (CPU us per request)   unit.ops,..   hhe unit.mjs ops   tm.ROUNDS.WARM.ITERS  paired b0 times
set -uo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VARS=${1//,/ }; shift
command -v valgrind > /dev/null || { sudo -n apt-get update > /dev/null 2>&1; sudo -n apt-get install -y valgrind > /dev/null 2>&1; }
. "$root/scripts/hhr-cpu.sh"; . "$root/scripts/hhr-perf.sh"
D=$root/target/hhn-src; O=$root/target/hhn-o; mkdir -p "$O"
JOBS=${CARGO_BUILD_JOBS:-8}; NODE=$(command -v node)
echo "HHR: $(uname -m) $(nproc) cpus; $(valgrind --version); node $(node --version)"
wait_slot() { while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do sleep 0.2; done; }
cgd() { # label n cmd...    one cachegrind run; prints IR <label> <n> <ir>
  local l=$1 n=$2 f; shift 2; f="$O/$l-$n"
  timeout -k 10 1500 valgrind --tool=cachegrind --cache-sim=no --cachegrind-out-file=/dev/null --log-file="$f.log" "$@" > "$f.out" 2> "$f.err"
  echo "IR $VAR $l $n rc=$? ir=$(sed -n 's/^.*I *refs: *//p' "$f.log" | tr -d ', ') $(tail -1 "$f.err" | cut -c1-160)"
}
srv1() { # case n     the server under cachegrind
  local f="$O/srv-$1-$2" port pid vp
  valgrind --tool=cachegrind --cache-sim=no --cachegrind-out-file=/dev/null --log-file="$f.log" "$E" "$K/serve-ep9.mjs" 0 > "$f.out" 2> "$f.err" &
  vp=$!
  for _ in $(seq 1 600); do port=$(sed -n 's/^listening //p' "$f.out"); [ -n "$port" ] && break; sleep 0.1; done
  timeout 900 node "$K/hhr/client.mjs" "$port" "$1" "$2" 8 > "$f.cl" 2>&1
  kill -TERM $vp; wait $vp
  echo "IR $VAR srv.$1 $2 rc=0 ir=$(sed -n 's/^.*I *refs: *//p' "$f.log" | tr -d ', ') $(cat "$f.cl" | tail -1)"
}
srvcg() { # case n     the server under callgrind
  local f="$O/cgs-$1-$2" port vp
  valgrind --tool=callgrind --callgrind-out-file="$f.cg" "$E" "$K/serve-ep9.mjs" 0 > "$f.out" 2> "$f.err" &
  vp=$!
  for _ in $(seq 1 900); do port=$(sed -n 's/^listening //p' "$f.out"); [ -n "$port" ] && break; sleep 0.1; done
  timeout 900 node "$K/hhr/client.mjs" "$port" "$1" "$2" 8 > "$f.cl" 2>&1
  kill -TERM $vp; wait $vp; echo "CGS $VAR $1 $2 $(tail -1 "$f.cl")"
}
tasks() {
  local t a m s n c
  for t in "$@"; do
    case $t in
      lad.*|ladn.*)
        IFS=. read -r a m s <<< "$t"
        [ -n "${s:-}" ] || s=$("$NODE" "$K/hhn/lad.mjs" list "$([ "$m" = serve ] && echo serve || echo x)" 2> /dev/null)
        [ -n "$s" ] || s=$(__HHR=1 "$E" "$K/hhn/lad.mjs" list "$m")
        for c in ${s//,/ }; do for n in 400 2400; do wait_slot
          if [ "$a" = ladn ]; then cgd "n.$m.${c//\//.}" $n "$NODE" --jitless --single-threaded "$K/hhn/lad.mjs" "$m" "${c//\//.}" $n &
          else cgd "e.$m.${c//\//.}" $n "$E" "$K/hhn/lad.mjs" "$m" "${c//\//.}" $n & fi
        done; done; wait ;;
      b0|b0.*) m=${t#b0}; m=${m#.}; m=${m:-native}
        for c in HR1 HR2 HR3 HR4 HR5; do
          "$E" "$K/b0.mjs" $c $m 0 50 > "$O/chk" 2> /dev/null; node "$K/b0.mjs" $c native 0 50 > "$O/want" 2> /dev/null
          cmp -s "$O/chk" "$O/want" && echo "TEXT $VAR $c $m = node" || echo "TEXT $VAR $c $m DIFFERS"
          for n in 400 2400; do wait_slot; cgd "b0.$m.$c" $n "$E" "$K/b0.mjs" $c $m 0 $n & done; done; wait ;;
      srv) for c in HR1 HR2 HR3 HR4 HR5; do for n in 400 2400; do wait_slot; srv1 $c $n & done; done; wait ;;
      parts) for c in HR1 HR2 HR3 HR4 HR5; do for n in 500 3500; do wait_slot; cgd "parts.native.$c" $n "$E" "$K/hhj/parts.mjs" native $c $n & done; done; wait ;;
      cgl.*) IFS=. read -r a m s <<< "$t"     # callgrind of ladder steps, the top functions
        for c in ${s//,/ }; do for n in 1000 2000; do wait_slot
          valgrind --tool=callgrind --callgrind-out-file="$O/cgl-${c//\//.}-$n.cg" "$E" "$K/hhn/lad.mjs" "$m" "${c//\//.}" $n > /dev/null 2>&1 & done; done; wait
        for c in ${s//,/ }; do c=${c//\//.}; node --max-old-space-size=6000 "$root/scripts/hhe/cg-delta.mjs" "L-$VAR-$m-$c" 1000 "$O/cgl-$c-1000.cg" "$O/cgl-$c-2000.cg"; done ;;
      cgs.*) s=${t#cgs.}
        for c in ${s//,/ }; do for n in 1000 2000; do wait_slot; srvcg "$c" $n & done; done; wait
        for c in ${s//,/ }; do node --max-old-space-size=6000 "$root/scripts/hhe/cg-delta.mjs" "S-$VAR-$c" 1000 "$O/cgs-$c-1000.cg" "$O/cgs-$c-2000.cg"; done ;;
      cpu.*) IFS=. read -r a m s <<< "$t"; command -v perf; uptime
        for r in 1 2 3; do for c in HR1 HR2 HR3 HR4 HR5; do
          cpu_one node "$m" "$s" $c "$NODE" "$K/serve-node.mjs"
          cpu_one ep9 "$m" "$s" $c "$E" "$K/serve-ep9.mjs"
        done; done; uptime ;;
      perf.*) lscpu | grep -i 'model name\|L1i\|L2\|L3'; getconf PAGESIZE; cat /sys/kernel/mm/transparent_hugepage/enabled; for c in $(echo "${t#perf.}" | tr , ' '); do perf_one node "$c" "$NODE" "$K/serve-node.mjs"; perf_one ep9 "$c" "$E" "$K/serve-ep9.mjs"; done ;;
      chk) for c in fin hdr; do "$NODE" "$K/hhr/chk-$c.mjs" > "$O/chk-$c.n" 2>&1; "$E" "$K/hhr/chk-$c.mjs" > "$O/chk-$c.e" 2>&1
          if diff -a "$O/chk-$c.n" "$O/chk-$c.e" > "$O/chk-$c.d"; then echo "CHK $VAR $c $(wc -l < "$O/chk-$c.n") lines = node"; else echo "CHK $VAR $c $(wc -l < "$O/chk-$c.n") lines, DIFFERS"; head -60 "$O/chk-$c.d" | sed 's/^/CHKD /'; fi; done ;;
      n0.*) n=${t#n0.}
        "$NODE" "$K/n0.mjs" rounds --server "node=$NODE,$K/serve-node.mjs" --server "ep9=$E,$K/serve-ep9.mjs" --routes HR1,HR2,HR3,HR4,HR5 \
          --row 1core=2 --client-cpus 8-15 --oha "$K/.bin/oha" --warm 4 --measure 4 --rounds "$n" --env NODE_ENV=production --work "$O/n0" --out "$O/n0.json" > "$O/n0.log" 2>&1 || tail -20 "$O/n0.log"
        "$NODE" "$K/n0.mjs" summary --n0 "$O/n0.json" --a node --b ep9 --txt "$O/n0.txt" --json "$O/n0s.json" > /dev/null 2>&1
        sed "s/^/N0 $VAR /" "$O/n0.txt"
        "$NODE" -e 'const s=JSON.parse(require("fs").readFileSync(process.argv[1]));for(const c of s.cells)console.log(`N0CPU ${process.argv[2]} ${c.route} node=${c.a.cpu_us_per_req} ep9=${c.b.cpu_us_per_req} rps node=${c.a.rps.median} ep9=${c.b.rps.median} word=${c.word}`)' "$O/n0s.json" "$VAR" ;;
      unit.*) s=${t#unit.}; for c in ${s//,/ }; do for n in 5000 25000; do wait_slot; cgd "u.$c" $n "$E" "$K/../../../scripts/hhe/unit.mjs" "$c" $n fetch &
          [ "$VAR" = base ] && { wait_slot; cgd "un.$c" $n "$NODE" --jitless --single-threaded "$K/../../../scripts/hhe/unit.mjs" "$c" $n fetch & }; done; done; wait ;;
      tm.*) IFS=. read -r a n m s <<< "$t"
        for r in $(seq 1 "$n"); do for c in HR1 HR2 HR3 HR4 HR5; do
          echo "TM $VAR $r $c ep9 $("$E" "$K/b0.mjs" $c native "$m" "$s" 2>&1 > /dev/null | grep '^b0 ')"
          echo "TM $VAR $r $c node $("$NODE" "$K/b0.mjs" $c native "$m" "$s" 2>&1 > /dev/null | grep '^b0 ')"
        done; done ;;
      ipc.*) IFS=. read -r a s <<< "$t"; . "$root/scripts/hhc/ipc.sh"; ipc_all "${s:-3}" ;;
      hello.*) IFS=. read -r a m s <<< "$t"
        cargo build --manifest-path "$K/hello/Cargo.toml" --locked --release --target-dir "$root/target/hhn-hello" > "$O/hello.log" 2>&1 || tail -5 "$O/hello.log"
        for r in 1 2 3; do cpu_one hello "$m" "$s" HR1 "$root/target/hhn-hello/release/ep9-http-hello"; done ;;
      ep9cpu.*) IFS=. read -r a m s <<< "$t"; uptime
        for r in 1 2 3; do for c in HR1 HR2 HR3 HR4 HR5; do cpu_one ep9 "$m" "$s" $c "$E" "$K/serve-ep9.mjs"; done; done; uptime ;;
      chkc) for c in fin2 hdr2 glob2; do "$NODE" "$K/hhc/$c.mjs" > "$O/chk-$c.n" 2>&1; "$E" "$K/hhc/$c.mjs" > "$O/chk-$c.e" 2>&1
          if diff -a "$O/chk-$c.n" "$O/chk-$c.e" > "$O/chk-$c.d"; then echo "CHK $VAR $c $(wc -l < "$O/chk-$c.n") lines = node"; else echo "CHK $VAR $c $(wc -l < "$O/chk-$c.n") lines, DIFFERS"; head -80 "$O/chk-$c.d" | sed "s/^/CHKD $c /"; fi; done ;;
      pmu) . "$root/scripts/hhn/pmu.sh"; pmu_all ;;
      *) echo "HHR: bad task $t" ;;
    esac
  done
}
for VAR in $VARS; do
  rm -rf "$D"; mkdir -p "$D"
  (cd "$root" && tar --exclude=./target --exclude=./.git -cf - .) | tar -xf - -C "$D" || exit 1
  if [ -L "$D/tools/bench/http/node_modules" ] || [ -L "$D/tools/bench/http/node_modules/hono" ]; then
    rm -rf "$D/tools/bench/http/node_modules"; cp -RL "$root/tools/bench/http/node_modules" "$D/tools/bench/http/node_modules"; fi
  ok=1
  if [ "$VAR" != base ]; then for v in ${VAR//+/ }; do
    case $v in
      pub|fin|strfn|noread) node "$root/scripts/hhe/js-variant.mjs" "$D" "$v" | tail -1 || ok=0 ;;
      finnone) f=$D/tools/bench/http/node_modules/hono/dist/compose.js; t=$(sed 's/\.finally(() => context.req.routeIndex = routeIndex)//' "$f"); rm -f "$f"; printf '%s\n' "$t" > "$f"; grep -c finally "$f" ;;
      *) f=$root/scripts/hhc/v-$v.patch; [ -f "$f" ] || f=$root/scripts/hhr/v-$v.patch; [ -f "$f" ] || f=$root/scripts/hhe/v-$v.patch; [ -f "$f" ] || f=$root/scripts/hhj/lv-${v#lv}.patch; (cd "$D" && patch -p1 -s < "$f") || { echo "HHR: $v patch FAILED"; ok=0; } ;;
    esac; done; fi
  [ $ok = 1 ] || continue
  find "$D/crates" -type f -exec touch {} +
  (cd "$D" && cargo build --manifest-path crates/ep9_rt/Cargo.toml --locked --target-dir "$root/target/hhn-t" --release --bin ep9rt 2>&1) > "$O/build.log"
  if [ "${PIPESTATUS[0]}" != 0 ] || ! grep -q Finished "$O/build.log"; then echo "HHR: $VAR build FAILED"; grep -A14 '^error' "$O/build.log" | head -80; continue; fi
  E=$D/ep9rt-var; cp "$root/target/hhn-t/release/ep9rt" "$E"; K=$D/tools/bench/http
  echo "HHR: $VAR built $(sha256sum "$E" | cut -c1-16) $(date -u +%T)"
  tasks "$@"
done
echo "HHR: END $(date -u +%T)"
