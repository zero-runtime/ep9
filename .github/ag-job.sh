export DIRS=built-ins SHARD=11 SHARDS=12 BASE=158f2c4bd8bccd54b1f2702e8eb99ac61202deb8
set -eu
mkdir -p ../work
cat > ../work/common.sh <<'EOFX'
# common part of the jobs: programs, realm files
ROOT=$PWD; J=$ROOT/third_party/bench-jetstream; T=$ROOT/tools/bench/jetstream; N=$(which node); W=$ROOT/../work; mkdir -p "$W/keep"
sync_bench() { bash scripts/sync-bench.sh bench-jetstream > /dev/null 2>&1; }
realm() { # realm <ep9> <row>: writes the realm file, prints its path
  mkdir -p "$W/keep/$2"; (cd "$J" && node "$T/ep9-host.mjs" --ep9 "$1" --keep "$W/keep/$2" "$J" "--test=$2" > "$W/keep/$2.host.txt" 2>&1); ls "$W/keep/$2"/*.js | sort | head -1; }
base_tree() { # base_tree <commit>: ../base with a copy of the target folder
  git fetch -q --depth 1 origin "$1" && git worktree add -q ../base FETCH_HEAD && for d in icu4x regress oxc ada-url; do [ -d third_party/$d ] && { rm -rf ../base/third_party/$d; cp -a third_party/$d ../base/third_party/$d; }; done; cp -a target ../base/target 2>/dev/null; true; }
realms() { # realms <ep9> <row>: all realm files of the row (Sunspider has 12)
  realm "$1" "$2" > /dev/null; ls "$W/keep/$2"/*.js | sort -V; }

EOFX
cat > ../work/t262c.mjs <<'EOFX'
// t262c.mjs <ep9> <shard> <shards> <strict 0|1> <base ep9>: test262 test/language, T0 of the base against T0 and forced T1 (form T, and form N for each 4th file)
import { spawn } from 'node:child_process';
import { mkdirSync, readFileSync, readdirSync, statSync, writeFileSync, rmSync } from 'node:fs';
import { availableParallelism } from 'node:os'; import { join, dirname, basename } from 'node:path';
const [,, ep9, S, N, strict, base] = process.argv; const DIRS = (process.env.DIRS ?? "language").split(","); const root = 'third_party/test262'; const files = [];
const walk = (function w(d) { for (const e of readdirSync(d).sort()) { const p = join(d, e); if (statSync(p).isDirectory()) w(p); else if (p.endsWith('.js') && !p.includes('_FIXTURE')) files.push(p); } }); for (const d of DIRS) walk(`${root}/test/${d}`);
const mine = files.filter((_, i) => i % +N === +S); mkdirSync('w', { recursive: true });
const inc = new Map(); const harness = (n) => { if (!inc.has(n)) inc.set(n, readFileSync(`${root}/harness/${n}`, 'utf8')); return inc.get(n); };
const run = (args, bin = ep9) => new Promise((ok) => { const p = spawn(bin, args, { stdio: ['ignore', 'pipe', 'pipe'] }); let o = '', e = '', t = false; p.stdout.on('data', (d) => { o += d; }); p.stderr.on('data', (d) => { if (e.length < 1 << 20) e += d; }); const k = setTimeout(() => { t = true; p.kill('SIGKILL'); }, 60000); p.on('close', (c, s) => { clearTimeout(k); ok({ c: t ? 'timeout' : c ?? s, o, e }); }); });
let next = 0, skip = 0, same = 0, ok0 = 0, timeouts = 0, depth = 0; const bad = [];
async function one(f, i) {
  const src = readFileSync(f, 'utf8'); const y = /\/\*---([\s\S]*?)---\*\//.exec(src)?.[1] ?? '';
  const flags = /flags:\s*\[([^\]]*)\]/.exec(y)?.[1].split(',').map((x) => x.trim()) ?? [];
  if (/negative:[\s\S]*phase:\s*(parse|early)/.test(y)) { skip++; return; }
  const mod = flags.includes('module'); if (strict === '1' ? mod || flags.includes('noStrict') || flags.includes('raw') : !mod && flags.includes('onlyStrict')) { skip++; return; }
  const incs = (/includes:\s*\[([^\]]*)\]/.exec(y)?.[1].split(',') ?? [...y.matchAll(/^ {2}- (\S+\.js)$/gm)].map((m) => m[1])).map((x) => x.trim()).filter(Boolean);
  const head = flags.includes('raw') ? '' : ['assert.js', 'sta.js', ...(flags.includes('async') ? ['doneprintHandle.js'] : []), ...incs].map(harness).join('\n;');
  const file = mod ? join(dirname(f), `zz_${basename(f, '.js')}.mjs`) : `w/${i}.js`; writeFileSync(file, `${head}\n;${src}`); const fl = mod ? ['--module'] : strict === '1' ? ['--strict'] : [];
  try { const a = await run([...fl, file], base); if (a.c === 'timeout') { timeouts++; return; } if (a.c === 0) ok0++;
    for (const x of [[], ['--force-tier=baseline'], ...(i % 4 ? [] : [['--force-tier=baseline', '--dispatch=match']])]) { const b = await run([...x, ...fl, file]);
      if (a.c === b.c && a.o === b.o && a.e === b.e) same++; else if (/Maximum call stack/.test(a.e + a.o) && /Maximum call stack/.test(b.e + b.o)) depth++; else bad.push({ f, x, a: [a.c, a.o.slice(-300), a.e.slice(-500)], b: [b.c, b.o.slice(-300), b.e.slice(-500)] }); }
  } finally { rmSync(file, { force: true }); } }
await Promise.all(Array.from({ length: availableParallelism() + 1 }, async () => { while (next < mine.length) { const i = next++; await one(mine[i], i); } }));
console.log(`T262 shard ${S}/${N} strict ${strict}: files ${mine.length} skipped ${skip}, exit 0 in T0 ${ok0}, equal runs ${same}, depth ${depth}, timeouts ${timeouts}, DIFFERENT ${bad.length}`);
for (const b of bad.slice(0, 12)) console.log(JSON.stringify(b).slice(0, 900)); mkdirSync('out', { recursive: true }); writeFileSync(`out/bad-${S}-${strict}.json`, JSON.stringify(bad, null, 1)); process.exitCode = bad.length ? 1 : 0;

EOFX
. ../work/common.sh
bash scripts/sync-test262.sh 2>&1 | tail -2
cargo build --release --locked -p ep9_cli > b.log 2>&1 || { grep -E "^error" -A12 b.log | head -80; exit 1; }
base_tree $BASE && (cd ../base && cargo build --release --locked -p ep9_cli > b.log 2>&1) || { echo "no base"; tail -5 ../base/b.log; exit 1; }
rc=0; for m in 0 1; do node ../work/t262c.mjs "$PWD/target/release/ep9" $SHARD $SHARDS $m "$PWD/../base/target/release/ep9" || rc=1; done; echo "rc t262 $rc"; exit $rc
