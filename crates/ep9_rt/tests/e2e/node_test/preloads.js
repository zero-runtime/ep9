// stress-every: 50
// `--require` and `--import` beside `--test`: with one process for all files they run behind the global setup and their
// hooks belong to the root; with a process for each file the children have them.
// node: 24.22.1
'use strict';
const { spawnSync } = require('child_process'), fs = require('fs'), os = require('os'), path = require('path');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-test-pre-'));
const file = (name, text) => fs.writeFileSync(path.join(dir, name), text);
const say = (s) => `require('fs').appendFileSync(require('path').join(__dirname, 'log.txt'), ${JSON.stringify(s)} + '\\n');`;
file('setup.js', `module.exports.globalSetup = () => { ${say('setup')} }; module.exports.globalTeardown = () => { ${say('teardown')} };`);
file('pre.js', `${say('required')} const t = require('node:test'); t.before(() => { ${say('before of required')} }); t.beforeEach(() => { ${say('beforeEach of required')} });`);
file('pre.mjs', `import { createRequire } from 'module'; import { after } from 'node:test'; const require = createRequire(import.meta.url), __dirname = import.meta.dirname; ${say('imported')} await null; after(() => { ${say('after of imported')} });`);
for (const n of ['a', 'b']) file(`${n}.test.js`, `require('node:test')('${n}', () => { ${say('test ' + n)} });`);
const run = (...args) => {
  const r = spawnSync(process.execPath, ['--test', '--test-reporter=tap', '--test-concurrency=1', '--test-global-setup=./setup.js', ...args, 'a.test.js', 'b.test.js'], { cwd: dir, encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '', NODE_TEST_CONTEXT: undefined } });
  const log = fs.readFileSync(path.join(dir, 'log.txt'), 'utf8').trim().split('\n'); fs.rmSync(path.join(dir, 'log.txt'));
  print(args.join(' '), '=>', r.status, r.stdout.match(/^# (pass|fail) \d+/gm).join(), r.stderr); print('  ' + log.join(', '));
};
for (const way of ['none', 'process']) for (const pre of [['--require=./pre.js'], ['--import=./pre.mjs'], ['-r', './pre.js', '--import', './pre.mjs']]) run(`--test-isolation=${way}`, ...pre);
fs.rmSync(dir, { recursive: true });
