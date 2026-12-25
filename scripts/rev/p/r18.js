globalThis.obj = { x: 1, y: 2.5 }; globalThis.arr = [1, 2, 3, 4]; globalThis.stop = false; let lex = 1; const fixed = 7; class K { get a() { return this.q; } constructor() { this.q = 1; } } globalThis.k = new K();
function sum(a, b) { return a + b; } globalThis.sum2 = sum;
function loop(o, a, k) { let s = 0, n = 0; const loc = 5; while (!stop) { s = (s + o.x) ; if (typeof s !== 'number') { log.push('type ' + typeof s); s = 0; } s = (s + a[n & 3]) % 1000003; if (typeof s !== 'number' || s !== s) s = 0; s += k.a + lex + fixed + loc; s = sum2(s, 1) % 1000003; if (s !== s || typeof s !== 'number') { s = 0; } n++; } return n > 0; }
globalThis.log = [];
console.log(loop(obj, arr, k), log.length > 0, log[0], loc_());
function loc_() { return lex; }
