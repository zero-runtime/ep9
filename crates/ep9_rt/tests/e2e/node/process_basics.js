// stress-every: 23
// process (lane L5 stage 3): the lazy global, node:process, and the basic fields.
const EventEmitter = require('events');
const path = require('path');
const d = Object.getOwnPropertyDescriptor(globalThis, 'process');
print('accessor', typeof d.get, typeof d.set, d.enumerable, d.configurable);
print('same', require('process') === process, require('node:process') === process);
print('tag', Object.prototype.toString.call(process), process instanceof EventEmitter);
print('argv', process.argv.length, path.isAbsolute(process.argv[0]), process.argv[1] === __filename);
print('env', typeof process.env, typeof process.env.PATH);
print('platform', process.platform === require('os').platform(), process.arch === require('os').arch());
print('pid', Number.isInteger(process.pid) && process.pid > 0);
print('version', /^v\d+\.\d+\.\d+$/.test(process.version), process.versions.node === process.version.slice(1));
print('cwd', process.cwd() === path.resolve('.'), path.isAbsolute(process.cwd()));
const t = process.hrtime();
print('hrtime', Array.isArray(t), t.length, typeof process.hrtime.bigint());
const dt = process.hrtime(t);
print('hrtime diff', dt[0] >= 0, dt[1] >= 0 && dt[1] < 1e9);
print('exitCode', process.exitCode);
print('write', process.stdout.write('written\n'));
process.nextTick((a, b) => print('tick', a, b), 'x', 'y');
Promise.resolve().then(() => print('job'));
try {
  process.nextTick(5);
} catch (e) {
  print(e.name, e.code);
}
try {
  process.exitCode = 'x';
} catch (e) {
  print(e.name, e.code);
}
process.exitCode = '0';
print('exitCode now', process.exitCode);
print('sync');
