// node: 24.22.1
// The errors of the argument checks: the code is in String(e) and in the head of the stack, and
// the text says what came (node's determineSpecificType).
const show = (f) => {
  try { f(); print('no error'); } catch (e) { print(String(e), '|', e.stack.split('\n')[0] === String(e), e.code, Object.keys(e).join(), e.constructor.name); }
};
const path = require('path');
const fs = require('fs');
class K {}
const values = [1, -0, 0, NaN, 1n, true, Symbol('s'), Symbol(), null, undefined, {}, new K(), Object.create(null), [], () => 1, function f() {}, K, new Map(), new Date(0), { constructor: 5 }];
for (const v of values) {
  show(() => path.join(v));
  if (typeof v !== 'function') show(() => setTimeout(v));
}
for (const v of ['x'.repeat(27), 'x'.repeat(28), 'y'.repeat(29), "it's", "it's \"x\""]) show(() => setImmediate(v));
show(() => fs.readFileSync({}));
show(() => fs.readFileSync('/x', 'bad'));
show(() => fs.mkdirSync('/x', { recursive: 1 }));
show(() => require(''));
show(() => require(5));
show(() => process.hrtime(1));
show(() => process.exit('x'));
show(() => process.exit(2 ** 53));
show(() => process.exit(1.5));
show(() => { process.exitCode = {}; });
show(() => process.nextTick());
show(() => queueMicrotask());
show(() => atob());
show(() => structuredClone());
show(() => new (require('events'))().on('x'));
show(() => new (require('events'))().emit('error', 5));
