// Top-level await: the order of modules that wait, await of values and rejections, for await.
import { log } from './log.mjs';
import { slow } from './slow.mjs';
import { quick } from './quick.mjs';

log('main starts', slow, quick);
const first = await 5;
const second = await new Promise((r) => setTimeout(() => r(first + 1), 2));
log('values', first, second);
try { await Promise.reject(new RangeError('no')); } catch (e) { log(e.name, e.message); }
for await (const x of [1, Promise.resolve(2), 3]) log('x', x);
const label = await (async () => { await null; return 'arrow'; })();
log(label);
export const tail = await Promise.all([1, 2].map(async (x) => x * (await second)));
log('tail', tail.join());
if (await false) log('never'); else log('else');
