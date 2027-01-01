import { AsyncLocalStorage } from 'node:async_hooks';
const C = new AsyncLocalStorage();
console.log('late', C.getStore());
await 1;
C.enterWith('module');
await new Promise((r) => { setTimeout(r, 1); });
console.log('late 2', C.getStore());
export function f() { console.log('f', C.getStore()); }
export async function g() { await 1; console.log('g', C.getStore()); }
