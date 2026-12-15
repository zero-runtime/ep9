// exit: 1
// stderr: Error: boom
// The uncaughtExceptionMonitor runs first; it removes the only 'uncaughtException' listener,
// so the error is uncaught (Codex rt-s3 F6): no timer runs, the status is 1.
const h = () => print('handler');
process.on('uncaughtException', h);
process.on('uncaughtExceptionMonitor', (e, origin) => {
  print('monitor', e.message, origin);
  process.removeListener('uncaughtException', h);
});
process.on('exit', (c) => print('exit', c));
setTimeout(() => print('timer ran'), 0);
throw new Error('boom');
