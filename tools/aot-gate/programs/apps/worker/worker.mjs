import { isMainThread, parentPort, workerData } from 'node:worker_threads';
import { work } from './shared.mjs';
parentPort.postMessage({ main: isMainThread, work: work(workerData.n) });
parentPort.on('message', (m) => { if (m === 'end') { parentPort.close(); return; } parentPort.postMessage([m.list.reduce((a, b) => a + b), m.when.getTime(), m.map.get('k')]); });
