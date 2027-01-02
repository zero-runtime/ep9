// stress-every: 200
// Regression tests for node:tls security, sessions, ciphers, identity, EKM, and callback throws.
'use strict';
const crypto = require('crypto'), tls = require('tls'), { file, pair, once, listen } = require('./lib/help.js');

const tryCode = (fn) => {
  try { return `ok:${fn()}`; } catch (e) { return `err:${e.code || e.name}`; }
};

(async () => {
  const ca = file('ca.crt');

  // 1. checkServerIdentity: IPv4 zone ID, falsy CN entries, multi-byte UTF-8 after comma in quoted SAN
  console.log('id_ipv4_zone', tls.checkServerIdentity('127.0.0.1', { subjectaltname: 'IP Address:127.0.0.1%garbage' })?.code ?? 'ACCEPTED');
  console.log('id_ipv6_zone', tls.checkServerIdentity('fe80::1', { subjectaltname: 'IP Address:fe80::1%eth0' })?.code ?? 'ACCEPTED');
  console.log('id_cn_null', tls.checkServerIdentity('null', { subject: { CN: [null] } })?.code ?? 'ACCEPTED');
  console.log('id_cn_false', tls.checkServerIdentity('false', { subject: { CN: [false] } })?.code ?? 'ACCEPTED');
  console.log('id_split_utf8', tls.checkServerIdentity('good.com', { subjectaltname: 'DNS:"a",\u00e9, DNS:good.com' })?.code ?? 'ACCEPTED');

  // 2. Cipher string parsing: negations and attached @SECLEVEL=N
  for (const c of ['HIGH:!HIGH', 'HIGH:-HIGH', '!HIGH:HIGH', 'DEFAULT@SECLEVEL=0', 'ALL@SECLEVEL=0']) {
    console.log('cipher', c, tryCode(() => { tls.createSecureContext({ ciphers: c }); return 'ok'; }));
  }

  // 3. SecureContext multi-cert getCertificate() and setTicketKeys() return value
  {
    const sc = tls.createSecureContext({ key: [file('rsa.key'), file('ec.key')], cert: [file('rsa.crt'), file('ec.crt')] });
    const ctxCN = new crypto.X509Certificate(sc.context.getCertificate()).subject.split('\n').pop();
    console.log('multi_cert_ctx', ctxCN);
    console.log('setTicketKeys_ret', sc.context.setTicketKeys(Buffer.alloc(48)));
  }

  // 4. exportKeyingMaterial TLS 1.3 255 * hash_len cap (including huge length without OOM)
  {
    const srv = tls.createServer({ ...pair('rsa'), maxVersion: 'TLSv1.3' }, (s) => s.end('ok'));
    const port = await listen(srv);
    const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca });
    await once(c, 'secureConnect');
    console.log('ekm_12240', tryCode(() => c.exportKeyingMaterial(12240, 'label').length));
    console.log('ekm_12241', tryCode(() => c.exportKeyingMaterial(12241, 'label').length));
    console.log('ekm_huge', tryCode(() => c.exportKeyingMaterial(536870912, 'label').length));
    c.resume(); c.end();
    await once(c, 'close');
    srv.close(); await once(srv, 'close');
  }

  // 5. mTLS server must not send session tickets to untrusted clients, while valid mTLS still succeeds
  for (const maxVersion of ['TLSv1.2', 'TLSv1.3']) {
    let srvConns = 0;
    const srv = tls.createServer({ ...pair('rsa'), ca, requestCert: true, rejectUnauthorized: true, maxVersion }, (s) => {
      srvConns++;
      s.end(`ok:${s.authorized}`);
    });
    srv.on('tlsClientError', () => {});
    const port = await listen(srv);

    const untrusted = await new Promise((resolve) => {
      let gotSess = false, data = '';
      const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca, ...pair('self'), maxVersion });
      c.on('session', () => { gotSess = true; });
      c.on('data', (d) => { data += d.toString(); });
      c.on('error', () => {});
      c.on('close', () => resolve({ gotSess, data }));
    });
    const trusted = await new Promise((resolve) => {
      let data = '';
      const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca, ...pair('client'), maxVersion });
      c.on('data', (d) => { data += d.toString(); });
      c.on('error', (e) => resolve({ err: e.code }));
      c.on('close', () => resolve({ data }));
    });
    console.log('mtls', maxVersion, srvConns, untrusted.gotSess, JSON.stringify(untrusted.data), trusted.data);
    srv.close(); await once(srv, 'close');
  }

  // 6. TLS 1.3 client session Buffer reuse 5 times
  {
    const srv = tls.createServer({ ...pair('rsa'), maxVersion: 'TLSv1.3' }, (s) => s.end('ok'));
    const port = await listen(srv);
    const conn = (sess) => new Promise((resolve) => {
      let s = null, reused = null;
      const c = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca, ...(sess ? { session: sess } : {}) }, () => {
        reused = c.isSessionReused();
        c.resume(); c.end();
      });
      c.on('session', (b) => { if (!s) s = b; });
      c.on('close', () => resolve({ reused, sess: s }));
    });
    const first = await conn();
    const reuses = [];
    for (let i = 0; i < 5; i++) reuses.push((await conn(first.sess)).reused);
    console.log('tls13_reuse_5x', first.reused, reuses.join(','));
    srv.close(); await once(srv, 'close');
  }

  // 7. Client 'secureConnect' throw must not wedge held records
  {
    const caught = [];
    const onU = (e) => caught.push(e.message);
    process.on('uncaughtException', onU);
    const srv = tls.createServer(pair('rsa'), (s) => {
      s.on('data', (d) => s.end('echo:' + d.toString()));
    });
    const port = await listen(srv);
    const got = await new Promise((resolve) => {
      const cli = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca });
      cli.on('secureConnect', () => {
        setTimeout(() => cli.end('hi'), 10);
        throw new Error('sc-boom');
      });
      let out = '';
      cli.on('data', (d) => { out += d; });
      cli.on('end', () => resolve(out));
    });
    process.off('uncaughtException', onU);
    srv.close(); await once(srv, 'close');
    console.log('secureConnect_throw', got, caught.includes('sc-boom'));
  }

  // 8. Server 'newSession' throw with no server 'error' listener must not wedge handshake
  {
    const onU = () => {};
    process.on('uncaughtException', onU);
    const srv = tls.createServer({ ...pair('rsa'), maxVersion: 'TLSv1.2' }, (s) => s.end('ok'));
    srv.on('newSession', () => { throw new Error('ns-boom'); });
    const port = await listen(srv);
    const got = await new Promise((resolve) => {
      const cli = tls.connect({ port, host: '127.0.0.1', servername: 'localhost', ca, maxVersion: 'TLSv1.2' });
      let out = '';
      cli.on('data', (d) => { out += d; });
      cli.on('end', () => resolve(out));
    });
    process.off('uncaughtException', onU);
    srv.close(); await once(srv, 'close');
    console.log('newSession_throw', got);
  }
})();
