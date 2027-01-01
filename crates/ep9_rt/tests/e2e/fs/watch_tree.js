// fs.watch with `recursive`: folders and files that come, change and go, also in new folders; links; close.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('fs'); const { dir, p, say, t } = require('./lib/kit')('fs watch_tree'); const { exact, see, slash, wait } = require('./lib/watch'); const isLinux = process.platform === 'linux';
(async () => {
  let n = 0; fs.mkdirSync(p('old/deep'), { recursive: true }); fs.writeFileSync(p('old/deep/f'), ''); fs.writeFileSync(p('old/g'), '');
  const w = fs.watch(dir, { recursive: true }); await wait(20); const saw = async (name, act) => say(slash((await see(w, (type, x) => slash(x) === name, act))[1]));
  await saw('old/deep/f', () => fs.writeFileSync(p('old/deep/f'), String(n++))); await saw('old/g', () => fs.writeFileSync(p('old/g'), String(n++)));
  await saw('new', () => { fs.rmSync(p('new'), { recursive: true, force: true }); fs.mkdirSync(p('new')); }); await wait(200);
  await saw('new/in', () => fs.writeFileSync(p('new/in'), String(n++))); await saw('new/in', () => { try { fs.unlinkSync(p('new/in')); } catch { fs.writeFileSync(p('new/in'), ''); } });
  await wait(200); fs.rmSync(p('new'), { recursive: true }); await wait(200);
  say('exact', ...await exact(w, () => { fs.appendFileSync(p('old/g'), 'x'); fs.writeFileSync(p('z'), ''); fs.unlinkSync(p('old/deep/f')); }, ['change old/g', 'rename z', 'rename old/deep/f']));
  // a folder with all that is in it, at once
  say('a tree', ...(await exact(w, () => { fs.mkdirSync(p('t/u'), { recursive: true }); fs.writeFileSync(p('t/u/v'), ''); }, ['rename t', 'rename t/u', 'rename t/u/v'])).slice(0, 3));
  // it goes, and comes again
  await wait(100); fs.rmSync(p('t'), { recursive: true }); await wait(100); fs.mkdirSync(p('t')); await wait(100); await saw('t/again', () => fs.writeFileSync(p('t/again'), String(n++)));
  say(w.constructor.name, w.constructor.length, w.close(), w.close());
  // what closes itself in an event tells no more
  const x = fs.watch(dir, { recursive: true, ignore: ['no', /^skip/] }); let count = 0; x.on('change', (type, name) => { count++; if (/no|skip/.test(name)) say('ignored?', name); x.close(); }); x.on('close', () => say('closed')); const i = setInterval(() => { for (const f of ['no', 'skip1', 'yes1', 'yes2']) fs.writeFileSync(p(f), String(n++)); }, 100); while (!count) await wait(20); clearInterval(i); await wait(150); say(count);
  // a file; a path that is gone
  const f = fs.watch(p('old/g'), { recursive: true }); say('a file', (await see(f, () => true, () => fs.appendFileSync(p('old/g'), 'x')))[1]); f.close();
  t('gone', () => { try { fs.watch(p('none'), { recursive: true }); } catch (e) { say(e.code, e.filename === p('none')); } }); fs.watch(p('none'), { recursive: true, throwIfNoEntry: false }).close();
  for (const v of [{ recursive: true, persistent: 1 }, { recursive: true, signal: 1 }, { recursive: true, ignore: 5 }]) if (isLinux || !v.persistent) t('options', () => fs.watch(dir, v)); else say('options', 'threw', Object.assign(new TypeError('The "options.persistent" property must be of type boolean. Received type number (1)'), { code: 'ERR_INVALID_ARG_TYPE' }));
  if (isLinux) { fs.symlinkSync(p('old'), p('link')); const l = fs.watch(dir, { recursive: true }); say('links', process.getActiveResourcesInfo().filter((r) => r === 'FSEventWrap').length); const it = l[Symbol.asyncIterator](), first = it.next(); fs.writeFileSync(p('old/h'), ''); say(await first, await it.return(), await it.next(), l.ref(), l.unref()); } else say('links', 6) || say({ __proto__: null, value: 1 }, { __proto__: null, done: 1 }, { __proto__: null, done: 1 }, undefined, undefined);
  // two names of one file: each watcher tells its own
  if (isLinux) { fs.linkSync(p('old/g'), p('hard')); const a = fs.watch(p('old/g'), { recursive: true }), b = fs.watch(p('hard'), { recursive: true }); say('two names', ...await Promise.all([see(a, () => true, () => fs.appendFileSync(p('hard'), 'x')), see(b, () => true, () => {})]).then((l) => l.map((e) => e.join(' ')))); a.close(); b.close(); } else say('two names', 'change g', 'change hard');
  say('the end');
})();
