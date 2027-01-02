// What run.mjs knows about node's benchmark programs that the programs do not say themselves.

/** The modules of benchmark/ that ep9 has. `--` with no name after it takes all of them. */
export const MODULES = [
  'abort_controller', 'assert', 'blob', 'buffers', 'child_process', 'console', 'crypto', 'dgram', 'dns', 'error', 'es',
  'esm', 'events', 'fs', 'mime', 'misc', 'module', 'os', 'path', 'perf_hooks', 'process', 'querystring', 'readline',
  'source_map', 'streams', 'string_decoder', 'timers', 'url', 'util', 'v8', 'vm', 'webstreams', 'worker',
];

/** The folders of benchmark/ that are not measured, with the reason. */
export const NOT_MEASURED = {
  async_hooks: 'node:async_hooks is not built yet',
  cluster: 'ep9 has no node:cluster',
  diagnostics_channel: 'node:diagnostics_channel is not built yet',
  domain: 'ep9 has no node:domain',
  fetch: 'needs an HTTP server',
  http: 'ep9 has the names of node:http only; the programs also need wrk or autocannon',
  http2: 'ep9 has the names of node:http2 only',
  https: 'ep9 has the names of node:https only',
  internal: 'internals of node (--expose-internals)',
  napi: 'needs a build of native addons (tools/napi-gate has the tests of the addons)',
  net: 'ep9 has the names of node:net only',
  permission: 'ep9 has no permission model',
  repl: 'ep9 has no node:repl',
  sqlite: 'ep9 has no node:sqlite',
  test_runner: 'ep9 has no node:test',
  tls: 'ep9 has the names of node:tls only',
  ts: 'measured as TypeScript files, not as a module of node',
  validators: 'internals of node (--expose-internals)',
  websocket: 'needs an HTTP server',
  webstorage: 'ep9 has no web storage',
  zlib: 'ep9 has the names of node:zlib only',
};

/** Files that are left out although a run is possible, with the reason. */
export const LEFT_OUT = {
  'v8/startup-snapshot-callbacks.js': 'needs --build-snapshot and --snapshot-blob, a feature of the node program',
  'dns/lookup-promises.js': 'it stops its clock before its loop ran, so the number is n by the time of one call',
  'process/coverage.js': 'needs NODE_V8_COVERAGE, a feature of V8; without it the program measures one start',
};

/**
 * Flags that only give a program a module or a global that it does not get without them, or that hold back warnings: a
 * configuration that runs without them does the same work. Any other flag (--permission) changes what the engine does, so it
 * is a part of the question, and its file is left out: without the flag the row would measure something else under this name.
 */
export const OPENS = new Set(['--expose-gc', '--expose-internals', '--experimental-require-module', '--experimental-stream-iter', '--experimental-vm-modules', '--no-warnings']);

/**
 * The argument that says how much work a program does. The rule: `n`. The others are here.
 *   linear: twice the value is twice the work.   pow2: one more is twice the work.   seconds: the length of the run.
 * A program with none of them does a fixed amount of work.
 */
export const KNOB = {
  'url/legacy-url-get-prop.js': { key: 'e', kind: 'pow2' },
  'url/legacy-url-parse.js': { key: 'e', kind: 'pow2' },
  'url/legacy-vs-whatwg-url-serialize.js': { key: 'e', kind: 'pow2' },
  'url/whatwg-url-get-prop.js': { key: 'e', kind: 'pow2' },
  'url/whatwg-url-parse.js': { key: 'e', kind: 'pow2' },
  'url/whatwg-url-properties.js': { key: 'e', kind: 'pow2' },
  'url/whatwg-url-validity.js': { key: 'e', kind: 'linear' },
};

/** Files whose amount of work never goes above node's own value, with the reason. */
export const CAP = {
  'module/module-loader.js': 'n = 1 and n = 1000 are two different questions: the first load and the cached one',
  'crypto/get-ciphers.js': 'n = 1 is the first call',
  'dgram/bind-params.js': 'n sockets are open at the same time, and a machine has 65,535 ports',
};

/**
 * Programs whose `n` is also the shape of the data (the length of the array, the number of modules, how many callbacks wait
 * at the same time): another n is another question, so they run with node's own n, and each n is a row.
 */
export const SHAPE = {
  'util/inspect-array.js': (c) => c.type === 'mixedArray',
  'esm/require-esm.js': () => true,
  'esm/detect-esm-syntax.js': () => true,
  'process/next-tick-loop.js': () => true,
  'process/next-tick-loop-args.js': () => true,
  'timers/timers-timeout-nexttick.js': () => true,
};

/** Programs that ask for a cache that the first run fills: the least n, or the row says nothing about the cache. */
export const LEAST = { 'vm/compile-script-in-isolate-cache.js': 20 };

/** The argument of the work for one configuration: { key, kind } or null (a fixed amount). */
export function knobOf(file, conf) {
  if (SHAPE[file]?.(conf)) return null;
  if (KNOB[file]) return KNOB[file];
  for (const key of ['dur', 'duration']) if (typeof conf[key] === 'number') return { key, kind: 'seconds' };
  return typeof conf.n === 'number' ? { key: 'n', kind: 'linear' } : null;
}

const keyOf = (o) => Object.entries(o).map(([k, v]) => `${k}=${v}`).join(' ');

/**
 * A spread of at most `max` configurations of a queue: each step takes the one with the most values that no picked one has,
 * then the one that differs most from the picked ones. Configurations that differ only in the amount of work are one,
 * but n = 1 beside a larger n stays: it asks for the first call.
 */
export function spread(file, queue, max) {
  const seen = new Map();
  for (const c of queue) {
    const knob = knobOf(file, c);
    const rest = { ...c };
    if (knob) delete rest[knob.key];
    const k = keyOf(rest) + (knob?.key === 'n' && c.n === 1 && queue.some((q) => q.n > 1) ? ' first' : '');
    if (!seen.has(k)) seen.set(k, { c, rest });
  }
  const left = [...seen.values()];
  const all = left.length;
  const picked = [];
  const have = new Set();
  while (picked.length < max && left.length) {
    let best = -1;
    let score = [-1, -1];
    left.forEach(({ rest }, i) => {
      const e = Object.entries(rest);
      const fresh = e.filter(([k, v]) => !have.has(`${k}=${v}`)).length;
      const far = picked.length ? Math.min(...picked.map((p) => e.filter(([k, v]) => p.rest[k] !== v).length)) : 0;
      if (fresh > score[0] || (fresh === score[0] && far > score[1])) { best = i; score = [fresh, far]; }
    });
    const [p] = left.splice(best, 1);
    picked.push(p);
    for (const [k, v] of Object.entries(p.rest)) have.add(`${k}=${v}`);
  }
  return { picked: picked.map((p) => p.c), all };
}

/** The name of a row: the file and its configuration without the amount of work (n = 1 as "first call"). */
export function rowName(file, conf) {
  const knob = knobOf(file, conf);
  const rest = { ...conf };
  if (knob) delete rest[knob.key];
  if (knob?.key === 'n' && conf.n === 1) rest.n = 1;
  const k = keyOf(rest).replace(/\s+/g, ' ');
  return k ? `${file} ${k}` : file;
}
