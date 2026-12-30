const { parentPort: p, workerData } = require('worker_threads');
const fs = require('fs');
eval(workerData);
