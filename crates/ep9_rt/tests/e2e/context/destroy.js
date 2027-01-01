// stress-every: 20
// createHook({ destroy }): the call comes in a later turn, once for each resource, and before the end of the process.
'use strict';
const { AsyncResource, createHook } = require('async_hooks');
const fs = require('fs');
const say = (...a) => fs.writeSync(1, a.join(' ') + '\n');
const names = new Map();
const again = { top: 'made in destroy' };
const make = (name) => {
  const r = new AsyncResource('x');
  names.set(r.asyncId(), name);
  r.emitDestroy();
  r.emitDestroy();
};
let watch;
const hook = createHook({
  init(id, type) { if (watch) names.set(id, `${watch} ${type}`); },
  destroy(id) {
    const name = names.get(id);
    if (!name) return;
    say('destroy', name);
    if (again[name]) make(again[name]);
  },
}).enable();
// Each step calls `done` when its last callback runs, so no time counts.
const steps = [
  (done) => { make('top'); say('sync'); done(); },
  (done) => setTimeout(() => { make('timer'); say('in timer'); done(); }, 1),
  (done) => setImmediate(() => { make('immediate'); say('in immediate'); done(); }),
  (done) => fs.stat(__filename, () => { make('file'); say('in callback'); done(); }),
  (done) => process.nextTick(() => { make('tick'); say('in tick'); done(); }),
  (done) => Promise.resolve().then(() => { make('job'); say('in job'); done(); }),
  (done) => { watch = 'cleared'; clearTimeout(setTimeout(() => {}, 1e6)); clearImmediate(setImmediate(() => {})); watch = ''; done(); },
  (done) => { watch = 'ended'; setTimeout(done, 1); watch = ''; },
  (done) => {
    watch = 'interval'; let n = 0;
    const t = setInterval(() => { say('interval', ++n); if (n === 2) { clearInterval(t); done(); } }, 1);
    watch = '';
  },
  (done) => { hook.disable(); make('while off'); hook.enable(); done(); },
];
(function next(i) {
  if (i === steps.length) return;
  say('--', i);
  steps[i](() => {
    hook.disable();
    // (the hook is off, and the immediates come behind the destroys of the turn and those that a destroy made)
    setImmediate(() => setImmediate(() => setImmediate(next, i + 1)));
    hook.enable();
  });
})(0);
let left = 1;
process.on('beforeExit', () => { say('beforeExit'); if (left--) make('before the exit'); });
process.on('exit', () => { say('exit'); make('at the exit'); });
