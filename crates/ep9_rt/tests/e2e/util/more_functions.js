// node: 24.22.1
// stress-every: 50
// util.diff, util.convertProcessSignalToExitCode, and the checks of the arguments of the other functions.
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
for (
  const a of [
    [],
    ['a'],
    ['a', 'b'],
    ['abc', 'abd'],
    ['', ''],
    ['', 'x'],
    [['a', 'b'], ['a', 'c', 'b']],
    [1, 2],
    ['a', ['a']],
    [['a', 1], ['a']],
    [[1], ['a']],
    ['a\nb', 'a\nc'],
    ['héllo', 'hello'],
    ['\uD83D\uDE00a', '\uD83D\uDE01a'],
    [['x'].concat(Array(5).fill('y')), Array(6).fill('y')],
    ['abcabba', 'cbabac'],
  ]
) show('diff ' + JSON.stringify(a), () => util.diff(...a));
for (const a of [[], ['a'], [null], ['SIGINT'], ['SIGKILL'], ['SIGXX'], [2], ['sigint']]) {
  show('sig ' + JSON.stringify(a), () => {
    try {
      return util.convertProcessSignalToExitCode(...a);
    } catch (e) {
      e.message = e.message.replace(/one of: .*?[.] Received/, 'one of: .. Received'); // (each system has its names)
      throw e;
    }
  });
}
for (
  const f of [
    'debounce',
    'throttle',
    'aborted',
    'transferableAbortSignal',
    'transferableAbortController',
    'setTraceSigInt',
    'parseEnv',
    'stripVTControlCharacters',
    'toUSVString',
    'styleText',
    'getSystemErrorMap',
    'getSystemErrorName',
    'getSystemErrorMessage',
    'deprecate',
    'promisify',
    'callbackify',
    'inherits',
    'isArray',
    'isDeepStrictEqual',
    'debuglog',
  ]
) {
  for (
    const a of [[], [1], [null], [{}], [() => {}], [() => {}, 'x'], [() => {}, -1], [() => {}, 1.5], [() => {}, 5, 1], [
      () => {},
      5,
      {},
    ], ['a', 'b']]
  ) {
    show(f + ' ' + S(a), () => {
      const r = util[f]?.(...a);
      if (r?.catch) r.catch(() => {});
      return typeof r === 'object' && r ? Object.keys(r).length : typeof r;
    });
  }
}
console.log(
  util.diff(['é', 'a', '漢字', ''], ['a', '', '漢']),
  util.diff('aé漢', 'é漢a'),
  util.diff([], ['x']),
  util.diff(['x'], []),
  util.diff(['ab'], ['a', 'b']),
);
const o = ['a' + 'b'.repeat(20), 'c'];
const r = util.diff(o, ['c']);
o[1] = 'z';
console.log(r);
