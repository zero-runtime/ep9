// The child process of the programs fork_*.js: `argv[2]` says what it does.
'use strict';
const net = require('net');
const [mode] = process.argv.slice(2);
const show = (v) => require('util').inspect(v, { depth: 4, breakLength: Infinity });
const modes = {
  // Each message comes back with its text; 'bye' ends the channel.
  echo: () => {
    process.on('message', (m) => {
      if (m === 'bye') return process.disconnect();
      process.send({ m, text: typeof m === 'string' && m.length > 100 ? m.length : show(m) });
    });
    process.on('disconnect', () => process.stdout.write('child: disconnect\n'));
  },
  // What a child sees of its channel.
  look: () => {
    const env = Object.keys(process.env).filter((key) => key.startsWith('NODE_CHANNEL') || key === 'EP9_AS_NODE');
    process.send({
      env, send: typeof process.send, connected: process.connected, channel: typeof process.channel,
      fd: typeof process.channel.fd, argv: process.argv.length, execArgv: process.execArgv.slice(-1),
    }, (e) => {
      process.channel.unref();
      process.channel.ref();
      process.disconnect();
      process.stdout.write(`child: ${e}, ${process.connected}, ${process.channel}\n`);
      try { process.disconnect(); } catch (e) { process.stdout.write(`child: ${e.code} ${e.message}\n`); }
      process.once('error', (e) => process.stdout.write(`child: error ${e.code}\n`));
      process.send('late');
      process.send('late', (e) => process.stdout.write(`child: callback ${e.code}\n`));
    });
  },
  // No listener for a message: the channel does not hold the process.
  idle: () => process.send('idle'),
  // A channel that its program holds no more.
  unref: () => {
    process.on('message', () => {});
    process.channel.unref();
    process.send('unref');
  },
  // Messages wait until somebody listens.
  late: () => { setImmediate(() => setImmediate(() => process.once('message', (m) => process.send(`late ${m}`)))); },
  // A server of the parent: this process takes some of its connections.
  server: () => {
    process.on('message', (m, server) => {
      server.on('connection', (socket) => socket.end('child'));
      process.send(`listening ${server.listening} ${typeof server.address().port}`);
      process.on('disconnect', () => server.close());
    });
  },
  // A connection of the parent.
  socket: () => {
    process.on('message', (m, socket) => {
      if (m !== 'socket') return process.disconnect();
      if (!socket) return process.send('no socket');
      process.send(`${socket instanceof net.Socket} ${socket.readyState}`);
      socket.setEncoding('utf8');
      socket.on('data', (text) => socket.write(`<${text}>`)).on('end', () => socket.end('end'));
      socket.on('close', () => process.send('closed'));
    });
  },
};
modes[mode]();
