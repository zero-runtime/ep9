// A worker of ../fork_datagrams.js: it binds a UDP socket to an address that is in use.
const port = Number(process.argv[2]);
require('dgram').createSocket('udp4').on('error', (e) => {
  process.send(`${e.code} ${e.syscall}`, () => process.disconnect());
}).bind(port, '127.0.0.1');
