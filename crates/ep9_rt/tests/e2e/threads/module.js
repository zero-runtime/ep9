// stress-every: 5
// node:worker_threads: the exports, the constants of the main thread, the environment data, the
// argument checks of `new Worker`, postMessageToThread with no other thread.
const wt = require('node:worker_threads');
const log = console.log;
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message, String(e) === `${e.name} [${e.code}]: ${e.message}`); } };
log(Object.keys(wt).join());
log(wt === require('worker_threads'), wt.isInternalThread, wt.isMainThread, wt.threadId, JSON.stringify(wt.threadName), wt.parentPort, wt.workerData);
log(wt.resourceLimits, wt.SHARE_ENV, wt.SHARE_ENV === Symbol.for('nodejs.worker_threads.SHARE_ENV'));
for (const name of ['MessageChannel', 'MessagePort', 'BroadcastChannel']) {
  void globalThis[name];
  const d = Object.getOwnPropertyDescriptor(globalThis, name);
  log(name, typeof d.value, d.writable, d.enumerable, d.configurable, wt[name] === globalThis[name], wt[name].name, wt[name].length);
}
for (const name of ['markAsUncloneable', 'markAsUntransferable', 'isMarkedAsUntransferable', 'receiveMessageOnPort', 'setEnvironmentData', 'getEnvironmentData', 'postMessageToThread', 'moveMessagePortToContext']) log(name, typeof wt[name], wt[name].name);
t('set', () => wt.setEnvironmentData('k', { a: 1 }));
t('get', () => JSON.stringify(wt.getEnvironmentData('k')));
t('delete', () => wt.setEnvironmentData('k'));
t('get', () => wt.getEnvironmentData('k'));
t('get nothing', () => wt.getEnvironmentData());
t('Worker()', () => { try { wt.Worker('x'); } catch (e) { return `${e.name} ${e.message}`; } });
t('no file', () => new wt.Worker());
t('number', () => new wt.Worker(5));
t('path', () => new wt.Worker('x.js'));
t('file text', () => new wt.Worker('file:///x.js'));
t('data text', () => new wt.Worker('data:text/javascript,1'));
t('eval', () => new wt.Worker(new URL('file:///x.js'), { eval: true }));
t('execArgv', () => new wt.Worker('./x.js', { execArgv: 'a' }));
t('argv', () => new wt.Worker('./x.js', { argv: 'a' }));
t('env', () => new wt.Worker('./x.js', { env: 5 }));
t('name', () => new wt.Worker('./x.js', { name: 5 }));
const show = (e) => log(e.name, e.code, e.message);
(async () => {
  await wt.postMessageToThread(0, 1).catch(show);
  await wt.postMessageToThread(0, 1, [], 'x').catch(show);
  await wt.postMessageToThread(0, 1, [], -1).catch(show);
  await wt.postMessageToThread(1, 1).catch(show);
})();
