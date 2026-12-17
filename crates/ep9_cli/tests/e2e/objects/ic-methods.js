// Named loads of a method whose site changes its state (the method form of the inline load, T1 S6
// head 3b; `t1_ic.rs` of ep9_tier runs this program too). Each case has its own function, so its
// site starts empty. 1 line per call.
let out = '';
function log(name, f, a, b) {
  let r;
  try { r = String(f(a, b)); } catch (e) { r = 'throws ' + (e.name || e); }
  out += name + ': ' + r + '\n';
}
function wide(n) { const o = {}; for (let i = 0; i < n; i++) o['p' + i] = i * 10; return o; }
class A { constructor(v) { this.v = v; } m() { return 'A' + this.v; } two(a, b) { return this.v + a + b; } }
class B extends A { n() { return 'B' + this.v; } }

// A method of the prototype, of the next one, and an own one.
{
  const f = (o) => o.m(), g = (o) => o.n(); const b = new B(1);
  for (let i = 0; i < 3; i++) log('near', g, b);
  for (let i = 0; i < 4; i++) log('far', f, b);
  log('other class', f, new A(2)); log('other class', f, new A(3)); log('far', f, b);
}
{ const f = (o) => o.m(); const o = { v: 1, m() { return 'own' + this.v; } }; for (let i = 0; i < 3; i++) log('own', f, o); }
{
  const f = (o) => o.m(); const o = wide(24); o.m = function () { return this.p3; };
  for (let i = 0; i < 3; i++) log('own out of line', f, o);
  const p = Object.create(o); const g = (o) => o.m(); for (let i = 0; i < 3; i++) log('proto out of line', g, p);
  o.p3 = 'set'; log('proto out of line', g, p); p.p3 = 'near'; log('proto out of line', g, p);
}
// Arguments that load, call and jump between the load and the call.
{
  const f = (o, p) => o.two(p.v, p.m()) + '/' + o.two(p ? p.v : 0, o.v === 1 ? 'one' : 'more');
  const x = new B(1), y = new B('y'); for (let i = 0; i < 3; i++) log('nested', f, x, y);
  log('nested', f, y, x); log('nested', f, x, { v: 5, m() { return 'own'; } }); log('nested', f, x, y); log('nested', f, x, null);
}
// The method is set, deleted, an accessor, no function; a nearer one comes and goes.
{
  const top = { m() { return 'top'; } }; const mid = Object.create(top); const o = Object.create(mid); const f = (o) => o.m();
  for (let i = 0; i < 3; i++) log('chain', f, o);
  top.m = () => 'set'; log('chain set', f, o); log('chain set', f, o);
  mid.m = () => 'mid'; log('chain mid', f, o); log('chain mid', f, o);
  delete mid.m; log('chain top', f, o); log('chain top', f, o);
  Object.defineProperty(top, 'm', { get() { return () => 'got'; }, configurable: true }); log('accessor', f, o); log('accessor', f, o);
  delete top.m; log('deleted', f, o); log('deleted', f, o);
  top.m = 5; log('no function', f, o); log('no function', f, o);
  Object.setPrototypeOf(mid, { m() { return 'new top'; } }); log('new top', f, o); log('new top', f, o);
  o.m = () => 'own'; log('own over', f, o); log('own over', f, o);
}
// A dictionary-mode prototype, and receivers that are no object at a warm site.
{
  const f = (o) => o.m(); const p = wide(40); p.m = () => 'dictionary'; for (let i = 0; i < 30; i++) delete p['p' + i];
  const o = Object.create(p); for (let i = 0; i < 3; i++) log('dictionary', f, o);
}
{
  const f = (o) => o.m(); String.prototype.m = function () { return 'string ' + typeof this; }; const b = new B(7);
  log('warm', f, b); log('warm', f, b);
  for (const v of ['s', 't', Symbol('q'), 5, undefined, null, 's']) { log('primitive', f, v); log('primitive', f, v); }
  const g = (o) => o.m(); for (const v of ['s', 't', Symbol('q'), b, 's']) log('string first', g, v);
  delete String.prototype.m; log('gone', g, 's'); log('gone', f, 's'); log('warm', f, b);
}
// Shapes and prototypes that die, with garbage between the calls.
{
  const f = (o) => o.m(); let junk = [];
  for (let i = 0; i < 12; i++) {
    const p = {}; p['q' + i] = i; p.m = () => 'm' + i; const o = Object.create(p); log('dying', f, o);
    junk = []; for (let k = 0; k < 4; k++) junk.push({ k, s: 'x' + k });
    log('dying', f, o);
  }
}
print(out.trimEnd());
