// stress-every: 200
// node:https proxy tunnel counts Latin-1 header bytes (not UTF-8 byte offsets) against maxHeaderSize.
'use strict';
const https = require('https'), http = require('http'), { file, listen } = require('../tls/lib/help.js');

const probe = async (padLen, maxHeaderSize) => {
  const proxy = http.createServer();
  proxy.on('connect', (req, sock) => {
    sock.on('error', () => {});
    // 22 + padLen + 4 bytes of header (with 0xE9 non-ASCII Latin-1 bytes) + 20 trailing bytes in one chunk
    const hdr = Buffer.concat([
      Buffer.from('HTTP/1.1 200 OK\r\nX-A: '),
      Buffer.alloc(padLen, 0xe9),
      Buffer.from('\r\n\r\n'),
      Buffer.alloc(20, 0x16),
    ]);
    sock.end(hdr);
  });
  const pport = await listen(proxy);
  const agent = new https.Agent({ proxyEnv: { HTTPS_PROXY: `http://127.0.0.1:${pport}` }, ca: file('ca.crt') });
  const res = await new Promise((resolve) => {
    const req = https.get({ host: 'localhost', port: 443, agent, maxHeaderSize }, (r) => {
      r.resume(); resolve('ok');
    });
    req.on('error', (e) => resolve(`${e.code}`));
  });
  agent.destroy();
  proxy.closeAllConnections(); proxy.close();
  return res;
};

(async () => {
  // 22 + 50 + 4 = 76 Latin-1 bytes <= 80: passes header limit, fails later on closed tunnel socket
  console.log('hdr_76_limit_80', await probe(50, 80));
  // 22 + 55 + 4 = 81 Latin-1 bytes > 80: exceeds header limit
  console.log('hdr_81_limit_80', await probe(55, 80));
})();
