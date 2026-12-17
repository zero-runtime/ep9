// The init of a Response (HONO L9): the short ways for status, statusText and the body check, each
// next to the values that must take the full steps. The .out is node v24.22.1's output. `t` prints
// the name of a thrown value only (its text can be the engine's); `m` also prints undici's text.
const show = (r) => (typeof r === 'string' ? r : JSON.stringify(r));
const run = (name, f, text) => {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `throws ${e.name}${text ? ` ${e.message}` : ''}`;
  }
  print(`${name}: ${show(r)}`);
};
const t = (name, f) => run(name, f, false);
const m = (name, f) => run(name, f, true);
const all = (r) => [...r.headers];
const info = (r) => [r.status, r.statusText, r.ok, r.body === null, r.bodyUsed, all(r)];
const R = (init, body = null) => new Response(body, init);
const J = (init) => Response.json(1, init);

// ---- status ----
const statuses = [
  200, 201, 299, 300, 304, 404, 599, 600, 199, 101, 0, -0, 1, 200.9, 200.0001, 599.9, 199.9, '201', ' 202 ', '0xCC', '', 'x',
  65535, 65536, 65736, 65735, 131272, -65336, -65337, 2 ** 31 + 200, 2 ** 32 + 200, -(2 ** 32) + 200, 2 ** 53, 1e300,
  NaN, Infinity, -Infinity, true, false, null, undefined, [203], [1, 2], {},
];
for (const v of statuses) {
  const name = Object.is(v, -0) ? '-0' : typeof v === 'string' ? JSON.stringify(v) : typeof v === 'object' && v !== null ? JSON.stringify(v) : String(v);
  m(`status ${name}`, () => R({ status: v }).status);
}
for (const v of [200, 201.5, 600, 199, 0, 65736, '201', undefined]) m(`status ${JSON.stringify(v)}, json`, () => J({ status: v }).status);
t('status 200n', () => R({ status: 200n }).status);
t('status 100n', () => R({ status: 100n }).status);
t('status of a symbol', () => R({ status: Symbol('s') }));
t('status of a Number object', () => R({ status: new Number(207) }).status);
t('status of an object with valueOf', () => R({ status: { valueOf() { return 206; }, toString() { return '207'; } } }).status);
t('status of an object with toString', () => R({ status: { toString() { return '207'; } } }).status);
t('status of an object with toPrimitive', () => R({ status: { [Symbol.toPrimitive](hint) { return hint === 'number' ? 208 : 209; } } }).status);
t('status valueOf that throws', () => R({ status: { valueOf() { throw new RangeError('no'); } } }));
t('status is a small integer after a read', () => { const r = R({ status: 204 }); return [r.status, 1 / r.status, r.ok, typeof r.status]; });

// ---- statusText ----
const wideSlice = '\u0100OK'.slice(1);
const texts = {
  empty: '', undefined, null: null, number: 5, zero: 0, false: false, 'String object of nothing': new String(''), 'String object': new String('Ok'),
  'an object that gives nothing': { toString() { return ''; } }, 'an empty array': [], 'an array': ['a', 'b'], space: ' ', tab: '\t', plain: 'Not Found',
  latin1: '\xe9\x80\xff', delete: 'a\x7f', 'line feed': '\n', 'line feed at the end': 'ok\n', nul: '\0', wide: '\u0100', 'wide at the end': 'ok\u20ac', 'a slice of a wide string': wideSlice,
  'an empty slice of a wide string': '\u0100'.slice(1), 'a joined string': `${'x'.repeat(20)}${wideSlice}`,
};
for (const k of Object.keys(texts)) {
  m(`statusText ${k}`, () => [R({ statusText: texts[k] }).statusText]);
}
for (const k of ['empty', 'undefined', 'null', 'line feed', 'wide']) m(`statusText ${k}, json`, () => [J({ statusText: texts[k] }).statusText]);
m('statusText symbol', () => R({ statusText: Symbol('s') }));
t('statusText toString that throws', () => R({ statusText: { toString() { throw new RangeError('no'); } } }));
m('no init', () => info(new Response()));
m('undefined init', () => info(R(undefined)));
m('null init', () => info(R(null)));
m('empty init', () => info(R({})));
m('init with no prototype', () => info(R({ __proto__: null, status: 202, statusText: 'A' })));
m('init that inherits', () => info(R(Object.create({ status: 203, statusText: 'P', headers: { a: '1' } }))));
m('function init', () => info(R(Object.assign(() => 0, { status: 205, statusText: 'F' }))));
m('number init', () => R(5));

