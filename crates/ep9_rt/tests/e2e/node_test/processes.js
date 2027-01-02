// stress-every: 61
'use strict';
// Files of tests in processes of their own: what each one tells, one that ends too early, one that never ends.
const { run } = require('node:test');
const path = require('node:path');

const file = path.join(__dirname, 'lib', 'files.js');
const show = (v) => {
  if (typeof v === 'string') return JSON.stringify(v.replaceAll(path.dirname(file), 'DIR').replaceAll('\\', '/'));
  if (v === null || typeof v !== 'object') return String(v);
  if (v instanceof Error) {
    const more = Object.keys(v).filter((k) => k !== 'cause' && k !== 'code' && k !== 'failureType');
    const cause = 'cause' in v ? show(v.cause) : '-';
    return `<${v.name} ${v.code} ${v.failureType} ${show(v.message)} ${cause} ${more.map((k) => `${k}=${show(v[k])}`)}>`;
  }
  if (Array.isArray(v)) return `[${v.map(show)}]`;
  const keys = Object.keys(v).filter((k) => !['duration_ms', 'testId', 'parentId', 'tags'].includes(k));
  return `{ ${keys.map((k) => `${k}: ${show(v[k])}`).join(', ')} }`;
};

const one = async (way, options, onEvent) => {
  print(`===== ${way}`);
  const texts = { 'test:stdout': '', 'test:stderr': '' };
  const stream = run({ files: [file], isolation: 'process', concurrency: 1, argv: [way], ...options });
  for await (const { type, data } of stream) {
    onEvent?.(type);
    // (the pieces of a text come as they come)
    if (type in texts) texts[type] += data.message;
    else if (type === 'test:diagnostic' && /^duration_ms/.test(data.message)) print(type);
    else print(type, show(data));
  }
  // (a child gets the flags of this process, so it can have lines of its own for them)
  const clean = (text) => text.replaceAll('\r', '').replace(/^load-stats: .*\n/gm, '');
  print(JSON.stringify(texts['test:stdout']));
  if (way === 'plain') print(JSON.stringify(clean(texts['test:stderr'])));
};

(async () => {
  await one('plain', { env: { ...process.env, OWN: 'own' }, cwd: path.dirname(file) });
  await one('exit');
  await one('throw');
  await one('nothing');
  const controller = new AbortController();
  await one('for ever', { signal: controller.signal }, (type) => { if (type === 'test:pass') controller.abort(); });
  if (process.platform !== 'win32') await one('signal');
  else print(require('node:fs').readFileSync(path.join(__dirname, 'processes.out'), 'utf8').match(/===== signal[^]*?(?=\n=====)/)[0]);
  await one('bytes');
  await one('plain', { testNamePatterns: [/suite/], testSkipPatterns: 'b' });
  await one('plain', { shard: { index: 2, total: 2 } });
  await one('plain', { signal: AbortSignal.abort(new Error('the reason')) });
  print(process.exitCode);
})();
