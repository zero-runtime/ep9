// A debug client beside ahead-of-time code: it comes while a loop of a unit runs, looks at the frames, writes a local
// of the frame that waits in the unit's code, and goes. The program goes on with the new value, twice.
//
//   p.mjs ─► facts of a run ─► units (optimized, baseline) ─► ep9 run --inspect=0, each way:
//     outer() ─► spin(), a hot loop ◄── connect, pause ── spin and outer with their locals ── write s ── disconnect
//     ─► the result of outer() has the new value, and sum() is right before, between and after the sessions
//
// usage: node tools/aot-gate/debugger.mjs --ep9 <ep9> --ep9c <ep9c> [--work <dir>]
//   --work <dir>   default target/aot-debugger
// Status: 0 = each session is right and native code of the unit ran; 1 = one is not; 2 = usage. Network: 127.0.0.1.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const { values: opt } = parseArgs({
  options: { ep9: { type: 'string' }, ep9c: { type: 'string' }, work: { type: 'string', default: join(root, 'target', 'aot-debugger') } },
});
for (const key of ['ep9', 'ep9c']) {
  if (opt[key] && existsSync(opt[key])) opt[key] = resolve(opt[key]);
  else {
    console.error(`aot-debugger: --${key} <path> is missing`);
    process.exit(2);
  }
}
const work = resolve(opt.work);
const mark = join(work, '.aot-debugger');
if (existsSync(work) && !existsSync(mark)) {
  console.error(`aot-debugger: ${work} is there and not made by this script`);
  process.exit(2);
}
rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });
writeFileSync(mark, '');

const env = { ...process.env, EP9_CODE_CACHE: 'off' };
delete env.NODE_OPTIONS;
writeFileSync(join(work, 'p.mjs'), `\
const train = process.env.AOT_TRAIN === '1', limit = train ? 300000 : 2 ** 28;
globalThis.flag = { stop: false, n: 0 };
function spin(flag, limit) {
  let turns = 0;
  while (turns < limit) { turns++; flag.n = turns; if (flag.stop) return turns; }
  return turns;
}
function outer(k, limit) {
  let s = k * 2 + 1, c = 0;
  while (!flag.stop) { spin(flag, limit); c = c + 1; if (train && c > 20) break; }
  s = s + k;
  return s;
}
function sum(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i * 3) | 0; return s; }
const before = sum(1000000);
for (let round = 0; round < 2; round++) {
  flag.stop = false;
  flag.n = 0;
  console.log('ready');
  console.log(round, outer(20, limit), sum(1000000) === before);
}
`);
const must = (cmd, args, more = {}) => {
  const r = spawnSync(cmd, args, { cwd: work, encoding: 'utf8', env: { ...env, ...more } });
  if (r.status === 0) return;
  console.error(`aot-debugger: ${args.join(' ')}: exit ${r.status}: ${r.stderr.slice(0, 400)}`);
  process.exit(1);
};
must(opt.ep9, ['run', '--facts-out', 'p.facts', 'p.mjs'], { AOT_TRAIN: '1' });
const UNITS = { optimized: ['--opt', '--force-opt', '--no-link', '--facts', 'p.facts'], baseline: ['--baseline'] };
for (const [name, flags] of Object.entries(UNITS)) {
  mkdirSync(join(work, name));
  must(opt.ep9c, ['build', ...flags, '--module', 'p.mjs', '-o', `${name}/p.ep9u`]);
  const list = { format: 'ep9-units', version: 1, goal: 'module', root: '..', units: [{ file: 'p.mjs', unit: 'p.ep9u' }] };
  writeFileSync(join(work, name, 'units.json'), JSON.stringify(list));
}

async function until(what, get) {
  for (let i = 0; i < 2000; i++) {
    const v = get();
    if (v) return v;
    await sleep(10);
  }
  throw new Error(`no ${what}`);
}

