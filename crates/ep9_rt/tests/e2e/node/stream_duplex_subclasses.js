// ES6 and legacy subclasses of Duplex, Transform, and PassThrough (including Symbol.hasInstance,
// overridden _transform/_flush/_final/_write/_read, and prototype chain checks) vs Node 24.22.1.
'use strict';

const { Duplex, Transform, PassThrough, Readable, Writable, Stream } = require('node:stream');

async function run() {
  // 1. ES6 class extends Duplex
  class EchoDuplex extends Duplex {
    constructor(opts) {
      super(opts);
      this.tag = 'echo';
    }
    _read() {}
    _write(chunk, _enc, cb) {
      this.push(Buffer.concat([Buffer.from(this.tag + ':'), chunk]));
      cb();
    }
    _final(cb) {
      this.push(null);
      cb();
    }
  }
  const ed = new EchoDuplex();
  const edOut = [];
  ed.on('data', (c) => edOut.push(c.toString()));
  ed.write('hi');
  ed.end();
  await new Promise((res) => ed.on('end', res));
  console.log('es6-duplex',
    ed instanceof EchoDuplex,
    ed instanceof Duplex,
    ed instanceof Readable,
    ed instanceof Writable,
    ed instanceof Stream,
    edOut.join(','),
  );

  // 2. ES6 class extends Transform with _transform + _flush
  class UpperTransform extends Transform {
    constructor(opts) {
      super(opts);
      this.count = 0;
    }
    _transform(chunk, _enc, cb) {
      this.count++;
      cb(null, chunk.toString().toUpperCase());
    }
    _flush(cb) {
      cb(null, `:${this.count}`);
    }
  }
  const ut = new UpperTransform({ encoding: 'utf8' });
  const utOut = [];
  ut.on('data', (c) => utOut.push(c));
  ut.write('ab');
  ut.write('cd');
  ut.end();
  await new Promise((res) => ut.on('end', res));
  console.log('es6-transform',
    ut instanceof UpperTransform,
    ut instanceof Transform,
    ut instanceof Duplex,
    utOut.join(''),
  );

  // 3. ES6 class extends PassThrough
  class CountingPT extends PassThrough {
    constructor(opts) {
      super(opts);
      this.bytes = 0;
    }
    _transform(chunk, enc, cb) {
      this.bytes += chunk.length;
      super._transform(chunk, enc, cb);
    }
  }
  const cpt = new CountingPT();
  const cptOut = [];
  cpt.on('data', (c) => cptOut.push(c.toString()));
  cpt.write('hello');
  cpt.end('!');
  await new Promise((res) => cpt.on('end', res));
  console.log('es6-pt', cpt instanceof CountingPT, cpt instanceof PassThrough, cpt.bytes, cptOut.join(''));

  // 4. Legacy .call(this, opts) subclasses
  function LegacyDuplex(opts) {
    Duplex.call(this, opts);
    this.kind = 'legacy-d';
  }
  Object.setPrototypeOf(LegacyDuplex.prototype, Duplex.prototype);
  Object.setPrototypeOf(LegacyDuplex, Duplex);
  LegacyDuplex.prototype._read = function () {};
  LegacyDuplex.prototype._write = function (c, _e, cb) { this.push(c); cb(); };

  const ld = new LegacyDuplex({ objectMode: true });
  ld.write('L1');
  ld.end();
  console.log('legacy-duplex', ld instanceof LegacyDuplex, ld instanceof Duplex, ld.read(), ld.kind);

  function LegacyTransform(opts) {
    Transform.call(this, opts);
  }
  Object.setPrototypeOf(LegacyTransform.prototype, Transform.prototype);
  Object.setPrototypeOf(LegacyTransform, Transform);
  LegacyTransform.prototype._transform = function (c, _e, cb) { cb(null, c + '!'); };

  const lt = new LegacyTransform({ objectMode: true });
  lt.write('T1');
  lt.end();
  console.log('legacy-transform', lt instanceof LegacyTransform, lt instanceof Transform, lt.read());

  function LegacyPT(opts) {
    PassThrough.call(this, opts);
  }
  Object.setPrototypeOf(LegacyPT.prototype, PassThrough.prototype);
  Object.setPrototypeOf(LegacyPT, PassThrough);
  const lpt = new LegacyPT({ objectMode: true });
  lpt.write('P1');
  lpt.end();
  console.log('legacy-pt', lpt instanceof LegacyPT, lpt instanceof PassThrough, lpt.read());

  // 5. Custom Symbol.hasInstance on Duplex bails out fast path
  let hiCalls = 0;
  const origHI = Object.getOwnPropertyDescriptor(Duplex, Symbol.hasInstance);
  Object.defineProperty(Duplex, Symbol.hasInstance, {
    value(inst) {
      hiCalls++;
      return Object.prototype.isPrototypeOf.call(Duplex.prototype, inst);
    },
    configurable: true,
  });
  const dHI = new Duplex();
  const ptHI = new PassThrough();
  if (origHI) Object.defineProperty(Duplex, Symbol.hasInstance, origHI);
  else delete Duplex[Symbol.hasInstance];
  console.log('hasInstance', hiCalls >= 2, dHI instanceof Duplex, ptHI instanceof PassThrough);
}

run().catch((e) => { console.error(e); process.exitCode = 1; });
