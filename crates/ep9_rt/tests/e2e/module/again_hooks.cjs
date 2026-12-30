// stress-every: 7
// A specifier that was asked for many times, then a hook or another `Module._resolveFilename`: node asks them
// for a built-in module each time, and not for a file that `require.cache` has.
// node: 24.22.1
'use strict';
const Module = require('node:module');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const print = (...a) => console.log(...a);
const times = (n, f) => { let last; for (let i = 0; i < n; i++) last = f(i); return last; };

globalThis.runs = 0;
const file = path.join(__dirname, 'lib', 'counted.cjs');
const askOs = () => require('os');
const askNodeOs = () => require('node:os');
const askFile = () => require('./lib/counted.cjs');
const os = times(12, askOs);
const counted = times(12, askFile);
print(times(12, askNodeOs) === os, counted.n);

let asked = [];
const { _resolveFilename } = Module;
Module._resolveFilename = function(request, ...rest) {
  asked.push(request);
  return Reflect.apply(_resolveFilename, this, [request === 'os' ? file : request, ...rest]);
};
print(askOs() === counted, askOs() === counted, askFile() === counted, asked);
Module._resolveFilename = _resolveFilename;
asked = [];
print(askOs() === os, times(12, askOs) === os, asked);

const hook = Module.registerHooks({
  resolve(specifier, context, nextResolve) {
    asked.push(specifier);
    return specifier.endsWith('os') ? { url: pathToFileURL(file).href, shortCircuit: true } : nextResolve(specifier, context);
  },
});
print(askOs() === counted, askNodeOs() === counted, askFile() === counted, asked);
print(times(3, askOs) === counted, asked.length);
hook.deregister();
asked = [];
print(askOs() === os, askNodeOs() === os, askFile() === counted, asked, globalThis.runs);
