// stress-every: 3
// 1 function with contexts of other slot counts (`ep9_baseline` `templates/block.rs`): after a block, after
// an `await` or a `yield` in a block, in each turn of a loop, and behind a register that had the context of
// another block before. An access may ask its own context only for a slot. `t1_shared.rs` runs it in T1, where
// a debug build stops at an access that asks for more. 1 line per function.
const out = [];
const later = (v) => ({ then(f) { f(v); } });

// The awaits are in contexts of 1, 2 and 3 slots.
async function small(x) { const g = () => x; await 0; x++; { let a = 1, b = 2; const h = () => a + b; await 0; x += b + h(); } return g(); }
async function deep(x) {
  let r = 0; const g = () => x + r;
  await later(0);
  r += x;
  { let a = 1, b = 2, c = 3; const h = () => a + b + c; r += await h(); c = r; r += c; { let d = c; const k = () => d + a; await 0; d += b; r += k(); } a = await r; r += h(); }
  await 0;
  x += r;
  return g();
}
async function turns(n) {
  let r = ''; const add = (v) => { r += v; };
  for (let i = 0, j = 10, k = 20; i < n; i++) { const f = () => i + j + k; await 0; k += j; { let m = i; const g = () => m + f(); await 0; if (m === 1) continue; m++; add(g() + ' '); } j += i; }
  for (const v of [1, 2]) { let w = v, u = v + w; const f = () => v + w + u; w = await f(); add(f() + ' '); }
  return r;
}
async function caught(x) {
  let r = x; const g = () => r;
  try { let a = 1, b = 2; const f = () => a + b; await 0; b += f(); if (x) throw [a, b]; r += b; }
  catch ([p, q, s = 5]) { const f = () => p + q + s; await 0; s += r; r = f(); }
  finally { let y = r, z = 1, w = 2; const f = () => y + z + w; await 0; w = 3; r += f(); }
  await 0; r++;
  return g();
}
const arrow = async (x, y = () => x) => { let a = x; const f = () => a + y(); await 0; a++; { let b = a, c = 1; const g = () => b + c; await 0; x = c + g(); } return f(); };
const object = { p: 4, async method(...all) { const f = () => this.p + all.length; for (const v of all) { const g = () => v + f(); await 0; this.p += g(); } return f(); } };

// The same with a generator.
function* yields(x) { const g = () => x; x += yield g(); { let a = 1, b = 2, c = x; const h = () => a + b + c; b = yield h(); x += h() + b; } yield x; return g(); }

// No await: a block between 2 blocks, and 2 blocks with the same registers: 3 slots, then 1.
function blocks(x) {
  const g = () => x;
  { let a = 1, b = 2, c = 3; const h = () => a + b + c; x += c; { let d = x; const k = () => d + a + c; x += k() + b + c; } a = x; x += h(); }
  { let a = x; const h = () => a; { let d = a, e = 2; const k = () => d + e + a; a++; x += k() + a + e; } x += h(); }
  return g() + x;
}
function branches(x) {
  let r = x; const g = () => r;
  if (x & 1) { let a = r, b = 2; const h = () => a + b; b = 3; r = h(); } else { let c = r; const h = () => c; c++; r = h(); }
  switch (x) { case 0: { let a = 1, b = r, c = 2; const h = () => a + b + c; c = b; r += h(); break; } case 1: { let d = r; const h = () => d; d += 5; r += h(); } }
  around: { let a = 1, b = 2; const h = () => a + b; { let c = 3; const k = () => c + b; if (x > 1) break around; r += k() + c; } r += h() + b; }
  r += x;
  return g();
}
// A class in an expression: the register of the context around it has the one of the block (3 slots) in the first
// class with 2 arguments, and the one of the function in the second.
const last = (...a) => a[a.length - 1].m();
function classes(x) {
  const g = () => x; let r = '';
  { let a = 1, b = 2, c = 'k'; const h = () => a + b + c; r += h() + last(class C { static [c + b] = 5; static m() { return C.k2; } }) + last(0, class C { static [c] = 6; static m() { return C.k; } }); }
  r += last(class D { static [x] = 7; static m() { return D[g()]; } }) + last(0, class D { static [x] = 8; static m() { return D[g()]; } });
  r += last(0, 0, class D { static [x] = 9; static m() { return D[g()]; } });
  return r;
}
// The contexts of outer functions: 1, 2 and 3 slots, 0 to 3 contexts out, and an own one.
function chain(x) {
  let a = x;
  return function (y) {
    let b = y, c = a + y;
    return function (z) {
      let d = z, e = b, f = c;
      const plain = () => a + b + d + a;
      const own = (w) => { let v = w; const k = () => v; const r = d + f + e + c + b + a + v; v = r; return k() + a; };
      f = plain(); a++; b += 2; d += 3;
      return [plain(), own(f), plain(), own(1)].join();
    };
  };
}
const spread = (it, ...sent) => { const r = []; for (const v of [undefined, ...sent]) r.push(it.next(v).value); return r.join(); };

(async () => {
  for (let i = 0; i < 4; i++) {
    const r = [await small(i), await deep(i), await turns(i + 1), await caught(i), await arrow(i), await object.method(i, 2), spread(yields(i), 3, 4, 5), blocks(i), branches(i), classes(i), chain(i)(2)(3)];
    out.push(r.join(' | '));
  }
  print(out.join('\n'));
})();
