// stress-every: 50
// The flags of node for TLS, in a program that starts `process.execPath`: versions, ciphers, the file of the key log,
// the certificates of the system.
// node: 24.22.1
'use strict';
const { spawnSync } = require('child_process'), fs = require('fs'), os = require('os'), path = require('path'), tls = require('tls');
if (process.argv[2] === 'talk') {
  const file = (n) => fs.readFileSync(path.join(__dirname, 'keys', n));
  const server = tls.createServer({ key: file('rsa.key'), cert: file('rsa.crt') }, (s) => s.end('hello'));
  server.on('tlsClientError', (e) => console.log('server', e.code));
  server.listen(0, '127.0.0.1', () => {
    const c = tls.connect({ port: server.address().port, host: '127.0.0.1', servername: 'localhost', ca: file('ca.crt') }, () => console.log(c.getProtocol(), c.getCipher().name));
    c.on('error', (e) => console.log('client', e.code)).on('close', () => server.close()).resume();
  });
} else {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-tls-line-')), log = path.join(dir, 'keys.log');
  const run = (...args) => {
    const r = spawnSync(process.execPath, args, { encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '' } });
    print(args.join(' ').replace(log, 'LOG').replace(dir, 'DIR').replace(__filename, 'FILE').slice(0, 110).replaceAll('\\', '/'), '=>', r.status, r.stdout.trim().replaceAll('\n', ' / '));
    return r;
  };
  const show = 'console.log(tls.DEFAULT_MIN_VERSION, tls.DEFAULT_MAX_VERSION, tls.DEFAULT_CIPHERS.slice(0, 50))';
  for (const flags of [[], ['--tls-min-v1.0'], ['--tls-min-v1.1'], ['--tls-min-v1.2'], ['--tls-min-v1.3'], ['--tls-max-v1.2'], ['--tls-max-v1.3'], ['--tls-min-v1.3', '--tls-min-v1.0', '--tls-max-v1.2', '--tls-max-v1.3'], ['--tls-cipher-list=ABC']]) run(...flags, '-e', show);
  run('--tls-min-v1.3', __filename, 'talk');
  run('--tls-max-v1.2', '--tls-cipher-list=ECDHE-RSA-AES256-GCM-SHA384', __filename, 'talk');
  for (const version of ['--tls-max-v1.2', '--tls-min-v1.3']) {
    const r = run(`--tls-keylog=${log}`, version, __filename, 'talk');
    print(/Warning: Using --tls-keylog makes TLS connections insecure by writing secret key material to file/.test(r.stderr));
    // (the two ends of a connection have the same secrets)
    const lines = fs.readFileSync(log, 'utf8').trim().split('\n'), names = {};
    for (const line of new Set(lines)) { const name = line.split(' ')[0]; names[name] = lines.filter((l) => l === line).length; }
    print(JSON.stringify(Object.entries(names).sort())); fs.rmSync(log);
  }
  print(/Failed to write TLS keylog \(this warning will not be repeated\)/.test(run(`--tls-keylog=${path.join(dir, 'none', 'x')}`.replace(dir, dir), '--tls-max-v1.2', __filename, 'talk').stderr));
  run('--use-system-ca', '-p', "const all = new Set(tls.getCACertificates('default')); tls.getCACertificates('system').every((c) => all.has(c))");
  // NODE_USE_SYSTEM_CA=1 overridden by --no-use-system-ca, --use-openssl-ca, conflict, and CLI > NODE_OPTIONS.
  const runEnv = (env, ...args) => {
    const r = spawnSync(process.execPath, args, { encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '', ...env } });
    return { status: r.status, out: r.stdout.trim(), err: r.stderr.trim() };
  };
  {
    const r = runEnv({ NODE_USE_SYSTEM_CA: '1' }, '--no-use-system-ca', '-p', "tls.getCACertificates('default').length === tls.getCACertificates('bundled').length");
    print('env_sysca_overridden', r.status, r.out);
  }
  {
    const r = runEnv({ NODE_EXTRA_CA_CERTS: '' }, '--use-openssl-ca', '-p', "tls.getCACertificates('default').length");
    print('use_openssl_ca', r.status, r.out);
  }
  {
    const r = runEnv({}, '--use-openssl-ca', '--use-system-ca', '-e', '0');
    print('conflict_flags', r.status, r.err.includes('either --use-openssl-ca or --use-system-ca can be used, not both'));
  }
  {
    const r = runEnv({ NODE_USE_SYSTEM_CA: '1' }, '--use-openssl-ca', '-e', '0');
    print('conflict_env', r.status, r.err.includes('either --use-openssl-ca or --use-system-ca can be used, not both'));
  }
  {
    const r = runEnv({ NODE_OPTIONS: '--tls-cipher-list=OLD_CIPHER' }, '--tls-cipher-list=NEW_CIPHER', '-p', 'tls.DEFAULT_CIPHERS');
    print('cli_over_env_cipher', r.status, r.out);
  }
  fs.rmSync(dir, { recursive: true });
}
