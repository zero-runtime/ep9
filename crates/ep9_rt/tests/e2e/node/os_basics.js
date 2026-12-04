// node:os, the stage 3 subset.
const os = require('os');
print(os === require('node:os'), JSON.stringify(os.EOL));
print(os.platform() === process.platform, os.arch() === process.arch);
print(['Linux', 'Darwin', 'Windows_NT'].includes(os.type()), os.endianness());
print(os.cpus().length > 0, os.cpus().length === os.availableParallelism());
print(typeof os.homedir(), os.homedir().length > 0, typeof os.tmpdir(), os.tmpdir().endsWith('/'));
