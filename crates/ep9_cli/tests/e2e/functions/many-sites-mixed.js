// Many sites of different kinds in 1 function, with a slot index past the reach of 1 load: 700
// copies of the text below (T1; `t1_shared.rs` of ep9_cli runs this program too).
const f = new Function('o', 'let s = 0;' + 'if (o.a === 1) s += o.b - 0.5; o.c = s; s = o.m0 ? 0 : s;'.repeat(700) + 'return [s, o.c];');
let out = '';
for (let k = 0; k < 2; k++) out += f({ a: 1, b: k, c: 0 }).join() + ' ' + f({ c: 0, a: 1, b: 1 }).join() + ' ';
print(out.trimEnd());
