exports.mark = 1;
function f(q) { const loc = 3; return eval('let yy = 2; const zz = 4; var vv = 5; function g() { return yy; } debugger; yy + zz + vv + loc + q + g()'); }
console.log(f(1));
function strictF() { 'use strict'; const loc = 6; return eval('let yy = 7; var vv = 8; debugger; yy + vv + loc'); }
console.log(strictF.call({ me: 1 }));
class C { constructor() { this.a = 9; } m() { return eval('let yy = 10; debugger; this.a + yy'); } n() { return [1].map((x) => eval('let yy = 11; debugger; this.a + yy + x')); } }
console.log(new C().m(), new C().n());
eval('let yy = 12; { let inner = 13; debugger; yy + inner }');
