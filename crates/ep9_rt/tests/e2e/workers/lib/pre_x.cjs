// -r of own_options.js
require('fs').writeSync(1, 'x in ' + require('worker_threads').threadId + '\n');