// One connect to the program that prints at `url`: what is wrong, if something is.
async function visit(url, round) {
  const ws = new WebSocket(url);
  await new Promise((ok, no) => {
    ws.onopen = ok;
    ws.onerror = () => no(new Error('no connection'));
  });
  const answers = new Map();
  let paused;
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id) answers.get(m.id)?.(m);
    else if (m.method === 'Debugger.paused') paused = m.params.callFrames;
  };
  let id = 0;
  const send = (method, params = {}) => new Promise((ok) => {
    answers.set(++id, ok);
    ws.send(JSON.stringify({ id, method, params }));
  });
  await send('Runtime.enable');
  await send('Debugger.enable');
  let frames;
  // The pause comes at a poll: in the loop of `spin` nearly always, else in `outer` between two calls.
  for (;;) {
    paused = undefined;
    await send('Debugger.pause');
    frames = await until('pause', () => paused);
    if (frames[0].functionName === 'spin') break;
    await send('Debugger.resume');
  }
  const wrong = [];
  const read = async (frame, expression) => {
    const r = await send('Debugger.evaluateOnCallFrame', { callFrameId: frames[frame].callFrameId, expression });
    return r.result?.result?.value;
  };
  const seen = [frames[1].functionName, await read(1, 's'), await read(1, 'k'), (await read(0, 'turns')) >= 0].join();
  if (seen !== 'outer,41,20,true') wrong.push(`the frames say ${seen}`);
  const write = { scopeNumber: 0, variableName: 's', newValue: { value: 1000 + round }, callFrameId: frames[1].callFrameId };
  const r = await send('Debugger.setVariableValue', write);
  if (r.error) wrong.push(`no write: ${r.error.message}`);
  await send('Runtime.evaluate', { expression: 'flag.stop = true' });
  // The first client lets the program go on and leaves; the second one leaves it at the pause.
  if (round === 0) await send('Debugger.resume');
  ws.close();
  return wrong;
}

async function session(units, flags) {
  const child = spawn(opt.ep9, ['run', ...flags, '--load-stats', '--inspect=0', '--unit-dir', units, 'p.mjs'], { cwd: work, env, stdio: ['ignore', 'pipe', 'pipe'] });
  const text = { stdout: '', stderr: '' };
  for (const s of ['stdout', 'stderr']) child[s].setEncoding('utf8').on('data', (d) => { text[s] += d; });
  const end = new Promise((ok) => child.on('close', (status, signal) => ok(status ?? signal)));
  const guard = setTimeout(() => child.kill('SIGKILL'), 90_000);
  const wrong = [];
  try {
    const url = await until('address', () => /ws:\/\/\S+/.exec(text.stderr)?.[0]);
    for (let round = 0; round < 2; round++) {
      await until('start', () => (text.stdout.match(/ready/g) ?? []).length > round);
      await sleep(150); // The loop is in machine code then.
      wrong.push(...await visit(url, round));
    }
  } catch (e) {
    wrong.push(e.message);
    child.kill('SIGKILL');
  }
  const status = await end;
  clearTimeout(guard);
  const out = text.stdout.split('\n').filter((l) => l && l !== 'ready').join('; ');
  if (status !== 0 || out !== '0 1020 true; 1 1021 true') wrong.push(`exit ${status}, output ${out}`);
  const count = (key) => Number(new RegExp(`^load-stats: native-${key} (\\d+)$`, 'm').exec(text.stderr)?.[1] ?? 0);
  if (!count(units === 'optimized' ? 'opt' : 'functions')) wrong.push('no native code of the unit ran');
  console.log(`${wrong.length ? 'FAILED' : 'ok'} ${units} unit, ${flags.join(' ')}${wrong.length ? `: ${wrong.join('; ')}` : ''}`);
  return wrong.length === 0;
}

const WAYS = [['--jitless'], ['--hybrid'], ['--hybrid', '--tier=baseline'], ['--hybrid', '--force-tier=opt'], ['--hybrid', '--force-tier=baseline']];
let failed = 0;
for (const units of Object.keys(UNITS)) for (const flags of WAYS) failed += (await session(units, flags)) ? 0 : 1;
console.log(`aot-debugger: ${Object.keys(UNITS).length * WAYS.length} sessions, ${failed} failed`);
process.exitCode = failed ? 1 : 0;
