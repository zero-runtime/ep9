// stress-every: 7
// Functions with 270 copies of each access: operators and elements.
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
many('int32', 'o - v', (k) => [k, 3]); many('doubles', 'o - v', (k) => [k + 0.5, 3]); many('product', 'o * v', (k) => [k + 0.5, -k]); many('quotient', 'o / v', (k) => [k, 2]); many('sum', 'o + v', (k) => [[1, 0.5, 'a', 2147483647, null, 1e300][k], k]); many('by 3', 'o * 3', (k) => [k * 0.5]); many('minus', '-o', (k) => [k * 0.5]);
many('less', 'o < v', (k) => [k * 0.5, 1]); many('if less', '(o < v ? 1 : 2)', (k) => [k * 0.5, 1]); many('equal', 'o == v', (k) => [[1, 'a', null, 0.5, true, 'ab'][k], [1, 'a', undefined, 0.5, 1, 'ac'][k]]); many('strictly', 'o === v', (k) => [[1, 'a', null, NaN, true, 'ab'][k], [1, 'a', null, NaN, 1, 'ac'][k]]); many('null', 'o == null', (k) => [[1, null, {}, undefined, 'a', 0][k]]);
many('or', 'o | v', (k) => [k * 1e9 + 0.5, 6]); many('shift', 'o << v', (k) => [k + 0.5, k]); many('zero shift', 'o >>> v', (k) => [-k, k]); many('or 0', 'o | 0', (k) => [k * 1e9 + 0.5]); many('not', '~o', (k) => [k * 1e9 + 0.5]);
many('instanceof', 'o instanceof v', (k) => [k & 1 ? new Sub(k) : {}, k < 3 ? Sub : Base]); many('element', 'o[v]', (k) => [[1, 'b', 0.5, , {}], k]); many('double element', 'o[v]', (k) => [[1.5, 2.5, , 3], k]); many('view element', 'o[v]', (k) => [new Float32Array([1, 2.5, 3]), k]);
print(out.trimEnd());
