// Twin test for Worker class (lane sr-workers): replaced members (emit, on, once, ref, unref,
// removeAllListeners, terminate, [Symbol.asyncDispose], process.nextTick/emit/emitWarning,
// path.isAbsolute/resolve, url.fileURLToPath), options Proxy order, hostile options cleanup,
// performance.eventLoopUtilization shape, environmentData inheritance.
const { Worker, setEnvironmentData, getEnvironmentData } = require('node:worker_threads');
const path = require('node:path');

// 1. Options Proxy read order & hostile option cleanup.
{
  const seen = [];
  const opts = new Proxy({ eval: true }, {
    get(t, p, r) {
      seen.push(String(p));
      if (p === 'workerData') throw new RangeError('bad workerData');
      return Reflect.get(t, p, r);
    },
  });
  try {
    new Worker('1', opts);
    print('hostile: no throw');
  } catch (e) {
    print('hostile:', e.name, e.message);
  }
  print('proxy reads:', seen.join(','));
}

// 2. Replaced path.isAbsolute / path.resolve.
{
  const origIsAbs = path.isAbsolute;
  const origResolve = path.resolve;
  const calls = [];
  path.isAbsolute = (p) => { calls.push('isAbsolute:' + p); return origIsAbs(p); };
  path.resolve = (p) => { calls.push('resolve:' + p); throw new RangeError('stop-resolve'); };
  try {
    try { new Worker('./a.js'); } catch (e) { print('rel path:', e.message); }
    print('path calls:', calls.join(','));
  } finally {
    path.isAbsolute = origIsAbs;
    path.resolve = origResolve;
  }
}

