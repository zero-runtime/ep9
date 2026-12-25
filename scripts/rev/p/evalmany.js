let s = 0; const t = Date.now(); for (let i = 0; i < 20000; i++) s += eval('i + 1'); console.error('same ms', Date.now() - t);
const t2 = Date.now(); for (let i = 0; i < 5000; i++) s += (0, eval)('1 + ' + i); console.error('new ms', Date.now() - t2);
