// node's errors of TextDecoder and TextEncoder: the labels (an unknown label, or the label of
// an encoding with no decoder: node's RangeError ERR_ENCODING_NOT_SUPPORTED), the options, a
// wrong `this`, an input that is not a BufferSource (node's error of each path) and the fatal
// error (node's TypeError ERR_ENCODING_INVALID_ENCODED_DATA). The legacy encodings that node
// decodes (single-byte, CJK) are map M4 W7 piece P1b, so no test reads them. Also: option
// getters with 2 values, the constructor text of an error, a `code` setter that decodes again,
// a `code` that a set cannot change, a replaced global TypeError or RangeError, a replaced array
// iterator.
// Control characters of a label show as \uXXXX (the .out file stays text).
const esc = (s) => s.replace(/[\u0000-\u001f\u007f-\u009f]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const show = (what, f) => {
  try {
    const r = f();
    print(what, 'ok', typeof r === 'string' ? JSON.stringify(r) : r && r.encoding);
  } catch (e) {
    print(what, e.name, e.code, esc(e.message), '|', esc(String(e)), '|', Object.keys(e).join(','), e instanceof TypeError, e instanceof RangeError);
  }
};
for (const label of ['nope', '', 'utf-32', 'utf-7', '\u00a0utf-8', 'utf\u00ad8', 'utf-8\u0000', '\u000butf-8',
  'replacement', 'csiso2022kr', 'hz-gb-2312', 'iso-2022-cn', 'iso-2022-cn-ext', 'iso-2022-kr', 'REPLACEMENT', 'unicode-1-1-utf-7']) {
  show(`label ${JSON.stringify(label)}`, () => new TextDecoder(label));
}
show('label symbol', () => new TextDecoder(Symbol('x')));
show('label object', () => new TextDecoder({ toString() { return 'utf-16be'; } }));
show('label null', () => new TextDecoder(null));
show('label undefined', () => new TextDecoder(undefined));
show('label number', () => new TextDecoder(8));
show('options string', () => new TextDecoder('utf-8', 'x'));
show('options number', () => new TextDecoder('utf-8', 1));
show('options null', () => new TextDecoder('utf-8', null));
show('options function', () => new TextDecoder('utf-8', function f() {}));
show('options array', () => new TextDecoder('utf-8', [1]));
show('options first', () => new TextDecoder('nope', 'x'));
show('label getter order', () => new TextDecoder({ toString() { print('label toString'); return 'utf-8'; } }, { get fatal() { print('fatal read'); return true; }, get ignoreBOM() { print('ignoreBOM read'); return false; } }));
// Option getters that give another value on the second read: node's utf-8 path uses the second
// reads (kFatal, kIgnoreBOM); the getters and the utf-16 converter use the first (kFlags).
const units = (s) => Array.from(s, (c) => c.codePointAt(0).toString(16)).join(' ') || '-';
for (const label of ['utf-8', 'utf-16le', 'utf-16be']) {
  const bad = { 'utf-8': [0xff], 'utf-16le': [0x00, 0xdc], 'utf-16be': [0xdc, 0x00] }[label];
  const bom = { 'utf-8': [0xef, 0xbb, 0xbf, 0x61], 'utf-16le': [0xff, 0xfe, 0x61, 0x00], 'utf-16be': [0xfe, 0xff, 0x00, 0x61] }[label];
  for (const [fatal, ignoreBOM, bytes] of [[[false, true], [false, false], bad], [[true, false], [false, false], bad],
    [[false, false], [false, true], bom], [[false, false], [true, false], bom]]) {
    const n = { fatal: 0, ignoreBOM: 0 };
    const d = new TextDecoder(label, { get fatal() { return fatal[n.fatal++]; }, get ignoreBOM() { return ignoreBOM[n.ignoreBOM++]; } });
    show(`${label} fatal ${fatal.join('>')} ignoreBOM ${ignoreBOM.join('>')} getters ${d.fatal} ${d.ignoreBOM}`, () => units(d.decode(new Uint8Array(bytes))));
  }
}
const td = new TextDecoder();
show('decode this', () => TextDecoder.prototype.decode.call({}, new Uint8Array(1)));
show('decode this null', () => TextDecoder.prototype.decode.call(null));
show('getter this', () => Object.getOwnPropertyDescriptor(TextDecoder.prototype, 'fatal').get.call(new TextEncoder()));
show('decode options', () => td.decode(new Uint8Array(1), 'x'));
show('decode options null', () => td.decode(new Uint8Array([0x61]), null));
show('decode this first', () => TextDecoder.prototype.decode.call(1, 1, 1));
show('decode options first', () => td.decode(1, 1));
show('utf-8 number', () => td.decode(1));
show('utf-8 null', () => td.decode(null));
show('utf-8 array', () => td.decode([1, 2]));
show('utf-8 string', () => td.decode('abc'));
show('utf-8 stream number', () => td.decode(1, { stream: true }));
// node reads `constructor?.name` once for the text of ERR_INVALID_ARG_TYPE; a primitive
// constructor, or a name that is not a non-empty string, gives util.inspect's text.
let reads = 0;
for (const [what, input] of [
  ['constructor 1', { constructor: 1 }],
  ['constructor "Foo"', { constructor: 'Foo' }],
  ['name ""', { constructor: { name: '' } }],
  ['name 5', { constructor: { name: 5 } }],
  ['getter 1', { get constructor() { reads++; return 1; } }],
  ['getter Bar', { get constructor() { reads++; return { get name() { reads++; return 'Bar'; } }; } }],
]) {
  reads = 0;
  try {
    print('utf-8 stream', what, 'no error', JSON.stringify(td.decode(input, { stream: true })));
  } catch (e) {
    print('utf-8 stream', what, e.name, e.code, e.message, '| reads', reads);
  }
}
td.decode(new Uint8Array([0xe2]), { stream: true });
show('utf-8 pending number', () => td.decode(1));
show('utf-8 after error', () => td.decode(new Uint8Array([0x61])));
// A call with no stream clears "BOM seen" before the input error and keeps the pending byte:
// the BOM that the next call completes is dropped.
const tb = new TextDecoder();
tb.decode(new Uint8Array([0x41]), { stream: true });
tb.decode(new Uint8Array([0xef]), { stream: true });
show('utf-8 pending null, BOM seen', () => tb.decode(null));
show('utf-8 BOM after error', () => tb.decode(new Uint8Array([0xbb, 0xbf]), { stream: true }));
for (const label of ['utf-16le', 'utf-16be']) {
  const d = new TextDecoder(label);
  show(`${label} number`, () => d.decode(1));
  show(`${label} object`, () => d.decode({}));
  show(`${label} stream null`, () => d.decode(null, { stream: true }));
}
for (const [label, bytes] of [['utf-8', [0x61, 0xff]], ['utf-8', [0xc3]], ['utf-8', [0xed, 0xa0, 0x80]],
  ['utf-16le', [0x00, 0xd8]], ['utf-16le', [0x61]], ['utf-16be', [0xdc, 0x00]], ['utf-16be', [0x00, 0x61, 0x00]]]) {
  const d = new TextDecoder(label, { fatal: true });
  show(`fatal ${label} ${bytes}`, () => d.decode(new Uint8Array(bytes)));
  show(`fatal ${label} after`, () => d.decode(new Uint8Array(label === 'utf-8' ? [0x61] : [0x61, 0x00].map((b, i, a) => (label === 'utf-16be' ? a[1 - i] : b)))));
}
show('fatal ok', () => new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xef, 0xbb, 0xbf, 0xe2, 0x82, 0xac])));
// A `code` setter on TypeError.prototype runs while the fatal error gets its `code` (node's C++
// binding sets it); here the setter decodes on a 2nd decoder. Each decoder keeps its own state:
// the fatal decoder `a` does not take the byte that `b` keeps.
for (const [label, bad, lead, rest] of [['utf-8', [0xff], [0xe2], [0x82, 0xac]],
  ['utf-16le', [0x00, 0xdc], [0x3d], [0xd8, 0x00, 0xde]], ['utf-16be', [0xdc, 0x00], [0xd8], [0x3d, 0xde, 0x00]]]) {
  const a = new TextDecoder(label, { fatal: true });
  const b = new TextDecoder(label);
  const log = [];
  Object.defineProperty(TypeError.prototype, 'code', {
    configurable: true,
    set(v) { log.push(`set ${v}`, `b ${units(b.decode(new Uint8Array(lead), { stream: true }))}`); },
  });
  try {
    log.push(`a ${units(a.decode(new Uint8Array(bad), { stream: true }))}`);
  } catch (e) {
    log.push(`a ${e.name} own code ${Object.hasOwn(e, 'code')}`);
  }
  delete TypeError.prototype.code;
  for (const [name, d] of [['a', a], ['b', b]]) {
    try {
      log.push(`${name} ${units(d.decode(new Uint8Array(rest)))}`);
    } catch (e) {
      log.push(`${name} ${e.name} ${e.code}`);
    }
  }
  print('reentry', label, log.join(' | '));
}
// node's JS errors (NodeError) define `code` (a class field): a setter does not run. Its C++
// binding errors set `code`: the setter runs and the error has no own `code`.
{
  const log = [];
  Object.defineProperty(Error.prototype, 'code', { configurable: true, set(v) { log.push(`set ${v}`); } });
  for (const [what, f] of [
    ['fatal utf-8', () => new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xff]))],
    ['fatal utf-16be', () => new TextDecoder('utf-16be', { fatal: true }).decode(new Uint8Array([0xdc, 0x00]))],
    ['utf-8 number', () => new TextDecoder().decode(1)],
    ['utf-16le number', () => new TextDecoder('utf-16le').decode(1)],
    ['utf-8 stream number', () => new TextDecoder().decode(1, { stream: true })],
    ['label', () => new TextDecoder('nope')],
    ['options', () => new TextDecoder('utf-8', 1)],
    ['this', () => TextDecoder.prototype.decode.call({})],
    ['encodeInto dest', () => new TextEncoder().encodeInto('a', 1)],
  ]) {
    try {
      f();
      log.push(`${what}: no error`);
    } catch (e) {
      log.push(`${what}: ${e.name} own code ${Object.hasOwn(e, 'code') ? e.code : '-'}`);
    }
  }
  delete Error.prototype.code;
  print('code form', log.join(' | '));
}
// A `code` on TypeError.prototype or RangeError.prototype that a set cannot change (read-only,
// or a getter with no setter). node's C++ binding errors set `code` with no throw (v8
// Object::Set): node's error is thrown, with the prototype's `code`. NodeError defines its own
// `code`. Each row puts the prototype back.
for (const [Base, what, desc] of [
  [TypeError, 'read-only', { value: 'RO', writable: false, configurable: true }],
  [TypeError, 'getter only', { get() { return 'GET'; }, configurable: true }],
  [RangeError, 'read-only', { value: 'RO', writable: false, configurable: true }],
  [RangeError, 'getter only', { get() { return 'GET'; }, configurable: true }],
]) {
  for (const [name, f] of [
    ['fatal utf-8', () => new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xff]))],
    ['fatal utf-16le', () => new TextDecoder('utf-16le', { fatal: true }).decode(new Uint8Array([0x00, 0xdc]))],
    ['utf-8 number', () => new TextDecoder().decode(1)],
    ['utf-16le number', () => new TextDecoder('utf-16le').decode(1)],
    ['utf-8 stream number', () => new TextDecoder().decode(1, { stream: true })],
    ['label', () => new TextDecoder('nope')],
  ]) {
    const old = Object.getOwnPropertyDescriptor(Base.prototype, 'code');
    Object.defineProperty(Base.prototype, 'code', desc);
    let line;
    try {
      f();
      line = 'no error';
    } catch (e) {
      line = `${e.name} ${e.code} own ${Object.hasOwn(e, 'code')} | ${e.message}`;
    } finally {
      if (old === undefined) delete Base.prototype.code;
      else Object.defineProperty(Base.prototype, 'code', old);
    }
    print('code', Base.name, what, name, line, Object.hasOwn(Base.prototype, 'code'));
  }
}
// globalThis.TypeError and RangeError replaced while each call runs: node's C++ binding errors
// use the realm's own TypeError (v8 Exception::TypeError) and NodeError its own classes, so no
// error is of the replaced class. Each row puts the globals back.
{
  const OrigTypeError = TypeError;
  const OrigRangeError = RangeError;
  const Fake = function Fake(m) { this.fake = m; };
  const calls = [
    ['fatal utf-8', () => new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xff]))],
    ['fatal utf-16le', () => new TextDecoder('utf-16le', { fatal: true }).decode(new Uint8Array([0x00, 0xdc]))],
    ['utf-8 number', () => new TextDecoder().decode(1)],
    ['utf-16le number', () => new TextDecoder('utf-16le').decode(1)],
    ['utf-8 stream number', () => new TextDecoder().decode(1, { stream: true })],
    ['label', () => new TextDecoder('nope')],
  ];
  for (let i = 0; i < calls.length; i++) {
    globalThis.TypeError = Fake;
    globalThis.RangeError = Fake;
    let line;
    try {
      calls[i][1]();
      line = 'no error';
    } catch (e) {
      line = `TypeError ${e instanceof OrigTypeError} RangeError ${e instanceof OrigRangeError} fake ${e instanceof Fake} ${e.code} own ${Object.hasOwn(e, 'code')} | ${e.message}`;
    } finally {
      globalThis.TypeError = OrigTypeError;
      globalThis.RangeError = OrigRangeError;
    }
    print('global', calls[i][0], line, globalThis.TypeError === OrigTypeError && globalThis.RangeError === OrigRangeError);
  }
}
// Array.prototype[Symbol.iterator] or the array iterator's next replaced while a NodeError is
// made: node gives the arguments to its message with ReflectApply (no array iterator), so the
// text stays. Each row puts the prototype back.
{
  const arrayIterator = Array.prototype[Symbol.iterator];
  const iteratorProto = Object.getPrototypeOf([][Symbol.iterator]());
  const next = iteratorProto.next;
  let count = 0;
  const fakeNext = function () { count++; return { value: `N${count}`, done: count > 3 }; };
  const fakeIterator = function () { return { next: fakeNext }; };
  const calls = [
    ['label', () => new TextDecoder('nope')],
    ['this', () => TextDecoder.prototype.decode.call({})],
  ];
  for (let m = 0; m < 2; m++) {
    for (let i = 0; i < calls.length; i++) {
      count = 0;
      if (m === 0) Array.prototype[Symbol.iterator] = fakeIterator;
      else iteratorProto.next = fakeNext;
      let line;
      try {
        calls[i][1]();
        line = 'no error';
      } catch (e) {
        line = `${e.name} ${e.code} | ${e.message}`;
      } finally {
        Array.prototype[Symbol.iterator] = arrayIterator;
        iteratorProto.next = next;
      }
      print('iterator', m === 0 ? 'Symbol.iterator' : 'next', calls[i][0], line, count);
    }
  }
}