// 3. Subclass with replaced emit/on/once/ref/unref/removeAllListeners/terminate + [Symbol.asyncDispose]
//    + process.emit('worker') + environmentData + performance.eventLoopUtilization.
(async () => {
  // First setEnvironmentData inside a workerData getter (before any prior setEnvironmentData call).
  {
    const w0 = new Worker(`
      const { parentPort, getEnvironmentData } = require('node:worker_threads');
      parentPort.postMessage(getEnvironmentData('fromGetter'));
    `, {
      eval: true,
      workerData: {
        get x() {
          setEnvironmentData('fromGetter', 'late-env');
          return 1;
        },
      },
    });
    const got0 = await new Promise((resolve) => {
      let msg;
      w0.on('message', (m) => { msg = m; });
      w0.on('exit', () => resolve(msg));
    });
    print('late envData getter:', got0);
    setEnvironmentData('fromGetter', undefined);
  }

  setEnvironmentData('greeting', 'hello-sr-workers');
  setEnvironmentData('drop', 1);
  setEnvironmentData('drop', undefined);
  print('env main:', getEnvironmentData('greeting'), getEnvironmentData('drop'));

  const seenWorkerEvents = [];
  const onWorker = (w) => seenWorkerEvents.push(w instanceof SubWorker);
  process.on('worker', onWorker);

  const hooks = [];
  class SubWorker extends Worker {
    emit(ev, ...a) {
      if (ev === 'online' || ev === 'message' || ev === 'exit') hooks.push('emit:' + ev);
      return super.emit(ev, ...a);
    }
    ref() { hooks.push('ref'); return super.ref(); }
    unref() { hooks.push('unref'); return super.unref(); }
    removeAllListeners(ev) {
      hooks.push('rm:' + (ev === undefined ? 'all' : ev));
      return super.removeAllListeners(ev);
    }
  }

  const w = new SubWorker(`
    const { parentPort, getEnvironmentData } = require('node:worker_threads');
    parentPort.postMessage(getEnvironmentData('greeting') + '|' + getEnvironmentData('drop'));
  `, { eval: true, name: '  custom-name  ' });

  const eluFn = w.performance.eventLoopUtilization;
  print('elu fn:', eluFn.name, eluFn.length);
  const elu0 = eluFn();
  print('elu before online:', elu0.idle, elu0.active, elu0.utilization);
  print('threadName:', w.threadName, 'stdin:', w.stdin, 'threadId>0:', w.threadId > 0);

  const got = await new Promise((resolve) => {
    let msg;
    w.on('message', (m) => { msg = m; });
    w.on('exit', (code) => resolve([msg, code]));
  });
  print('worker got:', got.join(','));
  print('after exit:', w.threadId, w.threadName, Object.keys(w.resourceLimits).length);
  const elu1 = w.performance.eventLoopUtilization();
  print('elu after exit:', elu1.idle, elu1.active, elu1.utilization);
  // postMessage after exit is a silent no-op; terminate after exit resolves to undefined.
  w.postMessage('late');
  print('terminate after exit:', await w.terminate());
  print('process worker event:', seenWorkerEvents.join(','));
  print('hooks has online/message/exit/rm:',
    hooks.includes('emit:online'),
    hooks.includes('emit:message'),
    hooks.includes('emit:exit'),
    hooks.includes('rm:message'),
    hooks.includes('rm:all'));

  // 4. [Symbol.asyncDispose] calls replaced `this.terminate()` and awaits it.
  const disposeCalls = [];
  const fake = {
    terminate() {
      disposeCalls.push('called');
      return { then(res) { disposeCalls.push('then'); res(99); } };
    },
  };
  const dr = await Worker.prototype[Symbol.asyncDispose].call(fake);
  print('asyncDispose:', disposeCalls.join(','), dr);

  // 5. terminate(cb) emits DEP0132 via process.emitWarning and calls this.ref() & cb(null, code).
  const warnings = [];
  const origWarn = process.emitWarning;
  process.emitWarning = (msg, type, code) => warnings.push(`${type}:${code}`);
  try {
    const w2 = new Worker('setInterval(() => {}, 1000)', { eval: true });
    await new Promise((r) => w2.once('online', r));
    let cbArgs;
    const p = w2.terminate((err, code) => { cbArgs = [err, code]; });
    const termCode = await p;
    print('term cb:', warnings.join(','), cbArgs.join(','), termCode);

    // 6. terminate() one-shot resolver guard: once() calls resolve(42) then throws -> fulfills 42.
    const w3 = new Worker('setInterval(() => {}, 1000)', { eval: true });
    await new Promise((r) => w3.once('online', r));
    const origOnce = w3.once.bind(w3);
    w3.once = (ev, fn) => {
      if (ev === 'exit') {
        origOnce(ev, () => {});
        fn(42);
        throw new Error('after resolve');
      }
      return origOnce(ev, fn);
    };
    print('term resolve-then-throw:', await w3.terminate());

    // 7. transferList shrinking during iteration & env snapshot before value coercion.
    const ab1 = new ArrayBuffer(4);
    const ab2 = new ArrayBuffer(4);
    const tl = [];
    Object.defineProperty(tl, 0, { enumerable: true, configurable: true, get() { tl.length = 1; return ab1; } });
    tl[1] = ab2;
    const env = {
      A: { toString() { env.B = 'mutated'; return 'a'; } },
      B: 'original',
    };
    const w4 = new Worker(`
      const { parentPort, workerData } = require('node:worker_threads');
      parentPort.postMessage(workerData.byteLength + ':' + process.env.A + ':' + process.env.B);
    `, { eval: true, workerData: ab1, transferList: tl, env });
    const got4 = await new Promise((resolve) => {
      let msg;
      w4.on('message', (m) => { msg = m; });
      w4.on('exit', () => resolve(msg));
    });
    print('transfer/env snapshot:', got4, ab1.detached, ab2.detached);

    // 8. Overridden emit returning a rejected promise must NOT trigger uncaughtException via MessagePort.
    let uncaughtHit = 0;
    const onUncaught = () => { uncaughtHit++; };
    let unhandledHit = 0;
    const onUnhandled = () => { unhandledHit++; };
    process.on('uncaughtException', onUncaught);
    process.on('unhandledRejection', onUnhandled);
    const w5 = new Worker("require('node:worker_threads').parentPort.postMessage('hi')", { eval: true });
    const origEmit = w5.emit.bind(w5);
    w5.emit = (ev, ...a) => {
      origEmit(ev, ...a);
      if (ev === 'message') return Promise.reject(new Error('emit-rej'));
      return true;
    };
    await new Promise((r) => w5.once('exit', r));
    await new Promise((r) => setImmediate(r));
    process.off('uncaughtException', onUncaught);
    process.off('unhandledRejection', onUnhandled);
    print('emit reject:', uncaughtHit, unhandledHit);

    // 9. options.env getter read count (3 reads, uses 3rd) and shrinking proxied argv array.
    let envReads = 0;
    let readDeletedIdx = false;
    const rawArgv = ['a', 'b'];
    const proxyArgv = new Proxy(rawArgv, {
      get(t, k, r) {
        if (k === '0') { rawArgv.length = 1; return 'zero'; }
        if (k === '1') { readDeletedIdx = true; throw new Error('read deleted 1'); }
        return Reflect.get(t, k, r);
      },
    });
    const w6 = new Worker(`
      const { parentPort } = require('node:worker_threads');
      parentPort.postMessage(process.env.WHICH + ':' + process.argv[2]);
    `, {
      eval: true,
      argv: proxyArgv,
      get env() { envReads++; return { WHICH: String(envReads) }; },
    });
    const got6 = await new Promise((resolve) => {
      let msg;
      w6.on('message', (m) => { msg = m; });
      w6.on('exit', () => resolve(msg));
    });
    print('env/argv getter:', envReads, readDeletedIdx, got6);

    // 10. Constructible w.performance.eventLoopUtilization, NEL U+0085 preserved in options.name,
    //     and Node getter read counts for resourceLimits + truthy/invalid options.
    {
      const rlCounts = {};
      const rl = new Proxy(
        { maxOldGenerationSizeMb: 10, maxYoungGenerationSizeMb: 4, codeRangeSizeMb: 2, stackSizeMb: 4 },
        {
          get(t, p, r) {
            rlCounts[p] = (rlCounts[p] || 0) + 1;
            return Reflect.get(t, p, r);
          },
        },
      );
      const optReads = {};
      const opts = new Proxy(
        { eval: true, argv: ['x'], name: ' \u0085nel\u0085 ', resourceLimits: rl },
        {
          get(t, p, r) {
            optReads[p] = (optReads[p] || 0) + 1;
            return Reflect.get(t, p, r);
          },
        },
      );
      const w7 = new Worker('', opts);
      const eluInst = new w7.performance.eventLoopUtilization();
      const nelCodes = [...w7.threadName].map((c) => c.codePointAt(0).toString(16)).join(',');
      await new Promise((r) => w7.on('exit', r));
      print(
        'elu/nel/reads:',
        typeof eluInst,
        `${eluInst.idle}:${eluInst.active}:${eluInst.utilization}`,
        nelCodes,
        `${optReads.argv}/${optReads.name}`,
        `${rlCounts.maxOldGenerationSizeMb}/${rlCounts.maxYoungGenerationSizeMb}/${rlCounts.codeRangeSizeMb}/${rlCounts.stackSizeMb}`,
      );

      // Invalid options.eval & options.env getter read counts.
      let evalReads = 0;
      try {
        new Worker(123, { get eval() { evalReads++; return true; } });
      } catch (e) {
        print('bad eval reads:', evalReads, e.code);
      }
      let badEnvReads = 0;
      try {
        new Worker('', { eval: true, get env() { badEnvReads++; return 42; } });
      } catch (e) {
        print('bad env reads:', badEnvReads, e.code);
      }
    }
  } finally {
    process.emitWarning = origWarn;
    process.off('worker', onWorker);
    setEnvironmentData('greeting', undefined);
  }
})();
