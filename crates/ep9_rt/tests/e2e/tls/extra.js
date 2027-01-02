// stress-every: 20
// NODE_EXTRA_CA_CERTS: a file that cannot be read, or not to its end, is told when the module is loaded, and what came before the broken place counts.
'use strict';
const fs = require('fs'), os = require('os'), path = require('path'), { spawnSync } = require('child_process'), { file } = require('./lib/help.js');
if (process.argv[2] === 'child') {
  const tls = require(process.argv[3]), list = tls.getCACertificates?.('extra'); console.log(list?.length, list?.every((c) => c.endsWith('-----END CERTIFICATE-----\n') && c.split('\n')[1].length === 64), tls.getCACertificates?.().length);
} else {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-extra-')), good = String(file('ca.crt')), broken = '-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n';
  const texts = { missing: null, empty: '', words: 'no certificate\n', good, two: good + String(file('self.crt')), broken, 'half-good': good + broken + String(file('self.crt')) };
  for (const name in texts) for (const id of name === 'missing' ? ['tls', 'https', '_tls_common'] : ['tls']) {
    const at = path.join(dir, name + '.pem'); if (texts[name] !== null) fs.writeFileSync(at, texts[name]);
    const r = spawnSync(process.execPath, [...require('../node/lib/program'), __filename, 'child', id], { env: { ...process.env, NODE_EXTRA_CA_CERTS: at }, encoding: 'utf8' });
    const told = r.stderr.match(/Warning: Ignoring extra certs from `(.*)`, load failed: (.*)/g) ?? [];
    console.log(name, id, r.status, r.stdout.trim(), told.length, told.every((l) => l.includes(at)), name !== 'missing' || process.platform === 'win32' || told[0].includes('No such file or directory'));
  }
  fs.rmSync(dir, { recursive: true });
}
