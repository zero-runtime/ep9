// Functions with 270 copies of each access: the first sites of a function have their own
// blocks, the next ones call the shared routines, and the ones past the site limit of a function
// have no in-line path (T1; `t1_shared.rs` of ep9_cli runs this program too). Each copy must give
// what the first one gives.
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
many('field', 'o.a', (k) => [{ a: k }]); many('second field', 'o.b', (k) => [{ a: 1, b: 'x' + k }]); many('out of line', 'o.p20', () => [wide(24)]);
many('missing', 'o.q', (k) => [{ a: k }]); many('missing then there', 'o.q', (k) => [k < 3 ? { a: k } : { q: k }]); many('method', 'o.m()', (k) => [new Sub(k)]); many('proto field', 'o.c', (k) => [new Sub(k)]); many('proto out of line', 'o.z11', (k) => [new Sub(k)]);
many('getter', 'o.g', (k) => [new Sub(k)]); many('array length', 'o.length', (k) => [Array(k).fill(0)]); many('string length', 'o.length', (k) => ['x'.repeat(k)]); many('string method', 'o.charAt(1)', (k) => ['ab' + k], 3);
many('2 shapes', 'o.a', (k) => [k & 1 ? { a: k } : { b: 0, a: k }], 8); many('4 shapes', 'o.a', (k) => [[{ a: k }, { b: 0, a: k }, wide(24), { __proto__: { a: 'up' } }][k & 3]], 10); many('6 shapes', 'o.a', (k) => [{ ['x' + k % 6]: 0, a: k }], 14);
many('lengths', 'o.length', (k) => [[[1, 2], 'abc', { length: 5 }, () => 1][k & 3]], 10); many('no object', 'o.a', (k) => [[{ a: 1 }, 5, 'str', true, Symbol('s'), null, undefined][k]], 7);
many('store', '(o.a = v, o.a)', (k) => [{ a: 0 }, k]); many('store of a double', '(o.a = v, o.a)', (k) => [{ a: 0.5 }, k + 0.5]); many('store of an object', '(o.a = v, o.a)', (k) => [{ a: {} }, { k }]); many('store of all', '(o.a = v, o.a)', (k) => [{ a: 1 }, [1, 0.5, 'x', null, { k }, -0][k]]);
many('store out of line', '(o.p20 = v, o.p20)', (k) => [wide(24), k]); many('store 2 shapes', '(o.a = v, o)', (k) => [k & 1 ? { a: 0 } : { b: 1, a: 0 }, k], 8); many('add', '(o = { a: 1 }, o.n = v, o.n)', (k) => [null, k], 5); many('adds', '(o = {}, o.a = v, o.b = o.a, o.c = o.b, o.d = 1, o.e = o.c, o.e)', (k) => [null, [1, 2, 'x', 0.5, null, { k }][k]], 6, 60);
many('setter', '(o.s = v, o.t)', (k) => [{ set s(x) { this.t = x; } }, k]); many('store 6 shapes', '(o.a = v, o.a)', (k) => [{ ['x' + k % 6]: 0, a: k }, k], 14); many('frozen', '(o.a = v, o.a)', (k) => [Object.freeze({ a: 1 }), k]); 
many('int32', 'o - v', (k) => [k, 3]); many('doubles', 'o - v', (k) => [k + 0.5, 3]); many('product', 'o * v', (k) => [k + 0.5, -k]); many('quotient', 'o / v', (k) => [k, 2]); many('sum', 'o + v', (k) => [[1, 0.5, 'a', 2147483647, null, 1e300][k], k]); many('by 3', 'o * 3', (k) => [k * 0.5]); many('minus', '-o', (k) => [k * 0.5]);
many('less', 'o < v', (k) => [k * 0.5, 1]); many('if less', '(o < v ? 1 : 2)', (k) => [k * 0.5, 1]); many('equal', 'o == v', (k) => [[1, 'a', null, 0.5, true, 'ab'][k], [1, 'a', undefined, 0.5, 1, 'ac'][k]]); many('strictly', 'o === v', (k) => [[1, 'a', null, NaN, true, 'ab'][k], [1, 'a', null, NaN, 1, 'ac'][k]]); many('null', 'o == null', (k) => [[1, null, {}, undefined, 'a', 0][k]]);
many('or', 'o | v', (k) => [k * 1e9 + 0.5, 6]); many('shift', 'o << v', (k) => [k + 0.5, k]); many('zero shift', 'o >>> v', (k) => [-k, k]); many('or 0', 'o | 0', (k) => [k * 1e9 + 0.5]); many('not', '~o', (k) => [k * 1e9 + 0.5]);
many('instanceof', 'o instanceof v', (k) => [k & 1 ? new Sub(k) : {}, k < 3 ? Sub : Base]); many('element', 'o[v]', (k) => [[1, 'b', 0.5, , {}], k]); many('double element', 'o[v]', (k) => [[1.5, 2.5, , 3], k]); many('view element', 'o[v]', (k) => [new Float32Array([1, 2.5, 3]), k]);
many('store element', '(o[v] = v, o[v])', (k) => [[1, 2, 3, 4, 5, 6], k]); many('store in 6 shapes', '(o[1] = v, o[1])', (k) => [[[1, 2], [1.5, 2], ['a', 'b'], [1, , 3], Object.assign([1, 2], { p: 1 }), Object.assign(['a', 'b'], { p: 1 })][k % 6], [k, 'x'][k & 1]], 12); many('store in a view', '(o[1] = v, o[1])', (k) => [new Uint8Array(4), k * 60]);
// Many sites of different kinds in 1 function, with a slot index past the reach of 1 load.
{
  const f = new Function('o', 'let s = 0;' + 'if (o.a === 1) s += o.b - 0.5; o.c = s; s = o.m0 ? 0 : s;'.repeat(700) + 'return [s, o.c];');
  for (let k = 0; k < 4; k++) out += f({ a: 1, b: k, c: 0 }).join() + ' ' + f({ c: 0, a: 1, b: 1 }).join() + ' '; out += '\n';
}
print(out.trimEnd());
