// The differences of `process` in a worker thread: node's
// lib/internal/bootstrap/switches/is_not_main_thread.js and lib/internal/process/worker_thread_only.js
// (v24.22.1). Written for ep9, with node's texts; not a copy of node's code.
//
// The completion value is a function (process, n) -> undefined. node/worker.rs calls it when a worker
// makes `process`. n holds execArgv (an array) and errors(). The streams of a worker are in lib/tty.js.
(function (process, n) {
  'use strict';

  const ERR_WORKER_UNSUPPORTED_OPERATION = n.errors().makeNodeErrorWithCode(TypeError,
    'ERR_WORKER_UNSUPPORTED_OPERATION', (what) => `${what} is not supported in workers`);

  function unavailable(name) {
    function unavailableInWorker() {
      throw new ERR_WORKER_UNSUPPORTED_OPERATION(`process.${name}()`);
    }
    unavailableInWorker.disabled = true;
    return unavailableInWorker;
  }

  process.execArgv = n.execArgv;
  process.abort = unavailable('abort');
  process.chdir = unavailable('chdir');
  if (process.platform !== 'win32') {
    for (const name of ['initgroups', 'setegid', 'seteuid', 'setgid', 'setgroups', 'setuid'])
      process[name] = unavailable(name);
  }
  if (typeof process.umask === 'function') {
    const read = process.umask;
    process.umask = function umask(mask) {
      // process.umask() is a read-only operation in workers.
      if (mask !== undefined) throw new ERR_WORKER_UNSUPPORTED_OPERATION('Setting process.umask()');
      return Reflect.apply(read, process, []);
    };
  }
})
