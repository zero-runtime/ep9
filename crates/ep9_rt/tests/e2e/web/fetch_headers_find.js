// Headers.get, has and delete, and the copy of a Headers (HONO L9): the calls that one walk of the
// list answers, each next to one that must take the JS steps. The .out is node v24.22.1's output.
// `t` prints the name of a thrown value only, `m` also prints undici's text.
const show = (r) => (typeof r === 'string' ? r : JSON.stringify(r));
const run = (name, f, text) => {
  let r;
  try {
    r = f();
  } catch (e) {
    r = `throws ${e.name}${e.code === undefined ? '' : ` ${e.code}`}${text ? ` ${e.message}` : ''}`;
  }
  print(`${name}: ${show(r)}`);
};
const t = (name, f) => run(name, f, false);
const m = (name, f) => run(name, f, true);
const all = (h) => [...h];
const H = (x) => new Headers(x);
const size = (h) => { let c = 0; h.forEach(() => { c++; }); return c; };
// The 3 calls for the name `n`: get, has, then the list after delete (on a new Headers of `make`).
const three = (make, n) => { const h = make(); const d = make(); const r = d.delete(n); return [h.get(n), h.has(n), r === undefined, all(d)]; };
const abc = () => H([['a', '1'], ['b', '2'], ['c', '3']]);
const dup = () => H([['a', '1'], ['b', '2'], ['a', '3'], ['c', '4'], ['a', '5'], ['b', '6']]);

// ---- the hits and their places ----
for (const n of ['a', 'B', 'c', 'd', '1']) m(`1 hit or none: ${n}`, () => three(abc, n));
for (const n of ['A', 'b', 'c']) m(`2 and 3 hits: ${n}`, () => three(dup, n));
m('an empty list', () => three(() => H(), 'a'));
m('an empty value', () => three(() => H({ a: '', b: '2' }), 'a'));
m('2 empty values', () => three(() => H([['a', ''], ['a', '']]), 'a'));
m('a value that is the name', () => three(() => H([['x', 'a'], ['a', 'x'], ['y', 'a']]), 'a'));
m('names of one length', () => three(() => H({ 'x-aa': '1', 'x-ab': '2', 'x-ac': '3' }), 'X-AB'));
m('a name that is a part of another', () => three(() => H({ 'x-ab': '1', 'x-a': '2', x: '3' }), 'x-a'));
m('cookie, 2', () => three(() => H([['cookie', 'a=1'], ['b', '2'], ['cookie', 'c=3']]), 'Cookie'));
m('set-cookie, 2', () => three(() => H([['set-cookie', 'a=1'], ['b', '2'], ['set-cookie', 'c=3']]), 'Set-Cookie'));
m('getSetCookie after a delete', () => { const h = H([['set-cookie', '1'], ['b', '2'], ['set-cookie', '3']]); const x = h.getSetCookie(); h.delete('SET-COOKIE'); return [x, h.getSetCookie(), all(h)]; });
m('__proto__ and constructor', () => [abc().get('__proto__'), abc().has('constructor'), three(() => H([['__proto__', '1'], ['constructor', '2']]), '__proto__')]);

