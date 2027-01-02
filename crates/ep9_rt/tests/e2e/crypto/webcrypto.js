// The global crypto: subtle with each algorithm, CryptoKey, its formats, and the errors of wrong use.
// node: 24.22.1
// stress-every: 40
'use strict';
const { inspect, isDeepStrictEqual } = require('util');
const keys = require('./lib/keys.js');
const { subtle } = globalThis.crypto;
const hex = (b) => Buffer.from(b).toString('hex');
const t = async (label, f) => { try { console.log(label, await f()); } catch (e) { console.log(label, '!', e.constructor.name, e.name, e.code); } };
const data = Buffer.from('hello world'), iv = Buffer.alloc(16, 1);
const exponent = new Uint8Array([1, 0, 1]);
const jwk = (k, isPublic) => { const { kty, crv, x, y, n, e } = k; return isPublic ? { kty, crv, x, y, n, e } : k; };
(async () => {
  for (const h of ['SHA-1', 'sha-256', 'SHA-384', { name: 'SHA-512' }, 'SHA3-256', { name: 'cSHAKE128', outputLength: 256 }, 'none', {}, 4]) await t('digest ' + JSON.stringify(h), async () => hex(await subtle.digest(h, data)));
  await t('digest view', async () => hex(await subtle.digest('SHA-1', new Uint16Array([1, 2, 3]).subarray(1))) + ' ' + ((await subtle.digest('SHA-1', data)) instanceof ArrayBuffer));
  await t('digest text', () => subtle.digest('SHA-1', 'abc'));
  await t('digest one', () => subtle.digest('SHA-1'));
  // HMAC and AES
  for (const hash of ['SHA-1', 'SHA-256', 'SHA-512']) {
    const key = await subtle.importKey('raw', Buffer.alloc(32, 1), { name: 'HMAC', hash }, true, ['sign', 'verify']);
    await t('hmac ' + hash, async () => { const s = await subtle.sign('HMAC', key, data); return [hex(s), await subtle.verify('HMAC', key, s, data), await subtle.verify('HMAC', key, s.slice(1), data)].join(' '); });
    await t('hmac jwk', async () => JSON.stringify(await subtle.exportKey('jwk', key)));
  }
  for (const [name, extra] of [['AES-CBC', { iv }], ['AES-CTR', { counter: Buffer.alloc(16, 255), length: 7 }], ['AES-GCM', { iv: Buffer.alloc(12, 1), additionalData: data, tagLength: 96 }]]) {
    for (const size of [16, 32]) {
      const key = await subtle.importKey('raw', Buffer.alloc(size, 7), name, true, ['encrypt', 'decrypt']);
      await t(name + size * 8, async () => { const s = await subtle.encrypt({ name, ...extra }, key, Buffer.alloc(40, 5)); return hex(s) + ' ' + hex(await subtle.decrypt({ name, ...extra }, key, s)); });
      if (size === 16) {
        await t('  short', () => subtle.decrypt({ name, ...extra }, key, Buffer.alloc(3)).then((b) => b.byteLength));
        await t('  other use', () => subtle.sign('HMAC', key, data));
        await t('  no iv', () => subtle.encrypt({ name }, key, data));
        await t('  inspect', () => inspect(key));
      }
    }
  }
  await t('ctr wraps', async () => { const key = await subtle.importKey('raw', iv, 'AES-CTR', true, ['encrypt']); return hex(await subtle.encrypt({ name: 'AES-CTR', counter: Buffer.alloc(16, 255), length: 1 }, key, Buffer.alloc(33))); });
  await t('wrap', async () => {
    const w = await subtle.importKey('raw', Buffer.alloc(16, 7), 'AES-KW', true, ['wrapKey', 'unwrapKey']);
    const key = await subtle.importKey('raw', Buffer.alloc(16, 9), 'AES-GCM', true, ['encrypt']);
    const a = await subtle.wrapKey('raw', key, w, 'AES-KW');
    const back = await subtle.unwrapKey('raw', a, w, 'AES-KW', 'AES-GCM', true, ['encrypt']);
    const g = await subtle.importKey('raw', Buffer.alloc(16, 7), 'AES-GCM', true, ['wrapKey', 'unwrapKey']);
    const b = await subtle.wrapKey('jwk', key, g, { name: 'AES-GCM', iv });
    const again = await subtle.unwrapKey('jwk', b, g, { name: 'AES-GCM', iv }, 'AES-GCM', true, ['encrypt']);
    return [hex(a), hex(b), isDeepStrictEqual(back, key), isDeepStrictEqual(again, key)].join(' ');
  });
  // keys with a public part: import, sign, the way back, all formats
  for (const [name, source, more, how] of [['RSASSA-PKCS1-v1_5', keys.rsa, { hash: 'SHA-256' }], ['RSA-PSS', keys.rsa, { hash: 'SHA-256' }, { saltLength: 20 }],
    ['ECDSA', keys.p256, { namedCurve: 'P-256' }, { hash: 'SHA-256' }], ['ECDSA', keys.p384, { namedCurve: 'P-384' }, { hash: 'SHA-512' }], ['Ed25519', keys.ed25519]]) {
    await t(name, async () => {
      const key = await subtle.importKey('jwk', source, { name, ...more }, true, ['sign']), pub = await subtle.importKey('jwk', jwk(source, true), { name, ...more }, true, ['verify']);
      const s = await subtle.sign({ name, ...how }, key, data), out = [s.byteLength, await subtle.verify({ name, ...how }, pub, s, data), await subtle.verify({ name, ...how }, pub, s, iv)];
      if (name === 'Ed25519' || name.endsWith('1_5')) out.push(hex(s).slice(0, 32));
      for (const [f, k] of [['pkcs8', key], ['jwk', key], ['spki', pub], ['jwk', pub], ['raw', pub]]) {
        let text;
        try { const e = await subtle.exportKey(f, k); text = f + (e.byteLength ?? JSON.stringify(Object.keys(e))) + isDeepStrictEqual(await subtle.importKey(f, e, { name, ...more }, true, k.usages), k); } catch (e) { text = f + e.name; }
        out.push(text);
      }
      return out.concat(inspect(pub)).join(' ');
    });
  }
  await t('oaep', async () => {
    const alg = { name: 'RSA-OAEP', hash: 'SHA-256' }, key = await subtle.importKey('jwk', keys.rsa, alg, true, ['decrypt']), pub = await subtle.importKey('jwk', jwk(keys.rsa, true), alg, true, ['encrypt']);
    return hex(await subtle.decrypt({ name: 'RSA-OAEP', label: iv }, key, await subtle.encrypt({ name: 'RSA-OAEP', label: iv }, pub, data)));
  });
  // derive
  for (const [name, source, more] of [['ECDH', keys.p256, { namedCurve: 'P-256' }], ['X25519', keys.x25519]]) {
    await t(name, async () => {
      const key = await subtle.importKey('jwk', source, { name, ...more }, true, ['deriveBits', 'deriveKey']), pub = await subtle.importKey('jwk', jwk(source, true), { name, ...more }, true, []);
      const aes = await subtle.deriveKey({ name, public: pub }, key, { name: 'AES-GCM', length: 128 }, true, ['encrypt']);
      return [hex(await subtle.deriveBits({ name, public: pub }, key, 256)), hex(await subtle.exportKey('raw', aes)), (await subtle.deriveBits({ name, public: pub }, key, null)).byteLength].join(' ');
    });
  }
  for (const [name, more] of [['PBKDF2', { salt: iv, iterations: 100 }], ['HKDF', { salt: iv, info: data }]]) {
    const key = await subtle.importKey('raw', data, name, false, ['deriveBits', 'deriveKey']);
    await t(name, async () => hex(await subtle.deriveBits({ name, hash: 'SHA-256', ...more }, key, 256)));
    await t('  key', async () => JSON.stringify(await subtle.exportKey('jwk', await subtle.deriveKey({ name, hash: 'SHA-256', ...more }, key, { name: 'HMAC', hash: 'SHA-1' }, true, ['sign']))));
    await t('  bits', () => subtle.deriveBits({ name, hash: 'SHA-256', ...more }, key, 9));
    await t('  null', () => subtle.deriveBits({ name, hash: 'SHA-256', ...more }, key, null));
    await t('  locked', () => subtle.exportKey('raw', key));
  }
  // generate
  for (const [alg, usages] of [[{ name: 'AES-CBC', length: 192 }, ['encrypt']], [{ name: 'HMAC', hash: 'SHA-384' }, ['sign']], [{ name: 'ECDSA', namedCurve: 'P-521' }, ['sign', 'verify']],
    [{ name: 'Ed25519' }, ['verify', 'sign']], [{ name: 'X25519' }, ['deriveKey']], [{ name: 'RSA-PSS', modulusLength: 1024, publicExponent: exponent, hash: 'SHA-1' }, ['sign', 'verify']]]) {
    await t('generate ' + alg.name, async () => inspect(await subtle.generateKey(alg, false, usages), { depth: 4 }));
  }
  // wrong use
  await t('no usage', () => subtle.importKey('raw', iv, 'AES-GCM', true, []));
  await t('usage', () => subtle.importKey('raw', iv, 'AES-GCM', true, ['sign']));
  await t('usage name', () => subtle.importKey('raw', iv, 'AES-GCM', true, ['nope']));
  await t('length', () => subtle.importKey('raw', Buffer.alloc(3), 'AES-GCM', true, ['encrypt']));
  await t('format', () => subtle.importKey('nope', iv, 'AES-GCM', true, ['encrypt']));
  await t('spki', () => subtle.importKey('spki', iv, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']));
  await t('curve', () => subtle.generateKey({ name: 'ECDSA', namedCurve: 'nope' }, true, ['sign']));
  await t('generate none', () => subtle.generateKey('AES-GCM', true, []));
  await t('generate length', () => subtle.generateKey({ name: 'AES-GCM', length: 3 }, true, ['encrypt']));
  await t('exponent', () => subtle.generateKey({ name: 'RSA-PSS', modulusLength: 1024, publicExponent: new Uint8Array([2]), hash: 'SHA-1' }, true, ['sign']));
  await t('new CryptoKey', () => new CryptoKey());
  await t('new SubtleCrypto', () => new SubtleCrypto());
  await t('this', () => subtle.digest.call({}, 'SHA-1', data));
  await t('getter', () => Object.getOwnPropertyDescriptor(CryptoKey.prototype, 'type').get.call({}));
  const key = await subtle.importKey('raw', iv, 'AES-GCM', true, ['encrypt', 'decrypt']);
  await t('cached', () => [key.algorithm === key.algorithm, key.usages === key.usages, Object.keys(key).length, Object.prototype.toString.call(key), key instanceof CryptoKey, key.constructor === CryptoKey].join());
  await t('names', () => [Object.keys(SubtleCrypto.prototype), Object.keys(CryptoKey.prototype), Object.keys(Crypto.prototype), crypto instanceof Crypto, subtle instanceof SubtleCrypto, require('crypto').webcrypto === crypto].join(' '));
  await t('clone', async () => { const k = structuredClone(key); return isDeepStrictEqual(k, key) + ' ' + (k === key) + ' ' + k.usages; });
  await t('KeyObject', () => { const k = require('crypto').KeyObject.from(key); return inspect(k) + k.export().length + isDeepStrictEqual(k.toCryptoKey('AES-GCM', true, ['encrypt', 'decrypt']), key); });
  const order = [];
  const first = subtle.digest('SHA-1', data).then(() => order.push('digest'));
  order.push('now'); queueMicrotask(() => order.push('micro')); process.nextTick(() => order.push('tick'));
  await first; await null;
  console.log('order', order.join());
})();
