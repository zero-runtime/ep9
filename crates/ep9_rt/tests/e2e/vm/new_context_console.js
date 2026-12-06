// node:vm: a new context has V8's console, whose methods print nothing (no inspector).
const vm = require('node:vm');
print(vm.runInNewContext('typeof console'));
print(vm.runInNewContext('console.log("not printed"); console.error("not printed"); typeof console.log(1)'));
print(vm.runInNewContext('["log", "warn", "error", "info", "debug", "dir", "table", "trace", "time", "count"].every((m) => typeof console[m] === "function")'));
print(vm.runInNewContext('JSON.stringify(Object.getOwnPropertyDescriptor(globalThis, "console").enumerable)'));
const lines = [];
vm.runInNewContext('console.log("given", 1)', { console: { log: (...a) => lines.push(a.join(' ')) } });
print(lines.join('|'));
