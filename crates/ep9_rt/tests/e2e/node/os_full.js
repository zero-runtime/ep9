// stress-every: 13
// node:os against itself, and the errors of bad arguments.
const os = require('os');
console.log(Object.keys(os).join());
for (const f of ['hostname', 'homedir', 'tmpdir', 'type', 'version', 'release', 'machine', 'arch', 'platform', 'endianness']) {
  console.log(f, typeof os[f](), os[f]().length > 0, `${os[f]}` === os[f](), os[f].name);
}
console.log(os.uptime() > 0, os.totalmem() > os.freemem(), os.freemem() > 0, os.loadavg().length, os.availableParallelism() > 0);
const cpus = os.cpus();
console.log(cpus.length > 0, Object.keys(cpus[0]).join(), Object.keys(cpus[0].times).join(), typeof cpus[0].speed);
const all = Object.values(os.networkInterfaces()).flat();
console.log(all.every((i) => /^[0-9a-f]{2}(:[0-9a-f]{2}){5}$/.test(i.mac) && i.cidr.startsWith(`${i.address}/`)));
console.log(all.every((i) => (i.family === 'IPv6') === ('scopeid' in i)));
const user = os.userInfo();
console.log(Object.keys(user).join(), Object.getPrototypeOf(user), user.username.length > 0, user.homedir.length > 0);
const bytes = os.userInfo({ encoding: 'buffer' });
console.log(Buffer.isBuffer(bytes.username), bytes.username.toString() === user.username);
console.log(os.userInfo({ encoding: 'hex' }).username === Buffer.from(user.username).toString('hex'));
console.log(typeof os.getPriority(), os.getPriority() === os.getPriority(process.pid));
for (const f of [
  () => os.getPriority('a'),
  () => os.getPriority(1.5),
  () => os.setPriority('a'),
  () => os.setPriority(0, 20),
  () => os.setPriority(0, -21),
  () => os.setPriority(2 ** 40, 0),
]) {
  try {
    f();
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
try {
  os.getPriority(2 ** 22 + 4321);
} catch (e) {
  console.log(e.name, e.code, e.message, JSON.stringify(Object.keys(e.info)), e.info.code, e.syscall, e.errno === e.info.errno);
}
for (const encoding of ['zz', 'hex', 'Buffer', 'UTF-8']) {
  const { username } = os.userInfo({ encoding });
  console.log(encoding, typeof username, Buffer.isBuffer(username));
}
const { constants } = os;
console.log(Object.keys(constants).join(), Object.isFrozen(constants.signals), Object.getPrototypeOf(constants.errno), constants.signals.SIGINT, constants.priority.PRIORITY_LOW);
console.log(constants.errno.ENOENT, constants.errno.EINTR, constants.signals.SIGTERM);
