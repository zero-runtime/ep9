// The fast paths of the header text (HONO L1): Headers.set with 2 strings, a record as the init,
// a Headers as the init. Each case is next to one that must take the slow steps. The .out is node
// v24.22.1's output. A thrown value prints its name; undici's own texts are in
// fetch_headers_checks.js and fetch_headers_errors.js.
const show = (r) => (typeof r === 'string' ? r : JSON.stringify(r));
const t = (name, f) => {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `throws ${e.name}${e.code === undefined ? '' : ` ${e.code}`}`;
  }
  print(`${name}: ${show(r)}`);
};
const all = (h) => [...h];
const H = (x) => new Headers(x);
const L = () => H([['a', '1'], ['b', '2'], ['c', '3']]);
const set = (h, n, v) => { h.set(n, v); return all(h); };

// ---- set ----
t('set gives undefined', () => [H().set('a', '1') === undefined, H({ a: '1' }).set('a', '2') === undefined]);
t('set upper case', () => set(H(), 'X-Request-ID', 'v'));
t('set upper case of a name in the list', () => set(L(), 'B', '9'));
t('set trims', () => set(H(), 'a', '\t \r\n v w \r\n \t'));
t('set only spaces', () => set(H({ a: '1' }), 'a', ' \t\r\n '));
t('set empty', () => set(H({ a: '1' }), 'a', ''));
t('set empty, new name', () => set(H(), 'a', ''));
t('set latin1', () => set(H(), 'a', ' \xe9\xff\x80 '));
t('set latin1 name', () => set(H(), '\xe9', 'x'));
t('set control chars', () => set(H(), 'a', 'x\x01\x7f\ty'));
t('set at the start', () => set(L(), 'a', '9'));
t('set in the middle', () => set(L(), 'b', '9'));
t('set at the end', () => set(L(), 'c', '9'));
t('set a new name', () => set(L(), 'aa', '9'));
t('set a name that is a part of another', () => set(H({ 'x-ab': '1', 'x-a': '2' }), 'x-a', '9'));
t('set a value that is a name', () => set(H([['a', 'b'], ['c', 'a']]), 'b', '9'));
t('set keeps the place', () => { const h = H([['z', '1'], ['y', '2']]); h.set('z', '3'); h.append('y', '4'); return [h.get('z'), h.get('y')]; });
t('set with the name 2 times', () => set(H([['a', '1'], ['b', '2'], ['a', '3']]), 'A', '9'));
t('set with the name 3 times', () => set(H([['a', '1'], ['a', '2'], ['b', '3'], ['a', '4'], ['c', '5']]), 'a', '9'));
t('set with the name 3 times, then again', () => { const h = H([['a', '1'], ['a', '2'], ['a', '3'], ['c', '5']]); h.set('a', '8'); h.append('c', '6'); return set(h, 'a', '9'); });
t('set-cookie 2 times', () => { const h = H([['set-cookie', '1'], ['set-cookie', '2'], ['b', '3']]); h.set('Set-Cookie', '9'); return [h.getSetCookie(), all(h)]; });
t('set cookie', () => { const h = H([['cookie', 'a=1']]); h.set('Cookie', 'b=2'); h.append('cookie', 'c=3'); return all(h); });
// The text of a string in other forms: a join, a slice, a wide string with no wide unit left.
const long = 'abcdefghijklmnopqrstuvwxyz';
t('set joined strings', () => { const n = `X-${long}`; const h = set(H(), n + '-1', long + long + ' '); return h; });
t('set a joined name in the list', () => { const h = H({ [`x-${long}-1`]: '1' }); const n = 'x-' + long; return set(h, n + '-' + 1, 'v-' + long + '-' + 2); });
t('set a slice', () => set(H(), `--${long}`.slice(4), ` ${long} `.slice(1, 25)));
t('set a slice of a wide string', () => set(H({ ab: '1' }), '\u0100ab'.slice(1), '\u0100v w'.slice(1)));
t('set a slice of a wide string, not normal', () => set(H({ ab: '1' }), '\u0100Ab'.slice(1), '\u0100 \xe9 '.slice(1)));
t('set a long slice of a wide string', () => set(H(), `\u0100${long}`.slice(1), `\u0100${long}${long}`.slice(1)));
t('set a wide join', () => set(H(), 'a', long + '\u0100'));
// Not 2 strings.
t('set 0 args', () => H().set());
t('set 1 arg', () => H().set('a'));
t('set 1 arg, bad name', () => H().set('a b'));
t('set 3 args', () => { const h = H(); h.set('a', '1', '2'); return all(h); });
t('set an undefined value', () => set(H(), 'a', undefined));
t('set numbers', () => set(H({ 5: 'x' }), 5, 6));
t('set a string and a number', () => set(H(), 'A', -0.5));
t('set a number and a string', () => set(H(), 7, ' s '));
t('set null and true', () => set(H(), null, true));
t('set a String object', () => set(H(), new String('Ab'), new String(' v ')));
t('set an array', () => set(H(), ['Ab'], [1, 2]));
t('set a symbol name', () => H().set(Symbol('s'), 'v'));
t('set a symbol value', () => H().set('a', Symbol('s')));
// The order of the conversions and the checks; a set that throws changes nothing.
const order = (nameText, valueText) => {
  const l = [];
  const h = L();
  try {
    h.set({ toString() { l.push('name'); return nameText; } }, { toString() { l.push('value'); return valueText; } });
  } catch (e) {
    l.push(e.message);
  }
  return [l, all(h)];
};
t('set order, good', () => order('B', ' v '));
t('set order, bad name', () => order('a b', 'v'));
t('set order, bad value', () => order('a', 'x\ny'));
t('set order, both bad', () => order('a b', 'x\ny'));
t('set order, wide name', () => order('a\u0100', 'x\ny'));
t('set order, wide value', () => order('a b', 'x\u0100'));
t('set an object name and a bad string value', () => {
  const l = [];
  const h = L();
  try { h.set({ toString() { l.push('name'); return 'a'; } }, 'x\0y'); } catch (e) { l.push(e.message); }
  try { h.set({ toString() { l.push('name'); return 'a b'; } }, 'x\0y'); } catch (e) { l.push(e.message); }
  try { h.set('a b', { toString() { l.push('value'); return 'x'; } }); } catch (e) { l.push(e.message); }
  try { h.set('a\u0100', { toString() { l.push('value'); return 'x'; } }); } catch (e) { l.push(e.message); }
  return [l, all(h)];
});
t('set a name that changes the list', () => { const h = L(); h.set({ toString() { h.delete('b'); h.append('d', '4'); return 'b'; } }, 'v'); return all(h); });
for (const [n, v] of [['a b', 'x'], ['', 'x'], ['a', 'x\ry'], ['a', ' x\ny '], ['a', 'x\0'], ['b\u0100', 'x'], ['b', '\u0100'], ['a b', '\u0100'], ['a\u0100', 'x\ny']]) {
  t(`set ${JSON.stringify([n, v])} changes nothing`, () => {
    const h = L();
    let m = 'no throw';
    try { h.set(n, v); } catch (e) { m = e.message; }
    return [m, all(h)];
  });
}
// A wrong receiver is found first.
const setOf = Headers.prototype.set;
t('set of an object', () => setOf.call({}, 'a', 'b'));
t('set of an object, bad strings', () => setOf.call({ list: [] }, 'a b', 'x\ny'));
t('set of undefined', () => setOf.call(undefined, 'a', 'b'));
t('set of a Response', () => setOf.call(new Response('x'), 'a', 'b'));
t('set through call', () => { const h = H(); setOf.call(h, 'A', ' b '); return all(h); });
class Sub extends Headers { get extra() { return this.get('x-extra'); } }
t('set on a subclass', () => { const h = new Sub({ a: '1' }); h.set('X-Extra', ' e '); return [h.extra, all(h)]; });
// A set during an iteration: the next step sees the new list.
const steps = (f) => { const h = H({ b: '2', d: '4' }); const o = []; for (const [k, v] of h) { o.push(k + v); if (o.length < 6) f(h, k); } return o; };
t('iterate, set the same name', () => steps((h, k) => h.set(k, 'n')));
t('iterate, set the next name', () => steps((h) => h.set('d', 'n')));
t('iterate, set a name after', () => steps((h) => h.set('c', 'n')));
t('iterate, set a name before', () => steps((h) => h.set('a', 'n')));
t('iterate, a set that throws', () => steps((h) => { try { h.set('c', '\n\0'); } catch { h.set('e', 'n'); } }));
t('iterate, forEach', () => { const h = H({ b: '2', d: '4' }); const o = []; h.forEach((v, k) => { o.push(k + v); if (k === 'b') h.set('D', ' n '); }); return o; });
t('iterate, keys and values', () => { const h = H({ b: '2', d: '4' }); const k = h.keys(); const v = h.values(); const o = [k.next().value, v.next().value]; h.set('c', '3'); return [o, [...k], [...v]]; });
t('set after a read', () => { const h = H({ b: '2' }); const x = all(h); h.set('b', '3'); const y = all(h); h.set('a', '1'); return [x, y, all(h)]; });

