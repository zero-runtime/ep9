// fs_streams subclasses, call without `new`, Proxy options trap order, Object.prototype setters.
// node: 24.22.1
// stress-every: 40
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-sub-'));
  try {
    const f = path.join(dir, 'a.txt');
    fs.writeFileSync(f, 'subclass-test');

    // 1. ES6 subclasses
    class SubR extends fs.ReadStream {
      tag() { return 'SubR:' + this.bytesRead; }
    }
    class SubW extends fs.WriteStream {
      tag() { return 'SubW:' + this.bytesWritten; }
    }
    const sr = new SubR(f, { encoding: 'utf8' });
    let txt = '';
    for await (const c of sr) txt += c;
    console.log('SubR:', sr instanceof SubR, sr instanceof fs.ReadStream, txt, sr.tag());

    const out = path.join(dir, 'b.txt');
    const sw = new SubW(out);
    sw.end('written');
    await new Promise((r) => sw.on('close', r));
    console.log('SubW:', sw instanceof SubW, sw instanceof fs.WriteStream, sw.tag(), fs.readFileSync(out, 'utf8'));

    // 2. Call without `new`
    const rNoNew = fs.ReadStream(f, { encoding: 'utf8' });
    let t2 = '';
    for await (const c of rNoNew) t2 += c;
    console.log('R no-new:', rNoNew instanceof fs.ReadStream, t2);

    const out2 = path.join(dir, 'c.txt');
    const wNoNew = fs.WriteStream(out2);
    wNoNew.end('no-new');
    await new Promise((r) => wNoNew.on('close', r));
    console.log('W no-new:', wNoNew instanceof fs.WriteStream, fs.readFileSync(out2, 'utf8'));

    // 3. ES5 WriteStream.call(this, ...)
    function OldW(...a) { fs.WriteStream.apply(this, a); }
    OldW.prototype = Object.create(fs.WriteStream.prototype);
    Object.setPrototypeOf(OldW, fs.WriteStream);
    const out3 = path.join(dir, 'd.txt');
    const ow = new OldW(out3);
    ow.end('es5');
    await new Promise((r) => ow.on('close', r));
    console.log('OldW:', ow instanceof OldW, ow instanceof fs.WriteStream, fs.readFileSync(out3, 'utf8'));

    // 4. Reflect.construct with unrelated newTarget -> !(this instanceof ReadStream) returns ReadStream
    function Other() {}
    const rc = Reflect.construct(fs.ReadStream, [f], Other);
    console.log('Reflect.construct Other:', rc instanceof fs.ReadStream, rc instanceof Other);
    rc.destroy();
    await new Promise((r) => rc.on('close', r));

    // 5. Proxy options trap order
    const log = [];
    const raw = { encoding: 'utf8', start: 0, end: 2 };
    const prox = new Proxy(raw, {
      get(t, k, r) { log.push('get:' + String(k)); return Reflect.get(t, k, r); },
      ownKeys(t) { log.push('ownKeys'); return Reflect.ownKeys(t); },
      getOwnPropertyDescriptor(t, k) { log.push('gopd:' + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
    });
    const pr = fs.createReadStream(f, prox);
    let ptxt = '';
    for await (const c of pr) ptxt += c;
    console.log('proxy:', ptxt, log.join(','));

    // 6. Object.prototype option inheritance (highWaterMark)
    Object.defineProperty(Object.prototype, 'highWaterMark', {
      value: 4, configurable: true, writable: true, enumerable: false,
    });
    try {
      const rProto = fs.createReadStream(f);
      console.log('Object.proto hwm:', rProto.readableHighWaterMark);
      rProto.destroy();
      await new Promise((r) => rProto.on('close', r));
    } finally {
      delete Object.prototype.highWaterMark;
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
