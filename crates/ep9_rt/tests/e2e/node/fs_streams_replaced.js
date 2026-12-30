// fs_streams replaced hooks: stream.open monkey-patch, options.fs overrides, fs.ReadStream/WriteStream
// overrides, fs.open/read/close overrides, Buffer.allocUnsafeSlow & Buffer.prototype.copy overrides,
// process.nextTick override.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-repl-'));
  try {
    const f = path.join(dir, 'in.txt');
    fs.writeFileSync(f, 'replaced-hooks-payload');

    // 1. Monkey-patched stream.open (success path + custom event before 'open')
    {
      const evs = [];
      const rs = fs.createReadStream(f);
      rs.open = function() {
        evs.push('custom-open');
        const fd = fs.openSync(this.path, this.flags, this.mode);
        this.fd = fd;
        this.emit('note', 'before');
        this.emit('open', fd);
      };
      rs.on('note', (v) => evs.push('note:' + v));
      rs.on('open', () => evs.push('open'));
      let text = '';
      rs.setEncoding('utf8');
      for await (const c of rs) text += c;
      console.log('monkey open ok:', evs.join(','), text);
    }

    // 2. Monkey-patched stream.open (error path)
    {
      const rs = fs.createReadStream(f);
      rs.open = function() {
        process.nextTick(() => this.emit('error', Object.assign(new Error('open-err'), { code: 'EACCES' })));
      };
      const done = new Promise((resolve) => {
        let code;
        rs.on('error', (e) => { code = e.code; });
        rs.on('close', () => resolve(code));
      });
      console.log('monkey open err:', await done);
    }

    // 3. WriteStream with only write (no writev -> _writev === null) and only writev (no write -> _write === null)
    {
      const wOnly = fs.createWriteStream(null, { fd: 1, autoClose: false, fs: { write(_fd, b, _o, l, _p, cb) { cb(null, l, b); } } });
      const wvOnly = fs.createWriteStream(null, { fd: 1, autoClose: false, fs: { writev(_fd, bs, _p, cb) { cb(null, bs.reduce((a, b) => a + b.length, 0), bs); } } });
      console.log('write/writev null:', typeof wOnly._write, wOnly._writev, wvOnly._write, typeof wvOnly._writev);
      wOnly.end('a');
      wvOnly.cork();
      wvOnly.write('b');
      wvOnly.write('c');
      wvOnly.uncork();
      wvOnly.end();
      await Promise.all([
        new Promise((r) => wOnly.on('finish', r)),
        new Promise((r) => wvOnly.on('finish', r)),
      ]);
    }

    // 4. fs.ReadStream / fs.WriteStream overrides & falsy restore
    {
      const origR = fs.ReadStream;
      const origW = fs.WriteStream;
      fs.ReadStream = function FakeR(p) { return { fakeR: p }; };
      fs.WriteStream = function FakeW(p) { return { fakeW: p }; };
      console.log('custom classes:', fs.createReadStream('a').fakeR, fs.createWriteStream('b').fakeW);
      fs.ReadStream = undefined;
      fs.WriteStream = null;
      console.log('falsy restore:', fs.ReadStream === origR, fs.WriteStream === origW);
      fs.ReadStream = origR;
      fs.WriteStream = origW;
    }

    // 5. Replaced fs.open, fs.read, fs.close directly on node:fs exports
    {
      const origOpen = fs.open, origRead = fs.read, origClose = fs.close;
      const seen = [];
      fs.open = function(...a) { seen.push('open'); return origOpen.apply(this, a); };
      fs.read = function(...a) { seen.push('read'); return origRead.apply(this, a); };
      fs.close = function(...a) { seen.push('close'); return origClose.apply(this, a); };
      try {
        let s = '';
        for await (const c of fs.createReadStream(f, 'utf8')) s += c;
        console.log('fs hooks:', seen.join(','), s === 'replaced-hooks-payload');
      } finally {
        fs.open = origOpen;
        fs.read = origRead;
        fs.close = origClose;
      }
    }

    // 6. Replaced Buffer.allocUnsafeSlow and Buffer.prototype.copy
    {
      const origAlloc = Buffer.allocUnsafeSlow;
      const origCopy = Buffer.prototype.copy;
      const sizes = [];
      let copies = 0;
      Buffer.allocUnsafeSlow = function(n) { sizes.push(n); return origAlloc.call(this, n); };
      Buffer.prototype.copy = function(...a) { copies++; return origCopy.apply(this, a); };
      try {
        let s = '';
        for await (const c of fs.createReadStream(f, 'utf8')) s += c;
        console.log('buf hooks:', sizes.join(','), copies, s === 'replaced-hooks-payload');
      } finally {
        Buffer.allocUnsafeSlow = origAlloc;
        Buffer.prototype.copy = origCopy;
      }
    }

    // 7. Replaced process.nextTick observed by WriteStream.prototype.close(cb) when already closed
    {
      const out = path.join(dir, 'nt.txt');
      const ws = fs.createWriteStream(out);
      ws.end('ok');
      await new Promise((r) => ws.on('close', r));
      const origNT = process.nextTick;
      let ntSeen = 0;
      process.nextTick = function(fn, ...a) { ntSeen++; return origNT.call(this, fn, ...a); };
      try {
        await new Promise((r) => ws.close(r));
        console.log('nextTick hook:', ntSeen >= 1);
      } finally {
        process.nextTick = origNT;
      }
    }

    // 8. Getter on options.fs.read mutating stream.fd sees allocUnsafeSlow first and passes updated fd
    {
      const order = [];
      const origAlloc = Buffer.allocUnsafeSlow;
      Buffer.allocUnsafeSlow = function(n) {
        order.push('alloc:' + n);
        return origAlloc.call(this, n);
      };
      try {
        let rs;
        let seenFd = null;
        const customFs = {
          get read() {
            if (rs) {
              order.push('get-read');
              rs.fd = 777;
            }
            return (fd, buf, off, len, pos, cb) => {
              seenFd = fd;
              cb(null, 0, buf);
            };
          },
          close(_fd, cb) { cb(); },
        };
        rs = fs.createReadStream(null, { fd: 111, autoClose: false, highWaterMark: 16, fs: customFs });
        for await (const _ of rs) {}
        console.log('read getter order:', order.join(','), 'seenFd:', seenFd);
      } finally {
        Buffer.allocUnsafeSlow = origAlloc;
      }
    }

    // 9. `end` getter mutating `this.pos` must not emit bytes past inclusive `end`
    {
      const ef = path.join(dir, 'end-pos.txt');
      fs.writeFileSync(ef, 'abcdef');
      const rs = fs.createReadStream(ef, { start: 0, end: 1, encoding: 'utf8' });
      let getterRan = 0;
      Object.defineProperty(rs, 'end', {
        configurable: true,
        get() {
          if (getterRan++ === 0) rs.pos = 1;
          return 1;
        },
      });
      let s = '';
      for await (const c of rs) s += c;
      console.log('end getter pos:', JSON.stringify(s), s.length);
    }

    // 10. Replacing fs.ReadStream.prototype after first stream affects subsequent createReadStream()
    {
      const warm = fs.createReadStream(f);
      warm.destroy();
      await new Promise((r) => warm.on('close', r));

      const origProto = fs.ReadStream.prototype;
      const customProto = Object.create(origProto);
      customProto.customTag = 'replaced-proto';
      fs.ReadStream.prototype = customProto;
      try {
        const rs = fs.createReadStream(f);
        console.log('replaced proto:', Object.getPrototypeOf(rs) === customProto, rs instanceof fs.ReadStream, rs.customTag);
        rs.destroy();
        await new Promise((r) => rs.on('close', r));
      } finally {
        fs.ReadStream.prototype = origProto;
      }
    }

    // 11. fs.open getter mutating Object.prototype.flags = 'a' during default WriteStream preserves existing file
    {
      const af = path.join(dir, 'append-proto.txt');
      fs.writeFileSync(af, 'KEEP-');
      const origOpenDesc = Object.getOwnPropertyDescriptor(fs, 'open');
      try {
        Object.defineProperty(fs, 'open', {
          configurable: true,
          enumerable: true,
          get() {
            Object.prototype.flags = 'a';
            return origOpenDesc.value;
          },
        });
        const ws = fs.createWriteStream(af);
        ws.end('APPEND');
        await new Promise((r) => ws.on('close', r));
        console.log('proto flags append:', fs.readFileSync(af, 'utf8'), ws.flags);
      } finally {
        delete Object.prototype.flags;
        Object.defineProperty(fs, 'open', origOpenDesc);
      }
    }

    // 12. Inherited flags getter returning 'w' then 'a' preserves file; open getter setting autoClose=false skips close check
    {
      const af2 = path.join(dir, 'append-twice.txt');
      fs.writeFileSync(af2, 'KEEP2-');
      let flagReads = 0;
      Object.defineProperty(Object.prototype, 'flags', {
        configurable: true,
        get() { return flagReads++ === 0 ? 'w' : 'a'; },
        set(v) { Object.defineProperty(this, 'flags', { value: v, writable: true, enumerable: true, configurable: true }); },
      });
      try {
        const ws = fs.createWriteStream(af2);
        ws.end('OK');
        await new Promise((r) => ws.on('close', r));
        console.log('double-read flags:', fs.readFileSync(af2, 'utf8'), ws.flags, flagReads);
      } finally {
        delete Object.prototype.flags;
      }

      const origOpenDesc = Object.getOwnPropertyDescriptor(fs, 'open');
      const origCloseDesc = Object.getOwnPropertyDescriptor(fs, 'close');
      try {
        Object.defineProperty(fs, 'open', {
          configurable: true,
          enumerable: true,
          get() {
            Object.prototype.autoClose = false;
            return origOpenDesc.value;
          },
        });
        fs.close = null;
        const rs = fs.createReadStream(f);
        Object.defineProperty(fs, 'close', origCloseDesc);
        console.log('open getter autoClose=false:', rs.autoClose);
        rs.destroy();
        await new Promise((r) => rs.on('close', r));
      } finally {
        delete Object.prototype.autoClose;
        Object.defineProperty(fs, 'open', origOpenDesc);
        Object.defineProperty(fs, 'close', origCloseDesc);
      }
    }

    // 13. WriteStream subclass `set fd` mutating Object.prototype.fs during `super(path)`
    {
      let customOpen = 0, customWrite = 0, customClose = 0;
      const customFs = {
        open(_p, _fl, _m, cb) { customOpen++; cb(null, 42); },
        write(_fd, buf, _o, len, _p, cb) { customWrite++; cb(null, len, buf); },
        close(_fd, cb) { customClose++; cb(null); },
      };
      class SubWS extends fs.WriteStream {
        set fd(v) {
          if (v === null && !Object.prototype.fs) {
            Object.prototype.fs = customFs;
          }
          Object.defineProperty(this, 'fd', { value: v, writable: true, enumerable: true, configurable: true });
        }
      }
      try {
        const ws = new SubWS(path.join(dir, 'sub-fd-fs.txt'));
        ws.end('hi');
        await new Promise((r) => ws.on('close', r));
        console.log('subws fd->proto.fs:', customOpen, customWrite, customClose, fs.existsSync(path.join(dir, 'sub-fd-fs.txt')));
      } finally {
        delete Object.prototype.fs;
      }
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
