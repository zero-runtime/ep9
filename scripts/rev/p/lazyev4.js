const pad = '/*' + 'x'.repeat(+process.argv[2]) + '*/';
const mk = { ieval: () => (0, eval)(pad + 'globalThis.late = function late(x) { let y = x + 1; debugger; return y; }'), deval: () => { let q = 5; globalThis.late = eval(pad + '(function late(x) { let y = x + q; debugger; return y; })'); }, func: () => { globalThis.late = new Function('x', pad + 'let y = x + 1; debugger; return y;'); }, plain: () => { globalThis.late = function late(x) { let y = x + 1; debugger; return y; }; } }[process.argv[3]];
mk(); if (process.argv[4] === 'warm') late(1);
const t0 = Date.now(); function spin() { while (Date.now() - t0 < 3500) { let k = 0; for (let i = 0; i < 1000; i++) k += i; } late(1); late(2); } setTimeout(spin, 1);
