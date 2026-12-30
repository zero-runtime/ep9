// stress-every: 30
// FileHandle shape, EventEmitter inheritance, #brandCheck, own bound close, all async ops,
// refcounting on concurrent ops + close, streams, and lazy readLines (fs_lines.ts).
'use strict';

const EventEmitter = require('node:events');
const fs = require('node:fs');
const fsp = fs.promises;
const os = require('node:os');
const path = require('node:path');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-fh-'));
const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

async function main() {
  const f1 = path.join(root, 'f1.txt');
  const fh = await fsp.open(f1, 'w+');
  const FileHandle = fh.constructor;

  // 1. Class shape, EventEmitter inheritance, static isFileHandle, own bound close, fd getter
  say('fh.ee', fh instanceof EventEmitter, Object.getPrototypeOf(FileHandle) === EventEmitter);
  say('fh.proto.close', Object.prototype.hasOwnProperty.call(FileHandle.prototype, 'close'));
  const closeDesc = Object.getOwnPropertyDescriptor(fh, 'close');
  say('fh.own.close', typeof closeDesc.value, closeDesc.writable, closeDesc.enumerable, closeDesc.configurable, closeDesc.value.name, closeDesc.value.length);
  const fake = Object.create(FileHandle.prototype);
  say('isFH', FileHandle.isFileHandle(fh), FileHandle.isFileHandle(fake), FileHandle.isFileHandle({}), FileHandle.isFileHandle(null));
  const fdGet = Object.getOwnPropertyDescriptor(FileHandle.prototype, 'fd').get;
  say('fd.getter', typeof fh.fd === 'number' && fh.fd >= 0, fdGet.call({}));

  // 2. write / read / writev / readv (including 0-byte fast paths & options objects)
  const w0 = await fh.write(Buffer.alloc(0));
  say('w0', w0.bytesWritten, w0.buffer.length);
  const wv0 = await fh.writev([]);
  say('wv0', wv0.bytesWritten, wv0.buffers.length);
  const w1 = await fh.write('hello ', 0, 'utf8');
  const w2 = await fh.write(Buffer.from('world!'), { offset: 0, length: 6, position: 6 });
  const wv1 = await fh.writev([Buffer.from('\nline2'), Buffer.from('\r\nline3')], 12);
  say('writes', w1.bytesWritten, w2.bytesWritten, wv1.bytesWritten);

  const r0 = await fh.read(Buffer.alloc(0));
  say('r0', r0.bytesRead, r0.buffer.length);
  const rbuf = Buffer.alloc(12);
  const r1 = await fh.read({ buffer: rbuf, offset: 0, length: 12, position: 0 });
  say('r1', r1.bytesRead, r1.buffer.toString('utf8'));

  const rvA = Buffer.alloc(5);
  const rvB = Buffer.alloc(7);
  const rv = await fh.readv([rvA, rvB], 0);
  say('rv', rv.bytesRead, rvA.toString('utf8') + rvB.toString('utf8'));

  // 3. stat, bigint stat, sync, datasync, utimes, truncate
  const st = await fh.stat();
  const stb = await fh.stat({ bigint: true });
  say('stat', st.size, typeof stb.size, stb.size === BigInt(st.size));
  await fh.sync();
  await fh.datasync();
  await fh.utimes(1000, 2000);
  const st2 = await fh.stat();
  say('utimes', st2.mtimeMs === 2000000);
  await fh.truncate(12);
  say('trunc', (await fh.stat()).size);

  // 4. Detached bound close + double close + close event + post-close ERR_FILE_CLOSED
  let closeEvents = 0;
  fh.on('close', () => closeEvents++);
  const detachedClose = fh.close;
  const pClose1 = detachedClose();
  const pClose2 = fh.close();
  say('sameClosePromise', pClose1 === pClose2);
  await pClose1;
  await fh.close(); // already closed -> resolves undefined
  say('closed', fh.fd, closeEvents);
  for (const [label, fn] of [
    ['closed.stat', () => fh.stat()],
    ['closed.read', () => fh.read(Buffer.alloc(4), 0, 4, 0)],
    ['closed.write', () => fh.write('x')],
    ['closed.sync', () => fh.sync()],
  ]) {
    try {
      await fn();
      say(label, 'ok');
    } catch (e) {
      say(label, e.code);
    }
  }

  // 5. Concurrent op + close() waits for kRefs before closing fd (and double close returns same promise),
  //    plus Symbol.asyncDispose
  {
    const h = await fsp.open(f1, 'r+');
    let closedEmitted = false;
    h.on('close', () => {
      closedEmitted = true;
    });
    const opP = h.stat();
    const clP = h.close();
    const clP2 = h.close();
    const [s] = await Promise.all([opP, clP]);
    say('concurrent.close', s.size, clP === clP2, closedEmitted, h.fd);

    const h2 = await fsp.open(f1, 'r');
    await h2[Symbol.asyncDispose]();
    say('asyncDispose', h2.fd);
  }

  // 6. writeFile, appendFile, readFile on FileHandle
  {
    const f2 = path.join(root, 'f2.txt');
    const h = await fsp.open(f2, 'w+');
    await h.writeFile('abc');
    await h.appendFile('def');
    await h.close();
    const h2 = await fsp.open(f2, 'r');
    const txt = await h2.readFile('utf8');
    await h2.close();
    say('rwFile', txt);
  }

  // 7. readLines() (lazy lib/fs_lines.ts): LF, CRLF across chunk boundary, \r, \u2028, \u2029,
  //    trailing newline, empty file, early break, replaced createReadStream hook
  {
    const fl = path.join(root, 'lines.txt');
    // Craft CRLF spanning a 4-byte highWaterMark boundary: "123\r" | "\n45\u2028" | "6\u20297\r8\n"
    fs.writeFileSync(fl, '123\r\n45\u20286\u20297\r8\n', 'utf8');
    const h = await fsp.open(fl, 'r');
    const got = [];
    for await (const line of h.readLines({ highWaterMark: 4, encoding: 'utf8' })) {
      got.push(line);
    }
    say('readLines.split', JSON.stringify(got), h.fd);

    // No trailing newline
    const fl2 = path.join(root, 'lines2.txt');
    fs.writeFileSync(fl2, 'first\r\nsecond', 'utf8');
    const h2 = await fsp.open(fl2, 'r');
    const got2 = [];
    for await (const line of h2.readLines({ highWaterMark: 3 })) {
      got2.push(line);
    }
    say('readLines.notrail', JSON.stringify(got2));

    // Empty file
    const fl3 = path.join(root, 'empty.txt');
    fs.writeFileSync(fl3, '');
    const h3 = await fsp.open(fl3, 'r');
    const got3 = [];
    for await (const line of h3.readLines()) got3.push(line);
    say('readLines.empty', got3.length);

    // Early break closes handle
    const h4 = await fsp.open(fl, 'r');
    const h4Closed = new Promise((res) => h4.once('close', res));
    const got4 = [];
    for await (const line of h4.readLines({ highWaterMark: 4 })) {
      got4.push(line);
      if (got4.length === 2) break;
    }
    await h4Closed;
    say('readLines.break', JSON.stringify(got4), h4.fd);

    // Replaced createReadStream hook on instance
    const h5 = await fsp.open(fl2, 'r');
    let hookSeen = false;
    const origCrs = h5.createReadStream.bind(h5);
    h5.createReadStream = function (opts) {
      hookSeen = true;
      return origCrs(opts);
    };
    const got5 = [];
    for await (const line of h5.readLines({ autoClose: false })) got5.push(line);
    say('readLines.hook', hookSeen, JSON.stringify(got5), h5.fd >= 0);
    await h5.close();
  }

  // 8. createWriteStream + createReadStream on FileHandle
  {
    const fsPath = path.join(root, 'stream.txt');
    const hw = await fsp.open(fsPath, 'w');
    await new Promise((res, rej) => {
      const ws = hw.createWriteStream();
      ws.on('close', res);
      ws.on('error', rej);
      ws.end('stream-body');
    });
    const hr = await fsp.open(fsPath, 'r');
    const chunks = [];
    await new Promise((res, rej) => {
      const rs = hr.createReadStream({ encoding: 'utf8' });
      rs.on('data', (c) => chunks.push(c));
      rs.on('close', res);
      rs.on('error', rej);
    });
    say('streams', chunks.join(''), hw.fd, hr.fd);
  }

  console.log(out.join('\n'));
}

main()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });
