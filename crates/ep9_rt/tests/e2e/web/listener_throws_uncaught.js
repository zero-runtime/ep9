// exit: 1
// stderr: listener failed
// A listener that throws with no 'uncaughtException' listener (map M4 W6 piece P2 EVT): the code
// after dispatchEvent and the ticks queued before the report run; then the run ends with
// status 1 and the report.
const t = new EventTarget();
t.addEventListener('foo', () => {
  throw new Error('listener failed');
});
t.addEventListener('foo', () => print('second listener'));
print('dispatch', t.dispatchEvent(new Event('foo')));
process.on('exit', (code) => print('exit', code));
print('main ends');
