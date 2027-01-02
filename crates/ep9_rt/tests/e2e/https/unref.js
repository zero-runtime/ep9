// stress-every: 20
// A connection that the program let go with unref() does not hold the process while its handshake waits for the peer, also if a request, a write or an end waits behind the handshake.
'use strict';
const net = require('net'), { spawn } = require('child_process'); const [, , how, port] = process.argv, at = { port, host: '127.0.0.1' };
const ways = {
  request: () => require('https').get(at).on('error', () => {}).on('socket', (c) => c.unref()),
  write: () => { const c = require('tls').connect(at); c.on('error', () => {}); c.write('x'); c.unref(); },
  end: () => { const c = require('tls').connect(at); c.on('error', () => {}); c.end('x'); c.unref(); },
  connected: () => { const c = require('tls').connect(at); c.on('error', () => {}); c.write('x'); c.on('connect', () => c.unref()); },
  starttls: () => { const below = net.connect(at), c = require('tls').connect({ socket: below }); c.on('error', () => {}); c.write('x'); below.on('connect', () => c.unref()); },
};
if (how) ways[how]();
else {
  // (a server that reads and says nothing)
  const mute = net.createServer((c) => { c.on('error', () => {}); c.resume(); });
  mute.listen(0, '127.0.0.1', async () => {
    for (const way in ways) { const p = spawn(process.execPath, [...require('../node/lib/program'), __filename, way, mute.address().port], { stdio: 'inherit' }); const [code, signal] = await require('events').once(p, 'exit'); console.log(way, code, signal); }
    mute.close();
  });
}
