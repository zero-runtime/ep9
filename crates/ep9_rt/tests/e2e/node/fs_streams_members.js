// fs_streams shapes: ownKeys, descriptors, prototype chains, open() deprecation, autoClose brand checks.
// node: 24.22.1
// stress-every: 25
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { Readable, Writable } = require('node:stream');

const isC = (f) => { try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; } };
const descFn = (f) => f === undefined ? '-' : `${f.name}|${f.length}|${isC(f)}|${Object.getPrototypeOf(f) === Function.prototype}`;
const show = (label, o) => {
  for (const k of Reflect.ownKeys(o)) {
    const d = Object.getOwnPropertyDescriptor(o, k);
    const val = 'value' in d
      ? (typeof d.value === 'function' ? 'fn ' + descFn(d.value) : typeof d.value)
      : `get ${descFn(d.get)} set ${descFn(d.set)}`;
    console.log(label, String(k), val, (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-'));
  }
};

show('ReadStream', fs.ReadStream);
show('ReadStream.prototype', fs.ReadStream.prototype);
show('WriteStream', fs.WriteStream);
show('WriteStream.prototype', fs.WriteStream.prototype);

console.log('identities:',
  fs.ReadStream === fs.FileReadStream,
  fs.WriteStream === fs.FileWriteStream,
  fs.ReadStream.prototype._construct === fs.WriteStream.prototype._construct,
  fs.WriteStream.prototype.destroySoon === Writable.prototype.end,
  Object.getPrototypeOf(fs.ReadStream) === Readable,
  Object.getPrototypeOf(fs.ReadStream.prototype) === Readable.prototype,
  Object.getPrototypeOf(fs.WriteStream) === Writable,
  Object.getPrototypeOf(fs.WriteStream.prototype) === Writable.prototype,
  typeof fs.createReadStream.prototype,
  typeof fs.createWriteStream.prototype,
  fs.createReadStream.name, fs.createReadStream.length,
  fs.createWriteStream.name, fs.createWriteStream.length);

// Deprecated open() shape
const oR = fs.ReadStream.prototype.open;
const oW = fs.WriteStream.prototype.open;
console.log('open shapes:',
  oR.name, oR.length, isC(oR), Object.getPrototypeOf(oR).name, Object.getPrototypeOf(oR).length,
  oR.prototype === Object.getPrototypeOf(oR).prototype,
  oW.name, oW.length, isC(oW), Object.getPrototypeOf(oW).name, Object.getPrototypeOf(oW).length,
  oW.prototype === Object.getPrototypeOf(oW).prototype);

// autoClose brand check & pending getter
for (const [label, fn] of [
  ['R.autoClose get {}', () => Object.getOwnPropertyDescriptor(fs.ReadStream.prototype, 'autoClose').get.call({})],
  ['R.autoClose set {}', () => Object.getOwnPropertyDescriptor(fs.ReadStream.prototype, 'autoClose').set.call({}, false)],
  ['W.autoClose get {}', () => Object.getOwnPropertyDescriptor(fs.WriteStream.prototype, 'autoClose').get.call({})],
  ['W.autoClose set {}', () => Object.getOwnPropertyDescriptor(fs.WriteStream.prototype, 'autoClose').set.call({}, false)],
  ['R.autoClose get null', () => Object.getOwnPropertyDescriptor(fs.ReadStream.prototype, 'autoClose').get.call(null)],
]) {
  try { fn(); console.log(label, 'OK'); } catch (e) { console.log(label, e.name, e.code); }
}
const rPend = Object.getOwnPropertyDescriptor(fs.ReadStream.prototype, 'pending').get;
const wPend = Object.getOwnPropertyDescriptor(fs.WriteStream.prototype, 'pending').get;
console.log('pending:', rPend.call({ fd: null }), rPend.call({ fd: 0 }), wPend.call({ fd: null }), wPend.call({ fd: 3 }));

// Instance ownKey order
(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-members-'));
  try {
    const f = path.join(dir, 'f.txt');
    fs.writeFileSync(f, 'hi');

    const rs = new fs.ReadStream(f);
    console.log('rs keys:', Reflect.ownKeys(rs).map(String).join(','));
    rs.destroy();
    await new Promise((r) => rs.on('close', r));

    const ws = new fs.WriteStream(path.join(dir, 'w.txt'));
    console.log('ws keys:', Reflect.ownKeys(ws).map(String).join(','));
    ws.destroy();
    await new Promise((r) => ws.on('close', r));

    const fd1 = fs.openSync(f, 'r');
    const rsFd = new fs.ReadStream(null, { fd: fd1, autoClose: false });
    console.log('rsFd keys:', Reflect.ownKeys(rsFd).map(String).join(','));
    rsFd.destroy();
    await new Promise((r) => rsFd.on('close', r));

    const fd2 = fs.openSync(path.join(dir, 'w2.txt'), 'w');
    const wsFd = new fs.WriteStream(null, { fd: fd2, autoClose: false });
    console.log('wsFd keys:', Reflect.ownKeys(wsFd).map(String).join(','));
    wsFd.destroy();
    await new Promise((r) => wsFd.on('close', r));

    const fh = await fs.promises.open(f, 'r');
    const fhRs = fh.createReadStream();
    console.log('fhRs keys:', Reflect.ownKeys(fhRs).map(String).join(','));
    fhRs.destroy();
    await new Promise((r) => fhRs.on('close', r));

    // Deprecated open() constructibility + warning
    const warnings = [];
    process.on('warning', (w) => warnings.push([w.name, w.code, w.message]));
    const rs2 = new fs.ReadStream(f);
    const constructed = new rs2.open();
    console.log('new open instanceof:', constructed instanceof rs2.open);
    rs2.destroy();
    await new Promise((r) => rs2.on('close', r));
    await new Promise((r) => setTimeout(r, 20));
    console.log('warnings:', JSON.stringify(warnings));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
})();
