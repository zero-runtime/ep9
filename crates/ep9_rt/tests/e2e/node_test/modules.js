// stress-every: 5
'use strict';
// Mocks of modules: `require`, `import`, built-in modules, and what is refused.
const { spawnSync } = require('node:child_process');
const path = require('node:path');
const program = require('../node/lib/program');

const file = path.join(__dirname, 'lib', 'modules.js');
const flag = '--experimental-test-module-mocks';
const { status, stdout, stderr } = spawnSync(process.execPath, [...program, flag, file], { encoding: 'utf8' });
print(stdout, status);
print(/ExperimentalWarning: .*/.exec(stderr)?.[0], /Error: .*/.exec(stderr)?.[0]);
print(typeof require('node:test').mock.module);
