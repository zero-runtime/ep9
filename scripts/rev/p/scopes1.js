function regs() {
  { let a = 'old'; let c = [1, 2]; use(a, c); }
  {
    debugger;
    let b = 2; const d = { x: 1 };
    use(b, d);
  }
  for (const it of [1, 2]) {
    debugger;
    let late = it * 2;
    use(late);
  }
  for (const k in { p: 1, q: 2 }) { debugger; let z = k; use(z); }
  switch (1) { case 0: let s0 = 1; use(s0); case 1: debugger; let s1 = 5; use(s1); }
  try { throw new Error('e'); } catch ({ message }) { debugger; const m2 = message; use(m2); } finally { debugger; let f = 1; use(f); }
}
function use() {}
regs();
function many(a, b = a + 1, ...rest) { debugger; var v1 = 1; { function inner() {} let q = inner; debugger; use(q); } return [a, b, rest, v1]; }
many(1, undefined, 3, 4);
class C { #p = 7; static s = 1; get g() { debugger; return this.#p; } m(x) { debugger; return super.toString === undefined ? x : x + 1; } static { debugger; let inStatic = 3; use(inStatic); } }
new C().g; new C().m(4);
