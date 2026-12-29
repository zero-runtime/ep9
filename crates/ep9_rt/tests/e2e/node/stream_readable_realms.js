// stress-every: 7
// Readable, pipe, for-await (stream_iter.ts), and Symbol.asyncDispose across node:vm contexts
// and inside a worker_threads Worker.
'use strict';

const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');
const Stream = require('node:stream');
const { Readable, Writable, getDefaultHighWaterMark, setDefaultHighWaterMark } = Stream;

const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

const context = vm.createContext({ Stream, Readable, Writable });
const other = vm.runInContext(`({
  Object, Error, RangeError, TypeError,
  Sub: class Sub extends Readable {
    constructor(o) { super(o); this.tag = 'vm'; }
    _read() { this.push('vm-data'); this.push(null); }
  },
  Old: function Old(o) { Readable.call(this, o); },
  bare: function() {},
  make: () => {
    const r = new Readable({ encoding: 'utf8', read() {} });
    r.push('mk');
    r.push(null);
    return r;
  },
})`, context);

// 1. VM subclass, old-style constructor, Reflect.construct
const sub = new other.Sub({ encoding: 'utf8' });
say('vm-sub', sub instanceof Readable, sub instanceof other.Object, sub.tag, sub.read());

other.Old.prototype = Object.create(Readable.prototype);
other.Old.prototype._read = function() { this.push('old-data'); this.push(null); };
const old = new other.Old({ encoding: 'utf8' });
say('vm-old', old instanceof Readable, Object.getPrototypeOf(old) === other.Old.prototype, old.read());

other.bare.prototype = 1;
const made = Reflect.construct(Readable, [{ read() {} }], other.bare);
say('vm-bare', made instanceof Readable, Object.getPrototypeOf(made) === Readable.prototype);

const m = other.make();
say('vm-make', m instanceof Readable, m.read());

// 2. Errors originate from module realm
say('vm-err', vm.runInContext('try { new Readable({ read() {} }).read(0x40000001); } catch (e) { e.code + ":" + (e instanceof RangeError); }', context));

// 3. Per-worker isolation + for-await (stream_iter.ts) + pipe + asyncDispose
async function finishAsync() {
  const orig = getDefaultHighWaterMark(true);
  setDefaultHighWaterMark(true, isMainThread ? 19 : 38);
  say('hwm', getDefaultHighWaterMark(true));
  setDefaultHighWaterMark(true, orig);

  const r = new Readable({ objectMode: true, read() {} });
  r.push('w1');
  r.push('w2');
  r.push(null);
  const got = [];
  for await (const c of r) got.push(c);
  say('iter', got.join(','), r.destroyed);

  const pSrc = new Readable({ objectMode: true, read() {} });
  const pOut = [];
  const pDst = new Writable({ objectMode: true, write(c, _e, cb) { pOut.push(c); cb(); } });
  const pipedDone = new Promise((res) => pDst.on('finish', res));
  pSrc.pipe(pDst);
  pSrc.push('p1');
  pSrc.push(null);
  await pipedDone;
  say('pipe', pOut.join(','));

  const disposed = new Readable({ read() {} });
  await disposed[Symbol.asyncDispose]();
  say('disposed', disposed.destroyed, disposed.closed);

  if (!isMainThread) {
    parentPort.postMessage(out);
    return;
  }
  const workerOut = await new Promise((resolve, reject) => {
    const w = new Worker(__filename);
    w.on('message', resolve);
    w.on('error', reject);
  });
  const parseIntGuard = await new Promise((resolve, reject) => {
    const w = new Worker(`
      'use strict';
      Object.defineProperty(Number, 'parseInt', {
        configurable: true,
        get() { throw new Error('parseInt-boom'); },
      });
      const { Readable, Writable } = require('node:stream');
      const r = new Readable({ objectMode: true, read() {} });
      r.push('ok');
      const w = new Writable({ write(_c, _e, cb) { cb(); } });
      require('node:worker_threads').parentPort.postMessage(r.read() + ':' + typeof w.write);
    `, { eval: true });
    w.on('message', resolve);
    w.on('error', reject);
  });
  console.log(out.join('\n'));
  console.log('worker-hwm-isolated', workerOut.some((l) => l === 'hwm 38'));
  const stripHwm = (arr) => arr.filter((l) => !l.startsWith('hwm ')).join('\n');
  console.log('worker-rest-same', stripHwm(workerOut) === stripHwm(out));
  console.log('parseint-getter-load', parseIntGuard);
}

finishAsync().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
