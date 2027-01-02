// The servers and the connections that go to a child process: `child.send(message, handle)`.
// node: 24.22.1
// stress-every: 40
'use strict';
const { fork } = require('child_process');
const net = require('net');
const path = require('path');
const program = path.join(__dirname, 'lib', 'fork_child.js');
const event = (of, name) => new Promise((done) => { of.once(name, done); });
const ask = (port, text) => new Promise((done) => {
  let all = '';
  const socket = net.connect(port, '127.0.0.1', () => { if (text) socket.end(text); });
  socket.setEncoding('utf8').on('data', (part) => { all += part; }).on('close', () => done(all));
});

(async () => {
  // A server: the child listens on the same address. The parent closes its own, and then only the child answers.
  {
    const child = fork(program, ['server']);
    const server = net.createServer((socket) => socket.end('parent'));
    await new Promise((done) => { server.listen(0, '127.0.0.1', done); });
    const { port } = server.address();
    child.send('server', server);
    print(await event(child, 'message'), server.listening);
    const both = new Set();
    for (let i = 0; i < 5; i++) both.add(await ask(port));
    print([...both].every((who) => who === 'parent' || who === 'child'));
    await new Promise((done) => { server.close(done); });
    print(await ask(port), await ask(port));
    child.disconnect();
    print('exit', await event(child, 'exit'));
  }

  // A connection: the parent has it no more, and the child reads and writes. With `keepOpen` the parent has it still:
  // it closes its own when the child has the connection (macOS loses what a socket holds that is only on its way).
  for (const keepOpen of [false, true]) {
    const child = fork(program, ['socket']);
    const log = [];
    let mine, answer;
    const all = new Promise((done) => {
      const note = (text) => { if (log.push(text) === (keepOpen ? 4 : 3)) done(); };
      child.on('message', (m) => {
        note(m);
        if (keepOpen && m === 'true open') mine.destroy();
      });
      const server = net.createServer({ pauseOnConnect: true }, (socket) => {
        mine = socket.on('close', () => note('parent closed'));
        child.send('socket', socket, { keepOpen }, (e) => note(`sent ${e} ${socket.destroyed}`));
        server.close();
      });
      answer = new Promise((done) => {
        server.listen(0, '127.0.0.1', () => done(ask(server.address().port, 'hello')));
      });
    });
    print(JSON.stringify(await answer));
    await all;
    print(log.sort().join(', '));
    child.send('bye');
    print('exit', await event(child, 'exit'));
  }

  // What is no handle, and a connection that has gone.
  {
    const child = fork(program, ['socket']);
    const error = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code} ${e.message}`; } };
    print(error(() => child.send('a', { handle: 1 })));
    const server = net.createServer();
    await new Promise((done) => { server.listen(0, '127.0.0.1', done); });
    const socket = net.connect(server.address().port, '127.0.0.1');
    await event(socket, 'connect');
    socket.destroy();
    child.send('socket', socket);
    print(await event(child, 'message'));
    server.close();
    child.send('bye');
    print('exit', await event(child, 'exit'));
  }
})();
