const D = +process.argv[2] || 3000;
function f(n) { console.log(n); return n ? 1 + f(n - 1) : 0; }
const t = Date.now(); f(D); console.error('ms', Date.now() - t);
