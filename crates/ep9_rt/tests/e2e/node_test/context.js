// stress-every: 11
'use strict';
// The context of a test: its members, `getTestContext`, `waitFor`, plans, own assertions, hooks.
const { run } = require('node:test');
const { inspect } = require('node:util');
const path = require('node:path');

globalThis.say = (...all) => { print(...all.map((v) => (typeof v === 'string' ? v : inspect(v)))); };
const stream = run({ files: [path.join(__dirname, 'lib', 'context.js')], isolation: 'none' });
stream.on('test:fail', ({ name, details }) => { print('fail', name, details.error.cause?.message); });
stream.on('test:summary', ({ counts }) => { print(inspect(counts)); process.exitCode = 0; });
