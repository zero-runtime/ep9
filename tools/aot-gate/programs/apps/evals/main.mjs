// Code from strings: direct and indirect eval, new Function, and what they can see.
let outer = 10; const fixed = 7;
function direct(code) { let local = 1; var v = 2; const r = eval(code); return [r, local, v]; }
console.log(direct('local + v + outer'), direct('local = 5; v = 6; outer += 1; "set"'), outer);
console.log(direct('(() => { let q = local * 100; return () => q + fixed; })()')[0]());
console.log(typeof direct('function inner() { return 1 } inner')[0], typeof globalThis.inner);
(0, eval)('var globalOne = 41'); console.log(globalThis.globalOne + 1, typeof outerX);
console.log((0, eval)('typeof outer'), (0, eval)('this === globalThis'));
const add = new Function('a', 'b', 'return a + b'); console.log(add(2, 3), add('x', 1), add.toString());
const Gen = Object.getPrototypeOf(function* () {}).constructor; console.log([...new Gen('n', 'for (let i = 0; i < n; i++) yield i * i')(4)]);
const Async = (async () => {}).constructor; console.log(await new Async('x', 'return (await x) + 1')(1));
for (const bad of ['let 1', 'return', 'a b', 'fixed = 1']) { try { eval(bad); } catch (e) { console.log(bad, '->', e.name); } }
let sum = 0; for (let i = 0; i < 300; i++) sum += eval('i * ' + (i % 5)) + new Function('return ' + i)(); console.log('sum', sum);
const ops = { plus: '+', minus: '-', times: '*' }; const made = Object.fromEntries(Object.entries(ops).map(([k, op]) => [k, new Function('a', 'b', `return a ${op} b`)]));
let t = 1; for (let i = 1; i < 30000; i++) t = made.minus(made.plus(t, i), made.times(i, 1)) | 0; console.log('t', t);
