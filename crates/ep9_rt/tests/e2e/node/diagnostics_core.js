// stress-every: 200
// The channels that the runtime itself tells: child_process, worker_threads, console.*, module.require.
'use strict';
const dc = require('diagnostics_channel');
const cp = require('child_process');
const path = require('path');
const { Worker } = require('worker_threads');
const program = [...require('./lib/program'), path.join(__dirname, '..', 'context', 'lib', 'say.js')];
const out = [];
const members = (m) => Object.keys(m).map((k) => `${k}:${m[k]?.constructor?.name ?? typeof m[k]}`).join();
for (const n of ['child_process', 'tracing:child_process.spawn:start', 'tracing:child_process.spawn:end', 'tracing:child_process.spawn:error', 'worker_threads']) {
  dc.subscribe(n, (m) => out.push(`${n} ${members(m)}`));
}
cp.spawn(process.execPath, [...program, 'x']).on('close', () => {
  out.push('-- no such program');
  cp.spawn(path.join(__dirname, 'no such program')).on('error', (e) => {
    out.push(e.code, '-- worker');
    new Worker('0', { eval: true }).on('exit', () => {
      for (const m of ['log', 'info', 'debug', 'error', 'warn']) dc.subscribe(`console.${m}`, (a) => out.push(`${m} ${JSON.stringify(a)}`));
      console.log('a', 1, { a: 1 });
      console.info('b');
      console.debug('c');
      console.error('%s', 'd');
      console.warn();
      for (const e of ['start', 'end', 'asyncStart', 'asyncEnd', 'error']) {
        dc.subscribe(`tracing:module.require:${e}`, (m) => {
          out.push(`${e} ${JSON.stringify({ id: m.id, own: m.parentFilename === __filename, result: typeof m.result, error: m.error && m.error.code })}`);
        });
      }
      require('fs');
      try {
        require('./nope');
      } catch (e) {
        out.push(e.code);
      }
      require('node:path');
      process.stdout.write(out.join('\n') + '\n');
    });
  });
});
