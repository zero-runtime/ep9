// Runs one ep9_rt e2e program in node with the globals of ep9rt stage 2. Used by tests/e2e.rs
// (expected_outputs_match_node) to check that every expected output file equals node's output.
//
//   node tests/node_driver.cjs <file.js | file.mjs | file.cjs>
//
// - The format is node's rule R4, as ep9rt's: .mjs an ES module, .cjs CommonJS, .js by the
//   "type" of the nearest package.json ("module": an ES module, else CommonJS).
// - A CommonJS file runs by require() (its module is not require.main here; the programs do
//   not read require.main of the entry). This driver is CommonJS (the plan named
//   node_driver.mjs), so after the file node runs the ticks before the promise jobs, as for a
//   CommonJS main and as ep9rt does.
// - An ES module runs by import() of a data: wrapper module that imports it and exports
//   nothing, as the ep9rt module entry does: its body runs in a job, so its promise jobs run
//   before its ticks, and the promise resolves with the wrapper's empty namespace, so a `then`
//   export of the entry is not called (as node's direct entry; Codex r1 F3).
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

// Rule R4: the format of the entry file.
function isEsm(f) {
  if (f.endsWith('.mjs')) return true;
  if (f.endsWith('.cjs')) return false;
  for (let dir = path.dirname(path.resolve(f)); ; dir = path.dirname(dir)) {
    const pj = path.join(dir, 'package.json');
    if (fs.existsSync(pj)) {
      try {
        return JSON.parse(fs.readFileSync(pj, 'utf8')).type === 'module';
      } catch {
        return false;
      }
    }
    if (path.dirname(dir) === dir) return false;
  }
}

if (isEsm(file)) {
  let settled = false;
  const url = pathToFileURL(path.resolve(file)).href;
  const wrapper = `import ${JSON.stringify(url)};`;
  import('data:text/javascript,' + encodeURIComponent(wrapper)).then(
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
    require(path.resolve(file));
  } catch (e) {
    entryThrew(e);
  }
}
