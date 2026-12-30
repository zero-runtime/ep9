const { parentPort, workerData } = require('worker_threads');
parentPort.postMessage([workerData, require.main === module, process.argv.slice(2), process.argv[1] === __filename]);