// ---- the order of the reads, the conversions and the errors ----
// Each key of the init writes its name; a value is an object that writes its conversion.
const order = (init, make = R) => {
  const l = [];
  const o = {};
  for (const k of Object.keys(init)) {
    Object.defineProperty(o, k, { enumerable: true, get() { l.push(`get ${k}`); const v = init[k]; return typeof v === 'function' ? v(l) : v; } });
  }
  try {
    l.push(info(make(o)));
  } catch (e) {
    l.push(`${e.name} ${e.message}`);
  }
  return l;
};
const num = (text, v) => (l) => ({ valueOf() { l.push(`valueOf ${text}`); return v; } });
const str = (text, v) => (l) => ({ toString() { l.push(`toString ${text}`); return v; } });
for (const [make, name] of [[R, 'Response'], [J, 'json'], [(o) => R(o, 'x'), 'Response with a body']]) {
  m(`order ${name}, all strings`, () => order({ statusText: 'T', status: 201, headers: { a: '1' } }, make));
  m(`order ${name}, no text`, () => order({ statusText: '', status: 200, headers: { a: '1' } }, make));
  m(`order ${name}, all undefined`, () => order({ statusText: undefined, status: undefined, headers: undefined }, make));
  m(`order ${name}, objects`, () => order({ statusText: str('text', 'T'), status: num('status', 201), headers: (l) => ({ a: str('a', '1')(l) }) }, make));
  m(`order ${name}, a bad status is converted, the rest is read`, () => order({ statusText: str('text', 'T'), status: num('status', 99), headers: { a: '1' } }, make));
  m(`order ${name}, a bad status, a bad text, a bad header`, () => order({ statusText: str('text', '\n'), status: num('status', 99), headers: { 'a b': '1' } }, make));
  m(`order ${name}, a bad status that is a number, a bad text`, () => order({ statusText: '\n', status: 600, headers: { 'a b': '1' } }, make));
  m(`order ${name}, a bad text, a bad header`, () => order({ statusText: '\n', status: 200, headers: { 'a b': '1' } }, make));
  m(`order ${name}, no text, a bad header`, () => order({ statusText: '', status: 200, headers: { 'a b': '1' } }, make));
  m(`order ${name}, a wide text, a bad status`, () => order({ statusText: '\u0100', status: 99 }, make));
  m(`order ${name}, a wide header value stops the reads`, () => order({ statusText: 'T', status: 200, headers: { a: '\u0100' } }, make));
  m(`order ${name}, headers of null`, () => order({ statusText: 'T', status: 200, headers: null }, make));
  m(`order ${name}, status 204`, () => order({ status: num('status', 204), headers: { a: '1' } }, make));
  m(`order ${name}, status 204, a bad header`, () => order({ status: 204, headers: { 'a b': '1' } }, make));
}
t('a status getter that throws', () => R({ get status() { throw new RangeError('no'); }, get statusText() { print('not read'); return ''; } }));
t('a valueOf that throws', () => R({ status: { valueOf() { throw new RangeError('no'); } }, get statusText() { print('not read'); return ''; } }));
m('valueOf changes the text', () => { const o = { status: { valueOf() { o.statusText = 'new'; return 200; } }, statusText: 'old' }; return R(o).statusText; });
m('a status getter adds the text', () => { const o = { get status() { o.statusText = 'late'; return 200; } }; return R(o).statusText; });
m('each state is its own', () => { const a = R({}); const b = R({ status: 201, statusText: 'B' }); const c = new Response(); return [info(a), info(b), info(c)]; });

