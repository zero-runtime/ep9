// stress-every: 7
// `<`, `>`, `<=` and `>=` with every pair of operand kinds, as a value and in a condition: each site
// first sees one kind of pair a few times, then all pairs. `undefined` is NaN, `null` and `false` are
// 0, `true` is 1; objects run their `valueOf` left side first; a Symbol throws.
// `in` and `instanceof` go through the same routine and throw for the pairs that these compares take.
let out = '', log = '';
const box = { valueOf() { log += 'b'; return 1; } }, sym = Symbol('s'), rope = (n) => 'left part of a rope ' + n;
const V = [0, -0, 1, 2, -1, 2147483647, -2147483648, 0.5, NaN, Infinity, -Infinity, undefined, null, true, false, '', '0', '1', 'a',
  rope(1), {}, box, [], [1], new Date(5), sym, 0n, 1n, 12345678901234567890n];
const OPS = {
  '<': [(a, b) => a < b, (a, b) => { if (a < b) return true; return false; }, (a, b) => !(a < b) === false],
  '>': [(a, b) => a > b, (a, b) => { if (a > b) return true; return false; }, (a, b) => !(a > b) === false],
  '<=': [(a, b) => a <= b, (a, b) => { if (a <= b) return true; return false; }, (a, b) => !(a <= b) === false],
  '>=': [(a, b) => a >= b, (a, b) => { if (a >= b) return true; return false; }, (a, b) => !(a >= b) === false],
  in: [(a, b) => a in b, (a, b) => { if (a in b) return true; return false; }],
  instanceof: [(a, b) => a instanceof b, (a, b) => { if (a instanceof b) return true; return false; }],
};
const WARM = [[1, 2], [0.5, 1], [undefined, 0], [null, 1], [true, 0], ['a', 'b'], [undefined, undefined]];
const run = (f, a, b) => { try { return f(a, b) ? 1 : 0; } catch (e) { return e instanceof TypeError ? 't' : '?'; } };
for (const op in OPS) for (const f of OPS[op]) {
  let warm = '';
  for (let i = 0; i < 4; i++) for (const [a, b] of WARM) warm += run(f, a, b);
  const rows = V.map((a) => V.map((b) => run(f, a, b)).join(''));
  out += op + ' ' + warm + '\n' + rows.join('\n') + '\n';
}
// One site that sees only `undefined > 0`, and one with a literal on each side.
let n = 0;
for (const o of [{}, { size: 0 }, { size: 3 }, { size: null }, { size: true }]) for (let i = 0; i < 5; i++) { if (o.size > 0) n++; if (0 >= o.size) n += 10; if (o.size <= null) n += 100; }
print(out + n + ' ' + log.length);
