// Getter/option read order, error codes/messages, sync vs async callback order, and re-entrancy
// / hostile inputs for Readable compared with Node 24.22.1.
'use strict';

const { Readable } = require('node:stream');

const out = [];

async function run() {
  // 1. Proxy option read order in new Readable(opts)
  {
    const reads = [];
    const opts = new Proxy({
      highWaterMark: 32,
      encoding: 'utf8',
      read() {},
      destroy(_e, cb) { cb(); },
      construct(cb) { cb(); },
    }, {
      get(target, prop, recv) {
        reads.push(String(prop));
        return Reflect.get(target, prop, recv);
      },
    });
    const r = new Readable(opts);
    out.push('1:proxy-reads:' + reads.join(','));
    out.push('1:hwm:' + r.readableHighWaterMark + ':enc=' + r.readableEncoding);
  }

  // 2. Getter options double-read order on read/destroy/construct/signal
  {
    const gReads = [];
    const opts = {
      get read() { gReads.push('read'); return function() {}; },
      get destroy() { gReads.push('destroy'); return function(_e, cb) { cb(); }; },
      get construct() { gReads.push('construct'); return function(cb) { cb(); }; },
      get signal() { gReads.push('signal'); return undefined; },
    };
    new Readable(opts);
    out.push('2:getter-reads:' + gReads.join(','));
  }

  // 3. Throwing getter on options aborts construction cleanly
  {
    try {
      new Readable({ get read() { throw new Error('opt-boom'); } });
    } catch (e) {
      out.push('3:opt-throw:' + e.message);
    }
  }

  // 4. Default _read throws ERR_METHOD_NOT_IMPLEMENTED -> errorOrDestroy
  {
    const r = new Readable();
    const gotErr = new Promise((res) => r.on('error', res));
    r.read();
    const e = await gotErr;
    out.push('4:not-impl:' + e.code + ':' + e.message);
  }

  // 5. Sync vs async _read + readable + data + end + close ordering
  {
    const seq = [];
    const r = new Readable({
      encoding: 'utf8',
      read() {
        seq.push('_read');
        this.push('A');
        this.push(null);
      },
    });
    const closed = new Promise((res) => r.on('close', () => { seq.push('close'); res(); }));
    r.on('readable', () => {
      seq.push('readable');
      let c;
      while ((c = r.read()) !== null) seq.push('chunk:' + c);
    });
    r.on('end', () => seq.push('end'));
    await closed;
    out.push('5:sync-seq:' + seq.join(','));
  }

  // 6. Re-entrant read() inside 'data' listener + shape mutation of _readableState mid-push
  {
    const seen = [];
    const r = new Readable({ objectMode: true, read() {} });
    r.push('first');
    r.push('second');
    r.push('third');
    r.push(null);
    const done = new Promise((res) => r.on('end', res));
    r.on('data', (c) => {
      seen.push(c);
      if (c === 'first') {
        r._readableState.customProp = 42;
        const next = r.read();
        seen.push('reentrant:' + next);
      }
    });
    await done;
    out.push('6:reentrant:' + seen.join(','));
  }

  // 7. Re-entrant push() inside 'readable' listener
  {
    const seen = [];
    const r = new Readable({ objectMode: true, read() {} });
    r.push('p1');
    let added = false;
    const done = new Promise((res) => r.on('end', res));
    r.on('readable', () => {
      if (!added) {
        added = true;
        r.push('p2');
        r.push(null);
      }
      let c;
      while ((c = r.read()) !== null) seen.push(c);
    });
    await done;
    out.push('7:push-in-readable:' + seen.join(','));
  }

  // 8. Non-object options & throwing chunk.length getter
  {
    const rNull = new Readable(null);
    out.push('8:null-opts:' + (rNull.readableHighWaterMark > 0));
    const rObj = new Readable({ read() {} });
    const badBuf = Buffer.from('ab');
    Object.defineProperty(badBuf, 'length', {
      get() { throw new Error('len-boom'); },
    });
    try {
      rObj.push(badBuf);
    } catch (e) {
      out.push('8:len-throw:' + e.message);
    }
  }

  // 9. setEncoding closes custom iterator via .return() when decoder.write throws
  {
    const r = new Readable({ read() {} });
    let returnCalled = 0;
    r._readableState.buffer.slice = () => ({
      [Symbol.iterator]() {
        let i = 0;
        return {
          next() { return i++ === 0 ? { value: 123, done: false } : { value: undefined, done: true }; },
          return() { returnCalled++; return { value: undefined, done: true }; },
        };
      },
    });
    try {
      r.setEncoding('utf8');
    } catch (e) {
      out.push('9:iter-close:' + returnCalled + ':' + e.code);
    }
  }

  // 10. options.signal getter flipping from truthy to undefined throws ERR_INVALID_ARG_TYPE
  {
    let n = 0;
    try {
      new Readable({
        get signal() { return n++ === 0 ? {} : undefined; },
        read() {},
      });
    } catch (e) {
      out.push('10:signal-flip:' + e.code);
    }
  }

  // 11. Throwing highWaterMark getter on 2nd read (for _read argument) routes through errorOrDestroy
  {
    let reads = 0;
    let errMsg = null;
    const r = new Readable({ objectMode: true, read() {} });
    Object.defineProperty(r._readableState, 'highWaterMark', {
      configurable: true,
      get() {
        reads++;
        if (reads === 2) throw new Error('hwm-boom-2');
        return 16;
      },
    });
    r.on('error', (e) => { errMsg = e.message; });
    r.read();
    await new Promise((res) => setImmediate(res));
    out.push(
      '11:hwm-throw:reads=' + reads
      + ':reading=' + r._readableState.reading
      + ':sync=' + r._readableState.sync
      + ':err=' + (r.errored && r.errored.message)
      + ':ev=' + errMsg
    );
  }

  // 12. Reentrant _read getter raising highWaterMark passes the updated watermark to _read
  {
    const seenSizes = [];
    const r = new Readable({ objectMode: true, highWaterMark: 16, read() {} });
    let once = true;
    Object.defineProperty(r, '_read', {
      configurable: true,
      get() {
        if (once) {
          once = false;
          r.read(64);
        }
        return function(sz) { seenSizes.push(sz); this.push(null); };
      },
    });
    r.read();
    out.push('12:reentrant-read-getter:' + seenSizes.join(','));
  }

  // 13. read(0) re-reads highWaterMark at the readable-notification check when lowered mid-call
  {
    const r = new Readable({ highWaterMark: 8, read() {} });
    r.push(Buffer.from('a'));
    r._readableState.reading = true;
    r._readableState.needReadable = true;
    let first = true;
    Object.defineProperty(r._readableState, 'highWaterMark', {
      configurable: true,
      get() {
        if (first) {
          first = false;
          Object.defineProperty(this, 'highWaterMark', {
            value: 1,
            writable: true,
            enumerable: true,
            configurable: true,
          });
          return 8;
        }
        return 1;
      },
    });
    let fired = 0;
    r.on('readable', () => { fired++; });
    r.read(0);
    await new Promise((res) => setImmediate(res));
    out.push('13:read0-lower-hwm:' + (fired > 0));
  }

  console.log(out.join('\n'));
}

run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
