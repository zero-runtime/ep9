require('worker_threads').parentPort.postMessage([process.argv[1], __filename, require.main === module]);