// ---- a record ----
const log = (f) => { const l = []; let r; try { r = all(f(l)); } catch (e) { r = `${e.name}: ${e.message}`; } return [l, r]; };
const says = (l, text) => ({ toString() { l.push(`str ${text}`); return text; } });
t('record names and values', () => all(H({ 'X-A': ' 1 ', b: '', 'C-d': '\xe9', e: long + long })));
t('record latin1 name', () => all(H({ a: '1', '\xe9': '2' })));
t('record 2 names that are 1', () => all(H({ 'X-A': '1', 'x-a': '2' })));
t('record of 0', () => all(H({})));
t('record of a function', () => { const f = () => 0; f.a = '1'; return H(Object.assign(f, { b: '2' })).get('b'); });
t('record number values', () => all(H({ a: 1, b: -0, c: 1.5, d: null, e: true, f: [1, 2], 7: 'x' })));
t('record a toString that throws', () => log((l) => H({ a: says(l, '1'), b: { toString() { l.push('b'); throw new RangeError('no'); } }, c: says(l, '3') })));
t('record a getter that throws', () => log((l) => H({ a: says(l, '1'), get b() { l.push('b'); throw new RangeError('no'); }, c: says(l, '3') })));
t('record a symbol after a good pair', () => log((l) => H({ a: says(l, '1'), b: Symbol('v'), c: says(l, '3') })));
t('record a symbol with no text', () => log((l) => H({ a: says(l, '1'), b: Symbol(), c: says(l, '3') })));
t('record a symbol key after a good pair', () => log((l) => H({ [Symbol('k')]: says(l, 'k'), a: says(l, '1') })));
t('record a symbol key and a symbol value', () => log((l) => H({ [Symbol('k')]: 'x', a: Symbol('v') })));
t('record a quote in the key of a symbol value', () => log(() => H({ 'a"b': Symbol('v') })));
t('record a bad name, then a symbol', () => log((l) => H({ 'a b': says(l, '1'), c: Symbol('v') })));
t('record a bad name, then a bad value', () => log((l) => H({ 'a b': says(l, '1'), c: says(l, 'x\ny') })));
t('record a bad value, then a bad name', () => log((l) => H({ c: says(l, 'x\ny'), 'a b': says(l, '1') })));
t('record a wide text of a toString', () => log((l) => H({ a: says(l, 'x\u0100'), b: says(l, '2') })));
t('record a wide key', () => log((l) => H({ a: says(l, '1'), 'b\u0100': says(l, '2'), c: says(l, '3') })));
t('record a wide key is not read', () => log((l) => H({ get '\u0100'() { l.push('read'); return 'x'; } })));
t('record __proto__ with a wide value', () => log(() => H(JSON.parse('{"a":"1","__proto__":"\u0100"}'))));
t('record a getter changes a later value', () => { const o = { get a() { o.b = 'new'; return '1'; }, b: 'old' }; return all(H(o)); });
t('record a toString changes a later value', () => { const o = { a: { toString() { o.b = ' new '; return '1'; } }, b: 'old' }; return all(H(o)); });
t('record a getter adds a key', () => { const o = { get a() { o.c = 'late'; return '1'; }, b: '2' }; return all(H(o)); });
t('record a slice of a wide string', () => all(H({ ['\u0100Ab'.slice(1)]: '\u0100 v '.slice(1) })));

