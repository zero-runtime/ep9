// node:cluster: the workers share a server by turns (SCHED_RR); the events, the ends and the errors.
// node: 24.22.1
// stress-every: 40
'use strict';
const cluster = require('cluster');
const net = require('net');

if (cluster.isWorker) {
  const { worker } = cluster;
  const say = (m) => process.send(m);
  process.on('message', ({ act, port }) => {
    if (act === 'listen') {
      const server = net.createServer((socket) => socket.end(String(worker.id)));
      server.on('error', (e) => say({ error: e.message.replace(port, 'PORT'), code: e.code, syscall: e.syscall, port: e.port === port }));
      server.listen({ port, host: '127.0.0.1' }, () => say({ port: server.address().port }));
      globalThis.server = server;
    }
    if (act === 'close') server.close(() => say('closed'));
    if (act === 'leave') worker.disconnect();
    if (act === 'kill') worker.kill();
    if (act === 'throw') throw new Error('x');
  });
  say({ id: worker.id, class: worker instanceof cluster.Worker, main: cluster.isPrimary, env: 'NODE_UNIQUE_ID' in process.env, state: worker.state });
} else {
  const { once } = require('events');
  const ask = (port) => new Promise((done) => {
    let all = '';
    net.connect(port, '127.0.0.1').setEncoding('utf8').on('data', (part) => { all += part; }).on('close', () => done(all)).on('error', (e) => done(e.code));
  });
  const message = async (worker) => (await once(worker, 'message'))[0];
  const ends = (worker) => Promise.all([once(worker, 'exit'), once(worker, 'disconnect')]);
  // (the worker tells its program first, and then the primary)
  const listen = async (worker) => {
    const told = once(worker, 'listening');
    worker.send({ act: 'listen', port: 0 });
    const m = await message(worker);
    await told;
    return m;
  };
  const log = [];
  for (const event of ['fork', 'online', 'listening', 'disconnect', 'exit']) {
    cluster.on(event, (worker, info) => log.push(`${event} ${worker.id}${event === 'listening' ? ` ${info.addressType} ${info.address} ${typeof info.port}` : ''}`));
  }
  const flush = (sort) => { const all = log.splice(0); print((sort ? all.sort() : all).join(', ')); };
  const start = async () => {
    const worker = cluster.fork({ FROM: 'here' });
    print(JSON.stringify(await message(worker)), worker.isConnected(), worker.isDead());
    return worker;
  };

  (async () => {
    print(cluster.isPrimary, cluster.isMaster, cluster.isWorker, Object.keys(cluster).join());
    print(typeof cluster.schedulingPolicy, cluster.SCHED_NONE, cluster.SCHED_RR, typeof cluster.Worker);
    cluster.once('setup', (settings) => print('setup', Object.keys(settings).join()));
    // (on Windows it is SCHED_NONE)
    cluster.schedulingPolicy = cluster.SCHED_RR;
    cluster.setupPrimary({ args: ['worker'] });
    const one = await start();
    const two = await start();
    print(Object.keys(cluster.workers).join());
    flush();

    // One address for both.
    const { port } = await listen(one);
    // (the first port 0 of each worker is one port)
    print((await listen(two)).port === port);
    flush();
    const who = [];
    for (let i = 0; i < 6; i++) who.push(await ask(port));
    print(who.every((id) => id === '1' || id === '2'));

    // One closes the server, then the other has all.
    two.send({ act: 'close' });
    print(await message(two));
    print([await ask(port), await ask(port)].join());

    // An address that somebody else has.
    const busy = net.createServer();
    await new Promise((done) => { busy.listen(0, '127.0.0.1', done); });
    two.send({ act: 'listen', port: busy.address().port });
    print(JSON.stringify(await message(two)));
    busy.close();

    // The ends: by the worker, by the primary, by an error, by a signal.
    two.send({ act: 'leave' });
    await ends(two);
    print(two.exitedAfterDisconnect, two.process.exitCode, two.isDead(), two.isConnected(), Object.keys(cluster.workers).join());
    let state;
    one.once('exit', () => { state = one.state; });
    const gone = ends(one);
    print(one.disconnect() === one);
    await gone;
    print(one.exitedAfterDisconnect, one.process.exitCode, state);
    flush(true);
    print(await ask(port));
    const three = await start();
    three.process.on('error', () => {});
    three.send({ act: 'kill' });
    await ends(three);
    print(three.exitedAfterDisconnect, three.process.exitCode, three.process.signalCode);
    const four = await start();
    const end = ends(four);
    four.kill();
    await end;
    print(four.exitedAfterDisconnect, four.process.exitCode, four.process.signalCode);
    await start();
    await new Promise((done) => { cluster.disconnect(done); });
    print('all gone', Object.keys(cluster.workers).length);
    cluster.settings.execArgv = 5;
    try { cluster.fork(); } catch (e) { print(e.name, e.message); }
  })();
}
