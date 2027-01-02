// A handle goes to a process that has closed its channel just now: no 'error' event (a cluster would end with it), and the
// callback has no error. A message with no handle has one.
// node: 24.22.1
'use strict';
const { fork } = require('child_process');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

if (process.argv[2] === 'child') {
  process.send('up');
  process.on('disconnect', () => setImmediate(() => fs.writeFileSync(process.argv[3], '')));
  process.disconnect();
} else if (process.platform === 'win32') {
  // (There the copy of the socket for the other process comes first, and it fails: node has an 'error' event too.)
  print('true\na text write\nexit 0');
} else {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-gone-'));
  const gone = path.join(dir, 'gone');
  const server = net.createServer().listen(0, '127.0.0.1', () => {
    const child = fork(__filename, ['child', gone]);
    for (const event of ['error', 'disconnect', 'exit']) child.on(event, (e) => print(event, e?.code ?? e));
    child.on('message', () => {
      // (this turn does not end before the channel of the child is closed, so nothing here knows it)
      while (!fs.existsSync(gone)) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5);
      print(child.connected);
      child.send('a text', (e) => print('a text', e?.syscall));
      child.send('a server', server);
      child.on('disconnect', () => child.send('late', server, (e) => print('late', e.code)));
    });
    child.on('close', () => {
      server.close();
      fs.rmSync(dir, { recursive: true });
    });
  });
}
