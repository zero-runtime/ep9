// Subclassing, non-new calls, Reflect.construct, Symbol.hasInstance, legacy Stream.pipe & eventNames.
'use strict';

const EventEmitter = require('node:events');
const Stream = require('node:stream');
const { Writable, Readable } = Stream;
const { WritableState } = Writable;
const { ReadableState } = Readable;

const tried = (f) => {
  try { return String(f()); } catch (e) { return `${e.name}:${e.code || ''}:${e.message.split('\n')[0]}`; }
};

// 1. Writable without `new`
{
  const w = Writable({ write(_c, _e, cb) { cb(); } });
  console.log('no-new', w instanceof Writable, w instanceof Stream, w instanceof EventEmitter, w.write('ok'));
}

// 2. Old-style subclass with Writable.call(this, opts)
{
  function OldWritable(opts) {
    this.seen = [];
    Writable.call(this, opts);
  }
  Object.setPrototypeOf(OldWritable.prototype, Writable.prototype);
  Object.setPrototypeOf(OldWritable, Writable);
  OldWritable.prototype._write = function(chunk, _enc, cb) {
    this.seen.push(chunk.toString());
    cb();
  };
  const o = new OldWritable();
  o.write('hello');
  o.end('!');
  console.log('old-sub', o instanceof OldWritable, o instanceof Writable, o.seen.join('+'));
}

// 3. ES6 class extends Writable
{
  class NewWritable extends Writable {
    constructor(opts) {
      super(opts);
      this.seen = [];
    }
    _write(chunk, _enc, cb) {
      this.seen.push(chunk.toString());
      cb();
    }
  }
  const n = new NewWritable();
  n.write('es6');
  console.log('es6-sub', n instanceof NewWritable, n instanceof Writable, n.seen.join('+'));
}

// 4. Reflect.construct with non-Writable newTarget (triggers `!(this instanceof Writable)` fallback)
{
  function Other() {}
  const r = Reflect.construct(Writable, [{ write(_c, _e, cb) { cb(); } }], Other);
  console.log('reflect-other', r instanceof Writable, Object.getPrototypeOf(r) === Writable.prototype);
}

// 5. Writable[Symbol.hasInstance] edge cases
{
  const has = Writable[Symbol.hasInstance];
  console.log(
    'hasInstance-falsy',
    has.call(Writable, null),
    has.call(Writable, undefined),
    has.call(Writable, false),
    has.call(Writable, 0),
    has.call(Writable, ''),
  );
  const duck = { _writableState: new WritableState({}, {}, false) };
  console.log(
    'hasInstance-duck',
    duck instanceof Writable,
    ({ _writableState: {} }) instanceof Writable,
    has.call(function NotWritable() {}, duck),
  );
  class SubW extends Writable {}
  console.log(
    'hasInstance-sub',
    duck instanceof SubW,
    (new SubW()) instanceof SubW,
    (new SubW()) instanceof Writable,
  );
  // Constructible check on Symbol.hasInstance itself
  console.log('hasInstance-new', typeof new has(null));
}

// 6. WritableState.call and ReadableState.call without `new`
{
  const targetW = {};
  const resW = WritableState.call(targetW, { highWaterMark: 128, objectMode: true }, {}, false);
  console.log('wstate-call', resW, targetW.highWaterMark, targetW.length, targetW.pendingcb, Object.keys(targetW).join(','));

  const targetR = {};
  const resR = ReadableState.call(targetR, { highWaterMark: 64, readableObjectMode: true }, {}, true);
  console.log('rstate-call', resR, targetR.highWaterMark, Array.isArray(targetR.buffer), targetR.length, Object.keys(targetR).join(','));
}

// 7. Legacy Stream, Stream.prototype.pipe, Stream.prototype.eventNames
{
  const s1 = new Stream();
  const s2 = new Stream();
  const got = [];
  s1.readable = true;
  s1.pause = () => got.push('pause');
  s1.resume = () => got.push('resume');
  s2.writable = true;
  s2.write = (c) => { got.push(`write:${c}`); return false; };
  s2.end = () => got.push('end');
  s2.on('pipe', (src) => got.push(`pipe:${src === s1}`));
  const ret = s1.pipe(s2);
  console.log('legacy-pipe-ret', ret === s2);
  console.log('legacy-eventNames', s1.eventNames().join(','), s2.eventNames().join(','));
  s1.emit('data', 'chunk1');
  s2.emit('drain');
  s1.emit('end');
  console.log('legacy-flow', got.join('|'));
  console.log('legacy-after-cleanup', s1.eventNames().join(','), s2.eventNames().join(','));

  // Stream.call on plain object & eventNames error on non-object _events
  const plain = {};
  Stream.call(plain);
  console.log('stream-call', Object.keys(plain).join(','));
  console.log('eventNames-bad', tried(() => Stream.prototype.eventNames.call({ _events: null })));
}
