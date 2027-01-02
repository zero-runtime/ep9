// stress-every: 61
'use strict';
// Abort during before/beforeEach hooks, concurrent hooks with timeout/signal, and child test:stderr flush.
const { run } = require('node:test');
const path = require('node:path');

const showErr = (e) => {
  if (!e) return '-';
  if (typeof e === 'string') return JSON.stringify(e);
  const cause = e.cause !== undefined ? ` cause=${showErr(e.cause)}` : '';
  return `<${e.code ?? '-'} ${e.failureType ?? '-'} ${JSON.stringify(e.message)}${cause}>`;
};

(async () => {
  const inProc = run({ files: [path.join(__dirname, 'lib', 'hooks_abort.js')], isolation: 'none' });
  for await (const { type, data } of inProc) {
    if (type === 'test:pass' || type === 'test:fail') {
      print(type, data.nesting, data.name, showErr(data.details?.error));
    }
  }
  print('log:', globalThis.hooksAbortLog.join(','));

  const stderrLines = [];
  const child = run({ files: [path.join(__dirname, 'lib', 'stderr_exit.js')], isolation: 'process' });
  for await (const { type, data } of child) {
    if (type === 'test:stderr') stderrLines.push(data.message);
    else if (type === 'test:pass' || type === 'test:fail') {
      print('child', type, data.name, showErr(data.details?.error));
    }
  }
  const clean = stderrLines.join('').replaceAll('\r', '').replace(/^load-stats: .*\n/gm, '');
  print('stderr:', JSON.stringify(clean));
  print('exitCode:', process.exitCode);
})();
