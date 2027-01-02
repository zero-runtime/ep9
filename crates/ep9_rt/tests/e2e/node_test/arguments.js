// stress-every: 101
'use strict';
// Wrong arguments: the error class, code and text of each function of `node:test`.
const { getTestContext, mock, run, snapshot } = require('node:test');

const text = (v) => {
  if (typeof v === 'function') return 'a function';
  if (typeof v === 'symbol' || typeof v === 'bigint' || typeof v === 'number') return String(v);
  return JSON.stringify(v);
};
const fails = (name, v, f) => {
  try {
    const got = f();
    print(name, text(v), typeof got);
  } catch (e) {
    print(name, text(v), e.name, e.code, e.message);
  }
};
const values = [null, 1, -1, 1.5, NaN, 'a', '', true, {}, () => {}, Symbol('s'), 1n, 2 ** 32, [1]];

const names = [
  'files', 'concurrency', 'timeout', 'signal', 'forceExit', 'only', 'setup', 'shard', 'testNamePatterns',
  'testSkipPatterns', 'testTagFilters', 'cwd', 'isolation', 'argv', 'execArgv', 'rerunFailuresFilePath',
  'globalSetupPath', 'coverage', 'lineCoverage', 'randomize', 'randomSeed', 'env',
];
// (Values that are good start a run: these are left out.)
const good = {
  concurrency: [1, true], timeout: [1, 1.5], signal: [], forceExit: [true], only: [true], setup: [values[9]],
  testNamePatterns: ['a', ''], testSkipPatterns: ['a', ''], cwd: ['a', ''], rerunFailuresFilePath: ['a', ''],
  globalSetupPath: ['a', ''], coverage: [true], lineCoverage: [1, 1.5], randomize: [true], randomSeed: [1],
  env: [{}, values[9], values[13]], testTagFilters: ['a'], isolation: ['', null],
};
for (const name of names) {
  for (const v of values) {
    if (v === null || good[name]?.some((g) => Object.is(g, v) || (typeof v === 'object' && name === 'env'))) continue;
    fails(`run ${name}`, v, () => { run({ files: [], [name]: v }); return 'a run'; });
  }
}
for (const v of values) if (v === null || typeof v !== 'object') fails('run', v, () => run(v));
for (const shard of [{}, { index: 1 }, { index: 'a', total: 2 }, { index: 0, total: 2 }, { index: 3, total: 2 }]) {
  fails('shard', shard, () => run({ files: [], shard }));
}
fails('both', 0, () => run({ files: ['a'], globPatterns: ['a'] }));

for (const v of values) {
  fails('setDefaultSnapshotSerializers', v, () => snapshot.setDefaultSnapshotSerializers(v));
  if (typeof v !== 'function') fails('setResolveSnapshotPath', v, () => snapshot.setResolveSnapshotPath(v));
  fails('mock.method', v, () => mock.method({ m() {} }, 'm', () => {}, v));
  fails('getter', v, () => mock.method({ m() {} }, 'm', { getter: v }));
  fails('mockImplementationOnce', v, () => mock.fn().mock.mockImplementationOnce(() => {}, v));
}
print(getTestContext());
