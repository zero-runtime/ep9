// fs.watch of a folder and of a file: the events, close, ref and unref, the arguments, the errors, the class.
// node: 24.22.1
// stress-every: 60
'use strict';
const fs = require('fs'), path = require('path'), { EventEmitter } = require('events');
const { dir, p, say, t } = require('./lib/kit')('fs watch'); const { exact, see, wait } = require('./lib/watch');
(async () => {
  let n = 0; const f = p('a.txt'); fs.writeFileSync(f, '1');
  const w = fs.watch(dir); await wait(20);
  say('change', (await see(w, (type, name) => name === 'a.txt', () => fs.writeFileSync(f, String(n++))))[1]);
  await wait(150); say('exact', ...await exact(w, () => { fs.appendFileSync(f, 'x'); fs.writeFileSync(p('b'), ''); fs.renameSync(p('b'), p('c')); fs.unlinkSync(p('c')); fs.mkdirSync(p('d')); fs.rmdirSync(p('d')); }, ['change a.txt', 'rename b', 'rename b', 'rename c', 'rename c', 'rename d', 'rename d']));
  // a file, 2 watchers of it, and one that closes in its own event
  const one = fs.watch(f), two = fs.watch(f, { encoding: 'buffer' }); let after = 0;
  const both = [see(one, (type, name) => name === 'a.txt', () => fs.appendFileSync(f, 'y')), see(two, (type, name) => Buffer.isBuffer(name) && name.toString() === 'a.txt', () => {})];
  one.on('change', () => { one.close(); one.on('change', () => after++); }); say('file', (await both[0]).length, (await both[1])[1]);
  await see(two, () => true, () => fs.appendFileSync(f, 'z')); say('after its close', after, one._handle); two.close();
  say('hex', (await (async () => { const h = fs.watch(dir, 'hex'); try { return await see(h, (type, name) => name === '612e747874', () => fs.appendFileSync(f, 'h')); } finally { h.close(); } })())[1]);
  // the class
  const proto = Object.getPrototypeOf(w); say(w instanceof EventEmitter, w.constructor.name, w.constructor.length, Object.keys(w), Object.getOwnPropertyNames(proto).sort(), typeof w[Symbol.dispose], proto.start(), w._handle.constructor.name, w._handle.owner === w);
  say('ref', w.ref() === w, w.unref() === w, w._handle.hasRef(), w.ref()._handle.hasRef(), w._handle.initialized);
  const started = Object.getOwnPropertySymbols(proto)[0]; say(String(started), w[started](null), w.close(), w.close(), w.ref() === w, w[started](null)); w.on('close', () => say('close, later'));
  say('sync'); await wait(10);
  // an own event of the handle
  const e = fs.watch(f); e._handle.onchange(0, 'change', 'by hand'); e.on('change', (...a) => say('by hand', ...a)); e._handle.onchange(0, 'change', 'by hand'); e.on('error', (x) => say(x.name, x.code, x.syscall, x.filename, Object.keys(x), x.message.replace(/: .*,/, ':,'), e._handle)); e._handle.onchange(process.platform === 'win32' ? -4058 : -2, '', 'foo');
  t('another handle', () => { const x = fs.watch(f), h = x._handle; x._handle = { close() {} }; try { x.close(); } catch (y) { h.close(); y.message = y.message.split('\n')[0]; throw y; } });
  // the arguments
  const none = p('none'); t('none', () => fs.watch(none)); try { fs.watch(none, () => {}); } catch (x) { say(Object.keys(x), x.filename === none, x.errno < 0); }
  const quiet = fs.watch(none, { throwIfNoEntry: false }); say('quiet', quiet.constructor.name, quiet._handle.initialized, quiet.close(), quiet._handle === null);
  for (const v of [undefined, null, 5, {}, 'a\0b', '']) t('path', () => fs.watch(v));
  for (const v of [5, { encoding: 'no' }, 'no', { signal: 1 }, { ignore: 5 }, { ignore: '' }, { ignore: ['a', {}] }]) t('options', () => fs.watch(dir, v));
  // the signal
  const c = new AbortController(); const s = fs.watch(dir, { signal: c.signal, persistent: false }); s.on('close', () => say('closed by the signal')); c.abort(); say(s._handle); await wait(10);
  fs.watch(dir, { signal: AbortSignal.abort() }).on('close', () => say('closed at once')); await wait(10);
  // Buffer, URL and relative paths; a watcher with no reference does not keep the program
  process.chdir(dir); for (const v of [Buffer.from(f), require('url').pathToFileURL(f), 'a.txt', '.' + path.sep]) { const x = fs.watch(v); say(x._handle.initialized); x.close(); }
  fs.watch(f, { persistent: false }); fs.watch(dir).unref(); process.chdir(path.parse(dir).root); say('the end');
})();
