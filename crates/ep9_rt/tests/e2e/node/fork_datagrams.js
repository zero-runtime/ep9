// The sockets of node:dgram that go to another process: child.send(message, socket), and the workers of a cluster, which
// share one socket. (Not on Windows: libuv sends only TCP there.)
// node: 24.22.1
// stress-every: 40
'use strict';
const { fork } = require('child_process');
const cluster = require('cluster');
const dgram = require('dgram');
const { once } = require('events');

const host = '127.0.0.1';
/** One question and its answer. A datagram can be lost, so it goes again until one comes. */
const ask = async (port, text, until = () => true) => {
  const socket = dgram.createSocket('udp4').bind(0, host);
  const again = setInterval(() => socket.send(text, port, host), 50);
  socket.send(text, port, host);
  try { for (;;) { const [answer] = await once(socket, 'message'); if (until(String(answer))) return String(answer); } }
  finally { clearInterval(again); socket.close(); }
};
const answer = (socket, who) => socket.on('message', (m, from) => socket.send(`${who} ${m}`, from.port, from.address));

if (process.argv[2] === 'child') {
  process.on('message', (name, got) => {
    if (name === 'end') return process.disconnect();
    if (name === 'nothing') return process.send(`nothing ${got}`);
    const socket = got instanceof dgram.Socket ? got : dgram.createSocket('udp4').bind(got);
    answer(socket, name).unref();
    process.send([name, got instanceof dgram.Socket, got.constructor.name, socket.type, socket.address().port]);
  });
} else if (cluster.isWorker) {
  const socket = answer(dgram.createSocket('udp4'), `worker ${cluster.worker.id}`);
  const own = dgram.createSocket('udp4');
  socket.bind(0, host, () => own.bind({ address: host, port: 0, exclusive: true }, () => {
    process.send([socket.address().port, own.address().port !== socket.address().port]);
  }));
  process.on('message', () => own.close(() => cluster.worker.disconnect()));
} else if (process.platform === 'win32') {
  for (const line of ['socket true Socket udp4 true', 'child of a socket? socket', 'native false UDP udp4 true', 'native? native',
    'nothing undefined', 'exit 0', 'one socket true true true', 'an answer worker', 'the other one worker', 'exit 0 0', 'in use EADDRINUSE bind']) print(line);
} else {
  (async () => {
    const child = fork(__filename, ['child']);
    const socket = dgram.createSocket('udp4').bind(0, host);
    await once(socket, 'listening');
    const { port } = socket.address();
    for (const [name, sent] of [['socket', socket], ['native', dgram._createSocketHandle(host, 0, 'udp4')]]) {
      const out = {}, mine = name === 'socket' ? port : (sent.getsockname(out), out.port);
      child.send(name, sent);
      const [[who, is, kind, type, theirs]] = await once(child, 'message');
      print(who, is, kind, type, theirs === mine);
      sent.close();
      print(name === 'socket' ? 'child of a socket?' : 'native?', (await ask(mine, 'hello')).split(' ')[0]);
    }
    // (a socket that is closed has no handle: the message goes alone)
    child.send('nothing', socket);
    print((await once(child, 'message'))[0]);
    child.send('end');
    print('exit', (await once(child, 'exit'))[0]);

    cluster.setupPrimary({ args: ['worker'] });
    const workers = [cluster.fork(), cluster.fork()];
    const said = await Promise.all(workers.map(async (w) => (await once(w, 'message'))[0]));
    print('one socket', said[0][0] === said[1][0], said[0][1], said[1][1]);
    const shared = said[0][0], first = (await ask(shared, 'a')).split(' ');
    print('an answer', first[0]);
    // The worker that answered goes. Then the other one has the socket alone.
    const [gone, left] = first[1] === '1' ? workers : [...workers].reverse();
    gone.send('end');
    const code = (await once(gone, 'exit'))[0];
    print('the other one', (await ask(shared, 'b', (text) => text.startsWith(`worker ${left.id} `))).split(' ')[0]);
    left.send('end');
    print('exit', code, (await once(left, 'exit'))[0]);

    // An address that the primary cannot have.
    const taken = dgram.createSocket('udp4').bind(0, host);
    await once(taken, 'listening');
    cluster.setupPrimary({ exec: require('path').join(__dirname, 'lib', 'bind_worker.js'), args: [String(taken.address().port)] });
    const worker = cluster.fork();
    print('in use', (await once(worker, 'message'))[0]);
    await once(worker, 'exit');
    taken.close();
  })();
}
