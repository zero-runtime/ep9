// A hook that is enabled after a promise was made, and one that is enabled in a reaction.
'use strict';
const ah = require('async_hooks');
const fs = require('fs');
const say = (...a) => fs.writeSync(1, a.join(' ') + '\n');
// (a small number for each id, in the order of their first sight)
const seen = [0];
const no = (id) => (seen.includes(id) ? seen.indexOf(id) : seen.push(id) - 1);
const now = () => no(ah.executionAsyncId());
const hook = ah.createHook({
  before(id) { say('before', no(id), 'trigger', no(ah.triggerAsyncId())); },
  after(id) { say('after', no(id), now()); },
  promiseResolve(id) { say('resolve', no(id), 'now', now()); },
});
let settle;
const p = new Promise((r) => { settle = r; });
const q = p.then(() => say('old'));
hook.enable();
say('now', now());
settle(1);
q.then(() => say('two'));
setTimeout(() => {
  hook.disable();
  Promise.resolve(1).then(() => {
    hook.enable();
    say('on', now(), no(ah.triggerAsyncId()));
  }).then(() => say('next'));
}, 5);
