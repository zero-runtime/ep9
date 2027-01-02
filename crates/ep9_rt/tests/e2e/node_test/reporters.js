// stress-every: 61
'use strict';
// What each reporter writes for the events of `lib/mixed.js`. No line has a time, a path or a frame of a stack.
const { run } = require('node:test');
const reporters = require('node:test/reporters');
const { Readable } = require('node:stream');
const path = require('node:path');

// (a place is shown from the folder of the process)
process.chdir(__dirname);

const slashes = (text) => text.replaceAll('\\\\', '/').replaceAll('\\', '/');
const clean = (text) => slashes(text)
  .replaceAll(slashes(__dirname), 'DIR')
  .replace(/duration_ms:? [\d.]+/g, 'duration_ms')
  .replace(/\(\d+(\.\d+)?ms\)/g, '(ms)')
  .replace(/(time|timestamp|hostname)="[^"]*"/g, '$1')
  .split('\n')
  .filter((line) => !/^\s*(at |async |stack: |`?\)?\s*$)/.test(line) && !/^\s*\[?Error \[ERR_TEST_FAILURE\]/.test(line))
  .join('\n');

(async () => {
  const events = [];
  const files = [path.join(__dirname, 'lib', 'mixed.js')];
  for await (const event of run({ files, isolation: 'none' })) events.push(event);
  for (const name of ['dot', 'tap', 'junit', 'spec']) {
    const from = Readable.from(events);
    const out = name === 'spec' ? from.pipe(new reporters.spec()) : reporters[name](from);
    let text = '';
    for await (const part of out) text += part;
    print(`===== ${name}\n${clean(text)}`);
  }
  print(Object.keys(reporters).join(), typeof reporters.lcov, typeof reporters.spec);
})();
