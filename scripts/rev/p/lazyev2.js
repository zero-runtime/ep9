const pad = '/*' + 'x'.repeat(+process.argv[2]) + '*/';
const mk = { ieval: () => (0, eval)(pad + 'globalThis.late = function late(x) { let y = x + 1; debugger; return y; }'), deval: () => { let q = 5; globalThis.late = eval(pad + '(function late(x) { let y = x + q; debugger; return y; })'); }, func: () => { globalThis.late = new Function('x', pad + 'let y = x + 1; debugger; return y;'); }, plain: () => { globalThis.late = function late(x) { let y = x + 1; debugger; return y; }; } }[process.argv[3]];
mk(); if (process.argv[4] === 'warm') late(1);
const t0 = Date.now(); const h = setInterval(() => { const t = Date.now() - t0; if (t > 1500) late(1); if (t > 9000) clearInterval(h); }, 20);
