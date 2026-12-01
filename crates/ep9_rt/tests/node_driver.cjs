// Runs one ep9_rt e2e program in node with the globals of ep9rt stage 1. Used by tests/e2e.rs
// (expected_outputs_match_node) to check that every expected output file equals node's output.
//
//   node tests/node_driver.cjs <file.js | file.mjs>
//
// - A .js file runs as a classic script (vm.runInThisContext), as crates/ep9_cli/tests/
//   node_driver.cjs does. This driver is CommonJS (the plan named node_driver.mjs), so after the
//   script node runs the ticks before the promise jobs, as for a CommonJS main and as ep9rt does.
// - A .mjs file runs by import(): its body runs in a job, as the ep9rt module entry does, so
//   its promise jobs run before its ticks.
// - print(...args) and gc(): as crates/ep9_cli/tests/node_driver.cjs.
// - The uncaught rule of ep9rt stage 1. A later callback, job or tick that throws, or a
//   rejection with no handler, ends node at once with exit code 1 (node with no
//   uncaughtException listener), as it ends ep9rt. But an entry that throws (a script, or a
//   module that rejects) is caught here: the driver prints "Uncaught ...", sets exit code 1 and
//   stops every timer and immediate (the ones set before and the ones set after). The ticks
//   and jobs still run, as ep9rt runs one drain (and the ep9 CLI its jobs).
// - A module whose top-level await never settles: exit code 1 (ep9rt), not 0 (node, for an
//   import() from CommonJS).
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const { pathToFileURL } = require('url');

const file = process.argv[2];

globalThis.print = function print(...args) {
  const text = (a) => (typeof a === 'symbol' ? String(a) : `${a}`);
  fs.writeSync(1, args.map(text).join(' ') + '\n');
};
globalThis.gc = function gc() {};

let stopped = false;
// handle -> its clear function, for the timers and immediates that can still run.
const live = new Map();

function wrap(setName, clearName, once) {
  const set = globalThis[setName];
  const clear = globalThis[clearName];
  globalThis[setName] = function (callback, ...rest) {
    // A callback that is not a function: node's TypeError.
    if (typeof callback !== 'function') return set(callback, ...rest);
    if (stopped) return undefined;
    const handle = set(function (...args) {
      if (once) live.delete(handle);
      return callback.apply(this, args);
    }, ...rest);
    live.set(handle, clear);
    return handle;
  };
  globalThis[clearName] = function (handle) {
    live.delete(handle);
    return clear(handle);
  };
}
wrap('setTimeout', 'clearTimeout', true);
wrap('setInterval', 'clearInterval', false);
wrap('setImmediate', 'clearImmediate', true);

function entryThrew(e) {
  const head = e instanceof Error ? `${e.name}: ${e.message}` : String(e);
  fs.writeSync(2, `Uncaught ${head}\n`);
  if (e instanceof Error && typeof e.stack === 'string') {
    fs.writeSync(2, `${e.stack}\n`);
  }
  process.exitCode = 1;
  stopped = true;
  for (const [handle, clear] of live) clear(handle);
  live.clear();
}

if (file.endsWith('.mjs')) {
  let settled = false;
  import(pathToFileURL(path.resolve(file)).href).then(
    () => {
      settled = true;
    },
    (e) => {
      settled = true;
      entryThrew(e);
    },
  );
  process.on('exit', (code) => {
    if (!settled && code === 0) {
      fs.writeSync(2, 'Uncaught Error: the top-level await of the entry never settled\n');
      process.exitCode = 1;
    }
  });
} else {
  try {
    vm.runInThisContext(fs.readFileSync(file, 'utf8'), { filename: file });
  } catch (e) {
    entryThrew(e);
  }
}