// ---- the name: each form ----
for (const n of ['', 'a b', ' a', 'a:', '\xe9', '\0', 'a\u0100', 'a b\u0100']) {
  m(`the name ${JSON.stringify(n)}`, () => { const h = abc(); return [['get', 'has', 'delete'].map((k) => { try { return h[k](n); } catch (e) { return `${e.name} ${e.message}`; } }), size(h)]; });
}
for (const n of ["!#$%&'*+-.^_`|~0123456789", 'ABCDEFGHIJKLMNOPQRSTUVWXYZ']) m(`the token chars ${n}`, () => three(() => H({ a: '1', [n]: '2' }), n));
for (const n of ['[', '@', '{', '/', '(', '\x7f']) m(`next to a token char ${JSON.stringify(n)}`, () => abc().has(n));
for (const len of [1, 63, 64, 65, 200]) {
  const low = 'abcdefghij'.repeat(20).slice(0, len);
  const up = low.toUpperCase();
  m(`a name of ${len} chars with capitals`, () => {
    const h = H({ z: '0' });
    h.set(up, '1');
    const r = [h.get(low), h.get(up), h.has(up), h.has(`${up}X`), all(h)[0][0] === low, all(h).length];
    h.set(up, '2');
    h.append(up, '3');
    r.push(h.get(up), all(H(h)).length);
    h.delete(up);
    return [...r, all(h)];
  });
}
m('a long name that is bad at the end', () => abc().get(`${'A'.repeat(70)} `));
m('a long name that is wide at the end', () => abc().get(`${'A'.repeat(70)}\u0100`));
m('a long latin1 name', () => abc().get(`${'A'.repeat(70)}\xe9`));
// The text of a string in other forms: a join, a slice, a wide string with no wide unit left.
const low = 'abcdefghijklmnopqrstuvwxyz';
const hl = () => H({ [`x-${low}`]: '1', ab: '2' });
m('a joined name', () => three(hl, 'x-' + low));
m('a joined name with capitals', () => three(hl, 'X-' + low.toUpperCase()));
m('a slice', () => three(hl, `--x-${low}`.slice(2)));
m('a slice of a wide string', () => three(hl, '\u0100ab'.slice(1)));
m('a slice of a wide string with capitals', () => three(hl, `\u0100X-${low.toUpperCase()}`.slice(1)));
m('a slice of a wide string, not a token', () => abc().get('\u0100a b'.slice(1)));
m('a joined name in the list', () => { const h = H(); h.set('k-' + low + '-' + 1, 'v'); return three(() => H(h), `K-${low}-1`); });
m('a name of the list as the argument', () => { const h = abc(); return [...h.keys()].map((k) => h.get(k)); });

// ---- the argument: not a string ----
for (const k of ['get', 'has', 'delete']) {
  m(`${k}, 0 arguments`, () => abc()[k]());
  m(`${k}, undefined, null, a number`, () => { const h = H({ undefined: 'u', null: 'n', 5: 'five', a: '1' }); return [h[k](undefined), h[k](null), h[k](5), all(h)]; });
  m(`${k}, a symbol`, () => abc()[k](Symbol('s')));
  m(`${k}, a String object and an array`, () => { const h = abc(); return [h[k](new String('A')), h[k](['B']), all(h)]; });
  m(`${k}, a toString that changes the list`, () => { const h = abc(); const r = h[k]({ toString() { h.delete('a'); h.append('b', '9'); h.append('d', '4'); return 'B'; } }); return [r, all(h)]; });
  t(`${k}, a toString that throws`, () => abc()[k]({ toString() { throw new RangeError('no'); } }));
  m(`${k}, a wrong receiver`, () => Headers.prototype[k].call({}, 'a'));
  m(`${k}, a wrong receiver and 0 arguments`, () => Headers.prototype[k].call(undefined));
  m(`${k}, a wrong receiver and a toString`, () => Headers.prototype[k].call(new Response('x'), { toString() { print('not called'); return 'a'; } }));
  m(`${k}, through call`, () => { const h = abc(); return [Headers.prototype[k].call(h, 'B'), all(h)]; });
}
class Sub extends Headers {
  get(n) { return `sub ${super.get(n)}`; }
}
m('a subclass', () => { const h = new Sub({ 'X-A': '1' }); return [h.get('x-a'), h.get('zz'), h.has('X-A'), h.delete('X-A') === undefined, all(h)]; });

// ---- a delete in an iteration ----
const steps = (f) => { const h = H({ b: '2', d: '4', f: '6' }); const o = []; for (const [k, v] of h) { o.push(k + v); if (o.length < 8) f(h, k); } return [o, all(h)]; };
m('iterate, delete this name', () => steps((h, k) => h.delete(k)));
m('iterate, delete the next name', () => steps((h) => h.delete('D')));
m('iterate, delete a name before', () => steps((h, k) => { if (k === 'd') h.delete('b'); }));
m('iterate, delete an absent name', () => steps((h) => h.delete('c')));
m('iterate, a delete that throws', () => steps((h) => { try { h.delete('a b'); } catch { h.delete('f'); } }));
m('iterate, forEach', () => { const h = H({ b: '2', d: '4', f: '6' }); const o = []; h.forEach((v, k) => { o.push(k + v); h.delete('D'); h.delete('zz'); }); return o; });
m('iterate, delete and set', () => steps((h, k) => { if (k === 'b') { h.delete('b'); h.set('e', '5'); } }));
m('a read after each delete', () => { const h = abc(); const o = [all(h)]; for (const n of ['zz', 'b', 'b', 'a', 'c']) { h.delete(n); o.push(all(h)); } h.set('b', '9'); return [o, all(h)]; });
m('delete, then append, then set', () => { const h = dup(); h.delete('a'); h.append('A', '7'); h.set('b', '8'); return [h.get('a'), h.get('b'), all(h)]; });

