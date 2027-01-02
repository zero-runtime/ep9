// stress-every: 31
'use strict';
// The command line with `--test`: which files run, in which form, with which end.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const program = require('../node/lib/program');

const from = path.join(__dirname, 'lib', 'command');
// (on Windows the folder can have another case than its true name)
const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), 'command-')));
fs.cpSync(from, dir, { recursive: true });
const slashes = (text) => text.replaceAll('\\\\', '/').replaceAll('\\', '/');
const clean = (text) => slashes(text)
  .replaceAll(slashes(dir), 'DIR')
  .replaceAll('\r', '')
  .replace(/\(\d+(\.\d+)?ms\)/g, '(ms)')
  .replace(/duration_ms:? .*/g, 'duration_ms')
  .replace(/"duration_ms.*/g, '')
  .replace(/(time|timestamp|hostname)="[^"]*"/g, '$1')
  .split('\n')
  .filter((line) => !/^\s*(at |async |$)|\(node:|\(Use /.test(line))
  .join('\n');

const env = { ...process.env };
delete env.NODE_TEST_CONTEXT;
const run = (...args) => {
  const { status, signal, stdout, stderr } = spawnSync(process.execPath, [...program, ...args], { cwd: dir, env, encoding: 'utf8' });
  print(`===== ${args.join(' ')}: ${status} ${signal}\n${clean(stdout)}`);
  print('stderr:', clean(stderr).split('\n').filter((line) => !/Warning|^\(Use/.test(line)).join('\n'));
};
const tap = '--test-reporter=tap';
const one = '--test-concurrency=1';

run('--test', tap, one);
run('--test', one, tap, 'other/**/*.js', 'test/*.js');
run('--test', tap, 'nothing/*.js');
run('--test', tap, 'nothing.js');
run('--test', tap, one, '--test-name-pattern=first', '--test-name-pattern', '/IN+er/i', 'test/one.js');
run('--test', tap, '--test-skip-pattern=fails', 'test/one.js');
run('--test', tap, '--test-only', 'other/two.test.mjs');
run('--test', tap, '--test-shard=2/3', one);
run('--test', tap, '--test-isolation=none', 'other/two.test.mjs', 'test/one.js');
run('--test', tap, '--test-global-setup=./other/setup.js', 'other/three_test.cjs');
run('--test', '--test-reporter=./other/reporter.js', '--test-reporter=dot',
    '--test-reporter-destination=stdout', '--test-reporter-destination=out.txt', 'test/one.js');
print(clean(fs.readFileSync(path.join(dir, 'out.txt'), 'utf8')));
run('--test', '--test-rerun-failures=state.json', tap, 'test/one.js');
run('--test', '--test-rerun-failures=state.json', tap, 'test/one.js');
print(clean(fs.readFileSync(path.join(dir, 'state.json'), 'utf8')));
run('--test-reporter=tap', 'other/three_test.cjs', 'an argument');
run('--test', '--test-force-exit', tap, 'other/three_test.cjs');
for (const flag of ['--test-concurrency=a', '--test-timeout=5000000x', '--test-random-seed=1.5']) {
  run('--test', tap, flag, 'other/three_test.cjs');
}
// (the text that a program writes when it stops, and its code for wrong flags, are its own)
for (const bad of [
  '--test-shard=3/2', '--test-shard=a', '--test-isolation=x', '--test-name-pattern=/(/', '--test-reporter=',
  '--test-reporter-destination=stdout', '--test-timeout=-1', '--test-concurrency=-1', '--test-random-seed=-1',
]) {
  const { status, stderr } = spawnSync(process.execPath, [...program, '--test', bad, 'x.js'], { cwd: dir, env, encoding: 'utf8' });
  // (an error with no line of a stack has the `{` of its fields behind its message)
  print(bad, status !== 0, /(\w+Error \[|--\S+ requires|invalid value).*/.exec(stderr)?.[0].replace(/ \{$/, ''));
}
fs.rmSync(dir, { recursive: true });
