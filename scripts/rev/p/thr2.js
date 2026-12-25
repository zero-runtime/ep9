const E = new Error('shared');
async function f() { throw 1; }
async function g() { throw E; }
function h() { throw 1; }
function i() { throw E; }
f().catch(() => {});
try { h(); } catch {}
g().catch(() => {});
try { i(); } catch {}
new Promise(() => { h(); }).catch(() => {});
try { h(); } catch {}
[3, 1].forEach(() => { try { i(); } catch {} });
try { [1].forEach(() => { i(); }); } catch {}
try { i(); } catch {}
const it = { [Symbol.iterator]() { return { next() { throw 1; } }; } };
try { for (const x of it); } catch {}
try { h(); } catch {}
try { Array.from(it); } catch {}
try { h(); } catch {}
Promise.resolve().then(() => { h(); }).catch(() => {});
Promise.resolve().then(() => { h(); }).catch(() => {});
Promise.resolve().then(() => { h(); }).catch(() => { console.log('end'); });
