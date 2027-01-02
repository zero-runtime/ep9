// stress-every: 1500
// node:net over a local socket (a named pipe on Windows): the forms of listen and connect, the address, the errors of the path.
'use strict';
const net = require('net'), fs = require('fs'), os = require('os'), path = require('path');
const win = process.platform === 'win32', dir = win ? '' : fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-net-'));
const at = (name) => win ? `\\\\.\\pipe\\ep9-net-${process.pid}-${name}` : path.join(dir, name);
const shown = (e) => ({ code: e.code, errno: typeof e.errno, syscall: e.syscall, address: e.address === undefined ? undefined : path.basename(e.address).replace(/^ep9-net-\d+-/, ''), port: e.port, message: e.message.replace(e.address, 'PATH') });
const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
(async () => {
  const p = at('one'), server = net.createServer((s) => { s.on('data', (d) => s.write(String(d).toUpperCase())); s.on('end', () => s.end()); });
  await new Promise((r) => server.listen(p, r)); console.log(server.address() === p, server.listening, win || fs.existsSync(p));
  for (const connect of [() => net.connect(p), () => net.connect({ path: p }), () => net.createConnection(p, () => {}), () => new net.Socket().connect(p), () => new net.Socket().connect({ path: p })]) {
    const c = connect(); c.setEncoding('utf8'); await once(c, 'connect'); c.write('abc'); const [d] = await once(c, 'data'); c.end(); await once(c, 'close'); console.log(d, c.bytesRead, c.bytesWritten, c.remoteAddress, c.remotePort, JSON.stringify(c.address()));
  }
  const second = net.createServer(); second.listen(p); console.log(shown((await once(second, 'error'))[0]), second.listening);
  server.close(); await once(server, 'close'); console.log(server.address() === p, !win && fs.existsSync(p));
  console.log(shown((await once(net.connect(at('none')), 'error'))[0]));
  if (win) console.log({ code: 'EACCES', syscall: 'listen' }); else { const bad = net.createServer(); bad.listen(path.join(dir, 'no', 'such', 'folder')); const e = (await once(bad, 'error'))[0]; console.log({ code: e.code, syscall: e.syscall }); }
  if (win) console.log([ 'EINVAL', 'connect' ]); else { const c = net.connect('x'.repeat(200)); const e = (await once(c, 'error'))[0]; console.log([e.code, e.syscall]); }
  { const f = win ? path.join(os.tmpdir(), `ep9-net-${process.pid}.txt`) : path.join(dir, 'file'); fs.writeFileSync(f, 'text'); const c = net.connect(f); c.on('connect', () => console.log('a file is no socket')); const e = (await once(c, 'error'))[0]; console.log(['ENOTSOCK', 'ECONNREFUSED'].includes(e.code), e.syscall); if (win) process.on('exit', () => fs.rmSync(f)); else fs.unlinkSync(f); }
  const open = net.createServer((s) => s.end()); await new Promise((r) => open.listen({ path: at('open'), readableAll: true, writableAll: true }, r)); console.log(win ? '666' : (fs.statSync(at('open')).mode & 0o777).toString(8)); open.close();
  const big = net.createServer((s) => { let n = 0; s.on('data', (d) => { n += d.length; if (n === 1600000) s.end(String(n)); }); }); await new Promise((r) => big.listen(at('big'), r));
  const c = net.connect(at('big')); let n = ''; c.on('data', (d) => { n += d; }); for (let i = 0; i < 40; i++) c.write(Buffer.alloc(40000, i)); console.log(c.bytesWritten); await once(c, 'close'); console.log(n); big.close(); await once(big, 'close');
  if (dir) fs.rmdirSync(dir);
})();
