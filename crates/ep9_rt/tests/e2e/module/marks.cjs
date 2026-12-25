// stress-every: 2
// `?` and `#` in the name of a file that `exports` or `imports` gives: node makes a URL of the target, and it
// compares a key without `*` with the whole name.
'use strict';
const { ask, load } = require('./lib/marks/ask.cjs');
const show = async (what, name, f) => {
  try {
    console.log(what, name, (await f(name)).file);
  } catch (e) {
    console.log(what, name, e.code, e.message.split('\n')[0].replaceAll('\\', '/').replaceAll(__dirname.replaceAll('\\', '/'), '<dir>'));
  }
};
(async () => {
  const names = ['x.js', 'x.js?a', 'x.js#a', 'none.js?a'];
  for (const name of [...names.map((name) => `marks/${name}`), '#l/x.js', '#l/x.js?a', '#l/x.js#a', '#l/none.js?a', '#x']) {
    await show('require', name, ask);
    await show('import', name, load);
  }
  for (const name of ['p/x.js', 'p/x.js?a', 'p/exact', 'p/exact?a', 'p/exact#a', './x.js?a', './x.js#a']) {
    await show('require', name, ask);
    await show('import', name, load);
  }
})();
