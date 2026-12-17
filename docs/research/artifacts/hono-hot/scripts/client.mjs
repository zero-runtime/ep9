// Scratch (never merged). client.mjs <port> <HRk> <n> [conns]: n keep-alive requests, each connection sends the next one
// after its answer. Prints the answer count and the bytes of one answer.
import net from 'node:net';
import { CASES } from '../cases.mjs';
const [port, id, nArg, cArg = '8'] = process.argv.slice(2);
const spec = CASES[id];
const total = Number(nArg), conns = Number(cArg);
const body = spec.body ?? '';
const req = `${spec.method} ${spec.path} HTTP/1.1\r\nhost: localhost:${port}\r\nuser-agent: oha/1.17.0\r\naccept: */*\r\naccept-encoding: gzip, compress, deflate, br\r\n${spec.body === null ? '' : `content-type: ${spec.contentType}\r\ncontent-length: ${body.length}\r\n`}\r\n${body}`;
let sent = 0, got = 0, size = 0, bad = 0;
await new Promise((done, fail) => {
  for (let i = 0; i < conns; i++) {
    const s = net.connect(Number(port), 'localhost');
    s.setNoDelay(true);
    let buf = '';
    const next = () => { if (sent < total) { sent++; s.write(req); } else { s.end(); } };
    s.on('connect', next);
    s.on('data', (d) => {
      buf += d.toString('latin1');
      const h = buf.indexOf('\r\n\r\n');
      if (h < 0) return;
      const m = /content-length: (\d+)/i.exec(buf.slice(0, h + 2));
      const len = h + 4 + Number(m[1]);
      if (buf.length < len) return;
      if (!buf.startsWith('HTTP/1.1 200')) bad++;
      size = len; buf = buf.slice(len); got++;
      if (got === total) done();
      next();
    });
    s.on('error', fail);
  }
});
console.log(`client ${id} got ${got} bad ${bad} bytes ${size}`);
process.exit(0);
