// node: 24.22.1
// stress-every: 500
// What a worker writes, and the order of the events of the worker and of its streams, for each kind of end.
const { Worker } = require('worker_threads');
const run = (code, opts = {}) =>
  new Promise((ok) => {
    const w = new Worker(code, { eval: true, stdout: true, stderr: true, ...opts });
    const log = [];
    let o = '', e = '';
    // (the streams end behind the exit event)
    const over = () =>
      log.length && ['oend', 'eend', 'oclose'].every((x) => log.includes(x))
        ? setImmediate(() => ok({ log: log.join(' '), o, e: e.split('\n')[0] }))
        : setImmediate(over);
    w.stdout.on('data', (d) => {
      o += d;
    });
    w.stderr.on('data', (d) => {
      e += d;
    });
    w.stdout.on('end', () => log.push('oend'));
    w.stderr.on('end', () => log.push('eend'));
    w.stdout.on('close', () => log.push('oclose'));
    for (const n of ['online', 'message', 'error', 'exit', 'messageerror']) {
      w.on(n, (v) => {
        log.push(n + ':' + (v && v.message || v));
        if (n === 'exit') over();
      });
    }
    opts.go?.(w);
  });
(async () => {
  const p = async (n, ...a) => console.log(n, JSON.stringify(await run(...a)));
  await p('log', 'console.log(1); console.error(2); console.log({a:1})');
  await p('write', 'process.stdout.write("a", () => process.stdout.write("b"));');
  await p(
    'writecb',
    'const { parentPort: p } = require("worker_threads"); process.stdout.write("a", () => p.postMessage("cb")); p.postMessage("sync")',
  );
  await p('exit in write', 'process.stdout.write("x".repeat(10)); process.exit(3)');
  await p('exit msg', 'require("worker_threads").parentPort.postMessage(1); process.exit(4)');
  await p('throw', 'console.log("before"); throw new Error("boom")');
  await p('reject', 'Promise.reject(new TypeError("rej"))');
  await p('throw null', 'throw null');
  await p('throw fn', 'throw () => {}');
  await p('throw obj', 'throw { a: 1 }');
  await p(
    'exit handler',
    'process.on("exit", (c) => { console.log("x", c); process.exitCode = 9; }); process.exitCode = 2',
  );
  await p('exit handler throw', 'process.on("exit", (c) => { throw new Error("late"); })');
  await p(
    'uncaught',
    'process.on("uncaughtException", (e) => { console.log("U", e.message); }); setTimeout(() => console.log("t"), 5); throw new Error("q")',
  );
  await p(
    'stdin none',
    'process.stdin.on("data", (d) => console.log("d" + d)); process.stdin.on("end", () => console.log("end"))',
  );
  await p(
    'stdin',
    'process.stdin.setEncoding("utf8"); process.stdin.on("data", (d) => console.log("d" + d)); process.stdin.on("end", () => console.log("end"))',
    {
      stdin: true,
      go: (w) => {
        w.stdin.write('a');
        w.stdin.write(Buffer.from('b'));
        w.stdin.end('c');
      },
    },
  );
  await p('stdin enc', 'process.stdin.on("data", (d) => console.log(d.toString("hex"))); ', {
    stdin: true,
    go: (w) => {
      w.stdin.end('6162', 'hex');
    },
  });
  await p('end stdout', 'process.stdout.end("z"); setTimeout(() => {}, 20)');
  await p('destroy stdout', 'process.stdout.destroy(); setTimeout(() => {}, 20)');
  await p('pipe', 'process.stdin.pipe(process.stdout)', {
    stdin: true,
    go: (w) => {
      w.stdin.write('hello ');
      w.stdin.end('world');
    },
  });
  await p(
    'props',
    'const s = process.stdout; console.log(s.isTTY, s.fd, s.columns, s.writableHighWaterMark === require("stream").getDefaultHighWaterMark(), s.constructor.name, process.stdin.constructor.name, process.stdin.fd, process.stdin.isTTY)',
  );
  await p('sync writes', 'for (let i = 0; i < 3000; i++) process.stdout.write("x"); ');
  const big = await run('for (let i = 0; i < 400; i++) process.stdout.write("y".repeat(1000));');
  console.log('big', big.o.length, big.log);
  await p('console after end', 'process.on("exit", () => console.log("last"))');
  await p('nextTick exit', 'process.nextTick(() => { console.log("t"); process.exit(); }); console.log("s")');
  await p('terminate', 'setInterval(() => {}, 1000); console.log("go")', {
    go: (w) => w.stdout.once('data', () => w.terminate().then((c) => console.log('term', c))),
  });
})();
