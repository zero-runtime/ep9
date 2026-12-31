// stress-every: 3000
// node:net: many small parts that wait go out 1024 at a time, one time for each turn: what comes in goes on between them.
'use strict';
const net = require('net');
const server = net.createServer((s) => s.pipe(s));
server.listen(0, '127.0.0.1', () => {
  const c = net.connect(server.address().port, '127.0.0.1');
  c.on('connect', () => {
    // One large write fills the system; then 6000 small ones wait and go out as one writev.
    let echoed = 0, atEnd = -1;
    const large = Buffer.alloc(24 << 20, 1);
    c.write(large);
    for (let i = 0; i < 6000; i++) c.write('ab', i === 5999 ? () => { atEnd = echoed; } : undefined);
    c.on('data', (d) => {
      echoed += d.length;
      if (echoed === large.length + 12000) c.end();
    });
    c.on('close', () => { console.log(echoed, atEnd > 0, c.bytesWritten, c.bytesRead); server.close(); });
  });
});
