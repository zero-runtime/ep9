// stress-every: 41
// The classes URL, URLSearchParams and URLPattern as a program sees them: members, their attributes, names
// and lengths, wrong receivers, a call without new, the errors. (They are host classes: `url/class.rs`,
// `url_params/class.rs`, `url_pattern/class.rs`.)
'use strict';
const { inspect } = require('node:util');

const isConstructor = (f) => {
  try {
    Reflect.construct(Object, [], f);
    return 'constructor';
  } catch {
    return 'no constructor';
  }
};
// (ep9 has no Blob, so no URL.createObjectURL; a function of an engine's C++ API has `arguments` and `caller`)
const missing = ['createObjectURL', 'revokeObjectURL', 'arguments', 'caller'];
const keysOf = (o) => Reflect.ownKeys(o).filter((k) => !missing.includes(k));
const attrs = (d) => `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
const about = (f) => (f ? `${f.name || "''"}/${f.length} ${isConstructor(f)} [${keysOf(f).map(String).join()}]` : f);
const table = (o) => {
  for (const key of keysOf(o)) {
    const d = Object.getOwnPropertyDescriptor(o, key);
    const kind = 'value' in d ? (typeof d.value === 'function' ? about(d.value) : typeof d.value === 'object' ? 'object' : d.value) : `get ${about(d.get)} set ${about(d.set)}`;
    print(' ', String(key), attrs(d), kind);
  }
};
const errorText = (e) => {
  const own = Reflect.ownKeys(e).filter((k) => k !== 'stack').map((k) => `${String(k)}:${attrs(Object.getOwnPropertyDescriptor(e, k))}`).join();
  return `${e.name} ${e.code} ${e.message} | ${own} | ${String(e.stack).split('\n')[0] === String(e)} ${e.constructor === TypeError}`;
};
const attempt = (what, f) => {
  try {
    const v = f();
    print(what, typeof v === 'string' ? JSON.stringify(v) : inspect(v));
  } catch (e) {
    print(what, errorText(e));
  }
};

const Iterator = Object.getPrototypeOf(new URLSearchParams().keys());
for (const C of [URL, URLSearchParams, URLPattern]) {
  print(about(C), attrs(Object.getOwnPropertyDescriptor(globalThis, C.name)), Object.getPrototypeOf(C) === Function.prototype, Object.getPrototypeOf(C.prototype) === Object.prototype);
  table(C);
  print(' prototype');
  table(C.prototype);
  attempt('call', () => C('http://a/'));
}
print('iterator', Object.getPrototypeOf(Iterator) === Object.getPrototypeOf(Object.getPrototypeOf([].values())));
table(Iterator);
print(URLSearchParams.prototype.entries === URLSearchParams.prototype[Symbol.iterator]);

// Receivers. (The text of a URL member on null and undefined names the private name in ep9.)
const url = new URL('http://u:p@h:81/p?q=1#f');
const params = new URLSearchParams('a=1');
const pattern = new URLPattern({ pathname: '/:x' });
const members = (o) => keysOf(o).filter((k) => k !== 'constructor' && k !== Symbol.toStringTag);
for (const [what, o] of [['{}', {}], ['1', 1], ['url', url], ['params', params], ['pattern', pattern], ['iterator', params.keys()], ['proxy', new Proxy(url, {})], ['heir', Object.create(params)]]) {
  for (const [C, P] of [['URL', URL.prototype], ['URLSearchParams', URLSearchParams.prototype], ['iterator', Iterator], ['URLPattern', URLPattern.prototype]]) {
    const texts = new Set();
    for (const key of members(P)) {
      const d = Object.getOwnPropertyDescriptor(P, key);
      for (const f of [d.value, d.get, d.set]) {
        if (!f) continue;
        // (inspect of a URL takes each object)
        if (P === URL.prototype && typeof key === 'symbol') continue;
        try {
          f.call(o, 'http://z/', 'b');
          texts.add(`ok ${String(key)}`);
        } catch (e) {
          texts.add(errorText(e));
        }
      }
    }
    for (const text of texts) print(what, C, text);
  }
}
for (const o of [null, undefined]) attempt(`${o} get`, () => URLSearchParams.prototype.get.call(o, 'a'));

// The errors of the arguments, with `input` and `base`.
const both = (f) => {
  try {
    return f();
  } catch (e) {
    return `${errorText(e)} | ${inspect(e.input)} ${inspect(e.base)}`;
  }
};
for (const [input, base] of [['x'], ['x', 'y'], ['/r', undefined], ['\ud800', 'b\udc00'], [5], [null, null], ['http://a b/'], ['', 'mailto:x']]) print(both(() => new URL(input, base)));
for (const f of [() => new URL(), () => URL.parse(), () => URL.canParse(), () => new URL(Symbol('s')), () => new URL('a:b', Symbol('s')), () => URL.parse('x'), () => URL.canParse('x', 'y')]) attempt('url', f);
print(both(() => { new URL('a:b').href = '\ud800 x'; }));
for (const key of ['append', 'delete', 'get', 'getAll', 'has', 'set', 'forEach']) {
  attempt(`${key}()`, () => new URLSearchParams('a=1')[key]());
  attempt(`${key}('a')`, () => new URLSearchParams('a=1')[key]('a'));
  attempt(`${key}(symbol)`, () => new URLSearchParams('a=1')[key](Symbol('s'), 'x'));
  attempt(`${key}(object)`, () => {
    const seen = [];
    const o = (name) => ({ toString() { seen.push(name); return name; } });
    const p = new URLSearchParams('a=1&b=2&a=3&a=v');
    const r = p[key](key === 'forEach' ? () => seen.push('call') : o('a'), o('v'));
    return [r, String(p), seen.join()];
  });
}
for (const init of [[['a']], [1], ['ab'], [null], [['a', 'b', 'c']], { [Symbol.iterator]: 1 }, { a: Symbol('s') }, [[Symbol('s'), 1]], Symbol('s'), [new Set(['a'])]]) attempt('params of', () => new URLSearchParams(init));
for (const args of [[1], ['/a', 1], [{ pathname: '/(' }], ['/a'], [{ pathname: 5 }], ['/a', 'zz'], [Symbol('s')], [{}, 1], ['/a', 'http://h/', 1]]) attempt('pattern of', () => new URLPattern(...args));
attempt('pattern test', () => pattern.test(1));
attempt('pattern exec', () => pattern.exec({ pathname: '/a' }, 'http://h/'));
