// Order of async calls against timers/setImmediate, AbortSignal on readFile/writeFile, FileHandle as path,
// and fs.promises === require('fs/promises') regardless of load order.
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const { p, pr, say } = require('./lib/kit')('fs async order');

fs.writeFileSync(p('a'), 'hello world');

(async () => {
  say('same object', fs.promises === fsp, require('fs/promises') === fs.promises);

  // 1. Inside a POLL callback, nextTick -> microtask -> setImmediate -> setTimeout(0).
  for (const name of ['access', 'stat', 'lstat', 'readFile', 'writeFile']) {
    const order = await new Promise((done) => {
      const log = [];
      const push = (tag) => { if (log.push(tag) === 4) done(log); };
      const cb = () => {
        setTimeout(() => push('timeout'), 0);
        setImmediate(() => push('immediate'));
        Promise.resolve().then(() => push('micro'));
        process.nextTick(() => push('tick'));
      };
      if (name === 'writeFile') fs.writeFile(p('order-w'), 'ok', cb);
      else fs[name](p('a'), cb);
    });
    say('phase', name, order.join());
  }

  // 2. Single-POLL stat finishes before 4-POLL readFile when started together.
  {
    const seen = [];
    await Promise.all([
      fsp.readFile(p('a'), 'utf8').then(() => seen.push('readFile')),
      fsp.stat(p('a')).then(() => seen.push('stat')),
    ]);
    say('stat before readFile', seen.join());
  }

  // 3. AbortSignal before call, right after call, and mid-async-iterable.
  for (const when of ['pre', 'post']) {
    for (const kind of ['cb-read', 'cb-write', 'p-read', 'p-write', 'p-write-iter']) {
      const ac = new AbortController();
      if (when === 'pre') ac.abort('stopped');
      let iterClosed = false;
      let run;
      if (kind === 'cb-read') {
        run = new Promise((r) => fs.readFile(p('a'), { signal: ac.signal }, (e) => r(e?.name + ':' + e?.cause)));
      } else if (kind === 'cb-write') {
        run = new Promise((r) => fs.writeFile(p('aw'), 'x', { signal: ac.signal }, (e) => r(e?.name + ':' + e?.cause)));
      } else if (kind === 'p-read') {
        run = fsp.readFile(p('a'), { signal: ac.signal }).then(() => 'ok', (e) => e.name + ':' + e.cause);
      } else if (kind === 'p-write') {
        run = fsp.writeFile(p('aw'), 'x', { signal: ac.signal }).then(() => 'ok', (e) => e.name + ':' + e.cause);
      } else {
        async function* gen() {
          try {
            yield 'chunk1';
            ac.abort('mid');
            yield 'chunk2';
          } finally {
            iterClosed = true;
          }
        }
        run = fsp.writeFile(p('awi'), gen(), { signal: ac.signal }).then(() => 'ok', (e) => e.name + ':' + e.cause);
      }
      if (when === 'post' && kind !== 'p-write-iter') ac.abort('stopped');
      const res = await run;
      say('abort', when, kind, res, kind === 'p-write-iter' ? iterClosed : '-');
    }
  }

  // 4. FileHandle as path to promises.readFile / writeFile / appendFile (open & closed).
  {
    const fh = await fsp.open(p('fh'), 'w+');
    await fsp.writeFile(fh, 'abc');
    await fsp.appendFile(fh, 'def');
    await fh.close();
    say('fh written', fs.readFileSync(p('fh'), 'utf8'));

    const fh2 = await fsp.open(p('fh'), 'r');
    say('fh read', await fsp.readFile(fh2, 'utf8'));
    say('fh read eof', JSON.stringify(await fsp.readFile(fh2, 'utf8')));
    await fh2.close();

    // Closed FileHandle rejects with ERR_OUT_OF_RANGE for fd = -1.
    await pr('closed readFile', () => fsp.readFile(fh2, 'utf8'));
    await pr('closed writeFile', () => fsp.writeFile(fh2, 'x'));
    await pr('closed appendFile', () => fsp.appendFile(fh2, 'x'));

    // Pre-aborted signal on FileHandle rejects with AbortError before fd check.
    const ac = new AbortController();
    ac.abort('fh-abort');
    await pr('aborted fh read', () => fsp.readFile(fh2, { signal: ac.signal }));
    await pr('aborted fh write', () => fsp.writeFile(fh2, 'x', { signal: ac.signal }));
  }

  // 5. Mutating a Buffer path right after an async call does not change the opened file.
  {
    fs.writeFileSync(p('AAA'), 'from-AAA');
    fs.writeFileSync(p('BBB'), 'from-BBB');
    const buf = Buffer.from(p('AAA'));
    const prom = fsp.readFile(buf, 'utf8');
    buf[buf.length - 3] = 66;
    buf[buf.length - 2] = 66;
    buf[buf.length - 1] = 66;
    say('mutated buf path', await prom);
  }
})();
