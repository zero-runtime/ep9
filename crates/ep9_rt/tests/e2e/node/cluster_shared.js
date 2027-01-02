// node:cluster with one listening socket for all workers (SCHED_NONE), and a server of http.
// node: 24.22.1
// stress-every: 40
'use strict';
const cluster = require('cluster');
const http = require('http');
const { once } = require('events');

if (cluster.isWorker) {
  http.createServer((req, res) => {
    if (req.url === '/end') res.on('finish', () => cluster.worker.disconnect());
    res.setHeader('connection', 'close');
    res.end(`${req.method} ${req.url}`);
  }).listen(0, '127.0.0.1');
} else {
  cluster.schedulingPolicy = cluster.SCHED_NONE;
  const get = (port, path) => new Promise((done) => {
    http.get({ port, path, host: '127.0.0.1', agent: false }, (res) => {
      let all = '';
      res.setEncoding('utf8').on('data', (part) => { all += part; }).on('end', () => done(all));
    }).on('error', (e) => done(e.code));
  });
  (async () => {
    const workers = [cluster.fork(), cluster.fork()];
    const ports = await Promise.all(workers.map(async (worker) => (await once(worker, 'listening'))[0].port));
    // (port 0 is one port for the first server of each worker)
    print(ports[0] === ports[1]);
    for (const path of ['/a', '/b', '/c']) print(await get(ports[0], path));
    const ends = workers.map((worker) => once(worker, 'exit'));
    print(await get(ports[0], '/end'));
    print((await Promise.race(ends)).join());
    print(await get(ports[0], '/end'));
    print((await Promise.all(ends)).join(' '), Object.keys(cluster.workers).length);
  })();
}
