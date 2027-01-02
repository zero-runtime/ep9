// node: 24.22.1
// stress-every: 100
// What a worker gets from its parent: argv, execArgv, env (a copy, its own, or the one of the parent), the data of the
// environment; and the members of process that it does not have.
const { Worker, SHARE_ENV, setEnvironmentData, getEnvironmentData } = require('worker_threads');
setEnvironmentData('a', { x: 1 });
setEnvironmentData('b', 2);
setEnvironmentData('b');
process.env.ZZ = 'parent';
const ask = (code, o) =>
  new Promise((ok) => {
    const w = new Worker(
      `const wt = require('worker_threads'); const r = (() => { ${code} })(); wt.parentPort.postMessage(r)`,
      { eval: true, ...o },
    );
    w.on('message', (m) => console.log(JSON.stringify(m)));
    w.on('error', (e) => console.log('E', e.message));
    w.on('exit', ok);
  });
(async () => {
  await ask('return [process.argv.length, process.argv.slice(2), process.execArgv]', {
    argv: [1, null, 'x', Symbol('q')],
    execArgv: ['--no-warnings'],
  });
  await ask(
    'return [process.env.ZZ, process.env.Q, (process.env.ZZ = "w", process.env.ZZ), Object.keys(process.env).length]',
    { env: { ZZ: 5, Q: undefined, U: null } },
  );
  await ask(
    'process.env.ZZ = "shared"; process.env.NEW1 = 1; delete process.env.NEW2; return Object.keys(process.env).includes("NEW1")',
    { env: SHARE_ENV },
  );
  console.log(process.env.ZZ, process.env.NEW1);
  process.env.T2 = 'x';
  await ask('return process.env.T2', { env: SHARE_ENV });
  await ask('process.env.ZZ = "own"; return process.env.ZZ');
  console.log(process.env.ZZ);
  await ask(
    'return [wt.getEnvironmentData("a"), wt.getEnvironmentData("b"), wt.threadId > 0, wt.isMainThread, wt.threadName, wt.resourceLimits.stackSizeMb]',
    { resourceLimits: { stackSizeMb: 4 } },
  );
  await ask(
    'const out = []; for (const f of ["chdir","abort","umask"]) { try { const r = process[f](f === "umask" ? undefined : "/"); out.push(f + " " + typeof r); } catch (e) { out.push(f + " " + e.code + " " + e.message); } } try { process.umask(1) } catch (e) { out.push(e.code) } try { process.title = "x"; out.push("title") } catch (e) { out.push(e.code + e.message) } return out',
  );
  await ask(
    'return [typeof process.send, process.connected, typeof process.on, process.debugPort === undefined, process.pid === ' +
      process.pid + ', process.ppid > 0]',
  );
  await ask(
    'return require.main === undefined ? "u" : String(require.main && require.main.id) + __filename + typeof module + typeof exports',
  );
  await ask('process.on("SIGINT", () => {}); return process.listenerCount("SIGINT")');
  await ask('process.exitCode = 5; return process.exitCode');
  await ask('return wt.workerData', {
    workerData: { a: new Map([[1, { b: new Set([1]) }]]), d: new Date(0), e: new RangeError('x').message },
  });
  await ask(
    'return process.memoryUsage().rss > 0 && process.uptime() > 0 && process.hrtime.bigint() > 0n && process.cpuUsage().user >= 0 && process.resourceUsage().maxRSS > 0',
  );
})();
