// stress-every: 7
'use strict';
// `assert.CallTracker` (deprecated in node, and still there).
const assert = require('node:assert');
const { inspect } = require('node:util');

const say = (f) => {
  try {
    print(inspect(f()));
  } catch (e) {
    const all = e.errors?.map((e) => [e.message, e.operator, e.expected, e.actual]);
    print(e.name, e.code, e.message, all && inspect(all));
  }
};

const tracker = new assert.CallTracker();
const twice = tracker.calls((a) => a * 2, 2);
const three = tracker.calls(3);
const once = tracker.calls();
say(() => tracker.report().map(({ stack, ...rest }) => ({ ...rest, stack: stack instanceof Error || typeof stack })));
say(() => tracker.verify());
say(() => twice(4));
twice.call({ t: 1 }, 1, 2);
say(() => tracker.getCalls(twice));
say(() => tracker.report().length);
for (let i = 0; i < 3; i++) three();
once();
say(() => tracker.verify());
once();
say(() => tracker.verify());
tracker.reset(once);
say(() => tracker.getCalls(once));
tracker.reset();
say(() => tracker.report().length);

for (const v of [undefined, null, 1, 'a', {}, () => {}]) {
  say(() => tracker.getCalls(v));
  say(() => tracker.reset(v));
  say(() => typeof tracker.calls(v));
  say(() => typeof tracker.calls(() => {}, v));
}
for (const n of [0, 1.5, -1]) say(() => tracker.calls(n));
say(() => assert.CallTracker());

const named = tracker.calls(function named(a, b) {}, 1);
say(() => [named.name, named.length]);
const thrower = tracker.calls(() => { throw new Error('thrown'); });
say(() => thrower());
say(() => tracker.getCalls(thrower));
const own = { f: tracker.calls(function() { return this; }) };
say(() => own.f() === own);
say(() => Object.isFrozen(tracker.getCalls(own.f)));
say(() => [tracker, Object.getOwnPropertyNames(assert.CallTracker.prototype)]);
say(() => assert.strict.CallTracker === assert.CallTracker);
