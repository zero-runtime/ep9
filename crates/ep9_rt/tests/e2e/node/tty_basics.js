// stress-every: 17
// node:tty without a terminal: tests/stdio.rs has the tests with one.
const tty = require('tty');
const { Socket } = process.stdout instanceof require('stream').Duplex ? { Socket: process.stdout.constructor } : {};
console.log(Object.keys(tty).join(), tty.isatty.length, tty.ReadStream.length, tty.WriteStream.length);
console.log([0.5, -1, '1', NaN, 2 ** 31, undefined, null, 77].map((fd) => tty.isatty(fd)).join());
console.log(Object.keys(tty.WriteStream.prototype).join(), tty.WriteStream.prototype.isTTY);
console.log(Object.keys(tty.ReadStream.prototype).join());
for (const f of [() => new tty.WriteStream(-1), () => tty.ReadStream(1.5), () => new tty.ReadStream('a')]) {
  try {
    f();
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
const depth = (env) => tty.WriteStream.prototype.getColorDepth(env);
for (const env of [
  { FORCE_COLOR: '' }, { FORCE_COLOR: '0' }, { FORCE_COLOR: '1' }, { FORCE_COLOR: 'true' }, { FORCE_COLOR: '2' }, { FORCE_COLOR: '3' }, { FORCE_COLOR: 'x' },
  { NO_COLOR: '1' }, { NODE_DISABLE_COLORS: '1' }, { TERM: 'dumb' },
]) {
  console.log(JSON.stringify(env), depth(env));
}
const depths = [
  { COLORTERM: 'truecolor' }, { TERM: 'xterm-256color' }, { TMUX: '1' }, { CI: '1' }, { CI: '1', TEAMCITY_VERSION: '1.0.0' },
  { TEAMCITY_VERSION: '9.1.0' }, { TERM: 'xterm' }, { CI: '1', GITHUB_ACTIONS: '1' }, { TERM_PROGRAM: 'iTerm.app', TERM_PROGRAM_VERSION: '3.0' },
  { TERM_PROGRAM: 'HyperTerm' }, { TERM_PROGRAM: 'Apple_Terminal' }, { TERM: 'xterm-truecolor' }, { TERM: 'xterm-256' }, { COLORTERM: '24bit' },
  { TERM: 'linux' }, { TERM: 'vt100' }, { TERM: 'unknown' },
].map(depth).join();
// Windows 10 and later have 24 bits in each of these cases.
const windows = depths === Array(17).fill(24).join();
console.log(process.platform === 'win32' && windows ? '24,8,24,1,1,4,4,24,24,24,8,24,8,24,4,4,1' : depths);
const { hasColors } = tty.WriteStream.prototype;
const s = { getColorDepth: depth };
console.log(hasColors.call(s, 16, { FORCE_COLOR: '1' }), hasColors.call(s, 256, { FORCE_COLOR: '1' }), hasColors.call(s, { FORCE_COLOR: '3' }));
for (const bad of ['a', 1, 2.5]) {
  try {
    hasColors.call(s, bad);
    console.log('no error', bad);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
