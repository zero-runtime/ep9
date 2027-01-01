// stress-every: 200
// What a hook throws goes to stderr once, the listeners of 'exit' run, and the process ends with 1.
'use strict';
const { createHook } = require('node:async_hooks');
const { spawnSync } = require('child_process');
const { writeSync } = require('fs');
const say = (...a) => writeSync(1, a.join(' ') + '\n');
const program = [...require('../node/lib/program'), __filename];
const values = {
  null: null, undefined, number: 5, symbol: Symbol('foo'), object: { a: 1 },
  stack: { stack: 'its own stack' }, error: new TypeError('of a hook'),
};
const events = ['init', 'before', 'after', 'destroy', 'promiseResolve'];
const [event, name, what] = process.argv.slice(-3);
if (events.includes(event)) {
  process.on('exit', (code) => say('exit', code));
  process.on('uncaughtException', () => say('never'));
  createHook({ [event]() { throw values[name]; } }).enable();
  if (what === 'timer') {
    setTimeout(() => say('timer'), 1);
  } else {
    new Promise((resolve) => resolve()).then(() => say('job')).then(() => setImmediate(() => {}));
  }
} else {
  for (const event of events) {
    for (const name of Object.keys(values)) {
      if (name !== 'null' && name !== 'error' && event !== 'before') continue;
      for (const what of ['timer', 'promise']) {
        if (what === 'timer' && event === 'promiseResolve') continue;
        const { status, stdout, stderr } = spawnSync(process.execPath, [...program, event, name, what], { encoding: 'utf8' });
        // (not the lines of the stack; node on Windows ends a line with \r\n)
        const text = stderr.trim().split(/\r?\n/).filter((line) => !line.startsWith('    at '));
        console.log(event, name, what, status, stdout.trim().split('\n'), text);
      }
    }
  }
}
