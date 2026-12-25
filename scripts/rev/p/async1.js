async function thrower() { await 0; throw new Error('x'); }
async function caller() { try { await thrower(); } catch (e) { return 'caught ' + e.message; } }
function inner() { throw new TypeError('sync'); }
function* g() { try { yield 1; } finally { cnt++; } }
let cnt = 0;
async function m() {
  console.log(await caller());
  try { inner(); } catch {}
  try { [1].forEach(inner); } catch {}
  for (const x of g()) { break; }
  await Promise.reject(new Error('r')).catch(() => {});
  new Promise(() => { throw new Error('ex'); }).catch(() => {});
  Promise.resolve().then(() => { throw new Error('then'); }).catch(() => {});
  try { JSON.parse('{'); } catch {}
  try { null.x; } catch {}
  for await (const v of (async function* () { yield 1; })()) { cnt += v; }
  thrower().catch(() => {});
}
m();
