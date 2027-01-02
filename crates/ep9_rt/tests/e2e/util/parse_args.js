// node: 24.22.1
// stress-every: 50
// util.parseArgs: the checks of its configuration, and its answers for many lists of arguments.
const util = require('util');
const S = (v) => {
  try {
    return util.inspect(v, { depth: 4, breakLength: Infinity });
  } catch (e) {
    return 'I:' + e.message;
  }
};
const show = (n, f) => {
  try {
    const r = f();
    console.log(n, S(r));
  } catch (e) {
    console.log(n, e?.name, e?.code, e?.message);
  }
};
const P = (c) => show('parseArgs ' + S(c), () => util.parseArgs(c));
for (
  const c of [
    undefined,
    null,
    1,
    'x',
    {},
    [],
    { args: 1 },
    { args: 'x' },
    { args: [1] },
    { args: [], strict: 1 },
    { args: [], allowPositionals: 1 },
    { args: [], tokens: 'x' },
    { args: [], allowNegative: 1 },
    { args: [], options: 1 },
    { args: [], options: { a: 1 } },
    { args: [], options: { a: {} } },
    { args: [], options: { a: { type: 'x' } } },
    { args: [], options: { a: { type: 'string', short: 'ab' } } },
    { args: [], options: { a: { type: 'string', short: 1 } } },
    { args: [], options: { a: { type: 'string', multiple: 1 } } },
    { args: [], options: { a: { type: 'string', default: 1 } } },
    { args: [], options: { a: { type: 'boolean', default: 'x' } } },
    { args: [], options: { a: { type: 'string', multiple: true, default: 'x' } } },
    { args: [], options: { a: { type: 'string', multiple: true, default: [1] } } },
    {
      args: [],
      options: { a: { type: 'string', default: 'd' }, b: { type: 'boolean', multiple: true, default: [true] } },
    },
    { args: [], options: { a: { type: 'string', description: 'x', default: undefined } } },
  ]
) P(c);
const opts = {
  foo: { type: 'boolean', short: 'f' },
  bar: { type: 'string', short: 'b' },
  multi: { type: 'string', multiple: true, short: 'm' },
  'no-color': { type: 'boolean' },
  color: { type: 'boolean' },
};
for (
  const args of [
    ['-f'],
    ['--foo'],
    ['--foo=1'],
    ['--foo='],
    ['-f=1'],
    ['-fb', 'x'],
    ['-fbx'],
    ['-bf'],
    ['-b'],
    ['--bar'],
    ['--bar='],
    ['--bar=x=y'],
    ['--bar', '-x'],
    ['--bar', '--foo'],
    ['--bar=-x'],
    ['-b-x'],
    ['-b', '-'],
    ['-'],
    ['--'],
    ['--', '--foo'],
    ['a', '--foo', 'b'],
    ['--m', 'x'],
    ['--multi', '1', '-m2', '--multi=3'],
    ['--unknown'],
    ['--unknown=x'],
    ['-x'],
    ['-fx'],
    ['-xyz'],
    ['--no-foo'],
    ['--no-bar'],
    ['--no-color'],
    ['--color', '--no-color'],
    ['--no-foo=1'],
    ['--__proto__'],
    ['--=x'],
    ['---a'],
    ['-é'],
    ['-f', '-f'],
    ['--bar', 'a', '--bar', 'b'],
    ['--bar', ''],
    ['', ' '],
    ['-m', 'a', 'pos'],
    ['-1'],
    ['--foo', '--', '--bar'],
    ['\uD800', '-😀'],
    ['--bar', 'x', '--', '--', 'y'],
  ]
) {
  for (
    const extra of [{}, { strict: false }, { allowPositionals: true }, {
      allowNegative: true,
      allowPositionals: true,
      tokens: true,
    }, { strict: false, tokens: true }]
  ) show(JSON.stringify(args) + JSON.stringify(extra), () => util.parseArgs({ args, options: opts, ...extra }));
}
show('proto', () => Object.getPrototypeOf(util.parseArgs({ args: [] }).values));