// ---- a Headers as the init ----
const res = (init) => all(new Response('x', init).headers);
t('copy apart, the source changes', () => { const h = L(); const c = H(h); h.set('a', '9'); h.append('b', '9'); h.delete('c'); return [all(h), all(c)]; });
t('copy apart, the copy changes', () => { const h = L(); const c = H(h); c.set('a', '9'); c.append('b', '9'); c.delete('c'); return [all(h), all(c)]; });
t('copy of 0', () => { const h = H(); const c = H(h); c.set('a', '1'); return [all(h), all(c)]; });
t('copy after set', () => { const h = H(); h.set('X-A', ' 1 '); h.set('b', '\xe9'); return all(H(h)); });
t('copy with an empty value', () => { const h = H([['a', '1'], ['b', ''], ['a', '']]); const c = H(h); c.append('a', '2'); return [all(h), all(c), c.get('a')]; });
t('copy with an empty value, then one with none', () => { const c = H(H({ a: '' })); const d = H(L()); c.set('a', '2'); d.set('a', '3'); return [all(c), all(d)]; });
t('copy of a subclass', () => { const h = new Sub({ 'x-extra': '1' }); const c = H(h); h.set('x-extra', '2'); return [all(h), all(c)]; });
t('copy of a Headers with own pairs', () => { const h = L(); h[Symbol.iterator] = () => [['A b', 'x'], ['z', '1']][Symbol.iterator](); return all(H(h)); });
t('copy set-cookie', () => { const h = H([['set-cookie', '1'], ['a', '2'], ['set-cookie', '3']]); const c = H(h); c.append('set-cookie', '4'); return [h.getSetCookie(), c.getSetCookie()]; });
// Code that runs between the copy and the end of the constructor: the getters status and
// statusText of the init come after headers.
const other = H({ o: '1', p: ' 2 ' });
t('status copies another Headers', () => { let c; const r = res({ headers: L(), get status() { c = H(other); return 201; } }); c.set('o', '9'); return [r, all(c), all(other)]; });
t('statusText copies another Headers', () => { let c; const r = res({ headers: L(), get statusText() { c = H(other); return 'ok'; } }); c.set('o', '9'); return [r, all(c), all(other)]; });
t('status copies the same Headers', () => { const h = L(); let c; const r = new Response('x', { headers: h, get status() { c = H(h); return 200; } }); c.set('a', '8'); r.headers.set('a', '9'); return [all(h), all(c), all(r.headers)]; });
t('status makes another Response', () => { let q; const r = res({ headers: L(), get status() { q = res({ headers: other }); return 200; } }); return [r, q]; });
t('status changes the source', () => { const h = L(); const r = res({ headers: h, get status() { h.set('a', '9'); h.append('d', '4'); return 200; } }); return [r, all(h)]; });
t('status copies a list with an empty value', () => { let c; const r = res({ headers: L(), get status() { c = all(H(H({ e: '' }))); return 200; } }); return [r, c]; });
t('status throws', () => res({ headers: L(), get status() { throw new RangeError('no'); } }));
t('a copy after status threw', () => { const c = H(other); c.set('o', '9'); return [all(c), all(other), all(H(other))]; });
t('statusText throws', () => res({ headers: L(), get statusText() { throw new RangeError('no'); } }));
t('a record after statusText threw', () => all(H({ 'X-A': ' 1 ' })));
t('bad pairs after a copy that was dropped', () => { try { res({ headers: L(), get status() { throw 1; } }); } catch { /* the list is dropped */ } return all(H([['a b', '1']])); });
t('a status that is out of range', () => res({ headers: L(), status: 99 }));
t('a copy after a status out of range', () => { const c = H(L()); c.set('a', '9'); return all(c); });
t('a wide statusText', () => res({ headers: L(), statusText: '\u0100' }));
// A Request and a Response as the init; the content type goes to the copy only.
t('Response as the init', () => { const a = new Response('x', { status: 201, statusText: 'Made', headers: { 'X-A': '1' } }); const b = new Response('y', a); b.headers.set('x-a', '2'); return [b.status, b.statusText, all(a.headers), all(b.headers)]; });
t('Response headers as the init', () => { const a = Response.json({}, { headers: { 'X-A': '1' } }); const c = H(a.headers); c.set('x-a', '2'); return [all(a.headers), all(c)]; });
t('Response from a Headers', () => { const h = H({ a: '1' }); const r = new Response('x', { headers: h }); return [all(h), all(r.headers)]; });
t('Response.json from a Headers', () => { const h = H({ a: '1' }); const r = Response.json(1, { headers: h }); r.headers.set('a', '2'); return [all(h), all(r.headers)]; });
t('Request as the init', () => { const a = new Request('http://a.example/', { method: 'PUT', headers: { 'X-A': ' 1 ' } }); const b = new Request('http://b.example/', a); b.headers.set('x-a', '2'); return [b.method, b.url, all(a.headers), all(b.headers)]; });
t('Request from a Headers', () => { const h = H({ a: '1' }); const r = new Request('http://a.example/', { method: 'POST', body: 'x', headers: h }); r.headers.set('a', '2'); return [all(h), all(r.headers)]; });
t('Request, method comes after headers', () => { let c; const r = new Request('http://a.example/', { headers: L(), get method() { c = H(other); return 'put'; } }); c.set('o', '9'); return [r.method, all(r.headers), all(c)]; });
t('Request from a Request', () => { const a = new Request('http://a.example/', { headers: L() }); const b = new Request(a, { headers: a.headers }); const c = new Request(a); b.headers.set('a', '8'); c.headers.set('a', '9'); return [all(a.headers), all(b.headers), all(c.headers)]; });
t('clone', () => { const a = new Response('x', { headers: L() }); const b = a.clone(); b.headers.set('a', '9'); return [a.headers.get('a'), b.headers.get('a')]; });
