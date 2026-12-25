// node:fs callback forms and promises: the phase of the loop of a callback, an abort after the call,
// a wrong argument (thrown by the call, or rejected), timers functions that a program replaced, the
// recursive readdir.
// node: 24.22.1
// stress-every: 15
'use strict';
const fs = require('fs'), fsp = require('fs/promises'), path = require('path'), os = require('os'), timers = require('timers');
const dir = path.join(fs.realpathSync(os.tmpdir()), `ep9 fs_async ${process.pid}`);
fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(path.join(dir, 'a', 'b'), { recursive: true });
const p = (...a) => path.join(dir, ...a);
const err = (e) => [e.name, e.code, e.syscall, e.cause === undefined ? '-' : String(e.cause), e.message.replaceAll(dir, '<dir>').replaceAll('\\', '/')].join(' | ');
const names = (list) => list.map((v) => typeof v === 'string' ? v.replaceAll('\\', '/') : `${v.name}:${path.relative(dir, v.parentPath).replaceAll('\\', '/')}:${v.isDirectory()}`).sort().join(' ');
for (const f of ['f', 'a/g', 'a/b/h', 'a/b/i']) fs.writeFileSync(p(f), f);
const cb = (k, ...a) => new Promise((done) => fs[k](...a, (e, v) => done(e ?? v)));
const calls = { stat: [p('f')], lstat: [p('f')], readFile: [p('f')], readdir: [dir], enoent: [p('zz')] };
(async () => {
  // The callback runs in the POLL phase: setImmediate comes before setTimeout, and nextTick first.
  for (const [k, a] of Object.entries(calls)) for (let i = 0; i < 5; i++) {
    const order = await new Promise((done) => {
      const order = []; const end = (v) => { if (order.push(v) === 4) done(order); };
      fs[k === 'enoent' ? 'readFile' : k](...a, () => {
        setTimeout(() => end('timeout'), 0); setImmediate(() => end('immediate')); Promise.resolve().then(() => end('job')); process.nextTick(() => end('tick'));
      });
    });
    if (i === 4) console.log(k, order.join());
  }
  // An abort after the call, and before it.
  for (const f of ['readFile', 'stat', 'promise', 'write']) for (const late of [true, false]) {
    const ac = new AbortController(); const o = { signal: ac.signal, encoding: 'utf8' }; if (!late) ac.abort('early');
    let sync = true; let r;
    if (f === 'promise') r = fsp.readFile(p('f'), o).then((v) => ['ok', v], (e) => ['rejects', e]);
    else if (f === 'write') r = fsp.writeFile(p('w'), 'x', o).then((v) => ['ok', v], (e) => ['rejects', e]);
    else r = new Promise((done) => fs[f](p('f'), o, (e, v) => done([sync ? 'in the call' : 'later', e ?? typeof v])));
    if (late) ac.abort(new Error('late'));
    sync = false;
    const [how, v] = await r; console.log(f, late, how, v instanceof Error ? err(v) : v);
  }
  // A wrong argument.
  for (const a of [[5], [undefined], ['a\0b'], [p('f'), 'nope'], [p('f'), { signal: 5 }], [p('f'), 5], [p('f'), { flag: 'q' }]]) {
    for (const k of ['readFile', 'stat', 'readdir']) {
      let made = 'throws'; try { const r = fsp[k](...a); made = 'rejects'; if (k === 'stat' && a.length > 1) { console.log(k, made, typeof await r); continue; } await r; } catch (e) { console.log(k, made, err(e)); }
    }
    if (a[0] === 5) continue; // (a number is a file for the callback form)
    try { fs.readFile(...a, () => console.log('called')); } catch (e) { console.log('readFile throws', err(e)); }
  }
  try { fs.readFile(p('f')); } catch (e) { console.log(err(e)); } try { fsp.lstat(p('f'), null).catch((e) => console.log('lstat rejects', e.name)); } catch { console.log('lstat throws'); }
  // The functions of node:timers belong to the program.
  const { setImmediate: si, setTimeout: st } = timers; const g = globalThis.setImmediate; timers.setImmediate = timers.setTimeout = globalThis.setImmediate = () => { throw new Error('called'); };
  console.log(await cb('readFile', p('f'), 'utf8'), await fsp.readFile(p('a', 'g'), 'latin1')); timers.setImmediate = si; timers.setTimeout = st; globalThis.setImmediate = g;
  // The forms of readdir.
  for (const o of [{ recursive: true }, { recursive: true, withFileTypes: true }, { withFileTypes: true }, 'utf8', null]) console.log(JSON.stringify(o), [names(await cb('readdir', dir, o)), names(await fsp.readdir(dir, o)), names(fs.readdirSync(dir, o))].join(' = '));
  for (const o of ['buffer', { encoding: 'hex' }, { encoding: 'buffer', withFileTypes: true }]) {
    const show = (list) => list.map((v) => Buffer.isBuffer(v) ? v.toString('hex') : typeof v === 'object' ? [v.name.toString('hex'), v.isFile()] : v).join();
    console.log(JSON.stringify(o), show(await cb('readdir', p('a'), o)), show(await fsp.readdir(p('a'), o)), show(fs.readdirSync(p('a'), o)));
  }
  // The data of writeFile.
  const text = async (d, o) => { try { await fsp.writeFile(p('w'), d, o); return JSON.stringify((await fsp.readFile(p('w'))).toString('latin1')); } catch (e) { return err(e); } };
  console.log(await text('a\u20ac', 'utf16le'), await text(new Uint16Array([65, 66])), await text(['x', Buffer.from('y'), 'z']), await text((async function* () { yield 'q'; yield 'r'; })()), await text('+', { flag: 'a', flush: true }));
  console.log(await text(5), await text({}), await text('x', { flush: 1 }), await text([5])); console.log((await text(Buffer.alloc(1_300_000, 'abc'))).length);
  console.log(await cb('stat', p('zz'), { throwIfNoEntry: false }), await fsp.stat(p('zz'), { throwIfNoEntry: false }), path.relative(dir, (await fsp.mkdir(p('m', 'n'), { recursive: true })).replace('\\\\?\\', '')), await fsp.mkdir(p('m', 'n'), { recursive: true }));
  // Operations in flight keep the process alive; many at once all end.
  let n = 0; for (let i = 0; i < 40; i++) fs.readFile(p(i % 2 ? 'f' : 'zz'), (e, v) => { n += e ? 1 : v.length; if (i === 39) { console.log(n > 0); fs.rmSync(dir, { recursive: true }); console.log(fs.existsSync(dir)); } });
})();
