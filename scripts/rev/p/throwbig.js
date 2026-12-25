let src = 'function big(x) {\n let s = 0;\n'; for (let i = 0; i < 20000; i++) src += ` s += x + ${i};\n`; src += ' throw s; }\n big';
const big = (0, eval)('(' + src.replace(/\n big$/, '') + ')');
function small() { throw 1; }
let t = Date.now(); for (let i = 0; i < 300; i++) { try { big(i); } catch { } } console.error('big ms', Date.now() - t);
t = Date.now(); for (let i = 0; i < 100000; i++) { try { small(); } catch { } } console.error('small ms', Date.now() - t);
