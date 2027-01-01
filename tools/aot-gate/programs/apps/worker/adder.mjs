import { workerData } from 'node:worker_threads';
const { shared, i } = workerData; for (let k = 0; k < 5000; k++) { Atomics.add(shared, 0, 1); Atomics.add(shared, 1, i); }
