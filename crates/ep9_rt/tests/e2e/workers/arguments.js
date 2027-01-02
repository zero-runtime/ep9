// node: 24.22.1
// stress-every: 20
// The checks of the arguments of node:worker_threads, with their codes and texts.
const wt = require('worker_threads');
const { Worker } = wt;
const show = (n, f) => {
  try {
    const r = f();
    console.log(n, 'ok', typeof r);
    if (r && r.terminate) {
      r.on('error', () => {});
      r.terminate();
    }
  } catch (e) {
    console.log(n, e.name, e.code, e.message);
  }
};
show('none', () => new Worker());
show('num', () => new Worker(1));
show('rel', () => new Worker('x.js'));
show('fileurl', () => new Worker('file:///x.js'));
show('data', () => new Worker('data:text/javascript,1'));
show('url http', () => new Worker(new URL('http://a/b')));
show('opts null', () => new Worker('./x.js', null));
show('opts num', () => new Worker('1', 5));
show('eval obj', () => new Worker({}, { eval: true }));
for (const env of [1, 'x', true, Symbol('q'), () => {}, []]) {
  show('env ' + String(env), () => new Worker('1', { eval: true, env }));
}
for (const k of ['argv', 'execArgv']) {
  for (const v of [1, 'x', {}, true]) {
    show(k + ' ' + String(v), () => new Worker('1', { eval: true, [k]: v }));
  }
}
for (
  const v of [
    '--foo',
    '--title=x',
    '-p',
    '--max-old-space-size',
    '--inspect',
    '--unhandled-rejections',
    '--unhandled-rejections=zz',
    '-e',
    '--input-type=module',
    '--stack-size=100',
    '--allow-natives-syntax',
    'foo',
    '--',
  ]
) show('execArgv ' + v, () => new Worker('1', { eval: true, execArgv: [v] }));
for (const v of ['--foo', '--max-old-space-size=40', '--expose-internals', '"', '--require', '--title=x --foo']) {
  show('NODE_OPTIONS ' + v, () => new Worker('1', { eval: true, env: { NODE_OPTIONS: v } }));
}
for (const v of [1, {}, 'n'.repeat(3), '', '  a b ', null, 0, Symbol('s')]) {
  show('name ' + String(v), () => new Worker('1', { eval: true, name: v }));
}
for (const v of [1, null, 'x', { maxOldGenerationSizeMb: 'x' }, { stackSizeMb: 0.5 }, { stackSizeMb: NaN }]) {
  show('limits ' + JSON.stringify(v), () => new Worker('1', { eval: true, resourceLimits: v }));
}
show('transfer', () => new Worker('1', { eval: true, workerData: () => {} }));
show('port', () => new Worker('1', { eval: true, workerData: new MessageChannel().port1 }));
show('tl', () => new Worker('1', { eval: true, transferList: [1] }));
show('tl2', () => new Worker('1', { eval: true, transferList: 5 }));
show('callable', () => Worker('1', { eval: true }));
for (
  const f of [
    'moveMessagePortToContext',
    'receiveMessageOnPort',
    'markAsUntransferable',
    'isMarkedAsUntransferable',
    'markAsUncloneable',
    'setEnvironmentData',
    'getEnvironmentData',
  ]
) {
  for (const a of [[], [1], [{}], [null], [new MessageChannel().port1], [new MessageChannel().port1, {}]]) {
    show(f + ' ' + a.length + typeof a[0], () => wt[f](...a));
  }
}
const p = (n, pr) => pr.then((v) => console.log(n, 'resolved', v), (e) => console.log(n, e.name, e.code, e.message));
(async () => {
  for (
    const a of [
      [],
      [0, 1],
      ['x', 1],
      [99, 1],
      [-1, 1],
      [1.5, 1],
      [99, 1, 5],
      [99, 1, 'x'],
      [99, 1, [], -1],
      [99, 1, [], 'x'],
      [99, 1, undefined, NaN],
      [99, () => {}],
      [null, 1],
    ]
  ) {
    await p(
      'pmt ' + a.map((x) => typeof x === 'function' ? 'f' : JSON.stringify(x)).join(),
      wt.postMessageToThread(...a),
    );
  }
})();
console.log(Object.keys(wt).sort().join());
console.log(
  wt.threadName,
  wt.threadId,
  wt.isMainThread,
  wt.isInternalThread,
  wt.resourceLimits,
  wt.workerData,
  wt.parentPort,
);
