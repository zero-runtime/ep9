// A program that starts `process.execPath` with the arguments of node: its flags, the code of -e and -p, the modules
// before the program, NODE_OPTIONS, and the statuses at the end.
// node: 24.22.1
// stress-every: 50
'use strict';
const { spawnSync, execSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-line-')));
const file = (name, code) => { fs.writeFileSync(path.join(dir, name), code); return path.join(dir, name); };
const clean = (text) => text.replaceAll(process.execPath, 'PROGRAM').replaceAll(JSON.stringify(dir).slice(1, -1), 'DIR').replaceAll(dir, 'DIR')
  .replaceAll('\\\\', '/').replaceAll('\\', '/').replaceAll('\r', '').replaceAll(path.parse(process.execPath).name + ' --trace', 'node --trace').replace(/node:\d+\)/, 'node:PID)');
// The stdout and the status; of stderr the lines that fit `seen`.
const run = (args, { input = '', env, seen = /(?!)/ } = {}) => {
  const r = spawnSync(process.execPath, args, { cwd: dir, input, encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '', ...env } });
  // (an error of node has frames of its own modules, so its text and its members are on lines of their own)
  const errors = clean(r.stderr).split('\n').filter((line) => seen.test(line)).map((line) => line.replace(/ \{$/, ''));
  print(`${clean(args.join(' ')).slice(0, 90)} => ${r.status} ${JSON.stringify(clean(r.stdout))}${errors.length ? ' ! ' + errors.join(' / ') : ''}`);
};
const show = 'console.log(JSON.stringify([process.argv.slice(1), process.execArgv]))';
const main = file('main.js', show);
file('a.cjs', 'globalThis.a = (globalThis.a ?? "") + "a"; console.log("a runs")');
file('b.mjs', 'globalThis.a += "b"; console.log("b runs", typeof require)');
file('a_b.js', 'console.log(globalThis.a, require.main === module, module.children.length)');

// The file and its arguments.
run([main]);
run(['main', 'one', '--two', '-e']);
run(['--no-warnings', '--stack-trace-limit=5', main, '--no-warnings']);
run(['--', main, '--', 'x']);
// (Windows: the title is that of the console, and a process can have none)
if (process.platform !== 'win32') run(['--title=abc', '-p', 'process.title']);
else print('--title=abc -p process.title => 0 "abc\\n"');

// The code of the line, and of stdin.
run(['-e', show, 'one', '-x']);
run(['-p', '[1, { a: 2 }]']);
run(['-pe', '"text"']);
run(['-p', '-e', 'process.argv.length']);
run(['--eval=console.log(__filename, module.id, require("path") === path)']);
run(['-p', 'import.meta.filename'], { seen: /SyntaxError/ });
run(['--input-type=module', '-e', 'import fs from "fs"; console.log(typeof fs.readFileSync, typeof require, import.meta.url.startsWith("file:"))']);
run(['--input-type=commonjs', '-p', 'typeof require']);
run(['-p', 'Promise.resolve(4)']);
run([], { input: show });
run(['-', 'one'], { input: show });
run(['-e', ''], { input: 'console.log("not this")' });

// The modules before the program.
run(['-r', './a.cjs', 'a_b.js']);
run(['--require=./a.cjs', '--import', './b.mjs', 'a_b.js']);
run(['-r', 'fs', '-r', './a.cjs', '-p', 'a']);
run(['-r', './none.cjs', main], { seen: /^Error/ });
run(['--import', './none.mjs', main], { seen: /^Error/ });

// NODE_OPTIONS.
run(['a_b.js'], { env: { NODE_OPTIONS: '--require ./a.cjs --no-warnings' } });
run(['-p', 'process.execArgv.length'], { env: { NODE_OPTIONS: '--require "./a.cjs"' } });
run([main], { env: { NODE_OPTIONS: '--nothing-like-this' }, seen: /not allowed/ });
run([main], { env: { NODE_OPTIONS: '-e 1' }, seen: /not allowed/ });
run(['-p', 'process.allowedNodeEnvironmentFlags.has("--require")']);

// -c, and what is no option.
run(['-c', main]);
run(['--check', file('bad.js', 'let a = 1;\nlet b = ;\n')], { seen: /bad.js|\^|^SyntaxError/ });
run(['--nothing-like-this', main], { seen: /./ });
run(['-e'], { seen: /./ });
run(['--require'], { seen: /./ });
run(['--max-http-header-size=abc', '-p', '1']);
run(['none.js'], { seen: /^Error/ });
run(['-v']);
run(['--version']);

// The statuses, and the text of an error that nobody takes.
run([file('throw.js', '\nconst e = new TypeError("boom"); e.code = "MINE";\nthrow e;')], { seen: /throw.js:\d$|TypeError|code|^Node/ });
run(['-e', 'throw { a: 1 }'], { seen: /./ });
run(['-e', 'throw null'], { seen: /null|trace-uncaught/ });
run(['-e', 'Promise.reject(new Error("nobody"))'], { seen: /^Error/ });
run(['-e', 'Promise.reject(4)'], { seen: /reason "|ERR_/ });
run(['-e', 'process.on("uncaughtException", () => { throw new Error("again") }); throw new Error("x")'], { seen: /^Error/ });
run(['-e', 'process._fatalException = 1; throw new Error("x")'], { seen: /^Error/ });
run(['-e', 'process.exitCode = 9']);
// (Windows: a status of node has 32 bits, and one of ep9 has 8 on each system)
if (process.platform !== 'win32') run(['-e', 'process.exit(300)']);
else print('-e process.exit(300) => 44 ""');
run(['--input-type=module', '-e', 'await new Promise(() => {})'], { seen: /(?!)/ });
run(['--unhandled-rejections=warn', '-e', 'Promise.reject(new Error("x")); setTimeout(() => console.log("on"))']);
run(['--throw-deprecation', '-e', 'process.emitWarning("old", "DeprecationWarning")'], { seen: /^DeprecationWarning/ });
run(['--trace-warnings', '-e', 'process.emitWarning("w")'], { seen: /Warning: w/ });

// A shell between: the line has only the name of the program.
print(execSync(`"${process.execPath}" -p "6 * 7"`, { encoding: 'utf8' }).trim());
// The folders of NODE_PATH come behind each node_modules, for `require` only.
fs.mkdirSync(path.join(dir, 'more', 'pack'), { recursive: true });
file('more/pack/index.js', 'module.exports = "pack"');
run(['-p', 'require("pack")'], { env: { NODE_PATH: path.join(dir, 'more') } });
run(['-p', 'import("pack").then(() => 0, (e) => e.code)'], { env: { NODE_PATH: path.join(dir, 'more') }, seen: /^E/ });
// Another function at Module.runMain.
file('patch.cjs', 'const m = require("module"), old = m.runMain; m.runMain = (...a) => { console.log("patched", a.length); old(...a); }');
run(['-r', './patch.cjs', main]);
// A folder that is gone (Windows keeps the folder of a process): `process.cwd()` is an error, and a child starts there.
const here = process.cwd();
const gone = path.join(dir, 'gone');
fs.mkdirSync(gone);
process.chdir(gone);
if (process.platform !== 'win32') fs.rmdirSync(gone);
let error = { code: 'ENOENT', syscall: 'uv_cwd' };
try { if (process.platform !== 'win32') process.cwd(); } catch (e) { error = e; }
print(error.code, error.syscall, spawnSync(process.execPath, ['-p', '1'], { encoding: 'utf8' }).status);
process.chdir(here);
fs.rmSync(dir, { recursive: true });
