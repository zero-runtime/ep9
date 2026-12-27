import { parentPort, workerData } from 'node:worker_threads';
await new Promise((resolve) => setTimeout(resolve, 1));
parentPort.postMessage([workerData, import.meta.main, typeof require]);
