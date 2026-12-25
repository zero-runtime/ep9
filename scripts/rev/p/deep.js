function r(n) { if (n === 0) { debugger; let a = 1; a++; a++; a++; a++; a++; a++; return a; } const k = r(n - 1); return k; }
r(5000);
[1].forEach(function cb() { return r(50); });
const big = Array.from({ length: 3000 }, (_, i) => new Function('x', 'return x + ' + i));
function run() { debugger; let t = 0; t++; t++; t++; t++; t++; return t; } run(); big[5](1);
console.log('end');
