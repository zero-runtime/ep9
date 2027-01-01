// A worker with a module of its own and one that both threads load.
import { Worker, isMainThread, threadId } from 'node:worker_threads';
import { once } from 'node:events';
import { work } from './shared.mjs';

console.log('main', isMainThread, threadId, work(2000));
const worker = new Worker(new URL('./worker.mjs', import.meta.url), { workerData: { n: 2000 } });
const answers = []; worker.on('message', (m) => answers.push(m));
worker.postMessage({ list: [1, 2, 3], when: new Date(0), map: new Map([['k', 1n]]) }); worker.postMessage('end');
const [code] = await once(worker, 'exit'); console.log(answers, code);
const shared = new Int32Array(new SharedArrayBuffer(8));
const pair = [0, 1].map((i) => new Worker(new URL('./adder.mjs', import.meta.url), { workerData: { shared, i } }));
await Promise.all(pair.map((w) => once(w, 'exit'))); console.log('shared', shared[0], shared[1]);
const bad = new Worker(new URL('./bad.mjs', import.meta.url)); const [error] = await once(bad, 'error'); console.log('bad:', error.message);
