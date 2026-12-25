// node:child_process: the checks of the arguments.
// node: 24.22.1
// stress-every: 100
'use strict';
const cp = require('child_process');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, e.name, e.code, e.message, Object.keys(e).join()); } };
const bad = {
  file: [[], [5], [''], ['a\0b'], [null]],
  args: [['x', 5], ['x', 'a'], ['x', ['a\0']], ['x', [], 5], ['x', [], null], ['x', [], []]],
  options: ['cwd', 'detached', 'uid', 'gid', 'shell', 'argv0', 'windowsHide', 'windowsVerbatimArguments', 'timeout', 'killSignal', 'stdio']
    .map((key) => ['x', [], { [key]: key === 'killSignal' ? 'SIGNONE' : Symbol.iterator }])
    .concat([['x', { cwd: 5 }], ['x', { cwd: 'a\0' }], ['x', { uid: 1.5 }], ['x', { shell: 'a\0' }], ['x', { argv0: 'a\0' }], ['x', { timeout: -1 }], ['x', { timeout: 1.5 }],
      ['x', { killSignal: 0 }], ['x', { killSignal: 99 }], ['x', { killSignal: true }], ['x', { stdio: 'all' }], ['x', { stdio: ['some'] }], ['x', { stdio: [{}] }], ['x', { stdio: 5 }],
      ['x', { env: { 'a\0': 1 } }], ['x', { env: { a: '\0' } }]]),
};
for (const name of ['spawnSync', 'spawn']) {
  for (const [group, list] of Object.entries(bad)) {
    list.forEach((args, i) => {
      // (a synchronous form takes a text of stdio for its input)
      if (name === 'spawnSync' && args[1]?.stdio?.[0] === 'some') return;
      t(`${name} ${group} ${i}`, () => cp[name](...args));
    });
  }
}
for (const maxBuffer of [-1, 'a', NaN, {}]) { t('maxBuffer', () => cp.spawnSync('x', { maxBuffer })); t('maxBuffer', () => cp.execFile('x', { maxBuffer })); }
t('input', () => cp.spawnSync('x', { input: 5 }));
t('input', () => cp.spawnSync('x', { input: 'a', encoding: 'none' }));
t('ipc', () => cp.spawnSync('x', { stdio: ['pipe', 'pipe', 'pipe', 'ipc'] }));
t('signal', () => cp.spawn('x', { signal: 5 }));
for (const name of ['exec', 'execSync']) for (const args of [[], [5], [''], ['a\0'], ['x', 5, 5]]) if (name === 'exec' || args.length < 3) t(name, () => cp[name](...args));
for (const args of [[], [5], ['x', 5], ['x', [], 5], ['x', [], {}, 5], ['x', { argv0: 5 }], ['x', { encoding: 'none', timeout: 'a' }]]) t('execFile', () => cp.execFile(...args));
for (const args of [[], [5], [null], ['a\0'], ['x', 5], ['x', [], 5], ['x', ['a\0'], { execArgv: [] }], ['x', { stdio: '33' }], ['x', { stdio: ['pipe'] }], ['x', { stdio: ['ipc', 'ipc'] }], ['x', { execArgv: ['a\0'] }], ['x', { execPath: 'a\0' }], ['x', { cwd: 5 }], ['x', { serialization: 'a' }]]) t('fork', () => cp.fork(...args));
t('two channels', () => cp.spawn('x', { stdio: ['ipc', 'ipc'] }));
{
  const child = new cp.ChildProcess();
  t('ChildProcess', () => Object.keys(child).join());
  for (const options of [undefined, 5, {}, { file: 5 }, { file: 'x', args: 5 }, { file: 'x', serialization: 'a' }, { envPairs: 5, stdio: ['ipc'] }, { envPairs: [], stdio: ['ipc'], file: 5 }]) t('ChildProcess spawn', () => child.spawn(options));
  t('kill', () => child.kill('SIGNONE')); t('kill', () => child.kill('sigterm') === true || child.kill('sigterm'));
}
console.log(['spawn', 'exec', 'execFile', 'spawnSync', 'execSync', 'execFileSync', 'fork', 'ChildProcess', '_forkChild'].map((name) => `${cp[name].name}:${cp[name].length}`).join(' '));
console.log(Object.keys(cp).join(), Object.keys(cp.ChildProcess.prototype).join());
