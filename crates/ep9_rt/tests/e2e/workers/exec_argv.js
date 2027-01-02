// node: 24.22.1
// stress-every: 20
// The flags of execArgv and of NODE_OPTIONS in env: which ones a worker takes.
const { Worker } = require('worker_threads');
for (
  const a of [
    ['--max-old-space-size=40'],
    ['--max-old-space-size'],
    ['--stack-trace-limit=5'],
    ['--jitless'],
    ['--abort-on-uncaught-exception'],
    ['--zzz', '--yyy=1'],
    ['--zzz', '--redirect-warnings'],
    ['a', '--zzz'],
    ['-pe'],
    ['-p', 'x'],
    ['-pe', '1'],
    ['--no-require', 'x'],
    ['--no-max-old-space-size'],
    ['--inspect=1'],
    ['--inspect=a:b'],
    ['--inspect-port=zz'],
    ['--input-type=x'],
    ['--cpu-prof-name=x'],
    ['--check', '--eval', '1'],
    ['-'],
    [''],
    ['--'],
    ['--', '--zz'],
    ['--title'],
    ['--require='],
    ['--require', '-x'],
    ['--require', ''],
    ['-r'],
    ['--loader', './x'],
    ['--prof-process'],
    ['--no_warnings'],
    ['--no-no-warnings'],
    ['-v'],
    ['--version'],
    ['--run'],
    ['--heapsnapshot-near-heap-limit=-1'],
    ['--experimental-strip-types'],
    ['--watch'],
    ['--interpreted-frames-native-stack'],
    ['--debug-port=1'],
    ['--trace-require-module=x'],
    ['--tls-min-v1.3', '--tls-max-v1.2'],
  ]
) {
  for (const o of [{ execArgv: a }, { env: { NODE_OPTIONS: a.join(' ') } }]) {
    try {
      const w = new Worker('1', { eval: true, ...o });
      w.on('error', () => {});
      w.terminate();
      console.log(JSON.stringify(o), 'ok');
    } catch (e) {
      console.log(JSON.stringify(o), e.message);
    }
  }
}
