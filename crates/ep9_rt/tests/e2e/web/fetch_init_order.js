// stress-every: 3
// The order in which the constructors read an init and convert its members, and what they do when code
// of the program changes the init, or a Headers, while they read it.
const show = (v) => (v && typeof v === 'object' ? Object.prototype.toString.call(v) : JSON.stringify(v));
const t = (name, f) => {
  try { print(name, 'ok', show(f())); } catch (e) { print(name, e.name, '|', e.message, '|', e.code); }
};
// A Proxy that prints its traps, and a value that prints its conversions.
const traps = (name, o) => {
  const handler = {};
  for (const trap of ['get', 'has', 'ownKeys', 'getOwnPropertyDescriptor', 'getPrototypeOf']) {
    handler[trap] = (o, key, receiver) => {
      print(' ', trap, name, typeof key === 'object' || key === undefined ? '' : key);
      return trap === 'get' ? Reflect.get(o, key, receiver) : Reflect[trap](o, key);
    };
  }
  return new Proxy(o, handler);
};
const conv = (name, v) => ({
  toString() { print('  toString', name); return v; },
  valueOf() { print('  valueOf', name); return v; },
});
const H = (h) => JSON.stringify([...h]);

t('Response, a symbol key', () => new Response(conv('body', 'b'), traps('init', {
  status: conv('status', 201),
  statusText: conv('text', 'T'),
  headers: traps('headers', { a: conv('a', '1'), [Symbol.toStringTag]: 'q' }),
})));
t('Response', () => {
  const init = { statusText: conv('text', 'T'), headers: traps('headers', { b: conv('b', '1'), A: conv('a', '2') }), status: conv('status', 201) };
  const r = new Response(conv('body', 'b'), traps('init', init));
  return `${H(r.headers)} ${r.status} ${r.statusText}`;
});
const options = ['method', 'url', 'cache', 'credentials', 'integrity', 'keepalive', 'mode', 'redirect', 'referrer', 'referrerPolicy', 'duplex', 'destination'];
t('Request', () => {
  const r = new Request(conv('url', 'http://a/'), traps('init', {
    method: conv('method', 'post'), body: conv('body', 'B'), cache: conv('cache', 'reload'), credentials: 'omit',
    duplex: 'half', headers: traps('headers', { x: '1' }), integrity: conv('integrity', 'I'),
    keepalive: conv('keepalive', 'K'), mode: 'same-origin', priority: conv('priority', 'high'), redirect: 'error',
    referrer: conv('referrer', 'http://r/'), referrerPolicy: 'origin', signal: null, window: null,
  }));
  return `${options.map((k) => r[k])} ${H(r.headers)}`;
});
t('Request, no member', () => { const r = new Request('http://a/', traps('init', {})); return `${options.map((k) => r[k])}`; });
t('a record', () => {
  const o = { a: '1', [Symbol.for('x')]: 1 };
  Object.defineProperty(o, 'h', { value: 1, enumerable: false, configurable: true });
  return H(new Headers(traps('record', o)));
});
t('a record, its descriptor', () => H(new Headers(new Proxy({ a: '1', b: '2' }, {
  getOwnPropertyDescriptor: (o, k) => ({ ...Reflect.getOwnPropertyDescriptor(o, k), enumerable: k !== 'a' }),
}))));

// Code of the program changes the init.
t('status changes the rest', () => {
  const init = { status: { valueOf() { init.statusText = 'later'; delete init.headers; return 202; } }, statusText: 'before' };
  const r = new Response(null, init);
  return r.status + r.statusText;
});
t('a header value changes the rest', () => {
  const init = { headers: { a: { toString() { init.status = 207; init.statusText = 'X'; return '1'; } } }, status: 200, statusText: 'before' };
  const r = new Response(null, init);
  return r.status + r.statusText + H(r.headers);
});
t('the body changes the rest', () => {
  const init = { body: { toString() { init.method = 'PUT'; init.headers = { z: '9' }; return 'B'; } }, method: 'POST', headers: { a: '1' } };
  const r = new Request('http://a/', init);
  return r.method + H(r.headers);
});
t('a getter changes the headers', () => {
  const h = new Headers({ a: '1' });
  const r = new Response(null, { headers: h, get status() { h.append('b', '2'); return 200; } });
  return H(r.headers) + H(h);
});
t('a getter deletes a member', () => {
  const init = { get headers() { delete init.status; return { q: '1' }; }, status: 300 };
  return new Response(null, init).status;
});
t('a value changes its record', () => {
  const o = { a: { toString() { delete o.b; o.c = '3'; return '1'; } }, b: '2' };
  return H(new Headers(o));
});
t('a value changes its pairs', () => {
  const list = [['a', { toString() { list.push(['z', '9']); list[1][1] = 'new'; return '1'; } }], ['b', '2']];
  return H(new Headers(list));
});
t('a value empties its pairs', () => {
  const list = [['a', { toString() { list.length = 1; return '1'; } }], ['b', '2']];
  return H(new Headers(list));
});

// Inits of other forms.
t('inherited', () => { const r = new Response(null, Object.create({ status: 206 }, { statusText: { value: 'z', enumerable: false } })); return r.status + r.statusText; });
t('null prototype', () => new Response(null, { __proto__: null, status: 206 }).status);
t('class', () => { class Init { statusText = 'q'; get status() { return 206; } } const r = new Response(null, new Init()); return r.status + r.statusText; });
t('private name', () => { class Init { #s = 1; status = 206; get statusText() { return `p${this.#s}`; } } const r = new Response(null, new Init()); return r.status + r.statusText; });
t('function', () => { const f = () => {}; f.status = 207; return new Response(null, f).status; });
t('array', () => { const f = []; f.status = 208; return new Response(null, f).status; });
t('Response', () => { const r = new Response(null, new Response('a', { status: 201, statusText: 's', headers: { b: '1' } })); return r.status + r.statusText + H(r.headers); });
t('Response with a member', () => { const a = new Response('q', { status: 201 }); Object.defineProperty(a, 'status', { value: 299 }); return new Response(null, a).status; });
t('Request', () => { const r = new Request('http://b/', new Request('http://a/', { method: 'PUT', headers: { x: '1' } })); return r.url + r.method + H(r.headers); });
