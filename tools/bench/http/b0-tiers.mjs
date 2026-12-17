#!/usr/bin/env node
// ep9 code (R40 W4-0; review finding A3): the tier trace of the B0 loop on node with its JIT. It
// shows when V8 stops making new code for hono and the shim, so that the B0 warm count can end
// the tier changes before the timed calls. Not a read: it takes no time.
//
//   node --allow-natives-syntax --trace-opt --trace-deopt b0-tiers.mjs run <HRk> <native|shim> <calls> <mark>
//   node b0-tiers.mjs read <trace file> <iters> <warm>[,<warm>...]
//
// run   the loop of b0.mjs (a new Request, await app.fetch, the respond read) <calls> times.
//       Every <mark> calls `%DebugPrint(i)` prints "DebugPrint: Smi: 0x.. (<i>)" through V8's own
//       stdout, so a mark keeps its place among V8's trace lines. The native call is made at run
//       time (new Function), so this file stays plain JS.
// read  per warm count W: the tier changes (a "completed compiling" line: new Maglev or TurboFan
//       code; a "bailout" line: a deopt) after the mark W and before the mark W + iters, that is
//       in the timed calls of a run with that warm count (to the mark: a change between 2 marks
//       counts at the lower one). A change after the last mark (after the loop) is not counted.
//       Prints one line; exit 0.
import { readFileSync } from 'node:fs';

const USAGE = 'usage: b0-tiers.mjs run <HRk> <native|shim> <calls> <mark> | read <trace file> <iters> <warm>[,<warm>...]';
const whole = (x) => typeof x === 'string' && /^[0-9]+$/.test(x);

async function run(id, mode, calls, mark) {
  const { CASES } = await import('./cases.mjs');
  const spec = Object.hasOwn(CASES, id) ? CASES[id] : undefined;
  if (spec === undefined || (mode !== 'native' && mode !== 'shim')) throw new Error(USAGE);
  if (mode === 'shim') (await import('./shim.mjs')).install(globalThis);
  const app = (await import('./app.mjs')).default;
  const url = `http://localhost${spec.path}`;
  const init = { method: spec.method };
  if (spec.body !== null) {
    init.body = spec.body;
    init.headers = { 'content-type': spec.contentType };
  }
  const debugPrint = new Function('i', '%DebugPrint(i)');
  // The same calls as b0.mjs: a new Request, await app.fetch, then the respond read.
  let sink = 0;
  for (let i = 1; i <= calls; i++) {
    const res = await app.fetch(new Request(url, init));
    let n = res.status;
    for (const [k, v] of res.headers) n += k.length + v.length;
    sink += n + (await res.text()).length;
    if (i % mark === 0) debugPrint(i);
  }
  process.stdout.write(`b0-tiers done calls=${calls} sink=${sink}\n`);
}

function read(file, iters, warms) {
  let at = 0;
  let calls = null;
  const all = [];
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    const m = /^DebugPrint: Smi: 0x[0-9a-f]+ \((\d+)\)$/.exec(line);
    const d = /^b0-tiers done calls=(\d+) /.exec(line);
    if (m) at = Number(m[1]);
    else if (d) calls = Number(d[1]);
    else if (/^\[completed compiling /.test(line)) all.push({ at, kind: 'opt' });
    else if (/^\[bailout /.test(line)) all.push({ at, kind: 'deopt' });
  }
  if (calls === null) throw new Error(`${file}: no "b0-tiers done" line (the run did not end)`);
  const events = all.filter((e) => e.at < calls);
  const n = (k) => events.filter((e) => e.kind === k).length;
  const last = events.length ? events[events.length - 1].at : null;
  const inWindow = warms.map((w) => `W=${w} ${events.filter((e) => e.at >= w && e.at < w + iters).length}`);
  return `${calls} calls, ${events.length} changes (new code ${n('opt')}, deopts ${n('deopt')}); the last after call ${last ?? '-'}; changes in the timed calls (W, W+${iters}]: ${inWindow.join(', ')}`;
}

const [cmd, ...a] = process.argv.slice(2);
try {
  if (cmd === 'run' && a.length === 4 && whole(a[2]) && whole(a[3]) && Number(a[3]) > 0) await run(a[0], a[1], Number(a[2]), Number(a[3]));
  else if (cmd === 'read' && a.length === 3 && whole(a[1]) && /^[0-9]+(,[0-9]+)*$/.test(a[2])) {
    process.stdout.write(`${read(a[0], Number(a[1]), a[2].split(',').map(Number))}\n`);
  } else {
    process.stderr.write(`b0-tiers: ${USAGE}\n`);
    process.exitCode = 2;
  }
} catch (e) {
  process.stderr.write(`b0-tiers: ${e.message}\n`);
  process.exitCode = 1;
}
