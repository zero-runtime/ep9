function late(x) { let y = x + 1; debugger; return y; }
let n = 0; const h = setInterval(() => { n++; if (n % 25 === 0) console.log('n', n); if (n > 60) late(n); if (n > 300) clearInterval(h); }, 20);
