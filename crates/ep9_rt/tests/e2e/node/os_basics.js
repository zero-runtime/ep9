// stress-every: 11
// node:os, the stage 3 subset.
const os = require('os');
// os.EOL and the separator differ by platform in node too: the lines print whether each is
// the one of this platform.
const win = process.platform === 'win32';
print(os === require('node:os'), os.EOL === (win ? '\r\n' : '\n'));
print(os.platform() === process.platform, os.arch() === process.arch);
print(['Linux', 'Darwin', 'Windows_NT'].includes(os.type()), os.endianness());
print(os.cpus().length > 0, os.cpus().length === os.availableParallelism());
print(typeof os.homedir(), os.homedir().length > 0, typeof os.tmpdir(), /[\\/]$/.test(os.tmpdir()));
