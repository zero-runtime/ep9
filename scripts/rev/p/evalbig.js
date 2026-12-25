const n = +process.argv[2]; let t = ''; for (let i = 0; i < n; i++) t += `function f${i}(a, b) { let c = a + b * ${i}; for (let k = 0; k < 3; k++) { c += k; if (c > 100) c -= 50; } return [c, a, b].map((x) => x + 1).join(); }\n`;
const a = performance.now(); (0, eval)(t + 'f0(1, 2)'); console.log(t.length, 'bytes', (performance.now() - a).toFixed(1), 'ms');
