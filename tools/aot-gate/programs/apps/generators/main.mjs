// Generators, async functions and async generators: values, return, throw, the order of jobs.
function* count(n) { try { for (let i = 0; i < n; i++) { const got = yield i; if (got) console.log('got', got); } return 'end'; } finally { console.log('closed'); } }
const g = count(3);
console.log(g.next(), g.next('a'), g.next('b'), g.next(), g.next());
for (const x of count(5)) { if (x === 2) break; }
const t = count(5); t.next();
try { t.throw(new Error('in')); } catch (e) { console.log(e.message, t.next()); }
console.log(count(5).return(7), [...count(3)]);
function* inner() { const x = yield 'i1'; console.log('inner got', x); return 'r'; }
function* outer() { const r = yield* inner(); yield r; yield* [1, 2]; }
const o = outer(); console.log(o.next().value, o.next('v').value, [...o]);
function* fib() { let [a, b] = [0, 1]; for (;;) { yield a; [a, b] = [b, a + b]; } }
let sum = 0; for (const x of fib()) { if (x > 1e6) break; sum += x; } console.log('fib sum', sum);
let hot = 0; for (let r = 0; r < 300; r++) for (const x of (function* () { for (let i = 0; i < 50; i++) yield i ^ r; })()) hot += x; console.log('hot', hot);

const order = [];
async function a1() { order.push('a1 start'); await null; order.push('a1 mid'); await a2(); order.push('a1 end'); return 'a1'; }
async function a2() { order.push('a2'); await undefined; order.push('a2 end'); }
queueMicrotask(() => order.push('micro'));
const p = a1(); order.push('sync');
Promise.resolve().then(() => order.push('then 1')).then(() => order.push('then 2'));
process.nextTick(() => order.push('tick'));
setTimeout(async () => {
  console.log(order.join(', '), await p);
  async function* ag(n) { try { for (let i = 0; i < n; i++) yield i * (await i); } finally { console.log('ag closed'); } }
  for await (const x of ag(4)) { console.log('ag', x); if (x === 4) break; }
  const it = ag(9); console.log(await Promise.all([it.next(), it.next(), it.return('r'), it.next()]));
  console.log(await Promise.allSettled([Promise.reject(new Error('x')), 1, new Promise((r) => setTimeout(r, 1, 'slow'))]).then((l) => l.map((e) => e.status + ':' + (e.value ?? e.reason.message))));
  console.log(await Promise.any([Promise.reject(1), 2]), await Promise.race([new Promise(() => {}), 3]));
  let total = 0; for (let i = 0; i < 2000; i++) total += await (async (x) => x + (await 1))(i); console.log('total', total);
}, 1);
