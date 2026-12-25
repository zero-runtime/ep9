const o = { m() { const f = (x) => { let q = x; debugger; return q; }; const g = (x) => { let q = this.k + x; debugger; return q; }; return f(1) + g(1); }, k: 7 };
o.m();
console.log('made a global:', Object.hasOwn(globalThis, 'viaThis'), 'on o:', Object.hasOwn(o, 'viaThis'));
