// stress-every: 10
// Edge cases for all host leaf methods and allocating short getters in T0 and T1:
// URL parts (including empty credentials `foo://@host` and `foo://:@host`, credentials, failed updates,
// searchParams LATER sync), Buffer parent/offset/isBuffer (bare, detached, RAB, shadowed .buffer,
// TypedArray canonical numeric vs non-numeric properties), TextDecoder fatal/ignoreBOM,
// Stats/Dirent is* (overridden _checkModeProperty, constructible isFile), EventEmitter off/removeListener
// (missing, single, once wrapper, getter on _events, non-callable throw), Writable prototype getters
// (null _writableState, getter on _writableState), and String/DataView ANY/LIST leaf calls.
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { EventEmitter } = require('node:events');
const { Writable } = require('node:stream');
const vm = require('node:vm');

const show = (label, f) => {
  try {
    const v = f();
    print(label, typeof v === 'string' ? JSON.stringify(v) : String(v));
  } catch (e) {
    print(label, 'ERR', e.name, e.code || '');
  }
};

// 1. URL host/hostname/username/password/port/pathname/search/hash edge cases (hot loop for T1 + T0)
const urls = [
  'https://example.com:8080/a/b?c=1#e',
  'https://example.com/a/b',
  'https://user:pass@example.com:9000/p?q=1#h',
  'https://user@example.com/p?#',
  'https://:pass@example.com/p',
  'foo://@example.com/x',
  'foo://:@example.com/x',
  'foo://u:p@example.com:123/x?a=b#z',
  'mailto:alice@example.com',
  'file:///tmp/a',
  'data:text/plain,hello',
];
function readAllParts(u) {
  return [
    u.href, u.toString(), u.toJSON(), u.protocol, u.username, u.password,
    u.host, u.hostname, u.port, u.pathname, u.search, u.hash,
  ].join('|');
}
for (let i = 0; i < 40; i++) readAllParts(new URL(urls[0]));
for (const s of urls) {
  const u = new URL(s);
  const a = readAllParts(u);
  const b = readAllParts(u);
  if (a !== b) throw new Error('url mismatch: ' + s);
  print('url', s, '->', a);
}
// URL searchParams LATER mutation + getters before/after
{
  const u = new URL('https://example.com:8080/p?a=1#frag');
  u.searchParams.set('a', '2');
  print('url-later-parts', u.protocol, u.host, u.hostname, u.port, u.pathname, u.hash);
  print('url-later-search', u.search, u.href);
  u.searchParams.delete('a');
  print('url-later-empty', JSON.stringify(u.search), u.href);
}
// URLSearchParams keys/values/entries iterator + toString + size
{
  const p = new URLSearchParams('a=1&b=2&c=3');
  const keys = [];
  for (const k of p.keys()) keys.push(k);
  print('usp', p.size, p.toString(), keys.join(','));
}

// 2. Buffer parent, offset, isBuffer (bare, method, call, bind, detached, RAB, shadowed .buffer)
{
  const { isBuffer } = Buffer;
  const pooled = Buffer.from('abcdef');
  const b = Buffer.from(new ArrayBuffer(6)).subarray(2, 5);
  let ok = pooled.parent === pooled.buffer && pooled.offset === pooled.byteOffset;
  for (let i = 0; i < 40; i++) {
    ok = ok && isBuffer(b) && Buffer.isBuffer(b) && b.parent === b.buffer && b.offset === b.byteOffset;
  }
  print('buf-hot', ok, b.offset, b.parent === b.buffer, isBuffer(b), isBuffer(new Uint8Array(2)), isBuffer(null));
  print('buf-call-bind', isBuffer.call(null, b), isBuffer.bind(undefined)(b), Buffer.isBuffer.call({}, b));

  // Shadowed own .buffer / .byteOffset
  const sh = Buffer.from('xyz');
  Object.defineProperty(sh, 'buffer', { value: 'custom-buf', configurable: true });
  Object.defineProperty(sh, 'byteOffset', { value: 777, configurable: true });
  print('buf-shadow', sh.parent, sh.offset);

  // Detached ArrayBuffer
  const ab = new ArrayBuffer(16);
  const db = Buffer.from(ab, 4, 4);
  structuredClone(ab, { transfer: [ab] });
  print('buf-detached', db.parent === ab, db.offset);

  // ResizableArrayBuffer shrunk out-of-bounds
  const rab = new ArrayBuffer(16, { maxByteLength: 32 });
  const rb = Buffer.from(rab, 8, 4);
  print('buf-rab-before', rb.parent === rab, rb.offset);
  rab.resize(4);
  print('buf-rab-oob', rb.parent === rab, rb.offset);

  // Non-TypedArray inheriting Buffer.prototype
  const fake = Object.create(Buffer.prototype);
  show('buf-fake-parent', () => fake.parent);
  show('buf-fake-offset', () => fake.offset);
  print('buf-u8-parent-offset', Object.getOwnPropertyDescriptor(Buffer.prototype, 'parent').get.call(new Uint8Array(2)),
    Object.getOwnPropertyDescriptor(Buffer.prototype, 'offset').get.call(new Uint8Array(2)));

  // TypedArray canonical numeric vs non-numeric property lookup (stored_get / find_load)
  const ta = new Uint8Array([10, 20, 30]);
  ta.foo = 'bar';
  Object.defineProperty(Uint8Array.prototype, 'protoProp', { value: 'fromProto', configurable: true });
  print('ta-props', ta.foo, ta.protoProp, ta['0'], ta['-0'], ta['1.5'], ta['NaN'], ta['Infinity']);
  delete Uint8Array.prototype.protoProp;
}

