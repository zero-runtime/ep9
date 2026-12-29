// Readable.prototype.pipe and unpipe: backpressure, multi-dest drain Set, writableNeedDrain,
// { end: false }, dest.write throw, dest error/close/finish unpipe, unpipe during write,
// already-ended pipe, and half-open Duplex endReadableNT.
'use strict';

const { Readable, Writable, Duplex } = require('node:stream');

const out = [];
const tick = () => new Promise((r) => setImmediate(r));

async function run() {
  // 1. Backpressure single dest + drain resume
  {
    const chunks = ['a', 'b', 'c'];
    let idx = 0;
    const src = new Readable({
      objectMode: true,
      highWaterMark: 1,
      read() {
        this.push(idx < chunks.length ? chunks[idx++] : null);
      },
    });
    const got = [];
    const dest = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(c, _e, cb) {
        got.push(c);
        setImmediate(cb);
      },
    });
    let paused = 0;
    let resumed = 0;
    src.on('pause', () => paused++);
    src.on('resume', () => resumed++);
    dest.on('pipe', (s) => out.push('1:pipe:' + (s === src)));
    dest.on('unpipe', (s) => out.push('1:unpipe:' + (s === src)));
    const done = new Promise((r) => dest.on('finish', r));
    src.pipe(dest);
    await done;
    out.push('1:done:' + got.join(',') + ':p' + (paused > 0) + ':r' + (resumed > 0));
  }

  // 2. Multi-dest pipe with multiAwaitDrain Set + unpipe one + unpipe all
  {
    const src = new Readable({ objectMode: true, read() {} });
    const a = [];
    const b = [];
    let cbA = null;
    let cbB = null;
    const d1 = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(c, _e, cb) { a.push(c); cbA = cb; },
    });
    const d2 = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(c, _e, cb) { b.push(c); cbB = cb; },
    });
    src.pipe(d1, { end: false });
    src.pipe(d2, { end: false });
    out.push('2:multi:' + src._readableState.pipesCount + ':' + src._readableState.multiAwaitDrain);
    await tick();
    src.push('x');
    out.push('2:paused:' + src.isPaused() + ':' + (typeof src._readableState.awaitDrainWriters.has === 'function') + ':' + src._readableState.awaitDrainWriters.size);
    cbA();
    out.push('2:afterA:' + src.isPaused() + ':' + src._readableState.awaitDrainWriters.size);
    cbB();
    out.push('2:afterB:' + src.isPaused() + ':' + src._readableState.awaitDrainWriters.size);
    src.unpipe(d1);
    out.push('2:afterUnpipe1:' + src._readableState.pipesCount);
    src.unpipe();
    out.push('2:afterUnpipeAll:' + src._readableState.pipesCount + ':' + src.isPaused() + ':' + a.join(',') + ':' + b.join(','));
  }

  // 3. dest.writableNeedDrain === true on initial pipe()
  {
    const src = new Readable({ objectMode: true, read() {} });
    let release;
    const dest = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(_c, _e, cb) { release = cb; },
    });
    dest.write('fill');
    out.push('3:needDrain:' + dest.writableNeedDrain);
    src.pipe(dest);
    out.push('3:pausedOnPipe:' + src.isPaused());
    release();
    src.unpipe(dest);
  }

  // 4. dest.write throws -> dest.destroy(error)
  {
    const src = new Readable({ objectMode: true, read() {} });
    const dest = new Writable({
      objectMode: true,
      write() { throw new Error('boom-write'); },
    });
    const gotErr = new Promise((r) => dest.on('error', r));
    src.pipe(dest);
    src.push('k');
    const e = await gotErr;
    out.push('4:err:' + e.message + ':' + dest.destroyed);
  }

  // 5. dest emits 'error' -> unpipes and preserves error when no other listener
  {
    const src = new Readable({ objectMode: true, read() {} });
    const dest = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
    let unpiped = false;
    dest.on('unpipe', () => { unpiped = true; });
    src.pipe(dest);
    dest.on('error', (e) => out.push('5:err:' + e.message + ':unpiped=' + unpiped));
    dest.emit('error', new Error('dest-err'));
  }

  // 6. unpipe during dest.write returning false does not leave src stuck paused
  {
    const src = new Readable({ objectMode: true, read() {} });
    const dest = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(_c, _e, cb) {
        src.unpipe(dest);
        cb();
      },
    });
    const extra = [];
    src.on('data', (c) => extra.push(c));
    src.pipe(dest);
    await tick();
    src.push('u1');
    src.resume();
    await tick();
    src.push('u2');
    out.push('6:extra:' + extra.join(',') + ':pipes=' + src._readableState.pipesCount);
  }

  // 7. Pipe after 'end' already emitted -> schedules endFn on nextTick
  {
    const src = new Readable({ objectMode: true, read() {} });
    src.push(null);
    src.resume();
    await new Promise((r) => src.on('end', r));
    const dest = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
    const done = new Promise((r) => dest.on('finish', r));
    src.pipe(dest);
    await done;
    out.push('7:late-finish');
  }

  // 8. Half-open Duplex with allowHalfOpen: false calls end() on writable when readable ends
  {
    const d = new Duplex({
      allowHalfOpen: false,
      read() {},
      write(_c, _e, cb) { cb(); },
    });
    const done = new Promise((r) => d.on('finish', r));
    d.push(null);
    d.resume();
    await done;
    out.push('8:duplex-finish:' + d.readableEnded + ':' + d.writableEnded);
  }

  // 9. Two-dest unpipe where a removeListener('close') handler synchronously pushes and installs
  // ondrain mid-cleanup: cleanup must still detach the drain listener so drain cannot resume a
  // paused source.
  {
    const src = new Readable({ objectMode: true, read() {} });
    let release1;
    const got1 = [];
    const got2 = [];
    const d1 = new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(c, _e, cb) { got1.push(c); release1 = cb; },
    });
    const d2 = new Writable({
      objectMode: true,
      highWaterMark: 10,
      write(c, _e, cb) { got2.push(c); cb(); },
    });
    src.pipe(d1, { end: false });
    src.pipe(d2, { end: false });
    await tick();
    let pushed = false;
    d1.on('removeListener', (ev) => {
      if (ev === 'close' && !pushed) {
        pushed = true;
        src.push('mid');
      }
    });
    src.unpipe(d1);
    src.pause();
    src.push('queued');
    const drainCount = d1.listenerCount('drain');
    if (release1) release1();
    await tick();
    out.push(
      '9:unpipe-reentrant:drain=' + drainCount
      + ':paused=' + src.isPaused()
      + ':g1=' + got1.join(',')
      + ':g2=' + got2.join(',')
      + ':buf=' + src.readableLength
    );
  }

  console.log(out.join('\n'));
}

run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