// ---- long lists ----
// `append` and `forEach` make few objects: this program also runs with a collection before each
// allocation.
const many = (count) => { const h = H(); for (let i = 0; i < count; i++) h.append(`N-${i}`, `v${i}`); return h; };
m('a list that grows from 127 to 130 pairs and gets short again', () => {
  const h = many(127);
  const r = [];
  const look = (n) => r.push([n, h.get(n), h.has(n), h.get('N-0'), h.get('n-126'), h.has('none')].join(' '));
  for (const n of ['Z-0', 'Z-1', 'Z-2']) { h.set(n, 'new'); look(n); h.set(n, 'set'); h.set('n-126', n); look(n); }
  const c = H(h);
  c.set('N-0', 'copy');
  for (const n of ['Z-2', 'Z-1', 'Z-0']) { h.delete('none'); h.delete(n); look(n); }
  return [r, size(h), size(c), h.get('n-0'), c.get('n-0'), c.get('z-2')];
});

// ---- the copy ----
for (const count of [0, 1, 2, 3, 32, 33]) {
  m(`a copy of ${count} pairs`, () => {
    const h = many(count);
    const c = H(h);
    const text = (x) => { let s = ''; x.forEach((v, k) => { s += `${k} ${v}|`; }); return s; };
    const same = text(h) === text(c);
    h.set('n-0', 'h');
    h.append('only-h', '1');
    c.set('N-0', 'c');
    c.delete('n-1');
    return [same, h.get('n-0'), c.get('n-0'), c.has('only-h'), h.has('n-1'), size(h), size(c)];
  });
}
// An empty value at each place: undici copies the joined values, so a name that is 2 times in the
// list becomes 1 pair.
for (const at of [0, 1, 2]) {
  m(`an empty value at ${at}`, () => { const v = ['1', '2', '3']; v[at] = ''; const h = H([['a', v[0]], ['b', v[1]], ['a', v[2]]]); const c = H(h); c.append('a', '9'); h.append('b', '8'); return [all(h), all(c), c.get('a')]; });
}
m('an empty value in 2 pairs', () => { const c = H(H([['a', ''], ['b', '']])); c.set('a', '1'); return all(c); });
m('a copy with a name 2 times', () => { const h = dup(); const c = H(h); c.append('A', '7'); h.delete('a'); return [all(h), all(c)]; });
m('a copy with set-cookie', () => { const h = H([['set-cookie', '1'], ['a', '2'], ['set-cookie', '3']]); const c = H(h); c.append('Set-Cookie', '4'); h.delete('set-cookie'); return [h.getSetCookie(), c.getSetCookie(), all(c)]; });
m('a copy of a copy', () => { const a = abc(); const b = H(a); const c = H(b); b.set('a', '9'); return [all(a), all(b), all(c)]; });
m('a copy of itself after a delete', () => { const h = abc(); h.delete('b'); return all(H(h)); });
m('a copy through a Response', () => { const h = abc(); const r = new Response('x', { headers: h }); const q = new Response('y', r); q.headers.set('a', '9'); r.headers.delete('b'); return [all(h), all(r.headers), all(q.headers)]; });
m('a copy of 3 pairs through a Request', () => { const h = abc(); const r = new Request('http://a.example/', { headers: h }); const q = new Request(r, { headers: r.headers }); q.headers.delete('A'); return [all(h), all(r.headers), all(q.headers)]; });
m('a clone', () => { const a = new Response('x', { headers: abc() }); const b = a.clone(); b.headers.delete('a'); a.headers.set('b', '9'); return [all(a.headers), all(b.headers)]; });
m('a status getter that copies 3 pairs', () => { let c; const r = new Response(null, { headers: abc(), get status() { c = H(dup()); return 200; } }); c.set('b', '9'); r.headers.delete('a'); return [all(r.headers), all(c)]; });
