// stress-every: 7
// Functions with 270 copies of each access: stores.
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
many('store', '(o.a = v, o.a)', (k) => [{ a: 0 }, k]); many('store of a double', '(o.a = v, o.a)', (k) => [{ a: 0.5 }, k + 0.5]); many('store of an object', '(o.a = v, o.a)', (k) => [{ a: {} }, { k }]); many('store of all', '(o.a = v, o.a)', (k) => [{ a: 1 }, [1, 0.5, 'x', null, { k }, -0][k]]);
many('store out of line', '(o.p20 = v, o.p20)', (k) => [wide(24), k]); many('store 2 shapes', '(o.a = v, o)', (k) => [k & 1 ? { a: 0 } : { b: 1, a: 0 }, k], 8); many('add', '(o = { a: 1 }, o.n = v, o.n)', (k) => [null, k], 5); many('adds', '(o = {}, o.a = v, o.b = o.a, o.c = o.b, o.d = 1, o.e = o.c, o.e)', (k) => [null, [1, 2, 'x', 0.5, null, { k }][k]], 6, 60);
many('setter', '(o.s = v, o.t)', (k) => [{ set s(x) { this.t = x; } }, k]); many('store 6 shapes', '(o.a = v, o.a)', (k) => [{ ['x' + k % 6]: 0, a: k }, k], 14); many('frozen', '(o.a = v, o.a)', (k) => [Object.freeze({ a: 1 }), k]); 
many('store element', '(o[v] = v, o[v])', (k) => [[1, 2, 3, 4, 5, 6], k]); many('store in 6 shapes', '(o[1] = v, o[1])', (k) => [[[1, 2], [1.5, 2], ['a', 'b'], [1, , 3], Object.assign([1, 2], { p: 1 }), Object.assign(['a', 'b'], { p: 1 })][k % 6], [k, 'x'][k & 1]], 12); many('store in a view', '(o[1] = v, o[1])', (k) => [new Uint8Array(4), k * 60]);
print(out.trimEnd());
