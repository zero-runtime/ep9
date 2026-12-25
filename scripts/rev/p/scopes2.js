'use strict';
const out = [];
let top1 = 1, top2 = { a: 1 };
function params(a, b = a + 1, { c, d: [e, f = 6] } = { c: 3, d: [4] }, ...rest) {
  let g = a + b;
  const h = c + e + f;
  var i = rest.length;
  return g + h + i;
}
function capture(n) {
  const fs = [];
  for (let i = 0; i < n; i++) {
    let j = i * 2;
    fs.push(() => i + j);
    j++;
  }
  let s = 0;
  for (const f of fs) {
    s += f();
  }
  return s;
}
function shadow(x) {
  let y = x + 1;
  {
    let x = 10, y = 20;
    out.push(x + y);
    {
      let x = 'in';
      out.push(x);
    }
    y++;
    out.push(y);
  }
  y++;
  return x + y;
}
function sw(v) {
  switch (v) {
    case 1:
      let q = 'one';
      out.push(q);
      break;
    case 2:
      q = undefined;
    default:
      const z = v;
      out.push(z);
  }
  return v;
}
function tc(x) {
  try {
    let inTry = x;
    if (x > 1) throw { code: x, inner: [1, x] };
    return inTry;
  } catch ({ code, inner: [p, q] }) {
    let sum = code + p + q;
    return sum;
  } finally {
    let fin = 'f';
    out.push(fin);
  }
}
function forin(o) {
  let ks = '';
  for (const k in o) {
    ks += k;
  }
  for (let [k, v] of Object.entries(o)) {
    ks += k + v;
  }
  return ks;
}
const fe = function me(n) {
  let r = n;
  if (n > 0) r += me(n - 1);
  return r;
};
class A {
  static s = 5;
  static { let sb = A.s; out.push(sb); }
  #p = 7;
  constructor(v) {
    this.v = v;
    let c = v + this.#p;
    out.push(c);
  }
  get g() { const w = this.v; return w; }
  static m(q) { let w = q + this.s; return w; }
  #priv(k) { let l = k; return l + this.#p; }
  call(k) { const r = this.#priv(k); return r; }
}
class B extends A {
  f = 3;
  constructor(v) {
    const before = v * 2;
    super(before);
    const after = this.f;
    out.push(after);
  }
  call(k) { const r = super.call(k); return r; }
}
function* gen(n) {
  let i = 0;
  while (i < n) {
    const got = yield i;
    i += got || 1;
  }
  return 'end';
}
function args() {
  let n = arguments.length;
  const a0 = arguments[0];
  return n + a0;
}
function clos() {
  let a = 1;
  let b = 2;
  const inc = () => { a++; let t = a + b; return t; };
  inc();
  b = a;
  inc();
  return a + b;
}
const label = () => {
  let c = 0;
  outer: for (let i = 0; i < 3; i++) {
    for (let j = 0; j < 3; j++) {
      if (j === 1) continue outer;
      if (i === 2) break outer;
      c += i * 3 + j;
    }
  }
  return c;
};
out.push(params(1), params(1, 2, { c: 9, d: [8, 7] }, 5, 5));
out.push(capture(3), shadow(4), sw(1), tc(1), tc(2), forin({ a: 1, b: 2 }), fe(3));
try { sw(2); } catch (e) { let name = e.name; out.push(name); }
const b = new B(3);
out.push(b.g, A.m(2), b.call(4));
const it = gen(3);
out.push(it.next().value, it.next(2).value, it.next().value);
out.push(args(3, 4), clos(), label());
let tpl = `${top1}-${top2.a}`;
out.push(tpl);
console.log(JSON.stringify(out));