// ---- the body check ----
const handle = (text = 'b') => new Response(text).body;
m('a handle', () => info(R(undefined, handle())));
m('a handle, the type is not set', () => info(R({ headers: { a: '1' } }, handle())));
m('the same handle object', () => { const h = handle(); return R(undefined, h).body === h; });
m('a used handle', () => { const h = handle(); h.cancel(); return info(R(undefined, h)); });
m('a locked handle', () => { const a = new Response('b'); const h = a.body; a.text(); return [h.locked, info(R(undefined, h))]; });
m('a used handle and a bad status', () => { const h = handle(); h.cancel(); return info(R({ status: 99 }, h)); });
m('a used handle and a bad header text', () => { const h = handle(); h.cancel(); return info(R({ headers: { a: '\u0100' } }, h)); });
m('a used handle and status 204', () => { const h = handle(); h.cancel(); return info(R({ status: 204 }, h)); });
m('a handle and status 204', () => info(R({ status: 204 }, handle())));
m('a handle of an empty text', () => info(R(undefined, handle(''))));
m('the status getter cancels the handle', () => { const h = handle(); return info(R({ get status() { h.cancel(); return 200; } }, h)); });
m('the statusText getter cancels the handle', () => { const h = handle(); return info(R({ get statusText() { h.cancel(); return 'x'; } }, h)); });
m('the headers getter reads the body', () => { const a = new Response('b'); const h = a.body; return info(R({ get headers() { a.text(); return { a: '1' }; } }, h)); });
m('valueOf of the status reads the body', () => { const a = new Response('b'); const h = a.body; return info(R({ status: { valueOf() { a.text(); return 200; } } }, h)); });
m('the status getter reads the body, then a bad status', () => { const a = new Response('b'); const h = a.body; return info(R({ get status() { a.text(); return 99; } }, h)); });
m('an init getter reads the body of a string', () => { const a = new Response('b'); return [info(R({ get status() { a.text(); return 200; } }, 'b')), a.bodyUsed]; });
m('null', () => info(R(undefined, null)));
m('undefined', () => info(new Response(undefined, { status: 204 })));
m('an empty string', () => info(R(undefined, '')));
m('a string, 204', () => info(R({ status: 204 }, 'x')));
m('an empty string, 204', () => info(R({ status: 204 }, '')));
m('null, 204, 205, 304', () => [204, 205, 304].map((status) => R({ status }).status));
m('a string, 205', () => info(R({ status: 205 }, 'x')));
m('a string, 304', () => info(R({ status: 304 }, 'x')));
m('bytes', () => info(R(undefined, new Uint8Array([104, 105]))));
m('search params', () => info(R(undefined, new URLSearchParams('a=1'))));
m('a body is converted before the init is read', () => {
  const l = [];
  const body = { toString() { l.push('body'); return 'x'; } };
  const r = new Response(body, { get headers() { l.push('headers'); return undefined; }, get status() { l.push('status'); return 200; } });
  return [l, info(r)];
});
m('a body that is a symbol, the init is not read', () => { const l = []; try { new Response(Symbol('b'), { get status() { l.push('status'); return 200; } }); } catch (e) { l.push(e.message); } return l; });
t('a body whose toString throws, the init is not read', () => new Response({ toString() { throw new RangeError('no'); } }, { get status() { print('not read'); return 200; } }));

// ---- a Response as the init ----
const src = () => new Response('b', { status: 418, statusText: 'Tea', headers: { 'X-A': ' 1 ', b: '2' } });
m('a Response as the init', () => info(R(src())));
m('a Response as the init, its body too', () => { const a = src(); return [info(new Response(a.body, a)), info(a)]; });
m('a Response as the init of json', () => info(J(src())));
m('a plain Response as the init', () => info(R(new Response())));
m('a Response with 204 as the init, with a body', () => info(R(new Response(null, { status: 204 }), 'x')));
class Sub extends Response {
  get status() { return 207; }
  get statusText() { return 'Sub'; }
}
m('a subclass as the init, its getters', () => info(R(new Sub('b', { status: 201, headers: { a: '1' } }))));
class Bad extends Response {
  get status() { return 99; }
}
m('a subclass as the init, a bad status', () => info(R(new Bad('b'))));
m('a subclass made from an init', () => { const s = new (class extends Response {})('x', { status: 202, statusText: 'S' }); return info(s); });
m('own getters on the init', () => {
  const a = src();
  const l = [];
  Object.defineProperty(a, 'status', { get() { l.push('status'); return '206'; } });
  Object.defineProperty(a, 'statusText', { get() { l.push('statusText'); return ''; } });
  Object.defineProperty(a, 'headers', { get() { l.push('headers'); return { c: '3' }; } });
  return [info(R(a)), l];
});
m('patched getters of Response.prototype', () => {
  const a = src();
  const l = [];
  const p = Response.prototype;
  const old = ['headers', 'status', 'statusText'].map((k) => [k, Object.getOwnPropertyDescriptor(p, k)]);
  let made;
  try {
    for (const [k, d] of old) Object.defineProperty(p, k, { configurable: true, enumerable: true, get() { l.push(k); return k === 'status' ? 299 : d.get.call(this); } });
    made = R(a);
  } finally {
    for (const [k, d] of old) Object.defineProperty(p, k, d);
  }
  return [info(made), l];
});
m('a Proxy of a Response as the init', () => { const l = []; try { R(new Proxy(src(), { get(o, k) { l.push(String(k)); return Reflect.get(o, k, o); } })); } catch (e) { l.push(e.name); } return l; });
