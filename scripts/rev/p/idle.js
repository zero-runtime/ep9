globalThis.o1 = { a: 1 }; console.log('here', o1); let t = 0; const h = setInterval(() => { t++; if (t > 400) clearInterval(h); }, 10);
