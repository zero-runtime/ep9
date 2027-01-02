// Writes node.txt beside this file: what node 24.22.1 (OpenSSL 3.5.9) gives for the functions that this crate has of
// its own, in lines that tests/against_node.rs reads. Run it with that node: `node make.cjs`.
'use strict';
const crypto = require('node:crypto');
const { subtle } = crypto.webcrypto;
const ptn = (n) => Uint8Array.from({ length: n }, (_, i) => i % 251);
const hex = (b) => Buffer.from(b).toString('hex');
const lines = [];
const add = (...parts) => lines.push(parts.join(' '));
const all = ['md5', 'sha1', 'sha256', 'sha224', 'sha512', 'sha384', 'sha512-224', 'sha512-256', 'sha3-224', 'sha3-256',
             'sha3-384', 'sha3-512', 'shake128', 'shake256', 'ripemd160', 'md5-sha1', 'blake2b512', 'blake2s256', 'sm3',
             'sha256-192', 'keccak-224', 'keccak-256', 'keccak-384', 'keccak-512'];
const size = { shake128: 16, shake256: 32 };
(async () => {
  for (const name of all)
    for (const n of [0, 1, 55, 56, 63, 64, 65, 71, 72, 73, 103, 104, 105, 111, 112, 127, 128, 129, 135, 136, 137, 143,
                     144, 145, 167, 168, 169, 256, 1000])
      add('digest', name, n, crypto.createHash(name, { outputLength: size[name] }).update(ptn(n)).digest('hex'));
  for (const name of ['shake128', 'shake256'])
    for (const n of [1, 16, 168, 169, 500])
      add('xof', name, 300, crypto.createHash(name, { outputLength: n }).update(ptn(300)).digest('hex'));
  for (const name of all.filter((n) => !n.startsWith('shake')))
    for (const key of [0, 20, 64, 65, 128, 129, 200])
      add('hmac', name, key, 77, crypto.createHmac(name, ptn(key)).update(ptn(77)).digest('hex'));
  for (const name of ['md5', 'sha1', 'sha224', 'sha256', 'sha384', 'sha512', 'sha512-256', 'sha3-256', 'ripemd160',
                      'blake2b512']) {
    for (const [rounds, len] of [[1, 20], [2, 64], [7, 100], [1000, 33]])
      add('pbkdf2', name, rounds, hex(crypto.pbkdf2Sync(ptn(9), ptn(21), rounds, len, name)));
    for (const len of [1, 20, 64, 200])
      add('hkdf', name, hex(crypto.hkdfSync(name, ptn(40), ptn(13), ptn(10), len)));
  }
  for (const [name, more] of [['TurboSHAKE128', { domainSeparation: 0x1f }], ['TurboSHAKE256', { domainSeparation: 7 }],
                              ['KT128', {}], ['KT256', {}], ['cSHAKE128', {}], ['cSHAKE256', {}]])
    for (const n of [0, 1, 17, 167, 168, 8191, 8192, 8193, 20000])
      for (const custom of name.startsWith('Turbo') ? [0] : [0, 1, 41]) {
        const alg = { name, outputLength: 256, ...more };
        if (custom) alg.customization = ptn(custom);
        add('sponge', name, n, custom, hex(await subtle.digest(alg, ptn(n))));
      }
  require('node:fs').writeFileSync(require('node:path').join(__dirname, 'node.txt'), lines.join('\n') + '\n');
})();
