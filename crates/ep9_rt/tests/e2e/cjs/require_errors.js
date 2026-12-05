// The errors of require: node's codes (rule R11), a module that throws leaves the cache and
// runs again, a syntax error and a bad JSON file.
const code = (f) => {
  try {
    f();
    return 'no error';
  } catch (e) {
    return `${e.name} ${e.code}`;
  }
};
print('missing file', code(() => require('./nope')));
print('missing package', code(() => require('no-such-package-for-ep9rt')));
print('bad arg', code(() => require(1)));
print('empty', code(() => require('')));
let runs = 0;
globalThis.countRun = () => ++runs;
print('throws', code(() => require('./errs/throws.js')));
print('throws again', code(() => require('./errs/throws.js')), runs);
print('syntax', code(() => require('./errs/syntax.js')));
print('bad json', code(() => require('./errs/bad.json')));
