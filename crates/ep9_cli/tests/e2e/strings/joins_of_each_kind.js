// stress-every: 150
// `+` and template literals with texts of each form and length, and with each other kind of operand.
const out = [];
const esc = (s) => typeof s === 'string' ? JSON.stringify(s).replace(/[^\x20-\x7e]/g, (c) => '\\u' + c.charCodeAt(0).toString(16)) : typeof s + ':' + String(s);
let rope = ''; for (let i = 0; i < 9; i++) rope += 'rope' + i;
const TEXTS = ['', 'a', 'ab', 'abcdefgh', 'abcdefghijkl', 'abcdefghijklm', 'x'.repeat(40), '\xe9\xff', 'w\u0101de', '\u4e2d', rope, rope.slice(3, 30), '1', '-0'];
const thing = {toString() { return 'thing'; }}, value = {valueOf() { return 7; }, toString() { return 'no'; }};
const OTHERS = [0, 1, -1, 1023, 1024, 123456, 2147483647, -2147483648, 4294967296, 0.5, -0, NaN, Infinity, 1e21, 1e-7, true, false, null, undefined, 5n, [1, 2], {}, thing, value, Symbol('s'), new Date(NaN)];
const attempt = (f, ...a) => { try { return esc(f(...a)); } catch (e) { return e.constructor.name + ' ' + e.message; } };
const fresh = () => [new Function('a', 'b', 'return a + b;'), new Function('a', 'b', 'return `${a}${b}`;'), new Function('a', 'b', 'return `<${a}, ${b}>`;'),
  new Function('a', 'b', 'let s = a; s += b; s += a; return s;'), new Function('a', 'b', 'return `${a}`;')];
// Sites that see 1 pair of kinds.
for (const f of fresh()) {
  let r = 0;
  for (let k = 0; k < 40; k++) { r = ''; for (const a of TEXTS) for (const b of TEXTS) { const s = f(a, b); r = (r * 31 + s.length + (s.charCodeAt(s.length >> 1) | 0)) % 1000003; } }
  out.push(r, attempt(f, 'ab', 'cd'), attempt(f, '\u0101', 'cd'), attempt(f, rope, rope));
}
for (const o of OTHERS) {
  const r = [];
  for (const f of fresh()) {
    for (let k = 0; k < 12; k++) { try { f('text', o); f(o, 'text'); } catch {} }
    r.push(attempt(f, 'text', o), attempt(f, o, 'text'), attempt(f, o, o), attempt(f, '\u0101', o));
  }
  out.push(r.join(' '));
}
// 1 site for all kinds, in turn.
{
  const all = fresh(), r = []; const list = [...TEXTS, ...OTHERS];
  for (let k = 0; k < 900; k++) { const f = all[k % 5], a = list[k % list.length], b = list[(k * 7 + 3) % list.length]; r.push(attempt(f, a, b).length); }
  out.push(r.join(''));
}
// The order of the steps, and an error in the middle.
{
  const log = []; const o = (n, v) => ({[Symbol.toPrimitive](h) { log.push(n + h); if (v === undefined) throw new Error(n); return v; }});
  const f = (a, b, c) => `${a}-${b}` + c, g = (a, b, c) => a + b + c;
  for (let k = 0; k < 20; k++) { f('p', 'q', 'r'); g('p', 'q', 'r'); }
  out.push(attempt(f, o('a', 1), o('b', 'x'), o('c', 2)), attempt(g, o('a', 1), o('b', 'x'), o('c', 2)), attempt(f, o('a', 1), o('b'), o('c', 2)), log.join());
}
print(out.join('\n'));
