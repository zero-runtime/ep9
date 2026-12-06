// node:vm: a callback made in a context runs later in that context (its realm and sandbox).
const vm = require('node:vm');
const sandbox = { setTimeout, print, x: 1 };
vm.createContext(sandbox);
vm.runInContext(
  'setTimeout(() => print("timer", x, typeof y, [] instanceof Array), 0);' +
    'Promise.resolve().then(() => print("job", x));' +
    'var y = 2; x = 5;',
  sandbox,
);
print('sync', sandbox.x, sandbox.y);
setTimeout(() => print('main timer'), 0);
