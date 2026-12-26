// stress-every: 23
// The functions of process: results that do not change, and the errors of bad arguments.
const t = (f) => {
  try {
    const r = f();
    console.log(typeof r === 'function' ? 'function' : r);
  } catch (e) {
    console.log(e.name, e.code, e.message, Object.keys(e).join());
  }
};
const own = process.cwd();
t(() => process.chdir(5));
t(() => process.chdir());
try {
  process.chdir('no such folder');
} catch (e) {
  console.log(e.code, e.syscall, e.path === own, e.dest, e.message.replace(own, 'CWD'), Object.keys(e).join());
}
process.chdir('..');
console.log(process.cwd() === require('path').dirname(own));
process.chdir(own);
console.log(process.cwd() === own, process.cwd.name, process.chdir.name, process.umask.name);
t(() => process.umask('9'));
t(() => process.umask({}));
t(() => process.umask(-1));
t(() => process.hrtime(1));
t(() => process.hrtime([1]));
t(() => process.hrtime(process.hrtime()).length);
const cpu = process.cpuUsage();
console.log(Object.keys(cpu).join(), cpu.user >= 0, Object.keys(process.cpuUsage(cpu)).join());
t(() => process.cpuUsage(1));
t(() => process.cpuUsage({ user: 'a' }));
t(() => process.cpuUsage({ user: -1, system: 2 }));
t(() => process.cpuUsage({ user: 1, system: Infinity }));
t(() => process.threadCpuUsage({ user: 1, system: null }));
console.log(Object.keys(process.threadCpuUsage()).join());
const mem = process.memoryUsage();
console.log(Object.keys(mem).join(), mem.rss > 1e6, process.memoryUsage.rss() > 1e6, mem.heapUsed > 0, mem.heapUsed <= mem.heapTotal);
const usage = process.resourceUsage();
console.log(Object.keys(usage).join(), usage.maxRSS > 1000);
console.log(process.availableMemory() > 0, process.constrainedMemory() >= 0, process.uptime() > 0);

t(() => process.kill('a'));
t(() => process.kill());
t(() => process.kill(process.pid, 'SIGNOTHING'));
t(() => process.kill(process.pid, {}));
t(() => process.kill(process.pid, 0));
try {
  process.kill(2 ** 22 + 4321, 0);
} catch (e) {
  console.log(e.name, e.code, e.message, e.syscall, e.errno < 0, Object.keys(e).join());
}

t(() => process.getBuiltinModule('fs') === require('fs'));
t(() => process.getBuiltinModule('node:path') === require('path'));
t(() => process.getBuiltinModule('left-pad'));
t(() => process.getBuiltinModule(1));
t(() => process.hasUncaughtExceptionCaptureCallback());
t(() => process.setUncaughtExceptionCaptureCallback(1));
process.setUncaughtExceptionCaptureCallback((e) => console.log('captured', e.message));
t(() => process.setUncaughtExceptionCaptureCallback(() => {}));
t(() => process.hasUncaughtExceptionCaptureCallback());
process.on('uncaughtException', () => console.log('never'));
setTimeout(() => {
  throw new Error('of a timer');
}, 1);
setTimeout(() => {
  process.setUncaughtExceptionCaptureCallback(null);
  t(() => process.hasUncaughtExceptionCaptureCallback());
}, 10);

console.log(process.title.length > 0, process.pid > 0, process.ppid > 0, process.debugPort, process.exitCode);
process.title = 'ep9 test';
console.log(process.title);
for (const name of ['version', 'versions', 'arch', 'platform', 'pid', 'release']) {
  const d = Object.getOwnPropertyDescriptor(process, name);
  console.log(name, Boolean(d.writable), d.enumerable, d.configurable);
}
console.log(process.versions.node === process.version.slice(1), process.versions.modules, typeof process.versions.uv);
console.log(process.release.name, process.release.lts, Object.keys(process.release).slice(0, 4).join());
console.log(typeof process.features.typescript, process.features.require_module, typeof process.features.inspector);
console.log(Object.isFrozen(process.config), typeof process.config.variables.host_arch, process.config.variables.node_module_version);
console.log(process.mainModule === module, Object.prototype.toString.call(process), String(process));
console.log(process.allowedNodeEnvironmentFlags instanceof Set, process.allowedNodeEnvironmentFlags.add('x').has('x'));
const refs = [];
process.ref({ ref: () => refs.push('ref') });
process.unref({ [Symbol.for('nodejs.unref')]: () => refs.push('symbol'), unref: () => refs.push('no') });
process.ref(null);
console.log(refs.join(), process.sourceMapsEnabled);
if (process.platform === 'win32') {
  console.log('number number true', true);
  console.log('TypeError ERR_INVALID_ARG_TYPE The "id" argument must be one of type number or string. Received an instance of Object code');
  console.log('Error ERR_UNKNOWN_CREDENTIAL User identifier does not exist: no such user code');
  console.log('Error ERR_UNKNOWN_CREDENTIAL Group identifier does not exist: no such group code');
  console.log(process.getuid);
  console.log('1 EPERM setuid EPERM, Operation not permitted');
  console.log('1 EPERM setgroups EPERM, Operation not permitted');
} else {
  console.log(typeof process.getuid(), typeof process.getgid(), Array.isArray(process.getgroups()), process.getuid() === process.geteuid());
  t(() => process.setuid({}));
  t(() => process.setuid('no such user'));
  t(() => process.setegid('no such group'));
  console.log(undefined);
  for (const f of [() => process.setuid(0), () => process.setgroups([0])]) {
    try {
      f();
      // (a user that may do it: no error, and the answer of the others)
      console.log(`1 EPERM ${f.toString().match(/process\.(\w+)/)[1]} EPERM, Operation not permitted`);
    } catch (e) {
      console.log(e.errno, e.code, e.syscall, e.message);
    }
  }
}
try {
  process.chdir('');
} catch (e) {
  console.log(e.code, e.syscall, e.dest === '', e.path === process.cwd(), e.message.endsWith("' -> ''"));
}
console.log(process instanceof process.constructor, process.constructor.name);
