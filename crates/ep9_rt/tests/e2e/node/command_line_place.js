// The rest of the command line of node: a path with `..`, an empty name of a file, types in the code of -e, an option of
// -e beside a file, and the place that the report of an uncaught error shows.
// node: 24.22.1
// stress-every: 50
'use strict';
const { spawnSync, fork } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-place-')));
fs.mkdirSync(path.join(dir, 'in'));
const file = (name, code) => { fs.writeFileSync(path.join(dir, name), code); return path.join(dir, name); };
const clean = (text) => text.replaceAll(process.execPath, 'PROGRAM').replaceAll(dir, 'DIR').replaceAll('\\', '/').replaceAll('\r', '');
const run = (args, { input = '', lines = 0, cwd = dir, env } = {}) => {
  const r = spawnSync(process.execPath, args, { cwd, input, encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '', ...env } });
  const errors = clean(r.stderr).split('\n').slice(0, lines).map((line) => line.replace(/loader:\d+$/, 'loader').replace(/ \{$/, ''));
  print(`${clean(args.join(' ')).slice(0, 90)} => ${r.status} ${JSON.stringify(clean(r.stdout))}${errors.length ? ' ! ' + errors.join(' / ') : ''}`);
};

// `path.resolve` makes the name of the program.
file('main.js', 'console.log(process.argv[1] === __filename, process.argv.slice(2).join())');
run(['in/.././main.js', 'a']);
run(['../main.js'], { cwd: path.join(dir, 'in') });
run(['in/../none.js'], { lines: 5 });
run([''], { input: 'console.log(process.argv.length, process.argv[1] === "")' });
run(['-p', ''], { input: 'console.log("not this")' });

// Types in a text that is no file; an option for such a text beside a file.
run(['-p', 'let a: number = 5; a']);
run(['-e', 'import fs from "fs"; const a: string = typeof fs.read; console.log(a)']);
run(['--input-type=module-typescript', '-e', 'const a: number = 6; console.log(a, typeof require)']);
run(['--input-type=commonjs-typescript', '-e', 'const a: number = 7; console.log(a, typeof require)']);
run([], { input: 'const a: number = 8; console.log(a)' });
run(['--no-strip-types', '-e', 'let a: number = 5;'], { lines: 5 });
run(['--input-type=commonjs', '-e', 'let a: number = 5;'], { lines: 5 });
run(['--input-type=module', 'main.js']);
run(['--input-type=module', file('a.mjs', 'console.log("does not run")')]);
run(['--disable-proto=other', '-p', '1'], { lines: 1 });

// A module of -r knows that it is one; the program does not run again if it was one.
file('early.js', 'console.log(module.isPreloading, module.id === ".")');
run(['-r', './early.js', '-p', 'module.isPreloading']);
run(['-r', './early.js', 'early.js']);

// The variable of the channel is left, and a program between has closed the descriptor.
run(['-p', 'process.connected'], { env: { NODE_CHANNEL_FD: '99' } });

// The place is that of the `throw`, also if a part of the library was between.
const calls = ['setTimeout(f)', 'setImmediate(f)', 'process.nextTick(f)',
  'const e = new (require("events"))(); e.on("a", () => {}); e.on("a", f); e.emit("a")',
  'new (require("async_hooks").AsyncResource)("x").runInAsyncScope(f)',
  'new (require("async_hooks").AsyncLocalStorage)().run(1, f)'];
for (const call of calls) run([file('throws.js', `const made = new Error("made");\nfunction f() {\n  throw made;\n}\n${call};`)], { lines: 3 });
run([], { input: 'let a = 1;\nthrow new Error("from stdin");', lines: 3 });

// `[...execArgv]` of a value that is no list.
for (const execArgv of [true, 1, {}]) {
  try { fork(path.join(dir, 'main.js'), { execArgv }); } catch (e) { print(e.name, e.message); }
}
// (`run` is a command of ep9, and not behind a fork or spawn of process.execPath)
file('run.js', 'console.log("the file run", process.argv[2])');
run(['run', 'two']);
fork(path.join(dir, 'main.js'), { execArgv: new Set(['--no-warnings']), silent: true }).on('exit', (code) => {
  print(code);
  const child = fork('run', ['one'], { cwd: dir, silent: true });
  child.stdout.on('data', (text) => print(clean(String(text)).trim()));
  child.on('close', () => fs.rmSync(dir, { recursive: true }));
});
