var out = [];
var g1 = 'global';
function sloppy(a, b) {
  var c = a;
  arguments[0] = 99;
  var d = a;
  if (true) {
    function inner(z) { var y = z + d; return y; }
    var e = inner(1);
  }
  with ({ w: 5, a: 'with' }) {
    var f = w;
    var h = a;
  }
  return [c, d, e, f, h].join();
}
function ev(x) {
  let loc = x;
  eval('var viaEval = loc + 1');
  let r = viaEval;
  return r;
}
function ev2(x) {
  let loc = x;
  const f = () => eval('loc * 2');
  let r = f();
  return r;
}
function dup(a, a) { var t = a; return t; }
function hoist() {
  var r = typeof later;
  var later = 1;
  function later2() {}
  return r + typeof later2;
}
function catchVar() {
  try { throw 1; } catch (e) { var e = 2; var inner = e; }
  return [e, inner].join();
}
async function as(p) {
  let a = await p;
  const b = a + 1;
  try {
    let c = await Promise.reject(new Error('x' + b));
    out.push(c);
  } catch (err) {
    let m = err.message;
    out.push(m);
  } finally {
    let fin = await 5;
    out.push(fin);
  }
  for await (const q of [1, Promise.resolve(2)]) {
    let dbl = q * 2;
    out.push(dbl);
  }
  return b;
}
async function* ag(n) {
  for (let i = 0; i < n; i++) {
    let r = yield i;
    out.push(String(r));
  }
}
const arrow = async (x) => { let y = await x; return y * 2; };
const F = new Function('p', 'let q = p + 1;\nreturn q;');
out.push(sloppy(1, 2), ev(3), ev2(4), dup(1, 2), hoist(), catchVar(), F(2));
(async () => {
  let first = await as(Promise.resolve(10));
  out.push(first);
  for await (const v of ag(2)) { let vv = v; out.push(vv); }
  let last = await arrow(21);
  out.push(last);
  console.log(JSON.stringify(out));
})();
