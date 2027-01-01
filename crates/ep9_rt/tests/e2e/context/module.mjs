// stress-every: 100
// A context through top-level await and import().
import { AsyncLocalStorage, executionAsyncId, triggerAsyncId, executionAsyncResource } from 'node:async_hooks';

const A = new AsyncLocalStorage();
const ids = () => [executionAsyncId(), triggerAsyncId()].map((id) => (id > 1 ? 'id' : id)).join();
console.log('top', A.getStore(), ids(), executionAsyncResource());
A.enterWith('top');
await 1;
console.log('after await', A.getStore(), ids());
const late = await A.run('importer', () => import('./lib/late.mjs'));
console.log('after import', A.getStore());
late.f();
await late.g();
await A.run('again', async () => {
  await import('./lib/late.mjs');
  console.log('second import', A.getStore());
});
setTimeout(() => console.log('timer', A.getStore(), ids()), 1);
process.on('exit', () => console.log('exit', A.getStore(), ids()));
