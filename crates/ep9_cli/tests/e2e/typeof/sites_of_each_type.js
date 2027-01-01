// stress-every: 40
// `typeof` as a value at sites that see 1 type, all types in turn, and a new type after many.
const revoked = Proxy.revocable(function () {}, {}); revoked.revoke();
const VALUES = [0, 1, -5, 2147483647, 2147483648, -0, 0.5, NaN, Infinity, undefined, null, true, false, '', 'text',
  'a' + String(Math.max(1, 2)), 'long '.repeat(9), Symbol('s'), Symbol.iterator, 5n, -(2n ** 70n), {}, {a: 1}, Object.create(null), [], [1],
  function () {}, () => 1, class {}, async () => {}, function* () {}, function () {}.bind(null), Math.max, new Proxy({}, {}),
  new Proxy(function () {}, {}), revoked.proxy, /x/, new Date(0), new Map(), new Error('e'), new Uint8Array(1), Object(1), Object('s'),
  Object(Symbol.iterator), Object(1n), Promise.resolve(1), (function () { return arguments; })(), Symbol, JSON, Math, globalThis, new WeakMap()];
const out = [];
for (const v of VALUES) {
  const f = new Function('v', 'return typeof v;'); let s;
  for (let i = 0; i < 40; i++) s = f(v);
  // The site has seen 1 type, now each other one.
  out.push(s + ' ' + VALUES.map((w) => f(w)[0]).join(''));
}
const all = (v) => typeof v;
let n = 0; for (let i = 0; i < 2000; i++) n += all(VALUES[i % VALUES.length]).length;
out.push(n, typeof notDeclared, typeof typeof 1, all() === 'undefined');
// The string is the one of the literal: a compare, a switch, a key.
const seen = {}; for (const v of VALUES) { seen[typeof v] = (seen[typeof v] | 0) + 1; switch (typeof v) { case 'object': n++; break; case 'function': n += 2; break; default: n += 3; } }
out.push(JSON.stringify(seen), n);
// `try` with `finally` (each way out swaps the message of the error that is on its way).
const way = (k) => { let s = ''; for (let i = 0; i < 3; i++) { try { try { s += 'a'; if (k === 1) throw new Error('x'); if (k === 2) continue; if (k === 3) break; if (k === 4) return s + 'r'; } finally { s += 'f'; try { if (k === 5) throw 1; } catch { s += 'c'; } finally { s += 'g'; } if (k === 6) return s + 'o'; } } catch (e) { s += e.message; } } return s; };
for (let k = 0; k < 7; k++) { let s; for (let i = 0; i < 30; i++) s = way(k); out.push(k + s); }
print(out.join('\n'));
