// TLSWrap and TLSSocket handles cannot be passed via child_process stdio or IPC.
// node: 24.22.1
// stress-every: 60
'use strict';
const tls = require('node:tls');
const { fork, spawn } = require('node:child_process');
const { file, pair, once } = require('./lib/help.js');

if (process.argv[2] === 'ipc_child') {
  process.on('message', (m, h) => {
    if (m === 'end') process.exit(0);
    process.send({ m, hasHandle: !!h, ctor: h?.constructor?.name });
    if (h?.close) try { h.close(); } catch {}
    if (h?.destroy) try { h.destroy(); } catch {}
  });
} else {
  const tryRun = (fn) => {
    try { return { ok: true, v: fn() }; }
    catch (e) { return { ok: false, name: e.name, code: e.code }; }
  };

  (async () => {
    const ca = file('ca.crt');
    const keys = pair('rsa');

    // T6.1a: spawn with stdio: [tlsSocket, ...] must reject synchronously with ERR_INVALID_ARG_VALUE.
    {
      const srv = tls.createServer(keys, (s) => {
        const res = tryRun(() => spawn(process.execPath, ['-e', '0'], { stdio: [s, 'ignore', 'ignore'] }));
        print('T6.1a', JSON.stringify(res));
        s.end('hi');
      });
      await new Promise((r) => srv.listen(0, '127.0.0.1', r));
      const c = tls.connect({ port: srv.address().port, host: '127.0.0.1', servername: 'localhost', ca });
      c.resume();
      await once(c, 'close');
      await new Promise((r) => srv.close(r));
    }

    // T6.1b: child.send('tlsWrap', s._handle) must reject synchronously with ERR_INVALID_HANDLE_TYPE.
    {
      const ch = fork(__filename, ['ipc_child']);
      const msgs = [];
      ch.on('message', (m) => msgs.push(m));
      const srv = tls.createServer(keys, (s) => {
        const res = tryRun(() => {
          ch.send('tlsWrap', s._handle, (e) => print('T6.1b_cb', e?.code || 'ok'));
          return 'called';
        });
        print('T6.1b_sync', JSON.stringify(res));
        s.on('error', () => {});
        s.end('hi');
      });
      await new Promise((r) => srv.listen(0, '127.0.0.1', r));
      const c = tls.connect({ port: srv.address().port, host: '127.0.0.1', servername: 'localhost', ca });
      c.on('error', () => {}); c.resume();
      await once(c, 'close');
      ch.send('end');
      await once(ch, 'exit');
      print('T6.1b_msgs', JSON.stringify(msgs));
      await new Promise((r) => srv.close(r));
    }

    // T6.1c: child.send('tlsSocket', s) must not leak the raw TCP fd; matches Node's async ERR_INVALID_HANDLE_TYPE.
    {
      const ch = fork(__filename, ['ipc_child']);
      const msgs = [];
      const uncaught = [];
      let cli;
      const onU = (e) => {
        uncaught.push(e.code || e.message);
        if (cli) cli.destroy();
      };
      process.on('uncaughtException', onU);
      ch.on('message', (m) => msgs.push(m));
      let cbRes = 'none';
      const srv = tls.createServer(keys, (s) => {
        const res = tryRun(() => {
          ch.send('tlsSocket', s, (e) => { cbRes = e?.code || 'ok'; });
          return 'called';
        });
        print('T6.1c_sync', JSON.stringify(res));
        s.on('error', () => {});
        s.end('hi');
      });
      await new Promise((r) => srv.listen(0, '127.0.0.1', r));
      cli = tls.connect({ port: srv.address().port, host: '127.0.0.1', servername: 'localhost', ca });
      cli.on('error', () => {}); cli.resume();
      const timer = setTimeout(() => cli.destroy(), 1000);
      await once(cli, 'close');
      clearTimeout(timer);
      if (uncaught.length === 0) await new Promise((r) => setTimeout(r, 100));
      process.removeListener('uncaughtException', onU);
      ch.send('end');
      await once(ch, 'exit');
      print('T6.1c_res', JSON.stringify({ cbRes, msgs, uncaught }));
      await new Promise((r) => srv.close(r));
    }
  })();
}
