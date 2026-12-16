#!/usr/bin/env node
// ep9 code (R40 W4-0): B0, one run of the in-process cost of one hono request:
// `await app.fetch(new Request(...))` on the app of app.mjs. It runs on node and on ep9rt.
//
//   <engine> [engine args] b0.mjs <HRk> <native|shim> <warm> <iters>   (one timed run)
//   <engine> [engine args] b0.mjs <HRk> <native|shim> check             (the check call only)
//
//   shim     install the JS classes of shim.mjs first (on node they replace the native ones)
//   native   the engine's own Request, Response and Headers (exit 3 when it has none)
// Each run first makes one check call and prints its check text to stdout:
//   "status <n>", one "<name>: <value>" line per response header (iteration order), "", the body
// A timed run then makes <warm> calls (not timed) and <iters> timed calls; each call makes a new
// Request (the server makes one per request) and awaits app.fetch; the body is not read in the
// timed loop (the server reads the bytes out of the Response, R40 F3). Then it prints to stderr:
//   b0 ns=<ns> iters=<iters> sink=<sink>
// Exit: 0 ok, 2 usage, 3 no native Request, 1 an error.
const USAGE = 'usage: b0.mjs <HR1..HR5> <native|shim> (<warm> <iters> | check)';

function fail(code, msg) {
  process.stderr.write(`b0: ${msg}\n`);
  process.exitCode = code;
}

async function main(argv) {
  const [id, mode, a, b] = argv;
  const whole = (x) => typeof x === 'string' && /^[0-9]+$/.test(x);
  const check = a === 'check' && b === undefined;
  if ((mode !== 'native' && mode !== 'shim') || !(check || (whole(a) && whole(b) && argv.length === 4))) return fail(2, USAGE);
  const { CASES } = await import('./cases.mjs');
  const spec = Object.hasOwn(CASES, id) ? CASES[id] : undefined;
  if (spec === undefined) return fail(2, `${USAGE} (no case ${id})`);
  if (mode === 'shim') (await import('./shim.mjs')).install(globalThis);
  else if (typeof globalThis.Request !== 'function') return fail(3, 'no native Request');
  const app = (await import('./app.mjs')).default;
  const url = `http://localhost${spec.path}`;
  const init = { method: spec.method };
  if (spec.body !== null) {
    init.body = spec.body;
    init.headers = { 'content-type': spec.contentType };
  }
  const call = () => app.fetch(new Request(url, init));

  const res = await call();
  let text = `status ${res.status}\n`;
  for (const [k, v] of res.headers) text += `${k}: ${v}\n`;
  text += `\n${await res.text()}\n`;
  process.stdout.write(text);
  if (check) return;

  const warm = Number(a);
  const iters = Number(b);
  let sink = 0;
  for (let i = 0; i < warm; i++) sink ^= (await call()).status;
  const t0 = process.hrtime.bigint();
  for (let i = 0; i < iters; i++) sink ^= (await call()).status;
  const ns = process.hrtime.bigint() - t0;
  process.stderr.write(`b0 ns=${ns} iters=${iters} sink=${sink}\n`);
}

await main(process.argv.slice(2));
