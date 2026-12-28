// stress-every: 17
// The reads that a program can see in the steps of URL, URLSearchParams, TextDecoder and node:url: a pathname
// that is no string, a list with a hole, a getter of the class as a plain value, `new` of a function, a flag
// that the program wrote, and structuredClone after a change of the record of the runtime.
'use strict';
const url = require('node:url');
const { inspect } = require('node:util');

const attempt = (what, f) => {
  try {
    const v = f();
    print(what, typeof v === 'string' ? JSON.stringify(v) : inspect(v, { breakLength: Infinity }));
  } catch (e) {
    print(what, e.name, e.code, e.message);
  }
};
const patched = (o, key, d, f) => {
  const old = Object.getOwnPropertyDescriptor(o, key);
  Object.defineProperty(o, key, { configurable: true, ...d });
  try {
    return f();
  } finally {
    if (old) Object.defineProperty(o, key, old);
    else delete o[key];
  }
};

// A pathname that is no string: node reads its length and its items, then its text.
for (const windows of [false, true]) {
  for (const [items, text] of [['/a', '/c:/x'], ['%2f', '%2F'], ['%2f', '/c:/abc'], ['%5c', '%5C'], ['', '/c:/%41'], ['%2x', '/c:/%4z'], ['%%2f', '%%2f']]) {
    const seen = [];
    const pathname = new Proxy({ length: items.length, ...items, toString() { return text; } }, { get(t, k) { seen.push(String(k)); return t[k]; } });
    attempt(`${windows} ${items} ${text}`, () => { const r = url.fileURLToPath({ href: 'x', protocol: 'file:', hostname: '', pathname }, { windows }); return r === pathname ? 'the object' : r; });
    print(seen.join(' '));
  }
}
attempt('array', () => url.fileURLToPath({ href: 1, protocol: 'file:', hostname: '', pathname: ['%', '2', 'f'] }, { windows: false }));
attempt('bigint length', () => url.fileURLToPath({ href: 1, protocol: 'file:', hostname: '', pathname: { length: 1n, get 0() { throw new Error('item 0'); } } }, { windows: false }));
attempt('undefined', () => url.fileURLToPath({ href: 1, protocol: 'file:', hostname: '' }, { windows: false }));

// An iterator over a list with a hole at 3 (a setter took that write): both items are read for each kind, and a
// throw does not move it.
for (const kind of ['entries', 'keys', 'values']) {
  const s = new URLSearchParams('a=1');
  patched(Array.prototype, 3, { get() {}, set() {} }, () => s.append('b', 2));
  const seen = [];
  const step = s[kind]();
  patched(Array.prototype, 3, { get() { if (!seen.includes('throw')) { seen.push('throw'); throw new Error('first'); } seen.push('hole'); return 'hole'; }, set(v) { Object.defineProperty(this, 3, { value: v, writable: true, enumerable: true, configurable: true }); } }, () => {
    for (let i = 0; i < 4; i++) try { const r = step.next(); seen.push(`${r.value} ${r.done}`); } catch (e) { seen.push(e.message); }
  });
  print(kind, seen.join(', '));
}

// The function of a getter as a plain value of the prototype.
const getter = (key) => Object.getOwnPropertyDescriptor(URL.prototype, key).get;
attempt('href', () => patched(URL.prototype, 'href', { value: getter('href') }, () => typeof URL.parse('no url')));
attempt('host', () => patched(URL.prototype, 'host', { value: getter('host') }, () => /^http:\/\/.*host\(\)/.test(new URL('http://h/').origin)));

// `new` of a function of node:url: the prototype is read before each step.
for (const name of ['domainToASCII', 'domainToUnicode', 'fileURLToPath', 'pathToFileURL', 'urlToHttpOptions']) {
  for (const arg of ['file:///a', new URL('file:///a'), undefined, { toString() { seen.push('text'); return 'x'; } }]) {
    var seen = [];
    const target = new Proxy(function() {}, { get(t, k) { seen.push(String(k)); return t[k]; } });
    attempt(`new ${name}`, () => { const v = Reflect.construct(url[name], [arg, { windows: false }], target); return [v instanceof target, v instanceof URL]; });
    attempt('proto throws', () => Reflect.construct(url[name], [arg, { windows: false }], new Proxy(function() {}, { get() { throw new Error('proto'); } })));
    print(seen.join(' '));
  }
}

// The flags of a decoder that the program wrote.
const flags = Object.getOwnPropertySymbols(new TextDecoder()).find((s) => s.description === 'flags');
for (const v of ['2', -1, 2 ** 32 + 2, 2 ** 32 + 4, null, { valueOf() { return 6; } }, { valueOf() { throw new Error('flags'); } }, NaN, 2n, Symbol('s')]) {
  const d = new TextDecoder();
  d[flags] = v;
  attempt('flags', () => [d.fatal, d.ignoreBOM]);
}

// structuredClone of an object with a private field.
class Private { #a = 1; b = 2; get a() { return this.#a; } }
attempt('clone', () => structuredClone(new Private()));
const record = globalThis[Symbol.for('ep9.rt')]?.mods['ep9:url'] ?? {};
for (const key of ['URL', 'URLPattern']) {
  patched(record, key, { value: 1 }, () => attempt(`clone without ${key}`, () => [structuredClone(new Private())]));
  patched(record, key, { value: 1 }, () => { for (const o of [new URL('a:b'), new URLSearchParams(), new URLPattern()]) attempt(`clone of ${o[Symbol.toStringTag]}`, () => structuredClone(o)); });
}

// The same from the code of another realm: the function that clones is the one of this realm.
const box = { structuredClone, list: [new Private(), new URL('a:b'), new URLSearchParams(), new URLPattern()] };
for (const i of [0, 1, 2, 3]) attempt(`context ${i}`, () => require('node:vm').runInNewContext(`structuredClone(list[${i}])`, box));
attempt('class of a context', () => require('node:vm').runInNewContext('structuredClone(new class { #a = 1; b = 3 })', box));

// util.inspect below the depth, with no `stylize`.
for (const o of [new URLSearchParams('a=1'), new URLSearchParams('a=1').keys()]) {
  for (const ctx of [{}, { stylize: 1 }, { stylize: (a, b) => a + b }, undefined]) attempt('stylize', () => o[inspect.custom](-1, ctx));
}
