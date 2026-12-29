// Readable non-new calls, old-style Readable.call(this), ES6 subclasses, Reflect.construct,
// prototype setters, wrap / Readable.wrap, and Readable.from.
'use strict';

const EventEmitter = require('node:events');
const { Readable } = require('node:stream');

// 1. Called without `new`
const noNew = Readable({ objectMode: true, read() {} });
noNew.push('a');
noNew.push(null);
console.log('no-new', noNew instanceof Readable, noNew.read(), noNew.read());

// 2. Old-style Readable.call(this, opts)
function OldSub(opts) {
  Readable.call(this, opts);
  this.tag = 'old';
}
Object.setPrototypeOf(OldSub.prototype, Readable.prototype);
Object.setPrototypeOf(OldSub, Readable);
OldSub.prototype._read = function() {
  this.push('from-old');
  this.push(null);
};
const oldInst = new OldSub({ encoding: 'utf8' });
console.log('old-sub', oldInst instanceof Readable, oldInst instanceof OldSub, oldInst.tag, oldInst.read());

// 3. ES6 class extends Readable with _construct / _read / _destroy
const seq = [];
class ModernSub extends Readable {
  constructor(opts) {
    super(opts);
    this.kind = 'modern';
  }
  _construct(cb) {
    seq.push('construct');
    process.nextTick(cb);
  }
  _read() {
    seq.push('read');
    this.push('m1');
    this.push(null);
  }
  _destroy(err, cb) {
    seq.push('destroy:' + (err ? err.message : 'null'));
    cb(err);
  }
}
const modInst = new ModernSub({ encoding: 'utf8' });
const modClosed = new Promise((res) => modInst.on('close', () => { seq.push('close'); res(); }));
modInst.on('data', (c) => seq.push('data:' + c));
modInst.on('end', () => seq.push('end'));

// 4. Reflect.construct with subclass and unrelated newTarget
function SubTarget() {}
SubTarget.prototype = Object.create(Readable.prototype);
const rc1 = Reflect.construct(Readable, [{ read() {} }], SubTarget);
console.log('reflect-sub', rc1 instanceof Readable, rc1 instanceof SubTarget, Object.getPrototypeOf(rc1) === SubTarget.prototype);

function UnrelatedTarget() {}
const rc2 = Reflect.construct(Readable, [{ read() {} }], UnrelatedTarget);
console.log('reflect-unrelated', rc2 instanceof Readable, rc2 instanceof UnrelatedTarget, Object.getPrototypeOf(rc2) === Readable.prototype);

// 5. Prototype setter on Readable.prototype observes constructor writes
const setterSeen = [];
Object.defineProperty(Readable.prototype, '_read', {
  configurable: true,
  enumerable: true,
  get() { return this.__customRead; },
  set(v) { setterSeen.push(typeof v); this.__customRead = v; },
});
const origProtoRead = Readable.prototype._read;
try {
  const rs = new Readable({ read() { this.push('s'); this.push(null); } });
  console.log('proto-setter', setterSeen.join(','), typeof rs._read);
} finally {
  // Restore original descriptor
  delete Readable.prototype._read;
  Readable.prototype._read = function(n) {
    const err = new Error('The _read() method is not implemented');
    err.code = 'ERR_METHOD_NOT_IMPLEMENTED';
    throw err;
  };
}
void origProtoRead;

// 6. Readable.prototype.wrap and Readable.wrap (backpressure + method proxying + destroy)
const wrapEvents = [];
const legacy = new EventEmitter();
legacy.pause = () => wrapEvents.push('legacy.pause');
legacy.resume = () => wrapEvents.push('legacy.resume');
legacy.customMethod = function(x) { return 'bound:' + (this === legacy) + ':' + x; };
legacy.destroy = (err) => wrapEvents.push('legacy.destroy:' + (err ? err.message : 'null'));

const wrapped = Readable.wrap(legacy, { highWaterMark: 1 });
wrapped.on('error', (e) => wrapEvents.push('wrapped.err:' + e.message));
console.log('wrap-proxy', wrapped.customMethod('ok'), wrapped.readableObjectMode);
legacy.emit('data', 'c1');
legacy.emit('data', 'c2');
console.log('wrap-reads', wrapped.read(), wrapped.read());
const wrappedClosed = new Promise((res) => wrapped.on('close', res));
wrapped.destroy(new Error('stop'));

// 7. Readable.from (array & async generator)
async function testFrom() {
  const a = [];
  for await (const x of Readable.from(['f1', 'f2', 'f3'])) a.push(x);
  const b = [];
  async function* gen() { yield 10; yield 20; }
  for await (const x of Readable.from(gen())) b.push(x);
  console.log('from', a.join(','), b.join(','));
}

Promise.all([modClosed, wrappedClosed, testFrom()]).then(() => {
  console.log('modern-seq', seq.join(','));
  console.log('wrap-events', wrapEvents.join(','));
});
