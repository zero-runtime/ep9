// Readable async iteration (stream_iter.ts), iterator(options), Symbol.asyncDispose,
// fromList (byte/string/objectMode/compaction), setEncoding, unshift, read(n), and readable events.
'use strict';

const EventEmitter = require('node:events');
const { Readable, Duplex } = require('node:stream');

const out = [];

async function run() {
  // 1. for await normal completion + iter.stream
  {
    const r = new Readable({ objectMode: true, read() {} });
    r.push('a');
    r.push(undefined);
    r.push('b');
    r.push(null);
    const it = r[Symbol.asyncIterator]();
    out.push('1:stream-eq:' + (it.stream === r));
    const got = [];
    for await (const c of it) got.push(String(c));
    out.push('1:got:' + got.join(',') + ':destroyed=' + r.destroyed);
  }

  // 2. break with default destroyOnReturn: true vs destroyOnReturn: false
  {
    const r1 = new Readable({ objectMode: true, read() {} });
    r1.push(1); r1.push(2); r1.push(3);
    for await (const c of r1) { if (c === 1) break; }
    out.push('2:break-default:' + r1.destroyed);

    const r2 = new Readable({ objectMode: true, read() {} });
    r2.push(1); r2.push(2); r2.push(3);
    for await (const c of r2.iterator({ destroyOnReturn: false })) { if (c === 1) break; }
    out.push('2:break-keep:' + r2.destroyed + ':next=' + r2.read());
  }

  // 3. iterator invalid options -> ERR_INVALID_ARG_TYPE
  {
    const r = new Readable({ read() {} });
    try {
      r.iterator(42);
    } catch (e) {
      out.push('3:bad-opts:' + e.code);
    }
  }

  // 4. throw inside for-await & stream error during for-await
  {
    const r = new Readable({ objectMode: true, read() {} });
    r.push('x');
    try {
      for await (const _ of r) throw new Error('user-throw');
    } catch (e) {
      out.push('4:user-throw:' + e.message + ':destroyed=' + r.destroyed);
    }

    const rErr = new Readable({
      objectMode: true,
      read() { process.nextTick(() => this.destroy(new Error('src-boom'))); },
    });
    try {
      for await (const _ of rErr) { /* empty */ }
    } catch (e) {
      out.push('4:src-boom:' + e.message);
    }
  }

  // 5. Half-open Duplex preserved on clean EOF in for-await
  {
    const d = new Duplex({
      allowHalfOpen: true,
      objectMode: true,
      read() {},
      write(_c, _e, cb) { cb(); },
    });
    d.push('h1');
    d.push(null);
    const got = [];
    for await (const c of d) got.push(c);
    out.push('5:half-open:' + got.join(',') + ':destroyed=' + d.destroyed + ':writable=' + d.writable);
  }

  // 6. Symbol.asyncIterator on legacy stream without .read -> wraps via Readable.wrap
  {
    const legacy = new EventEmitter();
    const it = Readable.prototype[Symbol.asyncIterator].call(legacy);
    process.nextTick(() => {
      legacy.emit('data', 'L1');
      legacy.emit('data', 'L2');
      legacy.emit('end');
    });
    const got = [];
    for await (const c of it) got.push(c);
    out.push('6:legacy-iter:' + got.join(','));
  }

  // 7. Symbol.asyncDispose: live, ended, errored, already destroyed
  {
    const rLive = new Readable({ read() {} });
    await rLive[Symbol.asyncDispose]();
    out.push('7:live:' + rLive.destroyed + ':' + (rLive.errored && rLive.errored.name));

    const rEnded = new Readable({ autoDestroy: false, read() {} });
    rEnded.push(null);
    rEnded.resume();
    await new Promise((res) => rEnded.on('end', res));
    await rEnded[Symbol.asyncDispose]();
    out.push('7:ended:' + rEnded.destroyed + ':' + rEnded.errored);

    const rAlready = new Readable({ read() {} });
    rAlready.destroy();
    try {
      await rAlready[Symbol.asyncDispose]();
      out.push('7:already:ok');
    } catch (e) {
      out.push('7:already:' + e.code);
    }

    const rFail = new Readable({
      autoDestroy: false,
      read() {},
      destroy(_err, cb) { cb(new Error('dispose-fail')); },
    });
    rFail.push(null);
    rFail.resume();
    await new Promise((res) => rFail.on('end', res));
    try {
      await rFail[Symbol.asyncDispose]();
      out.push('7:fail:unexpected-ok');
    } catch (e) {
      out.push('7:fail:' + e.message);
    }
  }

  // 8. fromList byte mode: single, multi-chunk concat, partial within 1st, partial across multi, >1024 compaction
  {
    const r = new Readable({ read() {} });
    r.push(Buffer.from('ab'));
    r.push(Buffer.from('cd'));
    r.push(Buffer.from('efgh'));
    out.push('8:part1:' + r.read(1).toString());
    out.push('8:part4:' + r.read(4).toString());
    out.push('8:rest:' + r.read().toString());

    const r2 = new Readable({ read() {} });
    r2.push(Buffer.from('123'));
    r2.push(Buffer.from('456'));
    out.push('8:concat:' + r2.read().toString());

    // Compaction when bufferIndex > 1024
    const rBig = new Readable({ objectMode: true, highWaterMark: 2048, read() {} });
    for (let i = 0; i < 1030; i++) rBig.push(i);
    let last = -1;
    for (let i = 0; i < 1026; i++) last = rBig.read();
    out.push('8:compact:' + last + ':idx=' + rBig._readableState.bufferIndex + ':rem=' + rBig.readableLength);
  }

  // 9. setEncoding UTF-8 split multibyte + decoder fromList partial/full + unshift with encoding
  {
    const euro = Buffer.from('€', 'utf8'); // 3 bytes: E2 82 AC
    const r = new Readable({ read() {} });
    r.push(euro.subarray(0, 1));
    r.push(euro.subarray(1, 2));
    r.setEncoding('utf8');
    out.push('9:mid:' + JSON.stringify(r.read()) + ':enc=' + r.readableEncoding);
    r.push(euro.subarray(2, 3));
    r.push('XY');
    r.unshift('6162', 'hex'); // 'ab' in hex -> saved as utf8
    out.push('9:slice2:' + r.read(2));
    out.push('9:slice2b:' + r.read(2));
    out.push('9:rest:' + r.read());
  }

  // 10. read(n) parsing & HWM growth & >1GiB ERR_OUT_OF_RANGE & push/unshift errors
  {
    const r = new Readable({ highWaterMark: 4, read() {} });
    r.push('abcdef');
    out.push('10:strN:' + r.read('2').toString() + ':' + r.read(2.9).toString());
    r.read(10);
    out.push('10:hwm:' + r.readableHighWaterMark);
    try {
      r.read(0x40000001);
    } catch (e) {
      out.push('10:oor:' + e.code);
    }
    const rErr = new Readable({ read() {} });
    const errs = [];
    rErr.on('error', (e) => errs.push(e.code));
    rErr.push(123);
    await new Promise((res) => setImmediate(res));
    out.push('10:badchunk:' + errs.join(','));

    const rEof = new Readable({ read() {} });
    const eofErrs = [];
    rEof.on('error', (e) => eofErrs.push(e.code));
    rEof.push(null);
    rEof.push('late');
    await new Promise((res) => setImmediate(res));
    out.push('10:afterEof:' + eofErrs.join(','));

    const rUnshift = new Readable({ autoDestroy: false, read() {} });
    const unshiftErrs = [];
    rUnshift.on('error', (e) => unshiftErrs.push(e.code));
    rUnshift.push(null);
    rUnshift.resume();
    await new Promise((res) => rUnshift.on('end', res));
    rUnshift.unshift('late');
    await new Promise((res) => setImmediate(res));
    out.push('10:afterEnd:' + unshiftErrs.join(','));
  }

  // 11. kEofReadablePending redemption + on/off('readable') + pause/resume/isPaused
  {
    const r = new Readable({
      read() { this.push(null); },
    });
    // Trigger sync EOF via read(0) before any 'readable' listener is attached
    r.read(0);
    let readableFired = 0;
    let endFired = 0;
    r.on('readable', () => { readableFired++; r.read(); });
    r.on('end', () => { endFired++; });
    await new Promise((res) => setTimeout(res, 20));
    out.push('11:eofRedeem:' + readableFired + ':' + endFired);

    const r2 = new Readable({ read() {} });
    out.push('11:p0:' + r2.isPaused());
    r2.pause();
    out.push('11:p1:' + r2.isPaused() + ':' + r2.readableFlowing);
    r2.resume();
    out.push('11:p2:' + r2.isPaused() + ':' + r2.readableFlowing);
    const fn = () => {};
    r2.on('readable', fn);
    r2.removeListener('readable', fn);
    r2.removeAllListeners('readable');
    await new Promise((res) => setImmediate(res));
    out.push('11:afterRm:' + r2._readableState.readableListening);
  }

  console.log(out.join('\n'));
}

run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
