// Headers and Response checks (HONO L1, header text): set, append and the copies; records; the
// texts and the order of the errors of 2 bad entries; which getter and toString of a record runs
// after a bad entry; a patched Array species. The .out is node v24.22.1's output.
const show = (r) => (typeof r === 'string' ? r : JSON.stringify(r));
const t = (name, f) => {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `${e.name}: ${e.message}`;
  }
  print(`${name}: ${show(r)}`);
};
const all = (h) => [...h];
const H = (x) => new Headers(x);
// set and append.
t('set', () => { const h = H(); h.set('A-b', ' x '); h.set('a-B', 'y'); return all(h); });
t('set place', () => { const h = H({ a: '1', b: '2', c: '3' }); h.set('b', '9'); return all(h); });
t('set dup', () => { const h = H([['a', '1'], ['b', '2'], ['a', '3'], ['c', '4']]); h.set('a', '9'); return all(h); });
t('set num', () => { const h = H(); h.set('n', 5); h.set(6, null); h.set('u', undefined); return all(h); });
t('set 1 arg', () => H().set('a'));
t('set bad name', () => H().set('a b', 'x'));
t('set empty name', () => H().set('', 'x'));
t('set bad value', () => H().set('a', 'x\ny'));
t('set wide name', () => H().set('a\u0100', 'x'));
t('set wide value', () => H().set('a', 'x\u0100'));
t('set both bad', () => H().set('a b', 'x\u0100'));
t('set latin1', () => { const h = H(); h.set('a', '\xe9'); return h.get('a'); });
t('set symbol', () => H().set(Symbol('q'), 'x'));
t('append', () => { const h = H({ a: '1' }); h.append('A', '2'); return all(h); });
t('cookie', () => { const h = H(); h.append('set-cookie', 'a=1'); h.append('set-cookie', 'b=2'); return [all(h), h.getSetCookie()]; });
t('set cookie', () => { const h = H(); h.append('set-cookie', 'a=1'); h.append('set-cookie', 'b=2'); h.set('Set-Cookie', 'c'); return all(h); });
// The copies and the records.
t('copy', () => { const h = H({ 'X-A': ' 1 ', b: '' }); const c = H(h); c.set('b', '2'); return [all(h), all(c)]; });
t('copy dup', () => { const h = H([['a', '1'], ['a', '2']]); const c = H(h); c.append('a', '3'); return [all(h), all(c)]; });
t('copy empty join', () => { const h = H([['a', '1'], ['a', '']]); return all(H(h)); });
t('record', () => all(H({ 'Content-Type': 'x', B: 2, __proto__: { z: 1 } })));
t('record wide', () => H({ a: '\u0100' }));
t('record wide key', () => H({ '\u0100': 'a' }));
t('record symbol', () => H({ [Symbol('s')]: 'a' }));
t('record proto key', () => all(H(JSON.parse('{"__proto__":"a","b":"c"}'))));
t('record symbol value', () => H({ a: Symbol('v') }));
t('pairs 3', () => H([['a', 'b', 'c']]));
// Response.
t('res headers', () => { const r = new Response('x', { headers: { 'X-Q': '1' } }); return all(r.headers); });
t('res copy', () => { const r = new Response('x', { status: 201, headers: { 'X-Q': '1' } }); const c = new Response(r.body, r); c.headers.set('x-q', '2'); return [c.status, all(r.headers), all(c.headers)]; });
t('res copy H', () => { const h = H({ a: '1' }); const c = new Response('x', { headers: h }); h.set('a', '2'); return [all(h), all(c.headers)]; });
t('res json ct', () => all(new Response('x', { headers: { 'content-type': 'application/json' } }).headers));
t('res wide', () => new Response('x', { headers: { a: '\u0100' } }));
t('statusText', () => new Response('x', { statusText: 'a\u0100' }));
t('statusText bad', () => new Response('x', { statusText: 'a\nb' }));
t('statusText ok', () => new Response('x', { statusText: ' hi ' }).statusText);
t('iter live', () => { const h = H({ a: '1', c: '3' }); const o = []; for (const [k, v] of h) { o.push(k + v); if (k === 'a') h.set('b', '2'); } return o; });
// 2 bad entries: each entry is checked in full before the next one is read.
t('record: wide value, then a symbol value', () => H({ a: '\u0100', b: Symbol('v') }));
t('record: wide key, then a symbol value', () => H({ '\u0100': 'a', b: Symbol('v') }));
t('record: bad name, then a wide value', () => H({ 'a b': 'x', c: '\u0100' }));
t('record: wide value stops the reads', () => { const l = []; try { H({ a: '\u0100', get b() { l.push('read b'); return 'x'; } }); } catch (e) { l.push(e.message); } return l; });
t('record: wide key stops the reads', () => { const l = []; try { H({ '\u0100': 'a', get b() { l.push('read b'); return 'x'; } }); } catch (e) { l.push(e.message); } return l; });
t('record: wide value stops a toString', () => { const l = []; try { H({ a: '\u0100', b: { toString() { l.push('str b'); return 'x'; } } }); } catch (e) { l.push(e.message); } return l; });
t('c.json shape with a wide header', () => { const r = new Response('{}', { headers: { 'content-type': 'a\u0100', x: 'y' } }); return all(r.headers); });
// A set that fails changes nothing.
t('set wide then ok', () => { const h = H(); h.set('a', '1'); let m; try { h.set('a', '\u0100'); } catch (e) { m = e.message; } return [m, all(h)]; });
t('set bad value keeps', () => { const h = H({ a: '1' }); let m; try { h.set('a', 'x\0y'); } catch (e) { m = e.message; } return [m, all(h)]; });
t('set object', () => { const h = H(); h.set({ toString: () => 'N' }, { toString: () => ' v ' }); return all(h); });
// More copies.
t('copy with a patched species', () => { const h = H({ a: '1', b: '2' }); const C = Array.prototype.constructor; let n = 0; Array.prototype.constructor = { get [Symbol.species]() { n++; return undefined; } }; let c; try { c = H(h); } finally { Array.prototype.constructor = C; } return [n, all(c)]; });
t('copy of a copy of a copy', () => { const h = H({ b: '2', a: '1' }); const c = H(H(H(h))); c.append('a', '9'); return [all(h), all(c)]; });
t('copy of a joined list', () => { const h = H([['a', '1'], ['b', 'x'], ['a', '2']]); const c = H(h); c.set('a', '3'); return [all(h), all(c)]; });
t('init twice with one Headers', () => { const h = H({ a: '1' }); const r1 = new Response('x', { headers: h }); const r2 = new Response('y', { headers: h }); r1.headers.set('a', '2'); r2.headers.append('a', '3'); return [all(h), all(r1.headers), all(r2.headers)]; });
