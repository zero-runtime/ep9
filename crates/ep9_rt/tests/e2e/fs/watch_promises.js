// fs.promises.watch: the events, the signal, the list that is full, the arguments.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('fs'); const { dir, p, pr, say } = require('./lib/kit')('fs watch_promises'); const { slash, wait } = require('./lib/watch');
const { watch } = fs.promises; const later = (f) => { const i = setInterval(f, 120); setTimeout(f, 30); return () => clearInterval(i); };
(async () => {
  // (a folder in which nothing happens: a late event of `dir` can come before the signal)
  fs.mkdirSync(p('calm'));
  let n = 0; const write = () => fs.writeFileSync(p('a'), String(n++)); say(watch.name === (['darwin', 'win32'].includes(process.platform) ? 'watch' : '_watch'), watch.length, Object.prototype.toString.call(watch()));
  let stop = later(write); for await (const e of watch(dir)) { if (e.filename !== 'a') continue; stop(); say(Object.getPrototypeOf(e), Object.keys(e), e.filename); break; }
  // the signal ends a wait, and one between two events
  await wait(50);
  const c = new AbortController(); stop = later(write); let got = 0;
  await pr('aborted', async () => { for await (const { filename } of watch(dir, { signal: c.signal, encoding: 'buffer' })) { if (++got === 1) { say(Buffer.isBuffer(filename)); stop(); c.abort('why'); } } });
  await wait(50); const c2 = new AbortController(); setTimeout(() => c2.abort(), 20); try { await watch(p('calm'), { signal: c2.signal }).next(); } catch (e) { say(e.name, e.code, e.cause.name); }
  // a folder below
  await wait(50);
  fs.mkdirSync(p('sub')); fs.mkdirSync(p('sub/deep')); stop = later(() => fs.writeFileSync(p('sub/deep/f'), String(n++)));
  for await (const e of watch(dir, { recursive: true, ignore: '*.log' })) { if (slash(e.filename) !== 'sub/deep/f') continue; stop(); say('below', slash(e.filename)); break; }
  // the list is full
  const strict = watch(dir, { maxQueue: 0, overflow: 'error' }); stop = later(write); await pr('overflow', () => strict.next()); stop(); say(await strict.next());
  const warned = new Promise((r) => process.once('warning', r)); const lax = watch(dir, { maxQueue: 0 }); const waits = lax.next(); stop = later(write); say((await warned).message); stop();
  // the arguments: nothing is checked before the first next()
  for (const a of [[], [5], [dir, null], [dir, 5], [dir, { persistent: 1 }], [dir, { recursive: 1 }], [dir, { maxQueue: 1.5 }], [dir, { overflow: 'x' }], [dir, { signal: {} }], [dir, { ignore: '' }], [dir, { encoding: 'x' }], [p('none')], [p('none'), { recursive: true }], [dir, { signal: AbortSignal.abort('r') }]]) await watch(...a).next().then(() => say('no error'), (e) => { const { syscall, ...rest } = e; say(rest instanceof Error, e.name, e.code, e.code === 'ENOENT' ? 'gone' : e.message, e.cause); });
  // Linux has a step before the others, which looks at the options first; macOS and Windows begin with the path
  let reads = 0; const isTree = watch.name === '_watch', o = { get recursive() { reads++; return false; } };
  await watch(5, 5).next().catch((e) => say('the first check', e.message.includes(isTree ? '"options"' : '"path"'))); await watch(5, o).next().catch((e) => say(e.code, reads === (isTree ? 3 : 0)));
  const w = watch(dir); say(await w.return(5), await w.next()); void waits; await wait(20); say('the end'); process.exit();
})();
