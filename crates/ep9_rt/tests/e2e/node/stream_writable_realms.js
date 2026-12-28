// stress-every: 7
// Writable, finished, destroy, setDefaultHighWaterMark, and Symbol.asyncDispose across
// node:vm contexts and inside a worker_threads Worker.
'use strict';

const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');
const Stream = require('node:stream');
const { Writable, finished, getDefaultHighWaterMark, setDefaultHighWaterMark } = Stream;

const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

const context = vm.createContext({ Stream, Writable, finished, seen: [] });
const other = vm.runInContext(`({
  Object, Array, Error, TypeError,
  Sub: class Sub extends Writable {
    constructor(o) { super(o); this.tag = 'vm'; }
    _write(chunk, _enc, cb) { seen.push(chunk.toString()); cb(); }
  },
  Old: function Old(o) { Writable.call(this, o); },
  bare: function() {},
  seen,
  make: () => new Writable({ write(c, _e, cb) { seen.push('m:' + c.toString()); cb(); } }),
})`, context);

// 1. VM subclass & old-style constructor & Reflect.construct
const sub = new other.Sub();
sub.write('vm-chunk');
say('vm-sub', sub instanceof Writable, sub instanceof other.Object, sub.tag, other.seen.join(','));
other.seen.length = 0;

other.Old.prototype = Object.create(Writable.prototype);
other.Old.prototype._write = function(c, _e, cb) { other.seen.push('old:' + c.toString()); cb(); };
const old = new other.Old();
old.write('a');
say('vm-old', old instanceof Writable, Object.getPrototypeOf(old) === other.Old.prototype, other.seen.join(','));
other.seen.length = 0;

other.bare.prototype = 1;
const made = Reflect.construct(Writable, [{ write(_c, _e, cb) { cb(); } }], other.bare);
say('vm-bare', made instanceof Writable, Object.getPrototypeOf(made) === Writable.prototype);

const m = other.make();
m.write('z');
say('vm-make', m instanceof Writable, other.seen.join(','));

// 2. Errors originate from module realm
say('vm-err', vm.runInContext('try { new Writable().write(null); } catch (e) { e.code + ":" + (e instanceof TypeError); }', context));

// 3. Per-worker defaultHighWaterMark isolation & asyncDispose
async function finishAsync() {
  const orig = getDefaultHighWaterMark(true);
  setDefaultHighWaterMark(true, isMainThread ? 21 : 42);
  say('hwm', getDefaultHighWaterMark(true));
  setDefaultHighWaterMark(true, orig);

  const disposed = new Writable({ write(_c, _e, cb) { cb(); } });
  await disposed[Symbol.asyncDispose]();
  say('disposed', disposed.destroyed, disposed.closed);

  const fin = new Writable({ write(_c, _e, cb) { cb(); } });
  let eosDone = false;
  finished(fin, (err) => {
    eosDone = !err;
  });
  fin.end('ok');
  await new Promise((r) => setImmediate(r));
  say('eos', eosDone, fin.writableFinished);

  if (!isMainThread) {
    parentPort.postMessage(out);
    return;
  }
  const workerOut = await new Promise((resolve, reject) => {
    const w = new Worker(__filename);
    w.on('message', resolve);
    w.on('error', reject);
  });
  console.log(out.join('\n'));
  console.log('worker-hwm-isolated', workerOut.some((l) => l === 'hwm 42'));
  const stripHwm = (arr) => arr.filter((l) => !l.startsWith('hwm ')).join('\n');
  console.log('worker-rest-same', stripHwm(workerOut) === stripHwm(out));
}

finishAsync().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
