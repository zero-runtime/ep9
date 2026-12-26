// node:child_process: spawnSync, execFileSync and execSync with a child of this same program.
// node: 24.22.1
// stress-every: 400
'use strict';
const { spawnSync, execFileSync, execSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const helper = path.join(__dirname, 'lib', 'child.js');
// (the program `ep9` takes the file after `run`)
const program = /ep9(\.exe)?$/.test(process.execPath) ? ['run', helper] : [helper];
const run = (args, options) => spawnSync(process.execPath, [...program, ...args], { encoding: 'utf8', ...options });
const shown = (r) => JSON.stringify([r.status, r.signal, r.output, r.stdout, r.stderr, r.error && r.error.code, Object.keys(r).join()]);

console.log(shown(run(['both', 3])));
// Each argument comes back as it was (Windows: the quotes of a command line).
const hard = ['', 'a b', '"', 'a"b c', '\\', 'a\\', 'a b\\', '\\"', 'a\\\\"b', '%PATH%', '$HOME', '^&|<>', "'", 'é€𝒳', '\t', '*', '--x=1 2'];
console.log(JSON.stringify(JSON.parse(run(['args', ...hard]).stdout)) === JSON.stringify(hard));
// The environment: only what is given (node adds what Windows needs).
const env = { ...process.env, EP9_A: 'x y', EP9_E: '', EP9_N: 5, EP9_U: undefined };
console.log(run(['env', 'EP9_A', 'EP9_E', 'EP9_N', 'EP9_U'], { env }).stdout);
console.log(run(['env', 'EP9_A', 'HOME'], { env: { EP9_A: '1' } }).stdout);
// The folder.
const same = (a, b) => fs.realpathSync(a.trim()) === fs.realpathSync(b);
console.log(same(run(['cwd']).stdout, process.cwd()), same(run(['cwd'], { cwd: __dirname }).stdout, __dirname));
console.log(run(['cwd'], { cwd: path.join(__dirname, 'nope') }).error.code);
// stdin: a text, bytes, nothing.
console.log(run(['cat'], { input: 'é1' }).stdout, run(['cat'], { input: Buffer.from('ab') }).stdout, run(['cat'], { input: new Uint16Array([0x6261, 0x6463]) }).stdout);
console.log(run(['cat'], { input: '6162', encoding: 'hex' }).stdout, run(['cat']).stdout, run(['cat'], { input: '' }).stdout);
console.log(run(['count'], { input: Buffer.alloc(3e6) }).stdout, run(['later'], { input: Buffer.alloc(3e6) }).stdout);
// The forms of stdio.
console.log(shown(run(['both', 0], { stdio: 'ignore' })), shown(run(['both', 0], { stdio: ['pipe', 'pipe', 'ignore'] })));
console.log(shown(run(['both', 0], { stdio: ['ignore', 'ignore', 'pipe', 'ignore'] })));
console.log('before'); run(['args', 'inherit'], { stdio: 'inherit' }); run(['args', 'fd'], { stdio: ['ignore', 1, 'inherit'] }); console.log('after');
{
  const file = path.join(process.env.TMPDIR || process.env.TEMP || '/tmp', `ep9-child-${process.pid}`);
  const fd = fs.openSync(file, 'w+');
  run(['both', 0], { stdio: ['ignore', fd, fd] });
  fs.closeSync(fd);
  console.log(JSON.stringify(fs.readFileSync(file, 'utf8')));
  console.log(run(['both', 0], { stdio: ['ignore', 98, 1] }).error.code);
  fs.unlinkSync(file);
}
// Too much output, and too long.
const cut = (r) => [r.error && r.error.message.replace(process.execPath, 'EXE'), r.status, r.signal, r.stdout.length >= 1000];
console.log(cut(run(['bytes', 1e6], { maxBuffer: 1000 })), cut(run(['bytes', 1e6], { maxBuffer: 1000, killSignal: 'SIGKILL' })), run(['bytes', 1e6], { maxBuffer: 1e6 }).stdout.length);
console.log(run(['bytes', 1000], { maxBuffer: 0 }).stdout.length, run(['bytes', 2e6], { maxBuffer: Infinity }).stdout.length);
{
  const start = Date.now();
  const r = run(['sleep', 60000], { timeout: 1500 });
  console.log(r.error.code, r.status, r.signal, Date.now() - start < 30000);
  // (the time counts also while bytes come without an end)
  const more = run(['flood'], { timeout: 700, maxBuffer: Infinity });
  console.log(more.error.code, more.status, more.signal, more.stdout.length % 64);
}
// execFileSync and execSync: the output, or an error with the result in it.
const caught = (f) => { try { return f(); } catch (e) { return [e.message.replaceAll(process.execPath, 'EXE').replaceAll(program.join(' '), 'HELPER'), e.code, e.status, e.signal, String(e.stdout), String(e.stderr), typeof e.pid, Object.keys(e).join()]; } };
console.log(execFileSync(process.execPath, [...program, 'args', 'a']), execFileSync(process.execPath, [...program, 'args', 'a'], { encoding: 'utf8' }));
console.log(caught(() => execFileSync(process.execPath, [...program, 'both', 4], { stdio: 'pipe' })));
console.log(caught(() => execFileSync(process.execPath, [...program, 'both', 5], { stdio: 'pipe', argv0: 'named' }))[0]);
console.log(caught(() => execFileSync('ep9-no-such-program', ['a', 'b'])));
console.log(execSync('echo one two').toString().trim(), execSync('echo three', { encoding: 'utf8' }).trim());
console.log(caught(() => execSync('exit 7', { stdio: 'pipe' })));
console.log(execSync(`"${process.execPath}" ${program.join(' ')} cat`, { input: 'in the shell' }).toString());
{
  const { error, ...rest } = spawnSync('ep9-no-such-program', ['a']);
  console.log(rest, error.message, error.code, error.syscall, error.path, error.spawnargs, error instanceof Error, Object.keys(error).join());
}
