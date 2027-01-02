// node: 24.22.1
// stress-every: 20
// The members of a Worker while it runs and after its end.
const { Worker, MessageChannel, receiveMessageOnPort } = require('worker_threads');
const w = new Worker('require("worker_threads").parentPort.on("message", () => {})', {
  eval: true,
  name: 'nm',
  resourceLimits: { maxOldGenerationSizeMb: 50, stackSizeMb: 3 },
});
console.log(
  w.threadId,
  w.threadName,
  w.stdin,
  w.stdout !== null,
  w.stderr !== null,
  w.resourceLimits.maxOldGenerationSizeMb,
  w.resourceLimits.stackSizeMb,
);
console.log(Object.getOwnPropertyNames(Worker.prototype).sort().join());
const t = async (n, f) => {
  try {
    const v = await f();
    console.log(n, 'ok', Object.keys(v ?? {}).sort().join());
  } catch (e) {
    console.log(n, e.name, e.code, e.message);
  }
};
w.on('online', async () => {
  for (
    const a of [undefined, null, 1, {}, { user: 1 }, { user: -1, system: 1 }, { user: 'x', system: 1 }, {
      user: 1,
      system: NaN,
    }, { user: 0, system: 0 }]
  ) await t('cpuUsage ' + JSON.stringify(a), () => w.cpuUsage(a));
  await t('heapstats', () => w.getHeapStatistics());
  for (const a of [1, null, { exposeInternals: 'x' }]) {
    await t('snap', async () => {
      const s = await w.getHeapSnapshot(a);
      s.destroy();
    });
  }
  await t('cpuprof', async () => {
    const p = await w.startCpuProfile();
    const s = await p.stop();
    JSON.parse(s);
    return p;
  });
  await t('elu', async () => w.performance.eventLoopUtilization());
  console.log(typeof w.performance, Object.keys(w.performance));
  const { port1, port2 } = new MessageChannel();
  try {
    w.postMessage(port1);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
  try {
    w.postMessage(1, 5);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
  try {
    w.postMessage(1, { transfer: 5 });
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
  try {
    w.postMessage(1, [port1, port1]);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
  try {
    w.postMessage();
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
  w.ref();
  w.unref();
  w.ref();
  console.log(await w[Symbol.asyncDispose]());
  console.log(w.threadId, w.threadName, w.resourceLimits, w.stdin, await w.terminate());
  for (const k of ['cpuUsage', 'getHeapStatistics', 'getHeapSnapshot', 'startCpuProfile']) {
    await t('dead ' + k, () => w[k]());
  }
  console.log(w.postMessage(1), w.ref(), w.unref(), w.performance.eventLoopUtilization());
});
w.on('exit', (c) => console.log('exit', c));
