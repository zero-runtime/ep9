// Annex B.3.2: a function in a block of sloppy code is a name of the block, and a `var` name of the
// function around it if nothing between the two stops it.
const show = (...a) => print(a.map((v) => (typeof v === "function" ? `${v.name}/${v.length}` : String(v))).join(" "));
const tried = (f) => { try { return f(); } catch (e) { return `${e.name}: ${e.message}`; } };

function hoisted(a) {
  const before = typeof one;
  if (a) { function one() { return () => two(); } function two(x) { return typeof one + a; } }
  else { function one(x, y) { return () => "else"; } }
  one.mark = a;
  return [before, one, typeof two, one()(), one.mark];
}
show(...hoisted(1)); show(...hoisted(0)); show(...hoisted(2));

function stopped() {
  { let f = 1; { function f() { return f; } show(f, f()); } show(f); }
  for (const g of [1, 2]) { { function g() { return typeof g; } show(g()); } show(g); }
  { class h {} { function h(a) { return h; } show(h()); } show(h); }
  return [tried(() => f), tried(() => g), tried(() => h)];
}
show(...stopped());

function parameters(f, g = () => typeof late) {
  { function f() { return "block"; } show(f()); }
  { function late() { return g; } }
  return [f, g(), late() === g];
}
show(...parameters(5));

function copied() {
  // The block function goes to the outer name when its declaration runs, not later.
  const out = [];
  for (let i = 0; i < 3; i++) { out.push(typeof f === "function" ? f() : typeof f); { f = null; function f() { return i; } } out.push(typeof f); }
  switch (1) { case 0: function k() { return "k"; } case 1: out.push(k()); }
  out.push(typeof k);
  return out;
}
show(...copied());

function strict() { "use strict"; { function only() { return 1; } show(only()); } return typeof only; }
function others() { { function* gen() { yield 1; } async function later() {} show(gen, later); } return [typeof gen, typeof later]; }
show(strict(), ...others());
{ function top() { return () => typeof top; } }
show(top()(), top);
{ let kept = 1; { function kept() {} } show(kept); }
show(typeof kept);
