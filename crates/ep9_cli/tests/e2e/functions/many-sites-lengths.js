// stress-every: 7
// Functions with 270 copies of each access: getters, lengths and sites with many shapes.
// The first sites of a function have their own blocks, the next ones call the shared routines, and
// the ones past the site limit of a function have no in-line path (T1; `t1_shared.rs` of ep9_cli
// runs this program too). Each copy must give what the first one gives. `many-sites*.js` are 5
// programs, because a debug build walks the bytecode of a function at each runtime call.
let out = '';
function show(v) { return typeof v === 'function' ? 'fn' : typeof v === 'object' && v !== null ? '{' + Object.keys(v).map((k) => k + ':' + show(v[k])).join() + '}' : Object.is(v, -0) ? '-0' : String(v); }
const wide = (n) => { const o = {}; for (let i = 0; i < n; i++) o['p' + i] = i; return o; };
class Base { m() { return this.v + 1; } get g() { return this.v * 2; } } Base.prototype.c = 'const'; for (let i = 0; i < 12; i++) Base.prototype['z' + i] = 'z' + i;
class Sub extends Base { constructor(v) { super(); this.v = v; } }
const same = (a, b) => a === b || a !== a && b !== b;
// `text` makes 1 value from o and v; `args` gives the operands of call k. No copy allocates more
// than its access does: the program also runs with a collection before each allocation.
function many(name, text, args, calls = 6, copies = 270) {
  let r = '';
  const f = new Function('o', 'v', 'same', 'const r = ' + text + '; let i = 1; ' + ('if (!same(r, ' + text + ')) return i; i++;').repeat(copies) + 'return [r];');
  for (let k = 0; k < calls; k++) {
    let s; try { const a = f(...args(k), ...(args(k).length < 2 ? [undefined] : []), same); s = typeof a === 'number' ? 'NOT EQUAL ' + a : show(a[0]); } catch (e) { s = 'throws ' + e.name; }
    r += s + ' ';
  }
  out += name + ': ' + r + '\n';
}
many('getter', 'o.g', (k) => [new Sub(k)]); many('array length', 'o.length', (k) => [Array(k).fill(0)]); many('string length', 'o.length', (k) => ['x'.repeat(k)]); many('string method', 'o.charAt(1)', (k) => ['ab' + k], 3);
many('2 shapes', 'o.a', (k) => [k & 1 ? { a: k } : { b: 0, a: k }], 8); many('4 shapes', 'o.a', (k) => [[{ a: k }, { b: 0, a: k }, wide(24), { __proto__: { a: 'up' } }][k & 3]], 10); many('6 shapes', 'o.a', (k) => [{ ['x' + k % 6]: 0, a: k }], 14);
many('lengths', 'o.length', (k) => [[[1, 2], 'abc', { length: 5 }, () => 1][k & 3]], 10); many('no object', 'o.a', (k) => [[{ a: 1 }, 5, 'str', true, Symbol('s'), null, undefined][k]], 7);
print(out.trimEnd());
