let src = 'globalThis.mod = { ';
for (let i = 0; i < 600; i++) src += `f${i}(a, b) { let c = a + b; if (c > ${i}) { c -= 1; } return c; },\n`;
src += 'late(x) { let y = x + 1; debugger; return y; } };';
(0, eval)(src);
let n = 0; const h = setInterval(() => { n++; if (n > 60) mod.late(n); if (n > 300) clearInterval(h); }, 20);
