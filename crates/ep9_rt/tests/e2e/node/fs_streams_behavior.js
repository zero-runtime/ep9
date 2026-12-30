// fs_streams behavior: paths (string/Buffer/Uint8Array/URL), ranges, fd=0, flush, writev, EAGAIN,
// retries > 5, destroy during IO (kIoDone), errorOrDestroy (autoClose:false), FileHandle, close(cb).
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-behav-'));
  try {
    const f = path.join(dir, 'data.txt');
    fs.writeFileSync(f, '0123456789abcdefghij');

    // 1. Buffer, Uint8Array, and URL path preservation
    const pBuf = Buffer.from(f);
    const pU8 = new Uint8Array(pBuf);
    const pUrl = pathToFileURL(f);
    for (const [label, inp, same] of [
      ['Buffer', pBuf, true],
      ['Uint8Array', pU8, true],
      ['URL', pUrl, false],
    ]) {
      const s = fs.createReadStream(inp, { start: 2, end: 5, encoding: 'utf8' });
      let got = '';
      for await (const c of s) got += c;
      console.log('path', label, same ? (s.path === inp) : (s.path === f), got, s.bytesRead);
    }

    // 2. Buffer backing size is exact (own ArrayBuffer, byteOffset === 0)
    const rsExact = fs.createReadStream(f);
    const bufs = [];
    for await (const b of rsExact) bufs.push([b.length, b.byteOffset, b.buffer.byteLength, Buffer.isBuffer(b)]);
    console.log('exact buf:', JSON.stringify(bufs));

    // 3. autoClose getter/setter mutation
    const rsAc = fs.createReadStream(f, { autoClose: false });
    console.log('autoClose init:', rsAc.autoClose);
    rsAc.autoClose = true;
    console.log('autoClose set:', rsAc.autoClose);
    rsAc.destroy();
    await new Promise((r) => rsAc.on('close', r));

    // 4. ReadStream errorOrDestroy with autoClose: false
    const rsErr = fs.createReadStream(null, {
      fd: 99,
      autoClose: false,
      fs: {
        read(_fd, buf, _off, _len, _pos, cb) {
          process.nextTick(() => cb(Object.assign(new Error('boom'), { code: 'EIO' }), 0, buf));
        },
      },
    });
    const errSeen = await new Promise((resolve) => {
      rsErr.on('error', (e) => resolve([e.code, rsErr.destroyed, rsErr._readableState.errorEmitted, rsErr._readableState.errored === e]));
      rsErr.resume();
    });
    console.log('errorOrDestroy autoClose:false:', JSON.stringify(errSeen));

    // 5. Destroy while IO is in flight -> waits for kIoDone before closing fd
    const ioOrder = [];
    let releaseRead;
    const rsPending = fs.createReadStream(null, {
      fd: 77,
      fs: {
        read(_fd, buf, _off, _len, _pos, cb) {
          ioOrder.push('read-start');
          releaseRead = () => { ioOrder.push('read-done'); cb(null, 0, buf); };
        },
        close(_fd, cb) { ioOrder.push('close'); cb(); },
      },
    });
    rsPending.resume();
    await new Promise((r) => setTimeout(r, 10));
    rsPending.destroy();
    ioOrder.push('destroyed-called');
    releaseRead();
    await new Promise((r) => rsPending.on('close', r));
    console.log('destroy during IO:', ioOrder.join(','));

    // 6. WriteStream with flush: true, cork/uncork (writev), destroySoon, close(cb) on closed
    const out = path.join(dir, 'out.txt');
    const ws = fs.createWriteStream(out, { flush: true });
    ws.cork();
    ws.write('hello ');
    ws.write('world');
    ws.uncork();
    ws.destroySoon('!');
    await new Promise((r) => ws.on('close', r));
    const closedCbOrder = [];
    ws.close(() => closedCbOrder.push('cb'));
    closedCbOrder.push('sync');
    await new Promise((r) => process.nextTick(r));
    console.log('ws flush+writev+closedCb:', fs.readFileSync(out, 'utf8'), ws.bytesWritten, closedCbOrder.join(','));

    // 7. WriteStream EAGAIN + partial writes + writev partial retry
    let wCalls = 0;
    const wLog = [];
    const wsRetry = fs.createWriteStream(null, {
      fd: 1, autoClose: false, start: 10,
      fs: {
        write(_fd, buf, _off, len, pos, cb) {
          wCalls++;
          if (wCalls === 1) return cb(Object.assign(new Error('again'), { code: 'EAGAIN' }), 0, buf);
          const n = Math.min(2, len);
          wLog.push([pos, buf.subarray(0, n).toString()]);
          cb(null, n, buf);
        },
      },
    });
    wsRetry.end('abcde');
    await new Promise((r) => wsRetry.on('finish', r));
    console.log('write retry:', wCalls, wsRetry.bytesWritten, wsRetry.pos, JSON.stringify(wLog));

    // 8. WriteStream retries > 5 -> ERR_SYSTEM_ERROR
    let zeroCalls = 0;
    const wsFail = fs.createWriteStream(null, {
      fd: 1, autoClose: false,
      fs: {
        write(_fd, buf, _off, _len, _pos, cb) { zeroCalls++; cb(null, 0, buf); },
      },
    });
    const failCode = await new Promise((resolve) => {
      wsFail.on('error', (e) => resolve(e.code));
      wsFail.write('x');
    });
    console.log('retries > 5:', zeroCalls, failCode);

    // 9. WriteStream writev partial retry + EAGAIN
    let wvCalls = 0;
    const wvGot = [];
    const wsV = fs.createWriteStream(null, {
      fd: 1, autoClose: false,
      fs: {
        writev(_fd, bufs, _pos, cb) {
          wvCalls++;
          if (wvCalls === 1) return cb(Object.assign(new Error('again'), { code: 'EAGAIN' }), 0, bufs);
          const all = Buffer.concat(bufs);
          const n = Math.min(3, all.length);
          wvGot.push(all.subarray(0, n).toString());
          cb(null, n, bufs);
        },
      },
    });
    wsV.cork();
    wsV.write('AB');
    wsV.write('CDEF');
    wsV.uncork();
    wsV.end();
    await new Promise((r) => wsV.on('finish', r));
    console.log('writev retry:', wvCalls, wsV.bytesWritten, wvGot.join('|'));

    // 10. FileHandle createReadStream & createWriteStream + handle.close() propagation + FileHandle with fs error
    const fh1 = await fs.promises.open(f, 'r');
    try {
      fs.createReadStream(null, { fd: fh1, fs: {} });
    } catch (e) {
      console.log('fh with fs:', e.name, e.code);
    }
    const fhS = fh1.createReadStream({ encoding: 'utf8', start: 0, end: 3 });
    let fhOut = '';
    for await (const c of fhS) fhOut += c;
    console.log('fh read:', fhOut, fh1.fd);

    const out2 = path.join(dir, 'fh_out.txt');
    const fh2 = await fs.promises.open(out2, 'w');
    const fhW = fh2.createWriteStream({ flush: true });
    fhW.end('via-fh');
    await new Promise((r) => fhW.on('close', r));
    console.log('fh write:', fs.readFileSync(out2, 'utf8'), fh2.fd);

    // 11. Validation errors
    for (const [label, fn] of [
      ['invalid fd', () => fs.createReadStream(null, { fd: 'nope' })],
      ['neg fd', () => fs.createReadStream(null, { fd: -1 })],
      ['ws no write/writev', () => fs.createWriteStream(null, { fd: 1, autoClose: false, fs: {} })],
      ['ws bad flush', () => fs.createWriteStream(null, { fd: 1, autoClose: false, flush: 'yes' })],
      ['ws flush no fsync', () => fs.createWriteStream(null, { fd: 1, autoClose: false, flush: true, fs: { write() {} } })],
      ['windowsHandle+fd', () => fs.createWriteStream(null, { fd: 1, windowsHandle: 1 })],
    ]) {
      try { fn(); console.log(label, 'OK'); } catch (e) { console.log(label, e.name, e.code); }
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