// 3. TextDecoder fatal / ignoreBOM
{
  const d0 = new TextDecoder();
  const d1 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  const d2 = new TextDecoder('utf-8', { fatal: false, ignoreBOM: true });
  let flags = '';
  for (let i = 0; i < 20; i++) {
    flags = `${d0.fatal},${d0.ignoreBOM}|${d1.fatal},${d1.ignoreBOM}|${d2.fatal},${d2.ignoreBOM}`;
  }
  print('td', flags);
  show('td-bad-fatal', () => Object.getOwnPropertyDescriptor(TextDecoder.prototype, 'fatal').get.call({}));
  show('td-bad-bom', () => Object.getOwnPropertyDescriptor(TextDecoder.prototype, 'ignoreBOM').get.call({}));
}

// 4. Stats & Dirent short methods (normal, overridden _checkModeProperty, constructible isFile)
{
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-leaf-'));
  const file = path.join(tmp, 'f.txt');
  fs.writeFileSync(file, 'hi');
  const st = fs.statSync(file);
  const de = fs.readdirSync(tmp, { withFileTypes: true })[0];
  let fsRes = '';
  for (let i = 0; i < 20; i++) {
    fsRes = `${st.isFile()},${st.isDirectory()},${st.isFIFO()}|${de.isFile()},${de.isDirectory()}`;
  }
  print('fs', fsRes);
  // Overridden _checkModeProperty on instance
  const st2 = fs.statSync(file);
  st2._checkModeProperty = () => 'custom';
  print('fs-override', st2.isFile());
  // Constructible StatsBase.prototype.isFile
  const st3 = fs.statSync(file);
  show('fs-new', () => typeof new st3.isFile());
  // Bad receiver for Dirent.prototype.isFile
  show('dirent-bad', () => de.isFile.call(null));
  fs.rmSync(tmp, { recursive: true, force: true });
}

// 5. EventEmitter off / removeListener short form
{
  const e = new EventEmitter();
  const f1 = () => 1;
  const f2 = () => 2;
  const f3 = () => 3;
  // Missing event / no _events
  print('ee-empty', e.off('x', f1) === e);
  e.on('x', f1);
  // Single listener mismatch (short form hit)
  for (let i = 0; i < 20; i++) e.off('x', f2);
  print('ee-after-miss', e.listenerCount('x'));
  // Once wrapper mismatch & match
  const e2 = new EventEmitter();
  e2.once('y', f1);
  e2.off('y', f2);
  print('ee-once-miss', e2.listenerCount('y'));
  e2.off('y', f1);
  print('ee-once-hit', e2.listenerCount('y'));
  // Getter on _events must run!
  let getterHits = 0;
  const fakeE = { get _events() { getterHits++; return undefined; } };
  EventEmitter.prototype.off.call(fakeE, 'a', f1);
  print('ee-getter', getterHits);
  // Non-callable listener must throw
  show('ee-non-fn', () => e.off('x', 123));
  // Single-listener on + off hot loop, and removeListener self-removal / event firing
  const e3 = new EventEmitter();
  for (let i = 0; i < 20; i++) { e3.on('a', f1); e3.off('a', f1); }
  print('ee-on-off', e3.listenerCount('a'), Object.keys(e3._events).length);
  const removed = [];
  const onRm = (ev, fn) => removed.push(ev + ':' + (fn === f1 ? 'f1' : fn === onRm ? 'self' : 'other'));
  e3.on('removeListener', onRm);
  e3.on('a', f1);
  e3.off('a', f1);
  e3.off('removeListener', onRm);
  print('ee-rm-event', removed.join(','), e3.listenerCount('removeListener'));
}

// 6. Writable prototype short_getter_gc
{
  const w = new Writable({ highWaterMark: 65536, write(_c, _e, cb) { cb(); } });
  let wRes = '';
  for (let i = 0; i < 20; i++) {
    wRes = `${w.writableLength},${w.writableCorked},${w.writableEnded},${w.writableFinished},${w.writableHighWaterMark},${w.closed},${w.destroyed}`;
  }
  print('writable', wRes);
  // Null _writableState
  const fakeW = Object.create(Writable.prototype);
  fakeW._writableState = null;
  print('writable-null', fakeW.writableLength, fakeW.writableCorked, fakeW.writableEnded);
  // Getter on _writableState
  let wsHits = 0;
  const getterW = Object.create(Writable.prototype);
  Object.defineProperty(getterW, '_writableState', { get() { wsHits++; return undefined; } });
  print('writable-getter', getterW.writableLength, wsHits);
}

// 7. String (ANY) and DataView (LIST) leaf forms in hot loops (0, 1, 2, 3 args)
{
  const s = 'hello world';
  const dv = new DataView(new ArrayBuffer(8));
  let res = '';
  for (let i = 0; i < 30; i++) {
    dv.setInt32(0, 0x01020304);
    dv.setInt32(4, 0x01020304, true);
    res = `${s.slice()}|${s.slice(1)}|${s.slice(1, 5)}|${s.startsWith('he')}|${dv.getInt32(0)}|${dv.getInt32(4, true)}`;
  }
  print('any-list', res);
}

// 8. Cross-realm call of short getters and short_with_data
{
  const u = new URL('https://example.com:8080/a?b=1#c');
  const b = Buffer.from('hi');
  const out = vm.runInNewContext(
    '(u, b, isBuf) => [u.toString(), u.host, u.port, u.pathname, u.hash, b.parent === b.buffer, b.offset === b.byteOffset, isBuf(b)].join("|")',
  )(u, b, Buffer.isBuffer);
  print('xrealm', out);
}
