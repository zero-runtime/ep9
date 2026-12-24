// Functions of another realm in each form. `createRealm()` gives the global object of a new one,
// with the functions `f`, `g` and `boom` (`tests/t1_calls.rs`).
for (var w = 0; w < 100; w++);
var r = createRealm(), out = [];
var f = r.f, g = r.g, boom = r.boom;
function own(a, b) { return [this === globalThis, typeof this, a, b, arguments.length].join(); }
var o = { f, g, own };
function each(name, h) { var t; try { t = h(); t = t instanceof r.Array ? 'RA' + t.length : Array.isArray(t) ? 'A' + t.length : typeof t === 'object' && t !== null ? 'O' + (Object.getPrototypeOf(t) === Object.prototype) : String(t); } catch (e) { t = e.name + (e instanceof Error) + (e instanceof r.Error); } out.push(name + ' ' + t); }
var call = Function.prototype.call, rcall = r.Function.prototype.call, rapply = r.Function.prototype.apply;
for (var i = 0; i < 4; i++) {
  each('f', () => f(i)); each('o.f', () => o.f(i, 1)); each('g', () => g(i)); each('f.call', () => f.call(null, i)); each('f.apply', () => f.apply(undefined, [i, 2])); each('spread', () => f(...[i, 3]));
  each('f.bind', () => f.bind(null, i)(4)); each('own bound', () => own.bind(null, i)(4)); each('r bind', () => r.Function.prototype.bind.call(own, null, i)(5)); each('r bind f', () => r.Function.prototype.bind.call(f, o)(5));
  each('rcall', () => rcall.call(own, null, i)); each('call', () => call.call(f, null, i)); each('rapply', () => rapply.call(own, null, [i]));
  own.rc = rcall; own.ra = rapply; each('own.rc', () => own.rc(null, i, 2)); each('own.ra', () => own.ra(null, [i, 2])); f.c = call; each('f.c', () => f.c(null, i)); boom.c = call; each('boom', () => boom()); each('boom.c', () => boom.c()); each('boom.bind', () => boom.bind(null, 1)());
  each('slice', () => r.Array.prototype.slice.call([1, 2])); var a = [1, 2]; a.slice = r.Array.prototype.slice; each('a.slice', () => a.slice(1)); a.push = r.Array.prototype.push; each('push', () => a.push(1)); a.concat = r.Array.prototype.concat; each('concat', () => a.concat([1]));
  each('next', () => r.Array.of(1).values().next()); each('size', () => new r.Map([[1, 2]]).size); each('new', () => new r.Map() instanceof r.Map); each('new f', () => new f(1)); each('map', () => [1].map(f)[0]); each('charCodeAt', () => { var s = Object('ab'); s.c = r.String.prototype.charCodeAt; return s.c(1); }); each('throws', () => { var s = Object('ab'); s.c = r.String.prototype.repeat; return s.c(-1); });
}
print(out.join('\n'));
