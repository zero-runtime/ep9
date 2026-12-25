globalThis.n = 0; globalThis.last = 0; const t0 = Date.now(); globalThis.log = [];
setInterval(() => { n++; last = Date.now() - t0; log.push(last); }, +process.argv[2] || 20);
