// Edge cases: null vs undefined options, F2 async iterable writeFile (1200 chunks, throws, return()),
// worker.terminate() on hostile infinite iterable & huge array-like, prototype-as-receiver, async stacks.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const { Worker } = require('node:worker_threads');
const { p, pr, say } = require('./lib/kit')('fs async edge');

fs.writeFileSync(p('f'), 'hello');

(async () => {
  // 1. null vs undefined options.
  await pr('p.stat(undefined)', async () => (await fsp.stat(p('f'), undefined)).size);
  await pr('p.stat(null)', () => fsp.stat(p('f'), null));
  await pr('p.lstat(undefined)', async () => (await fsp.lstat(p('f'), undefined)).size);
  await pr('p.lstat(null)', () => fsp.lstat(p('f'), null));
  await pr('p.statfs(undefined)', async () => typeof (await fsp.statfs(p(), undefined)).bsize);
  await pr('p.statfs(null)', () => fsp.statfs(p(), null));
  await pr('p.readFile(null)', async () => (await fsp.readFile(p('f'), null)).toString('utf8'));
  await pr('p.writeFile(null)', () => fsp.writeFile(p('n1'), 'ok', null));
  await pr('p.readdir(null)', async () => Array.isArray(await fsp.readdir(p(), null)));
  await pr('p.mkdir(null)', () => fsp.mkdir(p('d1'), null));
  await pr('p.rm(null)', () => fsp.rm(p('n1'), null));
  await pr('p.rmdir(null)', () => fsp.rmdir(p('d1'), null));

  // 2. F2 async iterable writeFile: 1200 chunks, empty chunks, Uint16Array, flush, throwing & return().
  {
    async function* many() {
      for (let i = 0; i < 1200; i++) yield i % 5 === 0 ? '' : 'a';
    }
    await fsp.writeFile(p('many'), many(), { flush: true });
    say('many chunks', fs.readFileSync(p('many'), 'utf8').length);

    let closed = false;
    async function* badChunk() {
      try {
        yield 'ok';
        yield 12345; // Buffer.from(12345) throws ERR_INVALID_ARG_TYPE -> closes iterator & fd!
        yield 'unreachable';
      } finally {
        closed = true;
      }
    }
    await pr('bad chunk', () => fsp.writeFile(p('bad'), badChunk()));
    say('bad chunk closed iter', closed);

    async function* throwingIter() {
      yield 'part';
      throw new Error('boom-iter');
    }
    await pr('throwing iter', () => fsp.writeFile(p('boom'), throwingIter()));

    // Sync iterable with Buffer + Uint16Array + string + appendFile.
    await fsp.writeFile(p('mix'), ['A', Buffer.from('B'), new Uint16Array([0x4443])]);
    await fsp.appendFile(p('mix'), (async function* () { yield 'E'; })());
    say('mix len', fs.readFileSync(p('mix')).length);
  }

  // 3. Prototype as receiver & Array/String object checks (never print while mutated).
  {
    const sf = await fsp.statfs(p());
    const sfProto = Object.getPrototypeOf(sf);
    say('statfs proto keys', Object.keys(sfProto).length, sf instanceof sfProto.constructor);
    const st = await fsp.stat(p('f'));
    const stProto = Object.getPrototypeOf(st);
    const res = [];
    for (const k of ['atime', 'mtime', 'ctime', 'birthtime']) {
      try { res.push(String(stProto[k])); } catch (e) { res.push(e.name); }
    }
    say('Stats.prototype getters', res.join());
    const dProto = fs.Dirent.prototype;
    say('Dirent.prototype isFile', dProto.isFile());

    // String object / Array passed where options or path expected.
    await pr('readFile String obj', () => fsp.readFile(new String(p('f'))));
    await pr('readFile Array opts', async () => Buffer.isBuffer(await fsp.readFile(p('f'), [])));
  }

  // 4. Async stack trace includes caller function name on rejection.
  {
    async function myUniqueCaller() {
      return await fsp.readFile(p('does-not-exist-stack'));
    }
    try {
      await myUniqueCaller();
    } catch (e) {
      say('async stack', e.code, String(e.stack).includes('myUniqueCaller'));
    }
  }

  // 5. worker.terminate() stops hostile infinite async iterable and huge readv array!
  for (const [label, code] of [
    ['infinite iter', `
      const fsp = require('node:fs/promises');
      const { parentPort, workerData } = require('node:worker_threads');
      async function* inf() { while (true) yield 'x'; }
      parentPort.postMessage('go');
      fsp.writeFile(workerData, inf());
    `],
    ['huge writev', `
      const fs = require('node:fs');
      const { parentPort, workerData } = require('node:worker_threads');
      const fd = fs.openSync(workerData, 'w');
      const fake = new Proxy([], { get(t, k) { return k === 'length' ? 2 ** 32 : Buffer.alloc(1); } });
      parentPort.postMessage('go');
      fs.writevSync(fd, fake);
    `],
  ]) {
    const codeExit = await new Promise((resolve) => {
      const w = new Worker(code, { eval: true, workerData: p('w-' + label.replace(' ', '-')) });
      w.once('message', () => {
        setTimeout(() => { w.terminate().then((c) => resolve(c)); }, 20);
      });
      w.once('error', () => resolve(-1));
    });
    say('terminate', label, codeExit);
  }
})();
