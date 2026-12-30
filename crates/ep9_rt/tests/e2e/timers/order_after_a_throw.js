// stress-every: 1000
// The ticks and jobs of an immediate that threw run after the next one of the same phase; and after a throw
// of the last one, the immediates that are new run in the same phase.
const log = [];
const say = (x) => {
  log.push(x);
  process.nextTick(() => log.push(`tick ${x}`));
  Promise.resolve().then(() => log.push(`job ${x}`));
};
const show = (name) => {
  print(name);
  print(log.splice(0).join(', '));
};
process.on('uncaughtException', (e) => say(`caught ${e.message}`));
const fail = (x) => {
  say(x);
  throw new Error(x);
};
// Runs `f` in the n-th CHECK phase from now.
const after = (n, f) => setImmediate(() => (n > 1 ? after(n - 1, f) : f()));

setImmediate(fail, 'i1');
setImmediate(say, 'i2');
setImmediate(fail, 'i3');
setImmediate(fail, 'i4');
setImmediate(say, 'i5');
setImmediate(() => {
  show('immediates');
  setImmediate(() => {
    setImmediate(() => {
      say('new');
      setImmediate(say, 'newer');
      after(3, rejected);
    });
    fail('the last one');
  });
});
function rejected() {
  show('the last immediate');
  setImmediate(() => {
    Promise.reject(new Error('rejection'));
    fail('i6');
  });
  setImmediate(say, 'i7');
  after(3, () => show('a rejection'));
}
