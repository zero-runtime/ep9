set -uo pipefail
mkdir -p ../work out
cat > ../work/kit.sh <<'EOFX'
# common part of the jobs of this lane
P=$PWD; X=; [ "${RUNNER_OS:-}" = Windows ] && { P=$(cygpath -m "$PWD"); X=.exe; }
N=$(node -p process.execPath); [ -n "$X" ] && { cp "$(cygpath -u "$N")" "$P/node.exe"; N=$P/node.exe; }; "$N" -v || exit 9
K=$P/../work; mkdir -p "$K"; K=$(cd "$K" && { [ -n "$X" ] && cygpath -m "$PWD" || pwd; }); W=$K/w; mkdir -p "$W" out
PY=python3; command -v python3 > /dev/null || PY=python
sudo sysctl -q -w kernel.perf_event_paranoid=-1 kernel.kptr_restrict=0 > /dev/null 2>&1 || true
export K W N P X NODE_DISABLE_COMPILE_CACHE=1
# build <name> [cargo flags]: the state of the tree as $K/<name>$X
build() { local n=$1; shift; cargo build --release --locked -p ep9_cli "$@" > b.log 2>&1; local r=$?; tail -1 b.log; echo "rc build $n $r"; [ $r = 0 ] || { grep -E '^error' -A12 b.log | head -80; exit 1; }; cp "target/release/ep9$X" "$K/$n$X"; }
# tree <commit>: the engine at a commit (crates and lock files only)
tree() { git fetch -q --depth 1 origin "$1" || return 1; git rm -rq --cached crates Cargo.toml Cargo.lock > /dev/null; rm -rf crates Cargo.toml Cargo.lock; git checkout -q FETCH_HEAD -- crates Cargo.toml Cargo.lock || return 1; echo "tree $1"; }
back() { git rm -rq --cached crates Cargo.toml Cargo.lock > /dev/null 2>&1; rm -rf crates Cargo.toml Cargo.lock; git checkout -q HEAD -- crates Cargo.toml Cargo.lock; }
get() { local f; f=$(npm pack --silent "$1" 2>/dev/null | tail -1); [ "sha512-$(openssl dgst -sha512 -binary "$f" | openssl base64 -A)" = "$2" ] || { echo "HASH $1"; return 1; }; mkdir -p "$3"; tar xzf "$f" -C "$3" --strip-components=1; }
babel_app() ( cd "$W" || exit 8; unset NODE_ENV
  get typescript@6.0.3 sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw== ts6
  get @babel/standalone@7.29.21 sha512-pvLQIsZAl3P6u4hDy3v6kjgtmtqIsMvS+FdzlU+QCAumxMI50ql/BFHBo40nN4HZLhmS/QbBNOorKB4xwyTRIg== bab
  get @types/node@24.13.6 sha512-SGrw/h3KPFshy3OE6ZL53LMBG5vGQQ8/gIpiqz/kRZhPJ7HgwCEs8LBuNtWLa8dvGZVpSF7+Bf+c11HUrCb/yg== types/node_modules/@types/node
  get undici-types@7.18.2 sha512-AsuCzffGHJybSaRrmr5eHr81mwJU3kjw6M+uprWvCXiNeN9SOGwQ3Jn8jb8m3Z6izVgknn1R0FTCEAP2QrLY/w== types/node_modules/undici-types
  mkdir -p hono && (cd hono && git init -q . && git config core.autocrlf false && git fetch -q --depth 1 https://github.com/honojs/hono.git "$(cat "$P/third_party/hint-hono.commit")" && git checkout -q FETCH_HEAD)
  echo '{ "extends": "./tsconfig.build.json", "compilerOptions": { "typeRoots": ["../types/node_modules/@types"], "declaration": true, "noEmit": false, "composite": false, "incremental": false, "outDir": "../out-x" } }' > hono/tsconfig.x.json
  "$N" ts6/lib/tsc.js -p hono/tsconfig.x.json; echo "node tsc rc $?"; cp "$K/babel.cjs" "$K/shim.cjs" . ; ls -d out-x )

EOFX
cat > ../work/shim.cjs <<'EOFX'
// A shim over the node:fs of ep9 for the functions that tsc and prettier need (a probe, not product code).
const fs = require('fs');
if (!fs.openSync) {
  const fds = new Map(); let next = 100;
  fs.openSync = (p, f = 'r') => { if (f[0] === 'w') fs.writeFileSync(p, ''); const d = next++; fds.set(d, { p, f, s: '' }); return d; };
  fs.writeSync = (d, s) => { fds.get(d).s += s; return s.length; };
  fs.closeSync = (d) => { const o = fds.get(d); if (o.s) fs.appendFileSync(o.p, o.s); fds.delete(d); };
}
if (typeof Buffer === 'undefined') {
  const dec = { utf8: new TextDecoder('utf-8', { ignoreBOM: true }), utf16le: new TextDecoder('utf-16le', { ignoreBOM: true }) };
  class Buf extends Uint8Array { toString(e = 'utf8', a = 0, b = this.length) { return dec[e].decode(this.subarray(a, b)); } }
  const read = fs.readFileSync;
  fs.readFileSync = (p, o) => { const r = read(p, o); if (typeof r === 'string') return r; return new Buf(r.buffer, r.byteOffset, r.byteLength); };
  globalThis.Buffer = { from: (s) => { const b = new TextEncoder().encode(s); return new Buf(b.buffer, b.byteOffset, b.byteLength); }, byteLength: (s) => new TextEncoder().encode(s).length };
}
process.argv.splice(1, 1);
require(require('path').resolve(process.argv[1]));

EOFX
cat > ../work/babel.cjs <<'EOFX'
// Babel (one file of 3 MB) takes 1 bundle of JS files to ES5: babel.cjs <babel.js> <folder>
const fs = require('fs'), path = require('path'); const Babel = require(path.resolve(process.argv[2])); const files = [];
const walk = (d) => { for (const n of fs.readdirSync(d).sort()) { const f = path.join(d, n); if (n.endsWith('.js')) files.push(f); else if (!n.includes('.')) walk(f); } }; walk(process.argv[3]);
let n = 0, h = 0; for (const f of files) { const c = Babel.transform(fs.readFileSync(f, 'utf8'), { presets: [['env', { modules: 'commonjs' }]], filename: 'x.js', babelrc: false, configFile: false, compact: false }).code; n += c.length; for (let i = 0; i < c.length; i += 7) h = (h * 31 + c.charCodeAt(i)) | 0; }
console.log(files.length, 'files', n, h);

EOFX
cat > ../work/pair.cjs <<'EOFX'
// usage: node pair.cjs <cases.json> <rounds> <raw.json>   cases: [{ prog, eng, cmd: [...], env? }]; each round runs all in turn, the start moves by 1, every second round backwards.
const { spawnSync } = require('child_process'), fs = require('fs'), os = require('os'); const [, , cf, R, raw] = process.argv; const cs = JSON.parse(fs.readFileSync(cf, 'utf8')); const T = cs.map(() => []);
console.log('cpu:', os.cpus()[0].model, os.cpus().length); const outs = {};
const PF = process.env.PERF === '1', C = cs.map(() => []);
const one = (i, keep) => { const c = cs[i]; const a = PF ? ['perf', 'stat', '-x,', '-o', 'pf.txt', '-e', 'instructions:u,cycles:u,branch-misses:u,L1-icache-load-misses:u,page-faults', '--', ...c.cmd] : c.cmd; const t = process.hrtime.bigint(); const r = spawnSync(a[0], a.slice(1), { env: { ...process.env, ...c.env }, stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 28 }); const d = Number(process.hrtime.bigint() - t) / 1e6;
  const o = String(r.stdout); outs[c.prog] ??= o; if (r.status !== 0 || (outs[c.prog] !== o)) { if (!c.bad) console.log(`BAD ${c.prog} ${c.eng}: rc ${r.status} ${r.signal || ''} ${o.slice(0, 200)} ${String(r.stderr).slice(0, 300)}`); c.bad = 1; } if (PF && keep) C[i].push(fs.readFileSync('pf.txt', 'utf8').split('\n').filter((l) => l && l[0] !== '#').map((l) => +l.split(',')[0])); return d; };
cs.forEach((_, i) => one(i)); const progs = [...new Set(cs.map((c) => c.prog))];
for (let r = 0; r < +R; r++) for (const p of progs) { const ix = cs.map((c, i) => i).filter((i) => cs[i].prog === p); const o = ix.map((_, k) => ix[(k + r) % ix.length]); if (r % 2) o.reverse(); for (const i of o) T[i].push(one(i, 1)); }
fs.writeFileSync(raw, JSON.stringify({ cpu: os.cpus()[0].model, cases: cs.map((c, i) => ({ prog: c.prog, eng: c.eng, ms: T[i], pf: C[i], bad: c.bad })) }));
const med = (a) => { const s = [...a].sort((x, y) => x - y); return (s[(s.length - 1) >> 1] + s[s.length >> 1]) / 2; };
for (const p of progs) { const q = {}; cs.forEach((c, i) => { if (c.prog === p) q[c.eng] = T[i]; }); const rat = (a, b) => q[a] && q[b] ? `${a}/${b} ${med(q[a].map((x, k) => x / q[b][k])).toFixed(3)}` : '';
  console.log(p.padEnd(10), Object.entries(q).map(([k, v]) => `${k} ${med(v).toFixed(0)}`).join('  '), '|', rat('t0', 'jl'), rat('t1', 'sp'), rat('t1', 't0'), rat('sp', 'jl'), ...Object.keys(q).filter((k) => !['t0', 't1', 'jl', 'sp', 'nd'].includes(k)).map((k) => rat(k, 't0'))); }
if (PF) for (const p of progs) { console.log('== ' + p + ': Gi, Gc, M branch misses, M L1I misses, k page faults; ratio to t0: instructions, cycles, time'); const m = {}; cs.forEach((c, i) => { if (c.prog === p) m[c.eng] = [...[0, 1, 2, 3, 4].map((k) => med(C[i].map((x) => x[k]))), med(T[i])]; }); const z = m.t0 || Object.values(m)[0];
  for (const [k, v] of Object.entries(m)) console.log(k.padEnd(9), (v[0] / 1e9).toFixed(2).padStart(8), (v[1] / 1e9).toFixed(2).padStart(8), (v[2] / 1e6).toFixed(1).padStart(8), (v[3] / 1e6).toFixed(1).padStart(8), (v[4] / 1e3).toFixed(1).padStart(8), '|', (v[0] / z[0]).toFixed(3), (v[1] / z[1]).toFixed(3), (v[5] / z[5]).toFixed(3)); }

EOFX
cat > ../work/apps.sh <<'EOFX'
# the 4 other programs: npm packages by their lock file, bundled to 1 file each
apps4() ( cd "$W" || exit 8; unset NODE_ENV; mkdir -p apps && cp "$K/apps-package.json" apps/package.json && cp "$K/apps-lock.json" apps/package-lock.json && cd apps && npm ci --ignore-scripts --no-audit --no-fund --loglevel=error 2>&1 | tail -3; "$N" "$K/bundle.cjs" . "$K" 2>&1 | tail -5; cp node_modules/bootstrap/dist/css/bootstrap.css .; ls -l *.cjs | awk '{print $5,$9}' )
# apps_cases <reps> <engines...>: cases.json; engine: name=binary flags
apps_cases() { "$N" - "$@" > cases.json <<'EOJ'
const [node, ps, ...es] = process.argv.slice(2); const K = process.env.K; const A = { babel: ['babel.cjs', 'bab/babel.js', 'out-x'], react: ['apps/react.cjs', '150'], rollup: ['apps/rollup.cjs', 'apps/node_modules/lodash-es', '8'], postcss: ['apps/postcss.cjs', 'apps/bootstrap.css', '5'], eslint: ['apps/eslint.cjs', 'out-x', '4'] };
const o = []; for (const p of ps.split(',')) for (const e of es) { const [n, b, ...f] = e.split('|'); o.push({ prog: p, eng: n, cmd: [b, ...(n === 'jl' ? [] : ['run']), ...f, K + '/shim.cjs', ...A[p]] }); } console.log(JSON.stringify(o));
EOJ
}

EOFX
cat > ../work/bundle.cjs <<'EOFX'
// bundle.cjs <folder with node_modules> <helpers>: each program as one CommonJS file in the folder
const path = require('path'); const [, , dir, K] = process.argv; const D = path.resolve(dir); const es = require(D + '/node_modules/esbuild');
const go = (n, extra = {}) => es.buildSync({ entryPoints: [K + `/app-${n}.js`], bundle: true, format: 'cjs', platform: 'node', outfile: `${D}/${n}.cjs`, nodePaths: [D + '/node_modules'], define: { 'process.env.NODE_ENV': '"production"' }, logLevel: 'error', ...extra });
go('eslint', { alias: { debug: D + '/node_modules/debug/src/browser.js' } }); go('react', { alias: { 'react-dom/server': D + '/node_modules/react-dom/cjs/react-dom-server-legacy.browser.production.js' } }); go('postcss'); go('rollup', { alias: { ROLLUP: D + '/node_modules/rollup/dist/rollup.browser.js' } });

EOFX
cat > ../work/apps-package.json <<'EOFX'
{ "private": true, "dependencies": { "eslint": "10.17.0", "@eslint/js": "*", "rollup": "2.80.0", "postcss": "8.5.35", "autoprefixer": "10.7.1", "postcss-nested": "9.0.1", "cssnano": "10.2.0", "react": "19.3.1", "react-dom": "19.3.1", "esbuild": "0.28.2", "bootstrap": "5.3.9", "lodash-es": "4.18.1" } }

EOFX
cat > ../work/apps-lock.json <<'EOFX'
{
  "name": "apps",
  "lockfileVersion": 3,
  "requires": true,
  "packages": {
    "": {
      "dependencies": {
        "@eslint/js": "*",
        "autoprefixer": "10.7.1",
        "bootstrap": "5.3.9",
        "cssnano": "10.2.0",
        "esbuild": "0.28.2",
        "eslint": "10.17.0",
        "lodash-es": "4.18.1",
        "postcss": "8.5.35",
        "postcss-nested": "9.0.1",
        "react": "19.3.1",
        "react-dom": "19.3.1",
        "rollup": "2.80.0"
      }
    },
    "node_modules/@cacheable/memory": {
      "version": "2.2.2",
      "resolved": "https://registry.npmjs.org/@cacheable/memory/-/memory-2.2.2.tgz",
      "integrity": "sha512-3hVfIqv0zB6W6TmFQS/O5qJY5G/PHpIFWn97VJso4m/GhjQra3X5Pwr7ST1e2QH5I0XBVCY55IK4ZvaP/HO1qw==",
      "license": "MIT",
      "dependencies": {
        "@cacheable/utils": "^2.5.2",
        "@keyv/bigmap": "^1.3.1",
        "hookified": "^3.0.4",
        "keyv": "^5.6.0"
      }
    },
    "node_modules/@cacheable/utils": {
      "version": "2.5.2",
      "resolved": "https://registry.npmjs.org/@cacheable/utils/-/utils-2.5.2.tgz",
      "integrity": "sha512-tg+/fHidqcD3cDa1n3CzrGjCVL9UzxP4UORvMgNtR1qSa3k95v8qkD3JfigHJwkoyec3ewI4pDlSIvWbs709pQ==",
      "license": "MIT",
      "dependencies": {
        "hashery": "^3.0.2",
        "keyv": "^5.6.0"
      }
    },
    "node_modules/@colordx/core": {
      "version": "7.6.1",
      "resolved": "https://registry.npmjs.org/@colordx/core/-/core-7.6.1.tgz",
      "integrity": "sha512-sp827Ru6AUeNPUvpdxtjONhD+YZxsM1ilwSP4f5rSt6XHMtfOK9OhavfjHik0iwfJKXNRmveEtcbQujA42y07Q==",
      "license": "MIT",
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@csstools/css-tokenizer": {
      "version": "4.0.3",
      "resolved": "https://registry.npmjs.org/@csstools/css-tokenizer/-/css-tokenizer-4.0.3.tgz",
      "integrity": "sha512-gdkFe/Z4KU1q8Y5S3GYScXGcOnO56dgWwIs5+97Ij1VIKISItOIUlCXUq4VLbdnRclF+SSQ49sLsn3KeV111AA==",
      "funding": [
        {
          "type": "github",
          "url": "https://github.com/sponsors/csstools"
        },
        {
          "type": "opencollective",
          "url": "https://opencollective.com/csstools"
        }
      ],
      "license": "MIT",
      "engines": {
        "node": ">=20.19.0"
      }
    },
    "node_modules/@esbuild/aix-ppc64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/aix-ppc64/-/aix-ppc64-0.28.2.tgz",
      "integrity": "sha512-XExcO+dvLKvVtNTibSTBej1NCAbaGhWn9Ww1ZPx80qsahhPFe/8jgWP0IchNe0F3HwkU7n8ejhH8bjonqht8mQ==",
      "cpu": [
        "ppc64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "aix"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/android-arm": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/android-arm/-/android-arm-0.28.2.tgz",
      "integrity": "sha512-kXXoiPVVGQcnIYGOeaovwOURpniDBpSq4A03qkQ+BMQqtGG6HYap3xne9C1O1yo4TR3qxlCX5IqqmX6fFo2Lqg==",
      "cpu": [
        "arm"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "android"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/android-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/android-arm64/-/android-arm64-0.28.2.tgz",
      "integrity": "sha512-5YfKeeI8qWfBZIX+u2xZC3Zlb3Os/gLS2sbEKM+I4ZOcsWmHS2WLysCcQZDAFRslDUU5Oiq44gf6PYN1vGwG5A==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "android"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/android-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/android-x64/-/android-x64-0.28.2.tgz",
      "integrity": "sha512-O387ite7SzUyCcy3JQX4P4bLtEA7bLLkx+esve5JHnyYfNTxcVpXZo9jhdB0lTKN44gztELTdU7nS8Nr16Fs1Q==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "android"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/darwin-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/darwin-arm64/-/darwin-arm64-0.28.2.tgz",
      "integrity": "sha512-n4KqkOQrraxHJcgjM1RvwbigfQKIKJVpM7xp+KsxiyUSrRdIXnt73VhrPAx0fV44hgfmIVKjxMN9J1t5jySVkw==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "darwin"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/darwin-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/darwin-x64/-/darwin-x64-0.28.2.tgz",
      "integrity": "sha512-uq6suIWYP37qzGddBKPw5QEQPi6HiLGsO7UmkpfyaYNQ3D+rN6w6WfwH+nuqcGXWvawGwxOEroO4YGnFh95azw==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "darwin"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/freebsd-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/freebsd-arm64/-/freebsd-arm64-0.28.2.tgz",
      "integrity": "sha512-n+I0BTSRIoy+d6RPKnEVwql5UwBJolytvY4mAOIEJorKlqgPII8ix6slVVrfZ5Tnj7glIZvloylbB/EJPMWEXw==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "freebsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/freebsd-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/freebsd-x64/-/freebsd-x64-0.28.2.tgz",
      "integrity": "sha512-78XJTJkvPs0kz2w61301PJjXl4g7q3JqiYMZ/M/yVI73EHBrCRTgkhu9oqG7vPqq+a/yadEW8aD+agKlk5xrmg==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "freebsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-arm": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-arm/-/linux-arm-0.28.2.tgz",
      "integrity": "sha512-XlDnu2q5yoqems+xay6wSAcg9DDD7K9RLKZEBOMZm3ckNpJBvOX20tSfby8KfrrhINDyv9V2YVZKY/SpoGJI8w==",
      "cpu": [
        "arm"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-arm64/-/linux-arm64-0.28.2.tgz",
      "integrity": "sha512-pW4AC0P3it8c7do9MVM4p51FzHzdM/TZrerurgRcHJ2WTa1VQ1CIq18xncfpBJw4ojkiZZrKW2yIBWBP92j6Ug==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-ia32": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-ia32/-/linux-ia32-0.28.2.tgz",
      "integrity": "sha512-CYbnj78HsIeA+DhgUKgFCfvNsTHFhMMrinUrMZpDXJXKN8T3XViTZ/+wtHeVxEWY8ewSzTFN+nRmSwO2tZaLUQ==",
      "cpu": [
        "ia32"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-loong64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-loong64/-/linux-loong64-0.28.2.tgz",
      "integrity": "sha512-buwkd8nsph4R+ajRvw0qM5Hja/TXQow3ptzWO2EbG/cqcIkHloRrdlBtQlshyYGTNFvfkfJ5tpPLVkY4DtsPfQ==",
      "cpu": [
        "loong64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-mips64el": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-mips64el/-/linux-mips64el-0.28.2.tgz",
      "integrity": "sha512-ZVykbDyk7519VwiNb9Lcj9m8XM6v5V9uKPvrEMkkEedVewf+0itkhahp4HDpgERXhwLRpWFypsGbG/J8s0QjJA==",
      "cpu": [
        "mips64el"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-ppc64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-ppc64/-/linux-ppc64-0.28.2.tgz",
      "integrity": "sha512-CAXl+Dtd9UUuJd8pKKdwh6MLm3MUMiqMPmhZ3tTSXPqfyQ3vDl6R5hZdZ/kYojK4ofXtdfSv1tFq8XzWx3heNQ==",
      "cpu": [
        "ppc64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-riscv64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-riscv64/-/linux-riscv64-0.28.2.tgz",
      "integrity": "sha512-GeXCej4IQtU1B+QlDV8W/RRvbzI3O/Stss+/bCXv4lZls5WGRtu2a+3JkA3i4qIUlMXpcHebWpF8AkJhATowuA==",
      "cpu": [
        "riscv64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-s390x": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-s390x/-/linux-s390x-0.28.2.tgz",
      "integrity": "sha512-3H1weTYZPxt/WOhByszQZybS9w5lKzUn1FDMsgEChbHWQwHYQQRfBxgCcZvPhjHfKyJjIievvMmEUawJrdY9Dg==",
      "cpu": [
        "s390x"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/linux-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/linux-x64/-/linux-x64-0.28.2.tgz",
      "integrity": "sha512-4xTZr1FUmSoQW4XIWmit3tzQrUTZM+N3P0XV8xROKYF50XfI7xeO90+1bZvNwxIufQ9hDQVRJH5YhgPVF8A/HQ==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "linux"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/netbsd-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/netbsd-arm64/-/netbsd-arm64-0.28.2.tgz",
      "integrity": "sha512-sSATRjPeDBg3pdgHoQfoYBob11Kk1FGa9lui5RIHZCoCkJa9QKlvl3/vKz2usCmYYjs7ymJR/2Nnsqe+Hjt5nw==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "netbsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/netbsd-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/netbsd-x64/-/netbsd-x64-0.28.2.tgz",
      "integrity": "sha512-lqnzCV+mM0gIADaKihiCg6ifgfU2L3h5E33rNQBN1Y4MaVGnzryzmvvf7UHxprpQdE8hpqLolJ9Rl+SkIRDpyw==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "netbsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/openbsd-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/openbsd-arm64/-/openbsd-arm64-0.28.2.tgz",
      "integrity": "sha512-AL2qJILH7lNjrDmCQDvdxMfAUIv8KMNZOvrwAQ8i8//ntL9FflhOyMJ8OZSMBb8/AWXe3/5v5S20y3zCoZWKoQ==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "openbsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/openbsd-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/openbsd-x64/-/openbsd-x64-0.28.2.tgz",
      "integrity": "sha512-QtiuPytchRyC4rwUKhexJdQKvDuZ6hWloi3igqPQNUJCS1/v9EiO3UTOXR6A3FoMo4fnAKbWJdqaIwhOzh8qEw==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "openbsd"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/openharmony-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/openharmony-arm64/-/openharmony-arm64-0.28.2.tgz",
      "integrity": "sha512-WkhYDmpTjLvGlScA1rwjRUmhl4k8oXR3cIbtqWmELgU/dFeHHlEllxDvdWcNJV9rbzCexB5vz8gtNewWLgCT7Q==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "openharmony"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/sunos-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/sunos-x64/-/sunos-x64-0.28.2.tgz",
      "integrity": "sha512-GPMSkTOtMnv2U2F8gxe4Io6qmVs+YKyp832Etqqxr0hFngmXQ3rzwytelm3GIn7T4VviRUlf3sOgBOiTdvaf7g==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "sunos"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/win32-arm64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/win32-arm64/-/win32-arm64-0.28.2.tgz",
      "integrity": "sha512-PIhhEkE9uPBleRBrQEJpUn7MBnibZzbGzYWPmY3x+YoVg/95zbjB4CxPPOQ8l5tYYM4mMaCthF8/1DIfBQQyWQ==",
      "cpu": [
        "arm64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "win32"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/win32-ia32": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/win32-ia32/-/win32-ia32-0.28.2.tgz",
      "integrity": "sha512-YmJbfTlvU7Sdn9BB+4PRES4oB6pxgS37MAONj+hBr/cpXS1aBPKXxNnDbu+QCWPj0o9dgyxeq79g6c5P8KeuYA==",
      "cpu": [
        "ia32"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "win32"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@esbuild/win32-x64": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/@esbuild/win32-x64/-/win32-x64-0.28.2.tgz",
      "integrity": "sha512-5ebpxr3nWMzrL/rnUI755Jkuee0bHL/Gq0WTF9lvcpv73wAp5eu8MfBUgWK9bhWvZjj7yX8etf/8tI8Ney695g==",
      "cpu": [
        "x64"
      ],
      "license": "MIT",
      "optional": true,
      "os": [
        "win32"
      ],
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/@eslint-community/eslint-utils": {
      "version": "4.10.1",
      "resolved": "https://registry.npmjs.org/@eslint-community/eslint-utils/-/eslint-utils-4.10.1.tgz",
      "integrity": "sha512-cuadcxVFE8sDK6iWJbs8Sn0av2Nrh2QSGQhVlBW9AaAHqHwjWsZHT8LJ4hFGPh7ASBV2deFdM7H/DPjulmh8rg==",
      "license": "MIT",
      "dependencies": {
        "eslint-visitor-keys": "^3.4.3"
      },
      "engines": {
        "node": "^12.22.0 || ^14.17.0 || >=16.0.0"
      },
      "funding": {
        "url": "https://opencollective.com/eslint"
      },
      "peerDependencies": {
        "eslint": "^6.0.0 || ^7.0.0 || >=8.0.0"
      }
    },
    "node_modules/@eslint-community/eslint-utils/node_modules/eslint-visitor-keys": {
      "version": "3.4.3",
      "resolved": "https://registry.npmjs.org/eslint-visitor-keys/-/eslint-visitor-keys-3.4.3.tgz",
      "integrity": "sha512-wpc+LXeiyiisxPlEkUzU6svyS1frIO3Mgxj1fdy7Pm8Ygzguax2N3Fa/D/ag1WqbOprdI+uY6wMUl8/a2G+iag==",
      "license": "Apache-2.0",
      "engines": {
        "node": "^12.22.0 || ^14.17.0 || >=16.0.0"
      },
      "funding": {
        "url": "https://opencollective.com/eslint"
      }
    },
    "node_modules/@eslint-community/regexpp": {
      "version": "4.12.4",
      "resolved": "https://registry.npmjs.org/@eslint-community/regexpp/-/regexpp-4.12.4.tgz",
      "integrity": "sha512-1qH3WeISXHFS8P3QI0lntHlMrlfTh1OarxlRbPNDEkSCqoyXC3apBE7MDyRKOL8HpuW48aQtff30wvEFww/4ww==",
      "license": "MIT",
      "engines": {
        "node": "^12.0.0 || ^14.0.0 || >=16.0.0"
      }
    },
    "node_modules/@eslint/config-array": {
      "version": "0.23.7",
      "resolved": "https://registry.npmjs.org/@eslint/config-array/-/config-array-0.23.7.tgz",
      "integrity": "sha512-Ix1tmZjA7/OmE7ROAfORe83hVnqlDzLpZVHFjHQt5mvLm1U03qMexpaxKqFIL362QV32SoPaZqmKQr3tdqFY2w==",
      "license": "Apache-2.0",
      "dependencies": {
        "@eslint/object-schema": "^3.0.5",
        "debug": "^4.3.1",
        "minimatch": "^11.0.5"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      }
    },
    "node_modules/@eslint/config-helpers": {
      "version": "0.7.0",
      "resolved": "https://registry.npmjs.org/@eslint/config-helpers/-/config-helpers-0.7.0.tgz",
      "integrity": "sha512-DObd/KKUsU+FaFv4PLxSRenpXfQWmPXXP3pPZ6/K1PCrMu2vQpMDMuQe/BqYeoLcz8ro0bVDF1RxOJgfVEdhUw==",
      "license": "Apache-2.0",
      "dependencies": {
        "@eslint/core": "^1.2.1"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      }
    },
    "node_modules/@eslint/core": {
      "version": "1.2.1",
      "resolved": "https://registry.npmjs.org/@eslint/core/-/core-1.2.1.tgz",
      "integrity": "sha512-MwcE1P+AZ4C6DWlpin/OmOA54mmIZ/+xZuJiQd4SyB29oAJjN30UW9wkKNptW2ctp4cEsvhlLY/CsQ1uoHDloQ==",
      "license": "Apache-2.0",
      "dependencies": {
        "@types/json-schema": "^7.0.15"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      }
    },
    "node_modules/@eslint/js": {
      "version": "10.0.1",
      "resolved": "https://registry.npmjs.org/@eslint/js/-/js-10.0.1.tgz",
      "integrity": "sha512-zeR9k5pd4gxjZ0abRoIaxdc7I3nDktoXZk2qOv9gCNWx3mVwEn32VRhyLaRsDiJjTs0xq/T8mfPtyuXu7GWBcA==",
      "license": "MIT",
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      },
      "funding": {
        "url": "https://eslint.org/donate"
      },
      "peerDependencies": {
        "eslint": "^10.0.0"
      },
      "peerDependenciesMeta": {
        "eslint": {
          "optional": true
        }
      }
    },
    "node_modules/@eslint/object-schema": {
      "version": "3.0.5",
      "resolved": "https://registry.npmjs.org/@eslint/object-schema/-/object-schema-3.0.5.tgz",
      "integrity": "sha512-vqTaUEgxzm+YDSdElad6PiRoX4t8VGDjCtt05zn4nU810UIx/uNEV7/lZJ6KwFThKZOzOxzXy48da+No7HZaMw==",
      "license": "Apache-2.0",
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      }
    },
    "node_modules/@eslint/plugin-kit": {
      "version": "0.7.3",
      "resolved": "https://registry.npmjs.org/@eslint/plugin-kit/-/plugin-kit-0.7.3.tgz",
      "integrity": "sha512-IkO+/KEUvwbVpiURZg+P7zF74z5Jxe0UgJxVni+RtoHQ6IZieXaO02kmadomap/q+l6bc/jdPGGqTjhuZnuz1Q==",
      "license": "Apache-2.0",
      "dependencies": {
        "@eslint/core": "^1.2.1",
        "levn": "^0.4.1"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      }
    },
    "node_modules/@humanfs/core": {
      "version": "0.19.2",
      "resolved": "https://registry.npmjs.org/@humanfs/core/-/core-0.19.2.tgz",
      "integrity": "sha512-UhXNm+CFMWcbChXywFwkmhqjs3PRCmcSa/hfBgLIb7oQ5HNb1wS0icWsGtSAUNgefHeI+eBrA8I1fxmbHsGdvA==",
      "license": "Apache-2.0",
      "dependencies": {
        "@humanfs/types": "^0.15.0"
      },
      "engines": {
        "node": ">=18.18.0"
      }
    },
    "node_modules/@humanfs/node": {
      "version": "0.16.8",
      "resolved": "https://registry.npmjs.org/@humanfs/node/-/node-0.16.8.tgz",
      "integrity": "sha512-gE1eQNZ3R++kTzFUpdGlpmy8kDZD/MLyHqDwqjkVQI0JMdI1D51sy1H958PNXYkM2rAac7e5/CnIKZrHtPh3BQ==",
      "license": "Apache-2.0",
      "dependencies": {
        "@humanfs/core": "^0.19.2",
        "@humanfs/types": "^0.15.0",
        "@humanwhocodes/retry": "^0.4.0"
      },
      "engines": {
        "node": ">=18.18.0"
      }
    },
    "node_modules/@humanfs/types": {
      "version": "0.15.0",
      "resolved": "https://registry.npmjs.org/@humanfs/types/-/types-0.15.0.tgz",
      "integrity": "sha512-ZZ1w0aoQkwuUuC7Yf+7sdeaNfqQiiLcSRbfI08oAxqLtpXQr9AIVX7Ay7HLDuiLYAaFPu8oBYNq/QIi9URHJ3Q==",
      "license": "Apache-2.0",
      "engines": {
        "node": ">=18.18.0"
      }
    },
    "node_modules/@humanwhocodes/module-importer": {
      "version": "1.0.1",
      "resolved": "https://registry.npmjs.org/@humanwhocodes/module-importer/-/module-importer-1.0.1.tgz",
      "integrity": "sha512-bxveV4V8v5Yb4ncFTT3rPSgZBOpCkjfK0y4oVVVJwIuDVBRMDXrPyXRL988i5ap9m9bnyEEjWfm5WkBmtffLfA==",
      "license": "Apache-2.0",
      "engines": {
        "node": ">=12.22"
      },
      "funding": {
        "type": "github",
        "url": "https://github.com/sponsors/nzakas"
      }
    },
    "node_modules/@humanwhocodes/retry": {
      "version": "0.4.3",
      "resolved": "https://registry.npmjs.org/@humanwhocodes/retry/-/retry-0.4.3.tgz",
      "integrity": "sha512-bV0Tgo9K4hfPCek+aMAn81RppFKv2ySDQeMoSZuvTASywNTnVJCArCZE2FWqpvIatKu7VMRLWlR1EazvVhDyhQ==",
      "license": "Apache-2.0",
      "engines": {
        "node": ">=18.18"
      },
      "funding": {
        "type": "github",
        "url": "https://github.com/sponsors/nzakas"
      }
    },
    "node_modules/@isaacs/nonrecursive-glob-match": {
      "version": "1.1.11",
      "resolved": "https://registry.npmjs.org/@isaacs/nonrecursive-glob-match/-/nonrecursive-glob-match-1.1.11.tgz",
      "integrity": "sha512-sOusAQgGncjOTVw+B4F9fZOiyW4Azu+iMCg7zGOSCCUE6G3NgYL7FITkl2vb1sKbSTbZq+7vbd9OYqcGi4ls2g==",
      "license": "BlueOak-1.0.0"
    },
    "node_modules/@keyv/bigmap": {
      "version": "1.3.1",
      "resolved": "https://registry.npmjs.org/@keyv/bigmap/-/bigmap-1.3.1.tgz",
      "integrity": "sha512-WbzE9sdmQtKy8vrNPa9BRnwZh5UF4s1KTmSK0KUVLo3eff5BlQNNWDnFOouNpKfPKDnms9xynJjsMYjMaT/aFQ==",
      "license": "MIT",
      "dependencies": {
        "hashery": "^1.4.0",
        "hookified": "^1.15.0"
      },
      "engines": {
        "node": ">= 18"
      },
      "peerDependencies": {
        "keyv": "^5.6.0"
      }
    },
    "node_modules/@keyv/bigmap/node_modules/hashery": {
      "version": "1.5.1",
      "resolved": "https://registry.npmjs.org/hashery/-/hashery-1.5.1.tgz",
      "integrity": "sha512-iZyKG96/JwPz1N55vj2Ie2vXbhu440zfUfJvSwEqEbeLluk7NnapfGqa7LH0mOsnDxTF85Mx8/dyR6HfqcbmbQ==",
      "license": "MIT",
      "dependencies": {
        "hookified": "^1.15.0"
      },
      "engines": {
        "node": ">=20"
      }
    },
    "node_modules/@keyv/bigmap/node_modules/hookified": {
      "version": "1.15.1",
      "resolved": "https://registry.npmjs.org/hookified/-/hookified-1.15.1.tgz",
      "integrity": "sha512-MvG/clsADq1GPM2KGo2nyfaWVyn9naPiXrqIe4jYjXNZQt238kWyOGrsyc/DmRAQ+Re6yeo6yX/yoNCG5KAEVg==",
      "license": "MIT"
    },
    "node_modules/@keyv/serialize": {
      "version": "1.1.1",
      "resolved": "https://registry.npmjs.org/@keyv/serialize/-/serialize-1.1.1.tgz",
      "integrity": "sha512-dXn3FZhPv0US+7dtJsIi2R+c7qWYiReoEh5zUntWCf4oSpMNib8FDhSoed6m3QyZdx5hK7iLFkYk3rNxwt8vTA==",
      "license": "MIT"
    },
    "node_modules/@popperjs/core": {
      "version": "2.11.8",
      "resolved": "https://registry.npmjs.org/@popperjs/core/-/core-2.11.8.tgz",
      "integrity": "sha512-P1st0aksCrn9sGZhp8GMYwBnQsbvAWsZAX44oXNNvLHGqAOcoVxmjZiohstwQ7SqKnbR47akdNi+uleWD8+g6A==",
      "license": "MIT",
      "peer": true,
      "funding": {
        "type": "opencollective",
        "url": "https://opencollective.com/popperjs"
      }
    },
    "node_modules/@types/estree": {
      "version": "1.0.11",
      "resolved": "https://registry.npmjs.org/@types/estree/-/estree-1.0.11.tgz",
      "integrity": "sha512-YBdNe5JcjYR0sPhJW1QIeRCmI11YhYvaRuGCs9+WCeTTb+Yhb2BE2XMe5/wAqF10FK5g3+q1PDhQABfT7aX0gg==",
      "license": "MIT"
    },
    "node_modules/@types/json-schema": {
      "version": "7.0.15",
      "resolved": "https://registry.npmjs.org/@types/json-schema/-/json-schema-7.0.15.tgz",
      "integrity": "sha512-5+fP8P8MFNC+AyZCDxrB2pkZFPGzqQWUzpSeuuVLvm8VMcorNYavBqoFcxK8bQz4Qsbn4oUEEem4wDLfcysGHA==",
      "license": "MIT"
    },
    "node_modules/acorn": {
      "version": "8.19.2",
      "resolved": "https://registry.npmjs.org/acorn/-/acorn-8.19.2.tgz",
      "integrity": "sha512-UlXz1bm+5jr58+6wbIbp2doUeFW8j+aQzLQjdP5o3jymYJ4GzQcYgqEKrMXG+4GSaQ3UB6pF6TmtxQwLmLq6gA==",
      "license": "MIT",
      "bin": {
        "acorn": "bin/acorn"
      },
      "engines": {
        "node": ">=0.4.0"
      }
    },
    "node_modules/acorn-jsx": {
      "version": "5.3.2",
      "resolved": "https://registry.npmjs.org/acorn-jsx/-/acorn-jsx-5.3.2.tgz",
      "integrity": "sha512-rq9s+JNhf0IChjtDXxllJ7g41oZk5SlXtp0LHwyA5cejwn7vKmKp4pPri6YEePv2PU65sAsegbXtIinmDFDXgQ==",
      "license": "MIT",
      "peerDependencies": {
        "acorn": "^6.0.0 || ^7.0.0 || ^8.0.0"
      }
    },
    "node_modules/ajv": {
      "version": "6.15.1",
      "resolved": "https://registry.npmjs.org/ajv/-/ajv-6.15.1.tgz",
      "integrity": "sha512-mKs4JNcB+u0Oc33E0AWfBgLCy4SCWKhJHBgpwxem9SwAR4x7AOPWdz/3qhAOQdyNMDMgyE6TttQD7uacwzYj3w==",
      "license": "MIT",
      "dependencies": {
        "fast-deep-equal": "^3.1.1",
        "fast-json-stable-stringify": "^2.0.0",
        "json-schema-traverse": "^0.4.1",
        "uri-js": "^4.2.2"
      },
      "funding": {
        "type": "github",
        "url": "https://github.com/sponsors/epoberezkin"
      }
    },
    "node_modules/autoprefixer": {
      "version": "10.7.1",
      "resolved": "https://registry.npmjs.org/autoprefixer/-/autoprefixer-10.7.1.tgz",
      "integrity": "sha512-31gytPEDUG/d6BMWYKP32EyyLmA0fxcR1sRuLsaOXrxq4qNVFcRLx9SUuWRqqoNzpynlxcyDHvCuOMjnWNJ9mQ==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/postcss/"
        },
        {
          "type": "tidelift",
          "url": "https://tidelift.com/funding/github/npm/autoprefixer"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "dependencies": {
        "browserslist": "^4.29.6",
        "caniuse-lite": "^1.0.30001828",
        "fraction.js": "^5.3.4",
        "picocolors": "^1.1.1",
        "postcss-value-parser": "^4.2.0"
      },
      "bin": {
        "autoprefixer": "bin/autoprefixer"
      },
      "engines": {
        "node": "^10 || ^12 || >=14"
      },
      "peerDependencies": {
        "postcss": "^8.1.0"
      }
    },
    "node_modules/balanced-match": {
      "version": "4.0.4",
      "resolved": "https://registry.npmjs.org/balanced-match/-/balanced-match-4.0.4.tgz",
      "integrity": "sha512-BLrgEcRTwX2o6gGxGOCNyMvGSp35YofuYzw9h1IMTRmKqttAZZVU67bdb9Pr2vUHA8+j3i2tJfjO6C6+4myGTA==",
      "license": "MIT",
      "engines": {
        "node": "18 || 20 || >=22"
      }
    },
    "node_modules/baseline-browser-mapping": {
      "version": "2.11.46",
      "resolved": "https://registry.npmjs.org/baseline-browser-mapping/-/baseline-browser-mapping-2.11.46.tgz",
      "integrity": "sha512-Jk24mGVzPSBapc3c6BQYCfVl0utM/TSF2m45rv7N751py9N6Xyfu+gDyAXEUxxREstjLmpCgHq4ucYuQaP9BQQ==",
      "license": "Apache-2.0",
      "bin": {
        "baseline-browser-mapping": "dist/cli.cjs"
      },
      "engines": {
        "node": ">=6.0.0"
      }
    },
    "node_modules/bootstrap": {
      "version": "5.3.9",
      "resolved": "https://registry.npmjs.org/bootstrap/-/bootstrap-5.3.9.tgz",
      "integrity": "sha512-20cU0rcfw8WdxtVbmfU+xT2EjvVTw9Ror/h1Qvd7DXCujRg8OO9mdBCsmTHdJFf3BuadmBNJtgIuUXsBqSkk/w==",
      "funding": [
        {
          "type": "github",
          "url": "https://github.com/sponsors/twbs"
        },
        {
          "type": "opencollective",
          "url": "https://opencollective.com/bootstrap"
        }
      ],
      "license": "MIT",
      "peerDependencies": {
        "@popperjs/core": "^2.11.8"
      }
    },
    "node_modules/brace-expansion": {
      "version": "5.1.6",
      "resolved": "https://registry.npmjs.org/brace-expansion/-/brace-expansion-5.1.6.tgz",
      "integrity": "sha512-5lEFQ+l0ycwynRkc7f9Cny32Pe2tmBvE2G7qtlXR+bFo270j9N0v5pUDuJQDzbzFPwVjEEijs70FMeAnv4bsSw==",
      "license": "MIT",
      "dependencies": {
        "balanced-match": "^4.0.2"
      },
      "engines": {
        "node": "20 || >=22"
      }
    },
    "node_modules/browserslist": {
      "version": "4.30.0",
      "resolved": "https://registry.npmjs.org/browserslist/-/browserslist-4.30.0.tgz",
      "integrity": "sha512-t4ozzUM4hG9tl8A7aKwCVFmXBSbKDkYeduivsnuYQ50ZremInN4uYkxAq4AnwqLxOp03cC4cMf3Dl2VkCxOUEQ==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/browserslist"
        },
        {
          "type": "tidelift",
          "url": "https://tidelift.com/funding/github/npm/browserslist"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "dependencies": {
        "baseline-browser-mapping": "^2.11.45",
        "caniuse-lite": "^1.0.30001835",
        "electron-to-chromium": "^1.5.513",
        "node-releases": "^2.0.70",
        "update-browserslist-db": "^1.4.0"
      },
      "bin": {
        "browserslist": "cli.js"
      },
      "engines": {
        "node": "^6 || ^7 || ^8 || ^9 || ^10 || ^11 || ^12 || >=13.7"
      }
    },
    "node_modules/cacheable": {
      "version": "2.6.0",
      "resolved": "https://registry.npmjs.org/cacheable/-/cacheable-2.6.0.tgz",
      "integrity": "sha512-VluBvpFvZJHlgdtHed9KbiYojHJowXnGMeA2ynHZ5YtFHNx5upeqnwuw3U0C3IWRbjjolaRxC+l18zr96ei3KA==",
      "license": "MIT",
      "dependencies": {
        "@cacheable/memory": "^2.2.2",
        "@cacheable/utils": "^2.5.2",
        "hookified": "^3.0.4",
        "keyv": "^5.6.0",
        "qified": "^0.13.2"
      }
    },
    "node_modules/caniuse-lite": {
      "version": "1.0.30001835",
      "resolved": "https://registry.npmjs.org/caniuse-lite/-/caniuse-lite-1.0.30001835.tgz",
      "integrity": "sha512-IG9v1v4TDMba/t3JZ1D1z1N+t2WIkFg3OnHbYwKR0tgbFbDK86BjYKUF1tPV4AzSESzvrSEDCPHvNs6oL5oyww==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/browserslist"
        },
        {
          "type": "tidelift",
          "url": "https://tidelift.com/funding/github/npm/caniuse-lite"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "CC-BY-4.0"
    },
    "node_modules/cross-spawn": {
      "version": "7.1.2",
      "resolved": "https://registry.npmjs.org/cross-spawn/-/cross-spawn-7.1.2.tgz",
      "integrity": "sha512-8BPK2r+sKWC8sDinRwLwrFMq2lXTBBwzYYEB9LiCznfMurOi4FOvQflq3XOLGG+HPdMSVpe+k/s96+AtDEOgPg==",
      "license": "MIT",
      "dependencies": {
        "path-key": "^3.1.0",
        "shebang-command": "^2.0.0",
        "which": "^2.0.1"
      },
      "engines": {
        "node": ">= 8"
      }
    },
    "node_modules/cssnano": {
      "version": "10.2.0",
      "resolved": "https://registry.npmjs.org/cssnano/-/cssnano-10.2.0.tgz",
      "integrity": "sha512-iQ8qnfSw30+Yc1hVCgLHw90YFozZD9AQ4DsoIBhcPP94senvwNeBaBv2XcXytnlymE3h3ndUDP+jSI5r1VSVTw==",
      "license": "MIT",
      "dependencies": {
        "@colordx/core": "^7.6.0",
        "@csstools/css-tokenizer": "^4.0.3",
        "browserslist": "^4.29.6",
        "caniuse-lite": "^1.0.30001835",
        "postcss-calc": "^11.3.0"
      },
      "engines": {
        "node": "^22.22.3 || ^24.15.0 || >=26.0"
      },
      "funding": {
        "type": "opencollective",
        "url": "https://opencollective.com/cssnano"
      },
      "peerDependencies": {
        "postcss": "^8.5.35"
      }
    },
    "node_modules/debug": {
      "version": "4.4.3",
      "resolved": "https://registry.npmjs.org/debug/-/debug-4.4.3.tgz",
      "integrity": "sha512-RGwwWnwQvkVfavKVt22FGLw+xYSdzARwm0ru6DhTVA3umU5hZc28V3kO4stgYryrTlLpuvgI9GiijltAjNbcqA==",
      "license": "MIT",
      "dependencies": {
        "ms": "^2.1.3"
      },
      "engines": {
        "node": ">=6.0"
      },
      "peerDependenciesMeta": {
        "supports-color": {
          "optional": true
        }
      }
    },
    "node_modules/deep-is": {
      "version": "0.1.4",
      "resolved": "https://registry.npmjs.org/deep-is/-/deep-is-0.1.4.tgz",
      "integrity": "sha512-oIPzksmTg4/MriiaYGO+okXDT7ztn/w3Eptv/+gSIdMdKsJo0u4CfYNFJPy+4SKMuCqGw2wxnA+URMg3t8a/bQ==",
      "license": "MIT"
    },
    "node_modules/electron-to-chromium": {
      "version": "1.5.515",
      "resolved": "https://registry.npmjs.org/electron-to-chromium/-/electron-to-chromium-1.5.515.tgz",
      "integrity": "sha512-WF3ablRiaduQgpJUG2CaaZE/mE9KoJJoe7vbcZ8SgxD1eo3iSEANlgo7UOl34qFxhsFjxq+/9AISR3ySEnrdqw==",
      "license": "ISC"
    },
    "node_modules/esbuild": {
      "version": "0.28.2",
      "resolved": "https://registry.npmjs.org/esbuild/-/esbuild-0.28.2.tgz",
      "integrity": "sha512-HKVLS8dvII+xoKW9kmqxbRKrnWEXfJJr/FZhhJmiqIB0e053QNYFqOBouTMO/k5sID4MvCiUCvv8b9M4h32wIA==",
      "hasInstallScript": true,
      "license": "MIT",
      "bin": {
        "esbuild": "bin/esbuild"
      },
      "engines": {
        "node": ">=18"
      },
      "optionalDependencies": {
        "@esbuild/aix-ppc64": "0.28.2",
        "@esbuild/android-arm": "0.28.2",
        "@esbuild/android-arm64": "0.28.2",
        "@esbuild/android-x64": "0.28.2",
        "@esbuild/darwin-arm64": "0.28.2",
        "@esbuild/darwin-x64": "0.28.2",
        "@esbuild/freebsd-arm64": "0.28.2",
        "@esbuild/freebsd-x64": "0.28.2",
        "@esbuild/linux-arm": "0.28.2",
        "@esbuild/linux-arm64": "0.28.2",
        "@esbuild/linux-ia32": "0.28.2",
        "@esbuild/linux-loong64": "0.28.2",
        "@esbuild/linux-mips64el": "0.28.2",
        "@esbuild/linux-ppc64": "0.28.2",
        "@esbuild/linux-riscv64": "0.28.2",
        "@esbuild/linux-s390x": "0.28.2",
        "@esbuild/linux-x64": "0.28.2",
        "@esbuild/netbsd-arm64": "0.28.2",
        "@esbuild/netbsd-x64": "0.28.2",
        "@esbuild/openbsd-arm64": "0.28.2",
        "@esbuild/openbsd-x64": "0.28.2",
        "@esbuild/openharmony-arm64": "0.28.2",
        "@esbuild/sunos-x64": "0.28.2",
        "@esbuild/win32-arm64": "0.28.2",
        "@esbuild/win32-ia32": "0.28.2",
        "@esbuild/win32-x64": "0.28.2"
      }
    },
    "node_modules/escalade": {
      "version": "3.2.0",
      "resolved": "https://registry.npmjs.org/escalade/-/escalade-3.2.0.tgz",
      "integrity": "sha512-WUj2qlxaQtO4g6Pq5c29GTcWGDyd8itL8zTlipgECz3JesAiiOKotd8JU6otB3PACgG6xkJUyVhboMS+bje/jA==",
      "license": "MIT",
      "engines": {
        "node": ">=6"
      }
    },
    "node_modules/escape-string-regexp": {
      "version": "4.0.0",
      "resolved": "https://registry.npmjs.org/escape-string-regexp/-/escape-string-regexp-4.0.0.tgz",
      "integrity": "sha512-TtpcNJ3XAzx3Gq8sWRzJaVajRs0uVxA2YAkdb1jm2YkPz4G6egUFAyA3n5vtEIZefPk5Wa4UXbKuS5fKkJWdgA==",
      "license": "MIT",
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    },
    "node_modules/eslint": {
      "version": "10.17.0",
      "resolved": "https://registry.npmjs.org/eslint/-/eslint-10.17.0.tgz",
      "integrity": "sha512-R1P81bAAOJ6qFbOHejCVcrTNSYJkXGLeCbl5Uv6nCUmJwZ5VhCMp/69aFerVxFLe2hfD14vudMFsI9JeLmoMgQ==",
      "license": "MIT",
      "workspaces": [
        "packages/*"
      ],
      "dependencies": {
        "@eslint-community/eslint-utils": "^4.8.0",
        "@eslint-community/regexpp": "^4.12.2",
        "@eslint/config-array": "^0.23.7",
        "@eslint/config-helpers": "^0.7.0",
        "@eslint/core": "^1.2.1",
        "@eslint/plugin-kit": "^0.7.3",
        "@humanfs/node": "^0.16.8",
        "@humanwhocodes/module-importer": "^1.0.1",
        "@humanwhocodes/retry": "^0.4.2",
        "@types/estree": "^1.0.6",
        "ajv": "^6.14.0",
        "cross-spawn": "^7.0.6",
        "debug": "^4.3.2",
        "escape-string-regexp": "^4.0.0",
        "eslint-scope": "^9.1.3",
        "eslint-visitor-keys": "^5.0.1",
        "espree": "^11.2.0",
        "esquery": "^1.7.0",
        "esutils": "^2.0.2",
        "fast-deep-equal": "^3.1.3",
        "file-entry-cache": "11.1.5 || >11.1.6 <12",
        "find-up": "^5.0.0",
        "glob-parent": "^6.0.2",
        "ignore": "^5.2.0",
        "imurmurhash": "^0.1.4",
        "is-glob": "^4.0.0",
        "json-stable-stringify-without-jsonify": "^1.0.1",
        "minimatch": "^11.0.5",
        "natural-compare": "^1.4.0",
        "optionator": "^0.9.3"
      },
      "bin": {
        "eslint": "bin/eslint.js"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      },
      "funding": {
        "url": "https://eslint.org/donate"
      },
      "peerDependencies": {
        "jiti": "*"
      },
      "peerDependenciesMeta": {
        "jiti": {
          "optional": true
        }
      }
    },
    "node_modules/eslint-scope": {
      "version": "9.1.3",
      "resolved": "https://registry.npmjs.org/eslint-scope/-/eslint-scope-9.1.3.tgz",
      "integrity": "sha512-2xcpwhZm063GTeitwFjQM9AXfCFCNVJVMbvCmNbFs1H+Q8RTx/VkH3HvfvDmDAvg3xiThSTqZ7XcTMsLsHfitQ==",
      "license": "BSD-2-Clause",
      "dependencies": {
        "@types/estree": "^1.0.8",
        "estraverse": "^5.2.0"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      },
      "funding": {
        "url": "https://opencollective.com/eslint"
      }
    },
    "node_modules/eslint-visitor-keys": {
      "version": "5.0.1",
      "resolved": "https://registry.npmjs.org/eslint-visitor-keys/-/eslint-visitor-keys-5.0.1.tgz",
      "integrity": "sha512-tD40eHxA35h0PEIZNeIjkHoDR4YjjJp34biM0mDvplBe//mB+IHCqHDGV7pxF+7MklTvighcCPPZC7ynWyjdTA==",
      "license": "Apache-2.0",
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      },
      "funding": {
        "url": "https://opencollective.com/eslint"
      }
    },
    "node_modules/espree": {
      "version": "11.2.0",
      "resolved": "https://registry.npmjs.org/espree/-/espree-11.2.0.tgz",
      "integrity": "sha512-7p3DrVEIopW1B1avAGLuCSh1jubc01H2JHc8B4qqGblmg5gI9yumBgACjWo4JlIc04ufug4xJ3SQI8HkS/Rgzw==",
      "license": "BSD-2-Clause",
      "dependencies": {
        "acorn": "^8.16.0",
        "acorn-jsx": "^5.3.2",
        "eslint-visitor-keys": "^5.0.1"
      },
      "engines": {
        "node": "^20.19.0 || ^22.13.0 || >=24"
      },
      "funding": {
        "url": "https://opencollective.com/eslint"
      }
    },
    "node_modules/esquery": {
      "version": "1.7.0",
      "resolved": "https://registry.npmjs.org/esquery/-/esquery-1.7.0.tgz",
      "integrity": "sha512-Ap6G0WQwcU/LHsvLwON1fAQX9Zp0A2Y6Y/cJBl9r/JbW90Zyg4/zbG6zzKa2OTALELarYHmKu0GhpM5EO+7T0g==",
      "license": "BSD-3-Clause",
      "dependencies": {
        "estraverse": "^5.1.0"
      },
      "engines": {
        "node": ">=0.10"
      }
    },
    "node_modules/estraverse": {
      "version": "5.3.0",
      "resolved": "https://registry.npmjs.org/estraverse/-/estraverse-5.3.0.tgz",
      "integrity": "sha512-MMdARuVEQziNTeJD8DgMqmhwR11BRQ/cBP+pLtYdSTnf3MIO8fFeiINEbX36ZdNlfU/7A9f3gUw49B3oQsvwBA==",
      "license": "BSD-2-Clause",
      "engines": {
        "node": ">=4.0"
      }
    },
    "node_modules/esutils": {
      "version": "2.0.3",
      "resolved": "https://registry.npmjs.org/esutils/-/esutils-2.0.3.tgz",
      "integrity": "sha512-kVscqXk4OCp68SZ0dkgEKVi6/8ij300KBWTJq32P/dYeWTSwK41WyTxalN1eRmA5Z9UU/LX9D7FWSmV9SAYx6g==",
      "license": "BSD-2-Clause",
      "engines": {
        "node": ">=0.10.0"
      }
    },
    "node_modules/fast-deep-equal": {
      "version": "3.1.3",
      "resolved": "https://registry.npmjs.org/fast-deep-equal/-/fast-deep-equal-3.1.3.tgz",
      "integrity": "sha512-f3qQ9oQy9j2AhBe/H9VC91wLmKBCCU/gDOnKNAYG5hswO7BLKj09Hc5HYNz9cGI++xlpDCIgDaitVs03ATR84Q==",
      "license": "MIT"
    },
    "node_modules/fast-json-stable-stringify": {
      "version": "2.1.0",
      "resolved": "https://registry.npmjs.org/fast-json-stable-stringify/-/fast-json-stable-stringify-2.1.0.tgz",
      "integrity": "sha512-lhd/wF+Lk98HZoTCtlVraHtfh5XYijIjalXck7saUtuanSDyLMxnHhSXEDJqHxD7msR8D0uCmqlkwjCV8xvwHw==",
      "license": "MIT"
    },
    "node_modules/fast-levenshtein": {
      "version": "2.0.6",
      "resolved": "https://registry.npmjs.org/fast-levenshtein/-/fast-levenshtein-2.0.6.tgz",
      "integrity": "sha512-DCXu6Ifhqcks7TZKY3Hxp3y6qphY5SJZmrWMDrKcERSOXWQdMhU9Ig/PYrzyw/ul9jOIyh0N4M0tbC5hodg8dw==",
      "license": "MIT"
    },
    "node_modules/file-entry-cache": {
      "version": "11.1.7",
      "resolved": "https://registry.npmjs.org/file-entry-cache/-/file-entry-cache-11.1.7.tgz",
      "integrity": "sha512-aSZGs82wJcgA4Glc/SYnd93U8Odp/p2NhksStVjstLTS4aqKShQ2MKP13iE+yVibPCAhr/kePUSceis7dcSs3A==",
      "license": "MIT",
      "dependencies": {
        "flat-cache": "^6.1.25"
      }
    },
    "node_modules/find-up": {
      "version": "5.0.0",
      "resolved": "https://registry.npmjs.org/find-up/-/find-up-5.0.0.tgz",
      "integrity": "sha512-78/PXT1wlLLDgTzDs7sjq9hzz0vXD+zn+7wypEe4fXQxCmdmqfGsEPQxmiCSQI3ajFV91bVSsvNtrJRiW6nGng==",
      "license": "MIT",
      "dependencies": {
        "locate-path": "^6.0.0",
        "path-exists": "^4.0.0"
      },
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    },
    "node_modules/flat-cache": {
      "version": "6.1.25",
      "resolved": "https://registry.npmjs.org/flat-cache/-/flat-cache-6.1.25.tgz",
      "integrity": "sha512-TTBpZ6VOf6SMqd4q8CyzeJNWyHEUI9eRmqjxKeBV4akeepNBlIqWqXt2YQlZVUi2dq2dbDI4NXvuIaxqwn4Wkg==",
      "license": "MIT",
      "dependencies": {
        "cacheable": "^2.6.0",
        "flatted": "^3.4.4",
        "hookified": "^3.0.4"
      }
    },
    "node_modules/flatted": {
      "version": "3.6.1",
      "resolved": "https://registry.npmjs.org/flatted/-/flatted-3.6.1.tgz",
      "integrity": "sha512-y+dSAAo8rcx1/R6Z3XbZkNN2bou7nx+EhemVqSpklBZdLCxJbtCG4WnuGXrDanpFht8umbN0+4BLlf8wtDoLhg==",
      "license": "ISC"
    },
    "node_modules/fraction.js": {
      "version": "5.3.4",
      "resolved": "https://registry.npmjs.org/fraction.js/-/fraction.js-5.3.4.tgz",
      "integrity": "sha512-1X1NTtiJphryn/uLQz3whtY6jK3fTqoE3ohKs0tT+Ujr1W59oopxmoEh7Lu5p6vBaPbgoM0bzveAW4Qi5RyWDQ==",
      "license": "MIT",
      "engines": {
        "node": "*"
      },
      "funding": {
        "type": "github",
        "url": "https://github.com/sponsors/rawify"
      }
    },
    "node_modules/fsevents": {
      "version": "2.3.3",
      "resolved": "https://registry.npmjs.org/fsevents/-/fsevents-2.3.3.tgz",
      "integrity": "sha512-5xoDfX+fL7faATnagmWPpbFtwh/R77WmMMqqHGS65C3vvB0YHrgF+B1YmZ3441tMj5n63k0212XNoJwzlhffQw==",
      "hasInstallScript": true,
      "license": "MIT",
      "optional": true,
      "os": [
        "darwin"
      ],
      "engines": {
        "node": "^8.16.0 || ^10.6.0 || >=11.0.0"
      }
    },
    "node_modules/glob-parent": {
      "version": "6.0.2",
      "resolved": "https://registry.npmjs.org/glob-parent/-/glob-parent-6.0.2.tgz",
      "integrity": "sha512-XxwI8EOhVQgWp6iDL+3b0r86f4d6AX6zSU55HfB4ydCEuXLXc5FcYeOu+nnGftS4TEju/11rt4KJPTMgbfmv4A==",
      "license": "ISC",
      "dependencies": {
        "is-glob": "^4.0.3"
      },
      "engines": {
        "node": ">=10.13.0"
      }
    },
    "node_modules/hashery": {
      "version": "3.0.6",
      "resolved": "https://registry.npmjs.org/hashery/-/hashery-3.0.6.tgz",
      "integrity": "sha512-o5cIFPKDvcNbz8gjVfiguXhjnByXuEPLT3c39hsxD59sLA/6odMTRQNT2DFskAo/i8URfwLZfnqJG1xjVCBi+Q==",
      "license": "MIT",
      "dependencies": {
        "hookified": "^3.1.0"
      },
      "engines": {
        "node": ">=22.18"
      }
    },
    "node_modules/hookified": {
      "version": "3.3.1",
      "resolved": "https://registry.npmjs.org/hookified/-/hookified-3.3.1.tgz",
      "integrity": "sha512-ORUEDMQ9CkwDKKg4hAwMiCQ4famgD9kSsVzpfsDlyviBRWJ1As3M9yaJvpIH702Ru7MJGFnOLeabeHKxwqE/5A==",
      "license": "MIT",
      "engines": {
        "node": ">=22.18.0"
      }
    },
    "node_modules/ignore": {
      "version": "5.3.2",
      "resolved": "https://registry.npmjs.org/ignore/-/ignore-5.3.2.tgz",
      "integrity": "sha512-hsBTNUqQTDwkWtcdYI2i06Y/nUBEsNEDJKjWdigLvegy8kDuJAS8uRlpkkcQpyEXL0Z/pjDy5HBmMjRCJ2gq+g==",
      "license": "MIT",
      "engines": {
        "node": ">= 4"
      }
    },
    "node_modules/imurmurhash": {
      "version": "0.1.4",
      "resolved": "https://registry.npmjs.org/imurmurhash/-/imurmurhash-0.1.4.tgz",
      "integrity": "sha512-JmXMZ6wuvDmLiHEml9ykzqO6lwFbof0GG4IkcGaENdCRDDmMVnny7s5HsIgHCbaq0w2MyPhDqkhTUgS2LU2PHA==",
      "license": "MIT",
      "engines": {
        "node": ">=0.8.19"
      }
    },
    "node_modules/is-extglob": {
      "version": "2.1.1",
      "resolved": "https://registry.npmjs.org/is-extglob/-/is-extglob-2.1.1.tgz",
      "integrity": "sha512-SbKbANkN603Vi4jEZv49LeVJMn4yGwsbzZworEoyEiutsN3nJYdbO36zfhGJ6QEDpOZIFkDtnq5JRxmvl3jsoQ==",
      "license": "MIT",
      "engines": {
        "node": ">=0.10.0"
      }
    },
    "node_modules/is-glob": {
      "version": "4.0.3",
      "resolved": "https://registry.npmjs.org/is-glob/-/is-glob-4.0.3.tgz",
      "integrity": "sha512-xelSayHH36ZgE7ZWhli7pW34hNbNl8Ojv5KVmkJD4hBdD3th8Tfk9vYasLM+mXWOZhFkgZfxhLSnrwRr4elSSg==",
      "license": "MIT",
      "dependencies": {
        "is-extglob": "^2.1.1"
      },
      "engines": {
        "node": ">=0.10.0"
      }
    },
    "node_modules/isexe": {
      "version": "2.0.0",
      "resolved": "https://registry.npmjs.org/isexe/-/isexe-2.0.0.tgz",
      "integrity": "sha512-RHxMLp9lnKHGHRng9QFhRCMbYAcVpn69smSGcq3f36xjgVVWThj4qqLbTLlq7Ssj8B+fIQ1EuCEGI2lKsyQeIw==",
      "license": "ISC"
    },
    "node_modules/json-schema-traverse": {
      "version": "0.4.1",
      "resolved": "https://registry.npmjs.org/json-schema-traverse/-/json-schema-traverse-0.4.1.tgz",
      "integrity": "sha512-xbbCH5dCYU5T8LcEhhuh7HJ88HXuW3qsI3Y0zOZFKfZEHcpWiHU/Jxzk629Brsab/mMiHQti9wMP+845RPe3Vg==",
      "license": "MIT"
    },
    "node_modules/json-stable-stringify-without-jsonify": {
      "version": "1.0.1",
      "resolved": "https://registry.npmjs.org/json-stable-stringify-without-jsonify/-/json-stable-stringify-without-jsonify-1.0.1.tgz",
      "integrity": "sha512-Bdboy+l7tA3OGW6FjyFHWkP5LuByj1Tk33Ljyq0axyzdk9//JSi2u3fP1QSmd1KNwq6VOKYGlAu87CisVir6Pw==",
      "license": "MIT"
    },
    "node_modules/keyv": {
      "version": "5.6.0",
      "resolved": "https://registry.npmjs.org/keyv/-/keyv-5.6.0.tgz",
      "integrity": "sha512-CYDD3SOtsHtyXeEORYRx2qBtpDJFjRTGXUtmNEMGyzYOKj1TE3tycdlho7kA1Ufx9OYWZzg52QFBGALTirzDSw==",
      "license": "MIT",
      "dependencies": {
        "@keyv/serialize": "^1.1.1"
      }
    },
    "node_modules/levn": {
      "version": "0.4.1",
      "resolved": "https://registry.npmjs.org/levn/-/levn-0.4.1.tgz",
      "integrity": "sha512-+bT2uH4E5LGE7h/n3evcS/sQlJXCpIp6ym8OWJ5eV6+67Dsql/LaaT7qJBAt2rzfoa/5QBGBhxDix1dMt2kQKQ==",
      "license": "MIT",
      "dependencies": {
        "prelude-ls": "^1.2.1",
        "type-check": "~0.4.0"
      },
      "engines": {
        "node": ">= 0.8.0"
      }
    },
    "node_modules/locate-path": {
      "version": "6.0.0",
      "resolved": "https://registry.npmjs.org/locate-path/-/locate-path-6.0.0.tgz",
      "integrity": "sha512-iPZK6eYjbxRu3uB4/WZ3EsEIMJFMqAoopl3R+zuq0UjcAm/MO6KCweDgPfP3elTztoKP3KtnVHxTn2NHBSDVUw==",
      "license": "MIT",
      "dependencies": {
        "p-locate": "^5.0.0"
      },
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    },
    "node_modules/lodash-es": {
      "version": "4.18.1",
      "resolved": "https://registry.npmjs.org/lodash-es/-/lodash-es-4.18.1.tgz",
      "integrity": "sha512-J8xewKD/Gk22OZbhpOVSwcs60zhd95ESDwezOFuA3/099925PdHJ7OFHNTGtajL3AlZkykD32HykiMo+BIBI8A==",
      "license": "MIT"
    },
    "node_modules/minimatch": {
      "version": "11.0.23",
      "resolved": "https://registry.npmjs.org/minimatch/-/minimatch-11.0.23.tgz",
      "integrity": "sha512-WHiydKyU5ZyO/Oyu3Cvgzx/P6Gxh8B7Gef9f+AprkOKVyFkCFuxPxvf1zCG1RUiQ1XkKINqazRCtpQSWgAm4Hw==",
      "license": "BlueOak-1.0.0",
      "dependencies": {
        "@isaacs/nonrecursive-glob-match": "^1.1.11",
        "brace-expansion": "^5.1.6"
      },
      "engines": {
        "node": "20 || >=22"
      },
      "funding": {
        "url": "https://github.com/sponsors/isaacs"
      }
    },
    "node_modules/ms": {
      "version": "2.1.3",
      "resolved": "https://registry.npmjs.org/ms/-/ms-2.1.3.tgz",
      "integrity": "sha512-6FlzubTLZG3J2a/NVCAleEhjzq5oxgHyaCU9yYXvcLsvoVaHJq/s5xXI6/XXP6tz7R9xAOtHnSO/tXtF3WRTlA==",
      "license": "MIT"
    },
    "node_modules/nanoid": {
      "version": "3.3.20",
      "resolved": "https://registry.npmjs.org/nanoid/-/nanoid-3.3.20.tgz",
      "integrity": "sha512-uKdg2G3GNCKQn9byYOpxbGqrT2fGO5KRt5J/8b3pok8rT6qxGWF6hxMyJiEYtAf+FVyYuD9hRaDqX5uPFYJ4ZQ==",
      "funding": [
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "bin": {
        "nanoid": "bin/nanoid.cjs"
      },
      "engines": {
        "node": "^10 || ^12 || ^13.7 || ^14 || >=15.0.1"
      }
    },
    "node_modules/natural-compare": {
      "version": "1.4.0",
      "resolved": "https://registry.npmjs.org/natural-compare/-/natural-compare-1.4.0.tgz",
      "integrity": "sha512-OWND8ei3VtNC9h7V60qff3SVobHr996CTwgxubgyQYEpg290h9J0buyECNNJexkFm5sOajh5G116RYA1c8ZMSw==",
      "license": "MIT"
    },
    "node_modules/node-releases": {
      "version": "2.0.71",
      "resolved": "https://registry.npmjs.org/node-releases/-/node-releases-2.0.71.tgz",
      "integrity": "sha512-cStaBkGexA4a3nKGgUOEwSMTmRkRtj6KQGFAPpa/erYWTA72Hkc63mAP1pAC+TA96cdXdGbX5mKDojzdqRR1Kg==",
      "license": "MIT",
      "engines": {
        "node": ">=18"
      }
    },
    "node_modules/optionator": {
      "version": "0.9.4",
      "resolved": "https://registry.npmjs.org/optionator/-/optionator-0.9.4.tgz",
      "integrity": "sha512-6IpQ7mKUxRcZNLIObR0hz7lxsapSSIYNZJwXPGeF0mTVqGKFIXj1DQcMoT22S3ROcLyY/rz0PWaWZ9ayWmad9g==",
      "license": "MIT",
      "dependencies": {
        "deep-is": "^0.1.3",
        "fast-levenshtein": "^2.0.6",
        "levn": "^0.4.1",
        "prelude-ls": "^1.2.1",
        "type-check": "^0.4.0",
        "word-wrap": "^1.2.5"
      },
      "engines": {
        "node": ">= 0.8.0"
      }
    },
    "node_modules/p-limit": {
      "version": "3.1.0",
      "resolved": "https://registry.npmjs.org/p-limit/-/p-limit-3.1.0.tgz",
      "integrity": "sha512-TYOanM3wGwNGsZN2cVTYPArw454xnXj5qmWF1bEoAc4+cU/ol7GVh7odevjp1FNHduHc3KZMcFduxU5Xc6uJRQ==",
      "license": "MIT",
      "dependencies": {
        "yocto-queue": "^0.1.0"
      },
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    },
    "node_modules/p-locate": {
      "version": "5.0.0",
      "resolved": "https://registry.npmjs.org/p-locate/-/p-locate-5.0.0.tgz",
      "integrity": "sha512-LaNjtRWUBY++zB5nE/NwcaoMylSPk+S+ZHNB1TzdbMJMny6dynpAGt7X/tl/QYq3TIeE6nxHppbo2LGymrG5Pw==",
      "license": "MIT",
      "dependencies": {
        "p-limit": "^3.0.2"
      },
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    },
    "node_modules/path-exists": {
      "version": "4.0.0",
      "resolved": "https://registry.npmjs.org/path-exists/-/path-exists-4.0.0.tgz",
      "integrity": "sha512-ak9Qy5Q7jYb2Wwcey5Fpvg2KoAc/ZIhLSLOSBmRmygPsGwkVVt0fZa0qrtMz+m6tJTAHfZQ8FnmB4MG4LWy7/w==",
      "license": "MIT",
      "engines": {
        "node": ">=8"
      }
    },
    "node_modules/path-key": {
      "version": "3.1.1",
      "resolved": "https://registry.npmjs.org/path-key/-/path-key-3.1.1.tgz",
      "integrity": "sha512-ojmeN0qd+y0jszEtoY48r0Peq5dwMEkIlCOu6Q5f41lfkswXuKtYrhgoTpLnyIcHm24Uhqx+5Tqm2InSwLhE6Q==",
      "license": "MIT",
      "engines": {
        "node": ">=8"
      }
    },
    "node_modules/picocolors": {
      "version": "1.1.1",
      "resolved": "https://registry.npmjs.org/picocolors/-/picocolors-1.1.1.tgz",
      "integrity": "sha512-xceH2snhtb5M9liqDsmEw56le376mTZkEX/jEb/RxNFyegNul7eNslCXP9FDj/Lcu0X8KEyMceP2ntpaHrDEVA==",
      "license": "ISC"
    },
    "node_modules/postcss": {
      "version": "8.5.35",
      "resolved": "https://registry.npmjs.org/postcss/-/postcss-8.5.35.tgz",
      "integrity": "sha512-BcO2AITrmcLMT9E6ePMePF2b8zIO3bDQrwcojnCZFncJ0V5cdITS09TOST7mj1wm/lCCMPmwkYUX3kY5zdLifA==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/postcss/"
        },
        {
          "type": "tidelift",
          "url": "https://tidelift.com/funding/github/npm/postcss"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "dependencies": {
        "nanoid": "^3.3.20",
        "picocolors": "^1.1.1",
        "source-map-js": "^1.3.0"
      },
      "engines": {
        "node": "^10 || ^12 || >=14"
      }
    },
    "node_modules/postcss-calc": {
      "version": "11.3.1",
      "resolved": "https://registry.npmjs.org/postcss-calc/-/postcss-calc-11.3.1.tgz",
      "integrity": "sha512-BxhFQ0tf9LaUBoVmRRAR1UIthn8FNyd6FO3Sw474Cx2oae/3iAZdBYdIWkFiRv0jIqkx5UCDPoHTfJHuAs/yxw==",
      "license": "MIT",
      "dependencies": {
        "@csstools/css-tokenizer": "^4.0.3"
      },
      "engines": {
        "node": "^22.22.3 || ^24.15 || >=26.0"
      },
      "peerDependencies": {
        "postcss": "^8.5.35"
      }
    },
    "node_modules/postcss-nested": {
      "version": "9.0.1",
      "resolved": "https://registry.npmjs.org/postcss-nested/-/postcss-nested-9.0.1.tgz",
      "integrity": "sha512-FfeEbUMZ9nhld7AUMA32mGKstuXpQoDNj60v722j6+vH06H2kfuGhjmYdxDlkslx8H9+GrR7/cvlfS1zsuBscw==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/postcss/"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "dependencies": {
        "postcss-selector-parser": "^7.1.7"
      },
      "engines": {
        "node": "^22.0.0 || ^24.0.0 || >= 26.0.0"
      },
      "peerDependencies": {
        "postcss": "^8.2.14"
      }
    },
    "node_modules/postcss-selector-parser": {
      "version": "7.2.1",
      "resolved": "https://registry.npmjs.org/postcss-selector-parser/-/postcss-selector-parser-7.2.1.tgz",
      "integrity": "sha512-GwxlMgTTXwIom+ebC7an3k6RaJDwklRQQnfiXsLPGicu8FYV/k/+1/9YY2OU2+r938H2t4X0TDxoif+HP2rjzQ==",
      "license": "MIT",
      "dependencies": {
        "util-deprecate": "^1.0.2"
      },
      "engines": {
        "node": ">=4"
      }
    },
    "node_modules/postcss-value-parser": {
      "version": "4.2.0",
      "resolved": "https://registry.npmjs.org/postcss-value-parser/-/postcss-value-parser-4.2.0.tgz",
      "integrity": "sha512-1NNCs6uurfkVbeXG4S8JFT9t19m45ICnif8zWLd5oPSZ50QnwMfK+H3jv408d4jw/7Bttv5axS5IiHoLaVNHeQ==",
      "license": "MIT"
    },
    "node_modules/prelude-ls": {
      "version": "1.2.1",
      "resolved": "https://registry.npmjs.org/prelude-ls/-/prelude-ls-1.2.1.tgz",
      "integrity": "sha512-vkcDPrRZo1QZLbn5RLGPpg/WmIQ65qoWWhcGKf/b5eplkkarX0m9z8ppCat4mlOqUsWpyNuYgO3VRyrYHSzX5g==",
      "license": "MIT",
      "engines": {
        "node": ">= 0.8.0"
      }
    },
    "node_modules/punycode": {
      "version": "2.3.1",
      "resolved": "https://registry.npmjs.org/punycode/-/punycode-2.3.1.tgz",
      "integrity": "sha512-vYt7UD1U9Wg6138shLtLOvdAu+8DsC/ilFtEVHcH+wydcSpNE20AfSOduf6MkRFahL5FY7X1oU7nKVZFtfq8Fg==",
      "license": "MIT",
      "engines": {
        "node": ">=6"
      }
    },
    "node_modules/qified": {
      "version": "0.13.4",
      "resolved": "https://registry.npmjs.org/qified/-/qified-0.13.4.tgz",
      "integrity": "sha512-LaDq8WI96p84Ep/TLtUevOKqrf5SNG1F/tGWIqNvWXpJVUoxED4BFYEs0aPxqDGTkHhp8flRhVzIEiO7F9GOPA==",
      "license": "MIT",
      "dependencies": {
        "hookified": "^3.3.0"
      },
      "engines": {
        "node": ">=22"
      }
    },
    "node_modules/react": {
      "version": "19.3.1",
      "resolved": "https://registry.npmjs.org/react/-/react-19.3.1.tgz",
      "integrity": "sha512-QNhWdt7nrgVWWQG58QuGsAR3jv3Hbe4mb4vz7w2csnHavciZJgda1CPNaldF6eVxv90ud3jUXpKlHL69gO38yw==",
      "license": "MIT",
      "engines": {
        "node": ">=0.10.0"
      }
    },
    "node_modules/react-dom": {
      "version": "19.3.1",
      "resolved": "https://registry.npmjs.org/react-dom/-/react-dom-19.3.1.tgz",
      "integrity": "sha512-Y0bARz53lhEC1NMCASs0/j+faB/zqt3R8hpvg1e8+61ZVJ4UL0UdC4cBbXfZMcIuhrfgeILTLe+ZeBCavQPtKQ==",
      "license": "MIT",
      "dependencies": {
        "scheduler": "^0.28.0"
      },
      "peerDependencies": {
        "react": "^19.3.1"
      }
    },
    "node_modules/rollup": {
      "version": "2.80.0",
      "resolved": "https://registry.npmjs.org/rollup/-/rollup-2.80.0.tgz",
      "integrity": "sha512-cIFJOD1DESzpjOBl763Kp1AH7UE/0fcdHe6rZXUdQ9c50uvgigvW97u3IcSeBwOkgqL/PXPBktBCh0KEu5L8XQ==",
      "license": "MIT",
      "bin": {
        "rollup": "dist/bin/rollup"
      },
      "engines": {
        "node": ">=10.0.0"
      },
      "optionalDependencies": {
        "fsevents": "~2.3.2"
      }
    },
    "node_modules/scheduler": {
      "version": "0.28.0",
      "resolved": "https://registry.npmjs.org/scheduler/-/scheduler-0.28.0.tgz",
      "integrity": "sha512-juorfCmIkIw8tT+p5BXSm6PJjQF/ycEYmKyzURCIt/RaZIhL+PulbQ9Yu2z1HdOJDdqDTlxA1+xKBmHXJsczAw==",
      "license": "MIT"
    },
    "node_modules/shebang-command": {
      "version": "2.0.0",
      "resolved": "https://registry.npmjs.org/shebang-command/-/shebang-command-2.0.0.tgz",
      "integrity": "sha512-kHxr2zZpYtdmrN1qDjrrX/Z1rR1kG8Dx+gkpK1G4eXmvXswmcE1hTWBWYUzlraYw1/yZp6YuDY77YtvbN0dmDA==",
      "license": "MIT",
      "dependencies": {
        "shebang-regex": "^3.0.0"
      },
      "engines": {
        "node": ">=8"
      }
    },
    "node_modules/shebang-regex": {
      "version": "3.0.0",
      "resolved": "https://registry.npmjs.org/shebang-regex/-/shebang-regex-3.0.0.tgz",
      "integrity": "sha512-7++dFhtcx3353uBaq8DDR4NuxBetBzC7ZQOhmTQInHEd6bSrXdiEyzCvG07Z44UYdLShWUyXt5M/yhz8ekcb1A==",
      "license": "MIT",
      "engines": {
        "node": ">=8"
      }
    },
    "node_modules/source-map-js": {
      "version": "1.3.0",
      "resolved": "https://registry.npmjs.org/source-map-js/-/source-map-js-1.3.0.tgz",
      "integrity": "sha512-pdUVfIWcK0kCgK831ibqkZDcL7I9zljjOu0TQFnA+fiQ6y1CYqYB7RkTOHHO45FGMg5P/Mvk/+4ToQ7gAYAL5Q==",
      "license": "BSD-3-Clause",
      "engines": {
        "node": ">=6.0.0"
      }
    },
    "node_modules/type-check": {
      "version": "0.4.0",
      "resolved": "https://registry.npmjs.org/type-check/-/type-check-0.4.0.tgz",
      "integrity": "sha512-XleUoc9uwGXqjWwXaUTZAmzMcFZ5858QA2vvx1Ur5xIcixXIP+8LnFDgRplU30us6teqdlskFfu+ae4K79Ooew==",
      "license": "MIT",
      "dependencies": {
        "prelude-ls": "^1.2.1"
      },
      "engines": {
        "node": ">= 0.8.0"
      }
    },
    "node_modules/update-browserslist-db": {
      "version": "1.4.1",
      "resolved": "https://registry.npmjs.org/update-browserslist-db/-/update-browserslist-db-1.4.1.tgz",
      "integrity": "sha512-6wmRjs6dnDMdO/Lez70VsBVHFnnKnhH2klppmVds65i3Pf4U93jaxLp789FgG0lJcAdED7bvxPSK5HFDvbMlzQ==",
      "funding": [
        {
          "type": "opencollective",
          "url": "https://opencollective.com/browserslist"
        },
        {
          "type": "tidelift",
          "url": "https://tidelift.com/funding/github/npm/browserslist"
        },
        {
          "type": "github",
          "url": "https://github.com/sponsors/ai"
        }
      ],
      "license": "MIT",
      "dependencies": {
        "escalade": "^3.2.0",
        "picocolors": "^1.1.1"
      },
      "bin": {
        "update-browserslist-db": "cli.js"
      },
      "peerDependencies": {
        "browserslist": ">= 4.21.0"
      }
    },
    "node_modules/uri-js": {
      "version": "4.4.1",
      "resolved": "https://registry.npmjs.org/uri-js/-/uri-js-4.4.1.tgz",
      "integrity": "sha512-7rKUyy33Q1yc98pQ1DAmLtwX109F7TIfWlW1Ydo8Wl1ii1SeHieeh0HHfPeL2fMXK6z0s8ecKs9frCuLJvndBg==",
      "license": "BSD-2-Clause",
      "dependencies": {
        "punycode": "^2.1.0"
      }
    },
    "node_modules/util-deprecate": {
      "version": "1.0.2",
      "resolved": "https://registry.npmjs.org/util-deprecate/-/util-deprecate-1.0.2.tgz",
      "integrity": "sha512-EPD5q1uXyFxJpCrLnCc1nHnq3gOa6DZBocAIiI2TaSCA7VCJ1UJDMagCzIkXNsUYfD1daK//LTEQ8xiIbrHtcw==",
      "license": "MIT"
    },
    "node_modules/which": {
      "version": "2.0.2",
      "resolved": "https://registry.npmjs.org/which/-/which-2.0.2.tgz",
      "integrity": "sha512-BLI3Tl1TW3Pvl70l3yq3Y64i+awpwXqsGBYWkkqMtnbXgrMD+yj7rhW0kuEDxzJaYXGjEW5ogapKNMEKNMjibA==",
      "license": "ISC",
      "dependencies": {
        "isexe": "^2.0.0"
      },
      "bin": {
        "node-which": "bin/node-which"
      },
      "engines": {
        "node": ">= 8"
      }
    },
    "node_modules/word-wrap": {
      "version": "1.2.5",
      "resolved": "https://registry.npmjs.org/word-wrap/-/word-wrap-1.2.5.tgz",
      "integrity": "sha512-BN22B5eaMMI9UMtjrGd5g5eCYPpCPDUy0FJXbYsaT5zYxjFOckS53SQDE3pWkVoWpHXVb3BrYcEN4Twa55B5cA==",
      "license": "MIT",
      "engines": {
        "node": ">=0.10.0"
      }
    },
    "node_modules/yocto-queue": {
      "version": "0.1.0",
      "resolved": "https://registry.npmjs.org/yocto-queue/-/yocto-queue-0.1.0.tgz",
      "integrity": "sha512-rVksvsnNCdJ/ohGc6xgPwyN8eheCxsiLM8mxuE/t/mOVqJewPuO1miLpTHQiRgTKCLexL4MeAFVagts7HmNZ2Q==",
      "license": "MIT",
      "engines": {
        "node": ">=10"
      },
      "funding": {
        "url": "https://github.com/sponsors/sindresorhus"
      }
    }
  }
}

EOFX
cat > ../work/app-eslint.js <<'EOFX'
// ESLint (the Linter class, recommended rules and some more) over the first 100 files of a folder
const fs = require('fs'), path = require('path'); const { Linter } = require('eslint/universal'); const js = require('@eslint/js'); const files = [];
const walk = (d) => { for (const n of fs.readdirSync(d).sort()) { const f = path.join(d, n); if (n.endsWith('.js')) files.push(f); else if (!n.includes('.')) walk(f); } }; walk(process.argv[2]);
const linter = new Linter({ configType: 'flat' }); const config = [js.configs.recommended, { languageOptions: { ecmaVersion: 2024, sourceType: 'module' }, rules: { eqeqeq: 'error', 'no-shadow': 'warn', 'prefer-const': 'error', 'no-use-before-define': 'warn', complexity: ['warn', 8], 'max-depth': ['warn', 3], 'no-param-reassign': 'warn', 'prefer-template': 'warn', 'no-else-return': 'warn', curly: 'error', 'no-var': 'error', 'object-shorthand': 'warn', 'no-unneeded-ternary': 'warn', 'array-callback-return': 'warn' } }];
let n = 0, h = 0, bytes = 0; const by = {}; const R = +process.argv[3] || 1;
for (let r = 0; r < R; r++) for (const f of files.slice(0, 100)) { const t = fs.readFileSync(f, 'utf8'); bytes += t.length; for (const m of linter.verify(t, config, { filename: 'x.js' })) { n++; by[m.ruleId] = (by[m.ruleId] || 0) + 1; h = (h * 31 + m.line * 7 + m.column) | 0; } }
console.log(Math.min(100, files.length), 'files', bytes, 'bytes', n, 'messages', h, Object.keys(by).length, 'rules');

EOFX
cat > ../work/app-react.js <<'EOFX'
// React renders a shop page to a string: context, hooks, memo, lists, forms, escapes
const React = require('react'); const { renderToString } = require('react-dom/server'); const { createElement: h, useState, useMemo, useContext, useId, useReducer, memo, Fragment } = React; const R = +process.argv[2] || 40;
const Theme = React.createContext('light'), User = React.createContext(null); let s = 7; const rnd = (n) => (s = (s * 1103515245 + 12345) & 0x7fffffff) % n;
const words = 'red blue small large <b>bold</b> cotton "soft" warm & dry linen summer winter classic modern'.split(' '); const text = (n) => Array.from({ length: n }, () => words[rnd(words.length)]).join(' ');
const data = Array.from({ length: 400 }, (_, i) => ({ id: i, name: text(3), price: 5 + rnd(20000) / 100, tags: Array.from({ length: 1 + rnd(4) }, () => words[rnd(words.length)]), stock: rnd(30), rating: rnd(50) / 10, about: text(18), reviews: Array.from({ length: rnd(4) }, (_, k) => ({ id: k, by: text(1), text: text(9) })) }));
const Price = memo(({ value }) => h('span', { className: 'price', 'data-value': value }, '$', value.toFixed(2)));
function Stars({ rating }) { return h('div', { className: 'stars', 'aria-label': `${rating} of 5` }, [1, 2, 3, 4, 5].map((i) => h('i', { key: i, className: i <= rating ? 'on' : 'off' }))); }
class Badge extends React.Component { render() { const { kind, children } = this.props; return h('em', { className: `badge badge-${kind}`, style: { color: kind === 'low' ? 'red' : 'green', marginLeft: 4, opacity: 0.9 } }, children); } }
function Item({ item }) { const theme = useContext(Theme); const user = useContext(User); const [open] = useState(item.id % 7 === 0); const id = useId(); const tags = useMemo(() => [...new Set(item.tags)].sort(), [item.tags]);
  return h('li', { id, className: `item ${theme}`, onClick: () => {}, hidden: false }, h('h3', null, h('a', { href: `/p/${item.id}?u=${user.id}`, title: item.name }, item.name)), h(Price, { value: item.price }), h(Stars, { rating: item.rating }), item.stock < 5 ? h(Badge, { kind: 'low' }, 'only ', item.stock, ' left') : null, h('ul', { className: 'tags' }, tags.map((t) => h('li', { key: t }, t))), open && h('p', { dangerouslySetInnerHTML: { __html: '<b>new</b>' } }), h('p', null, item.about), h(Fragment, null, item.reviews.map((r) => h('blockquote', { key: r.id, cite: r.by }, r.text, h('footer', null, r.by))))); }
function Filters() { const [state] = useReducer((a) => a, { min: 0, max: 100, sort: 'price' }); return h('form', { action: '/search', method: 'post' }, h('label', { htmlFor: 'min' }, 'Min'), h('input', { id: 'min', type: 'number', defaultValue: state.min, required: true }), h('select', { defaultValue: state.sort }, ['price', 'name', 'rating'].map((o) => h('option', { key: o, value: o }, o))), h('textarea', { defaultValue: 'a < b & c' }), h('button', { disabled: true }, 'Go')); }
function Page({ from }) { return h('html', { lang: 'en' }, h('head', null, h('title', null, 'Shop'), h('meta', { charSet: 'utf-8' })), h('body', null, h(User.Provider, { value: { id: 5, name: 'x' } }, h(Theme.Provider, { value: from % 2 ? 'dark' : 'light' }, h('header', { role: 'banner' }, h('svg', { viewBox: '0 0 10 10', strokeWidth: 2 }, h('path', { d: 'M0 0L10 10' })), h('nav', null, words.map((w, i) => h('a', { key: i, href: '#' + i }, w)))), h(Filters), h('ul', { className: 'items' }, data.map((d) => h(Item, { key: d.id, item: d }))))))); }
let n = 0, x = 0; for (let r = 0; r < R; r++) { const t = renderToString(h(Page, { from: r })); n += t.length; for (let i = 0; i < t.length; i += 7) x = (x * 31 + t.charCodeAt(i)) | 0; } console.log(n, x);

EOFX
cat > ../work/app-rollup.js <<'EOFX'
// Rollup 2 (JavaScript only) bundles 200 modules of lodash-es and what they import
const fs = require('fs'), path = require('path'); const { rollup } = require('ROLLUP'); const root = path.resolve(process.argv[2]);
const names = fs.readdirSync(root).filter((n) => n.endsWith('.js') && n[0] !== '_' && !/^(lodash|fp)/.test(n)).sort().slice(0, 200); const R = +process.argv[3] || 1;
const entry = names.map((n, i) => `export { default as m${i} } from ${JSON.stringify('./' + n)};`).join('\n');
const plugin = { name: 'files', resolveId: (s, from) => (s === 'entry' ? s : path.join(from === 'entry' || !from ? root : path.dirname(from), s).replace(/\\/g, '/')), load: (id) => (id === 'entry' ? entry : fs.readFileSync(id, 'utf8')) };
(async () => { let n = 0, h = 0, k = 0; for (let r = 0; r < R; r++) { const b = await rollup({ input: 'entry', plugins: [plugin], onwarn() {} }); const { output } = await b.generate({ format: 'cjs', sourcemap: true }); const c = output[0].code; k = Object.keys(output[0].modules).length; n += c.length; for (let i = 0; i < c.length; i += 7) h = (h * 31 + c.charCodeAt(i)) | 0; } console.log(k, 'modules', n, h); })();

EOFX
cat > ../work/app-postcss.js <<'EOFX'
// PostCSS with nested rules, autoprefixer and cssnano over a large style sheet
const fs = require('fs'); const D = (m) => m.default || m; const postcss = D(require('postcss')); const autoprefixer = D(require('autoprefixer')); const nested = D(require('postcss-nested')); const nano = D(require('cssnano')); const css = fs.readFileSync(process.argv[2], 'utf8'); const R = +process.argv[3] || 1;
const more = Array.from({ length: 300 }, (_, i) => `.card-${i} { display: flex; user-select: none; &:hover { transform: translateX(${i}px); .title { color: #ff${(i % 256).toString(16).padStart(2, '0')}00; } } @media (min-width: ${600 + i}px) { & > a { backdrop-filter: blur(${i % 9}px); } } }`).join('\n');
(async () => { let n = 0, h = 0; for (let r = 0; r < R; r++) { const p = postcss([nested, autoprefixer({ overrideBrowserslist: ['> 0.5%', 'last 4 versions', 'Firefox ESR'] }), nano()]); const o = await p.process(css + more, { from: undefined, map: { inline: false } }); n += o.css.length; for (let i = 0; i < o.css.length; i += 7) h = (h * 31 + o.css.charCodeAt(i)) | 0; } console.log(n, h); })().catch((e) => { console.log('ERROR', e && e.stack); process.exitCode = 1; });

EOFX
cat > ../work/cap1024.patch <<'EOFX'
diff --git a/crates/ep9_vm/src/shape.rs b/crates/ep9_vm/src/shape.rs
index 5566f2433..8aa36c26f 100644
--- a/crates/ep9_vm/src/shape.rs
+++ b/crates/ep9_vm/src/shape.rs
@@ -228,7 +228,7 @@ pub(crate) const ATTR_MASK: i32 = attr::WRITABLE | attr::ENUMERABLE | attr::CONF
 /// Up to this many keys a lookup scans the descriptors; above it uses the hash index.
 pub(crate) const LINEAR_MAX: usize = 8;
 /// Live transitions one shape may have; [`add`] reports [`Added::Dictionary`] past it.
-pub(crate) const MAX_TRANSITIONS: usize = 64;
+pub(crate) const MAX_TRANSITIONS: usize = 1024;
 /// Properties a fast shape may have (V8 kMaxNumberOfDescriptors); more is dictionary mode.
 pub(crate) const MAX_FAST_PROPERTIES: usize = 1020;
 

EOFX
cat > ../work/caproot.patch <<'EOFX'
diff --git a/crates/ep9_vm/src/shape.rs b/crates/ep9_vm/src/shape.rs
index 5566f2433..a25ecb8d9 100644
--- a/crates/ep9_vm/src/shape.rs
+++ b/crates/ep9_vm/src/shape.rs
@@ -227,8 +227,14 @@ pub(crate) const ACCESSOR: i32 = 8;
 pub(crate) const ATTR_MASK: i32 = attr::WRITABLE | attr::ENUMERABLE | attr::CONFIGURABLE | ACCESSOR;
 /// Up to this many keys a lookup scans the descriptors; above it uses the hash index.
 pub(crate) const LINEAR_MAX: usize = 8;
-/// Live transitions one shape may have; [`add`] reports [`Added::Dictionary`] past it.
+/// Live transitions one shape may have; [`add`] reports [`Added::Dictionary`] past it. A root shape has
+/// [`ROOT_TRANSITIONS`].
 pub(crate) const MAX_TRANSITIONS: usize = 64;
+/// Live transitions a root shape may have: the first keys of the objects that begin empty. All the code of
+/// a program shares the one root of `{}`, and a large program (a compiler, a bundler) has several hundred
+/// first keys. With 64, most objects of such a program are in dictionary mode from their first key on.
+/// The limit of the shapes below it stays: an object that is a table of names meets it at its second key.
+pub(crate) const ROOT_TRANSITIONS: usize = 1024;
 /// Properties a fast shape may have (V8 kMaxNumberOfDescriptors); more is dictionary mode.
 pub(crate) const MAX_FAST_PROPERTIES: usize = 1020;
 
@@ -1267,7 +1273,7 @@ fn record_transition(rt: &Runtime, shape: u64, child: u64) {
     if old.is_some_and(|t| table_insert(rt, t, child)) {
         return;
     }
-    let cap = table_capacity(old.map_or(0, table_live) + 1);
+    let cap = table_capacity(old.map_or(0, table_live) + 1, max_table(shape));
     let nt = rt.alloc(kind::TRANSITIONS, trf::ENTRIES + 8 * cap);
     object::init(nt, trf::CAPACITY, int32_bits(cap as i32));
     // The allocation may have collected: place what is still live, in order ([`slot_for`]).
@@ -2013,6 +2019,17 @@ fn own_descriptors(rt: &Runtime, old: u64) -> u64 {
 
 /// The largest TRANSITIONS capacity of a tree shape: the +32 word holds one more child.
 const MAX_TABLE: usize = MAX_TRANSITIONS - 1;
+
+/// The largest TRANSITIONS capacity of the tree shape `shape`.
+#[inline]
+fn max_table(shape: u64) -> usize {
+    if count(shape) == 0 {
+        ROOT_TRANSITIONS - 1
+    } else {
+        MAX_TABLE
+    }
+}
+
 /// Up to this many slots a table is scanned and packed; past it, binary searched and spread.
 const TABLE_SCAN_MAX: usize = 16;
 const _: () = assert!(MIN_TRANSITIONS <= TABLE_SCAN_MAX && TABLE_SCAN_MAX < MAX_TABLE);
@@ -2050,11 +2067,11 @@ fn table_live(t: CellPtr) -> usize {
 /// The capacity of a new table for `n` entries: `2 n` rounded up to a power of 2, at least
 /// [`MIN_TRANSITIONS`] and at most [`MAX_TABLE`] (4, 16, 63 as `n` grows past each), and never
 /// below `n`.
-fn table_capacity(n: usize) -> usize {
-    debug_assert!(n <= MAX_TABLE, "{n} entries for one transition table");
+fn table_capacity(n: usize, max: usize) -> usize {
+    debug_assert!(n <= max, "{n} entries for one transition table");
     (2 * n)
         .next_power_of_two()
-        .clamp(MIN_TRANSITIONS, MAX_TABLE)
+        .clamp(MIN_TRANSITIONS, max)
         .max(n)
 }
 
@@ -2192,9 +2209,9 @@ fn at_transition_cap(shape: u64) -> bool {
     let tab = rd(s, shf::TABLE);
     let at = rd(s, shf::TRANSITION) != UNDEFINED
         && tab != UNDEFINED
-        && table_cap(cell(tab)) >= MAX_TABLE
+        && table_cap(cell(tab)) >= max_table(shape)
         && (0..table_cap(cell(tab))).all(|i| entry(cell(tab), i) != UNDEFINED);
-    debug_assert_eq!(at, transition_count(shape) >= MAX_TRANSITIONS);
+    debug_assert_eq!(at, transition_count(shape) > max_table(shape));
     at
 }
 

EOFX
. ../work/kit.sh
VARS="cap1024 caproot"; ROUNDS=8; PROGS=babel,rollup,postcss,eslint
# VARS: names of patches (files $K/<name>.patch); each one is built on the state of the tree and compared with it ("t0")
. "$K/apps.sh"; ( babel_app; apps4 ) & A=$!; build t0; for v in $VARS; do git apply --whitespace=nowarn "$K/$v.patch" || { echo "PATCH $v"; exit 7; }; build "$v"; git apply -R --whitespace=nowarn "$K/$v.patch"; done; wait $A; cd "$W"
E=("jl|$N|--jitless" "t0|$K/t0$X|--tier=interpreter"); for v in $VARS; do E+=("$v|$K/$v$X|--tier=interpreter"); done
apps_cases "$N" "${PROGS:-babel,react,rollup,postcss,eslint}" "${E[@]}"
C=0; perf stat -x, -e instructions:u true 2>&1 | grep -q '^[0-9]' && C=1
PERF=$C "$N" "$K/pair.cjs" cases.json "${ROUNDS:-8}" "$P/out/pair.json"; echo "rc pair $?"
