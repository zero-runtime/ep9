// TLS servers in a cluster (each way of sharing), and a connection that a child process makes safe: the parent accepts it,
// and the child has the keys.
// node: 24.22.1
// stress-every: 60
'use strict';
const tls = require('tls'), net = require('net'), https = require('https'), cluster = require('cluster');
const { fork } = require('child_process');
const { file, pair, once, listen } = require('./lib/help.js');
const hello = (port) => new Promise((done) => {
  let all = '';
  const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt') });
  c.setEncoding('utf8').on('data', (d) => { all += d; }).on('error', (e) => done(e.code)).on('close', () => done(`${all} ${c.authorized}`));
});

if (process.argv[2] === 'child') {
  process.on('message', (m, socket) => {
    if (!socket) return process.disconnect();
    const c = new tls.TLSSocket(socket, { isServer: true, ...pair('rsa') });
    c.on('data', (d) => c.end(`child, ${d}`)).on('close', () => process.send('closed'));
    process.send('has it');
  });
} else if (cluster.isWorker) {
  const server = tls.createServer(pair('rsa'), (c) => c.end(`worker ${cluster.worker.id}`));
  server.listen(0, '127.0.0.1', () => {
    const web = https.createServer(pair('ec'), (req, res) => { res.setHeader('connection', 'close'); res.end(req.url); });
    web.listen(0, '127.0.0.1', () => process.send([server.address().port, web.address().port]));
  });
  process.on('message', () => cluster.worker.disconnect());
} else if (process.argv[2] === 'primary') {
  (async () => {
    const name = process.argv[3];
    cluster.schedulingPolicy = Number(process.argv[4]);
    const workers = [cluster.fork(), cluster.fork()];
    const said = await Promise.all(workers.map(async (w) => (await once(w, 'message'))[0]));
    const [port, web] = said[0];
    console.log(name, said[1][0] === port, said[1][1] === web);
    const who = []; for (let i = 0; i < 4; i++) who.push(await hello(port));
    console.log(who.every((w) => /^worker \d true$/.test(w)));
    console.log(await new Promise((done) => {
      https.get({ port: web, host: '127.0.0.1', servername: 'localhost', path: '/a', ca: file('ca.crt'), agent: false }, (res) => {
        res.setEncoding('utf8').on('data', (d) => done(`${res.statusCode} ${d}`));
      }).on('error', (e) => done(e.code));
    }));
    const ends = workers.map((w) => once(w, 'exit')); for (const w of workers) w.send('end');
    console.log((await Promise.all(ends)).join(' '));
  })();
} else {
  (async () => {
    for (const [name, policy] of [['one by one', cluster.SCHED_RR], ['shared', cluster.SCHED_NONE]]) {
      const p = fork(__filename, ['primary', name, String(policy)], { stdio: ['ignore', 'pipe', 'inherit', 'ipc'] });
      let out = '';
      p.stdout.setEncoding('utf8').on('data', (d) => { out += d; });
      await once(p, 'close');
      for (const line of out.replaceAll('\r', '').trimEnd().split('\n')) print(line);
    }
    const child = fork(__filename, ['child']);
    const server = net.createServer({ pauseOnConnect: true }, (socket) => child.send('take', socket));
    const port = await listen(server);
    const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt') }, () => c.write('hello'));
    c.setEncoding('utf8').on('data', (d) => print(d, c.authorized));
    const words = []; child.on('message', (m) => words.push(m));
    await once(c, 'close');
    while (words.length < 2) await once(child, 'message');
    print(words.join(', '));
    child.send('end');
    print('exit', (await once(child, 'exit'))[0]);
    server.close();
  })();
}
