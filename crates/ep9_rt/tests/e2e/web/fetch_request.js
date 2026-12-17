// Request (R40 W2-1): the url and method rules, the defaults, the RequestInit read order, the
// enum options, the errors (undici's texts, node v24.22.1), new Request(request), clone.
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
function run(label, f) {
  try {
    print(label, 'gives', show(f()));
  } catch (e) {
    print(label, err(e));
  }
}
const fields = ['method', 'url', 'destination', 'referrer', 'referrerPolicy', 'mode', 'credentials', 'cache', 'redirect', 'integrity', 'keepalive', 'isReloadNavigation', 'isHistoryNavigation', 'duplex', 'bodyUsed'];
const info = (q) => fields.map((f) => show(q[f])).join(' ') + ' ' + (q.body === null) + ' ' + show([...q.headers]);
print('defaults', info(new Request('http://a.example/x?y#z')));
// URLs.
for (const u of ['http://a/', 'HTTP://A.EXAMPLE:80/p/../q', 'https://a/%7e?q=é#c', 'data:,x', 'file:///tmp/x', 'about:blank', 'http://a/\ud800', 'blob:http://a/x']) {
  run(`url ${show(u)}`, () => new Request(u).url);
}
for (const u of ['/x', '', 'http://', 'http://a b/', 'http://u:p@a/', 'http://u@a/', 'http://:p@a/']) {
  run(`url ${show(u)}`, () => new Request(u).url);
}
run('url object', () => new Request({ toString() { return 'http://o/'; } }).url);
run('url URL', () => new Request(new URL('http://b/u')).url);
try {
  new Request(Symbol('u'));
} catch (e) {
  // The text is the engine's (V8's in node): the name only.
  print('url symbol', e.name);
}
run('no argument', () => new Request());
// Methods: the 6 normal names in any case become upper case; others are kept; 3 are refused.
for (const m of ['get', 'post', 'Delete', 'hEaD', 'options', 'put', 'PATCH', 'custom', 'Custom', 'M-SEARCH', 'connect', 'TRACE', 'track', 'bad method', '', 'GÉT', 'a\nb']) {
  run(`method ${show(m)}`, () => new Request('http://a/', { method: m }).method);
}
run('method object', () => new Request('http://a/', { method: { toString() { return 'put'; } } }).method);
run('method wide', () => new Request('http://a/', { method: 'GĀT' }));
run('method symbol', () => new Request('http://a/', { method: Symbol('m') }));
// The init read order: the keys sorted (body ... window), each read once.
const reads = [];
const init = {};
const values = { method: 'POST', body: 'b', headers: { 'X-H': '1' }, mode: 'same-origin', credentials: 'include', cache: 'no-store', redirect: 'manual', referrer: '', referrerPolicy: 'origin', integrity: 'sha256-x', keepalive: true, signal: undefined, window: undefined, duplex: 'half', priority: 'high', dispatcher: undefined };
for (const k of [...Object.keys(values), 'other']) {
  Object.defineProperty(init, k, { get() { reads.push(k); return values[k]; } });
}
const q = new Request('http://a/', init);
print('read order', show(reads));
print('init values', info(q));
// Enums.
for (const [k, v] of [['mode', 'bad'], ['mode', 'navigate'], ['credentials', 'x'], ['cache', 'x'], ['redirect', 'x'], ['referrerPolicy', 'x'], ['duplex', 'full'], ['priority', 'x']]) {
  run(`${k} ${v}`, () => new Request('http://a/', { [k]: v })[k]);
}
for (const v of ['same-origin', 'no-cors', 'cors']) run(`mode ${v}`, () => new Request('http://a/', { mode: v }).mode);
run('no-cors POST', () => new Request('http://a/', { mode: 'no-cors', method: 'POST' }).method);
run('no-cors PUT', () => new Request('http://a/', { mode: 'no-cors', method: 'PUT' }));
run('only-if-cached', () => new Request('http://a/', { cache: 'only-if-cached' }));
run('only-if-cached same-origin', () => new Request('http://a/', { cache: 'only-if-cached', mode: 'same-origin' }).cache);
run('referrer url', () => new Request('http://a/', { referrer: 'http://r.example/p' }).referrer);
run('referrer about:client', () => new Request('http://a/', { referrer: 'about:client' }).referrer);
run('referrer bad', () => new Request('http://a/', { referrer: '/rel' }));
run('referrer empty', () => new Request('http://a/', { referrer: '' }).referrer);
run('integrity', () => new Request('http://a/', { integrity: 5 }).integrity);
run('keepalive', () => new Request('http://a/', { keepalive: 'yes' }).keepalive);
run('window null', () => new Request('http://a/', { window: null }).url);
run('window', () => new Request('http://a/', { window: {} }));
run('window and bad url', () => new Request('/x', { window: {} }));
run('mode symbol', () => new Request('http://a/', { mode: Symbol('m') }));
run('init not an object', () => new Request('http://a/', 5));
run('init null', () => new Request('http://a/', null).method);
// The order of the checks: the url, window, referrer, mode, cache, method, then the body.
run('bad url and method', () => new Request('/x', { method: 'bad method' }));
run('navigate and method', () => new Request('http://a/', { mode: 'navigate', method: 'bad method' }));
run('method and GET body', () => new Request('http://a/', { method: 'bad method', body: 'x' }));
run('GET body', () => new Request('http://a/', { body: 'x' }));
run('HEAD body', () => new Request('http://a/', { method: 'head', body: '' }));
run('GET null body', () => new Request('http://a/', { body: null }).method);
run('headers bad name', () => new Request('http://a/', { headers: { 'a b': '1' } }));
run('headers not iterable', () => new Request('http://a/', { headers: [5] }));
// new Request(request): the fields come along; the init replaces them.
const base = new Request('http://a/b', { method: 'PUT', headers: { 'X-A': '1' }, mode: 'same-origin', credentials: 'omit', cache: 'reload', redirect: 'error', referrer: '', referrerPolicy: 'no-referrer', integrity: 'i', keepalive: true });
print('copy', info(new Request(base)));
print('copy with init', info(new Request(base, { method: 'post', headers: { 'X-B': '2' }, mode: 'cors', referrerPolicy: 'origin' })));
print('copy headers apart', new Request(base).headers === base.headers);
// clone.
const c = new Request('http://a/c', { method: 'POST', body: 'cb', headers: { a: '1' } });
const c2 = c.clone();
print('clone', info(c2), c2.headers === c.headers);
// The headers object and the toString tag.
const hq = new Request('http://a/');
print('headers', hq.headers === hq.headers, Object.prototype.toString.call(hq.headers), Object.prototype.toString.call(hq));
hq.headers.set('x', 'y');
print('headers change', show([...hq.headers]));
class Q2 extends Request {
  extra() { return this.url; }
}
print('subclass', new Q2('http://s/').extra(), new Q2('http://s/') instanceof Request);
try {
  Request('http://a/');
} catch (e) {
  print('call', e.name);
}
