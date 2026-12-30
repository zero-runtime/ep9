// node:crypto: argon2 and argon2Sync.
// node: 24.22.1
// stress-every: 100
'use strict';
const crypto = require('node:crypto');
const util = require('node:util');

const t = (label, fn) => {
  try {
    console.log(label, fn());
  } catch (e) {
    console.log(label, e.name, e.code, e.message, Object.keys(e).join());
  }
};

// Descriptors, names, lengths, constructibility, promisify.
for (const name of ['argon2', 'argon2Sync']) {
  const d = Object.getOwnPropertyDescriptor(crypto, name);
  const fn = crypto[name];
  console.log(
    'desc',
    name,
    d.enumerable,
    d.writable,
    d.configurable,
    fn.name,
    fn.length,
    typeof fn.prototype,
    typeof fn[util.promisify.custom]
  );
}

// RFC 9106 and OpenSSL test vectors (sync).
const message = Buffer.alloc(32, 0x01);
const nonce = Buffer.alloc(16, 0x02);
const secret = Buffer.alloc(8, 0x03);
const associatedData = Buffer.alloc(12, 0x04);
const defaults = { message, nonce, parallelism: 1, tagLength: 64, memory: 8, passes: 3 };

const vectors = [
  ['argon2d', { secret, associatedData, parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2i', { secret, associatedData, parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2id', { secret, associatedData, parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2d', { message: '1234567890', nonce: 'saltsalt' }],
  ['argon2id', { message: '', parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2i', { parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2id', { parallelism: 4, tagLength: 32, memory: 32 }],
  ['argon2id', { secret: Buffer.alloc(0), associatedData: Buffer.alloc(0) }],
  ['argon2id', {}],
];

for (const [alg, overrides] of vectors) {
  const buf = crypto.argon2Sync(alg, { ...defaults, ...overrides });
  console.log(
    'vec',
    alg,
    buf instanceof Buffer,
    buf.length,
    buf.buffer.byteLength,
    buf.byteOffset,
    buf.toString('hex')
  );
}

// Input buffer types, byteOffset slices, SharedArrayBuffer, UTF-8 / lone surrogates, detached buffers.
const base = { message: 'password', nonce: 'somesalt', parallelism: 1, tagLength: 32, memory: 32, passes: 1 };
{
  const ab = new ArrayBuffer(12);
  const full = new Uint8Array(ab);
  for (let i = 0; i < 12; i++) full[i] = 0x30 + i;
  const sub = new Uint8Array(ab, 2, 8);
  const dv = new DataView(ab, 2, 8);
  const u16 = new Uint16Array(ab, 2, 4);
  const sab = new SharedArrayBuffer(8);
  new Uint8Array(sab).set(sub);
  const expected = crypto.argon2Sync('argon2id', { ...base, message: sub, nonce: sub }).toString('hex');
  console.log(
    'views',
    crypto.argon2Sync('argon2id', { ...base, message: dv, nonce: dv }).toString('hex') === expected,
    crypto.argon2Sync('argon2id', { ...base, message: u16, nonce: u16 }).toString('hex') === expected,
    crypto.argon2Sync('argon2id', { ...base, message: sab, nonce: sab }).toString('hex') === expected,
    crypto.argon2Sync('argon2id', { ...base, message: Buffer.from(sub), nonce: Buffer.from(sub) }).toString('hex') === expected,
    expected
  );

  // Non-ASCII UTF-8 byte length: 4 chars == 8 UTF-8 bytes is a valid nonce; UTF-16 sliced algorithm name.
  const utf16Alg = ('\u2603argon2id').slice(1);
  console.log(
    'utf8-nonce',
    crypto.argon2Sync(utf16Alg, { ...base, message: 'a\uD800b', nonce: 'éééé' }).toString('hex')
  );

  // Detached ArrayBuffer / view has byteLength 0: valid message, out-of-range nonce.
  const d1 = new ArrayBuffer(16);
  const d1v = new Uint8Array(d1);
  structuredClone(d1, { transfer: [d1] });
  const emptyMsg = crypto.argon2Sync('argon2id', { ...base, message: '' }).toString('hex');
  console.log(
    'detached-msg',
    crypto.argon2Sync('argon2id', { ...base, message: d1 }).toString('hex') === emptyMsg,
    crypto.argon2Sync('argon2id', { ...base, message: d1v }).toString('hex') === emptyMsg
  );
  t('detached-nonce-ab', () => crypto.argon2Sync('argon2id', { ...base, nonce: d1 }));
  t('detached-nonce-view', () => crypto.argon2Sync('argon2id', { ...base, nonce: d1v }));
}

// Constructibility (`new argon2Sync` returns the Buffer; `new argon2` returns an object instanceof argon2).
{
  const constructedSync = new crypto.argon2Sync('argon2id', base);
  console.log(
    'new-sync',
    constructedSync instanceof Buffer,
    constructedSync.toString('hex') === crypto.argon2Sync('argon2id', base).toString('hex')
  );

  // Reflect.construct resolves newTarget.prototype before parameter getters or queueing async work.
  const order = [];
  const throwingNt = new Proxy(function () {}, {
    get(target, prop) {
      if (prop === 'prototype') {
        order.push('nt.proto');
        throw new Error('NT_BOOM');
      }
      return Reflect.get(target, prop);
    },
  });
  const trackedParams = {
    get parallelism() {
      order.push('param.p');
      return 1;
    },
    tagLength: 32,
    memory: 8,
    passes: 1,
    message: 'pw',
    nonce: '12345678',
  };
  try {
    Reflect.construct(crypto.argon2, ['argon2id', trackedParams, () => order.push('cb')], throwingNt);
  } catch (e) {
    order.push('async:' + e.message);
  }
  try {
    Reflect.construct(crypto.argon2Sync, ['argon2id', trackedParams], throwingNt);
  } catch (e) {
    order.push('sync:' + e.message);
  }
  console.log('construct-order', order.join(','));
}

// Getter order.
{
  const seen = [];
  const p = {};
  const vals = {
    parallelism: 1,
    tagLength: 32,
    memory: 32,
    passes: 1,
    message: 'password',
    nonce: 'somesalt',
    secret: undefined,
    associatedData: undefined,
  };
  for (const k of Object.keys(vals)) {
    Object.defineProperty(p, k, {
      get() {
        seen.push(k);
        return vals[k];
      },
    });
  }
  crypto.argon2Sync('argon2id', p);
  console.log('getter-order', seen.join(','));

  // Defined `secret` and `associatedData` are read twice in Node v24.22.1; the second read is used.
  const seen2 = [];
  let sCount = 0;
  let aCount = 0;
  const secondDigest = crypto.argon2Sync('argon2id', {
    ...base,
    secret: 'sec-2',
    associatedData: 'ad-2',
  }).toString('hex');
  const syncGetterDigest = crypto.argon2Sync('argon2id', {
    ...base,
    get secret() {
      seen2.push('s' + ++sCount);
      return sCount === 1 ? 'sec-1' : 'sec-2';
    },
    get associatedData() {
      seen2.push('a' + ++aCount);
      return aCount === 1 ? 'ad-1' : 'ad-2';
    },
  }).toString('hex');
  console.log('getter-second-sync', seen2.join(','), syncGetterDigest === secondDigest);

  let sUndef = 0;
  t('getter-second-undef', () =>
    crypto.argon2Sync('argon2id', {
      ...base,
      get secret() {
        return ++sUndef === 1 ? 'sec-1' : undefined;
      },
    })
  );
}

// Validation errors & order.
for (const alg of [undefined, null, 123, 'ARGON2ID', 'argon2', '']) {
  t(`alg=${String(alg)}`, () => crypto.argon2Sync(alg, base));
}
for (const p of [undefined, null, 'str', 123, [], () => {}]) {
  t(`params=${Array.isArray(p) ? '[]' : typeof p === 'function' ? 'fn' : String(p)}`, () =>
    crypto.argon2Sync('argon2id', p)
  );
}
for (const [label, overrides] of [
  ['msg-undef', { message: undefined }],
  ['msg-null', { message: null }],
  ['msg-num', { message: 123 }],
  ['nonce-undef', { nonce: undefined }],
  ['nonce-short', { nonce: '1234567' }],
  ['p-undef', { parallelism: undefined }],
  ['p-zero', { parallelism: 0 }],
  ['p-float', { parallelism: 1.5 }],
  ['p-nan', { parallelism: NaN }],
  ['p-high', { parallelism: 2 ** 24 }],
  ['tag-low', { tagLength: 3 }],
  ['tag-high', { tagLength: 2 ** 32 }],
  ['mem-low', { parallelism: 4, memory: 31 }],
  ['mem-high', { memory: 2 ** 32 }],
  ['passes-zero', { passes: 0 }],
  ['passes-high', { passes: 2 ** 32 }],
  ['secret-null', { secret: null }],
  ['ad-num', { associatedData: 42 }],
]) {
  t(`sync-${label}`, () => crypto.argon2Sync('argon2id', { ...base, ...overrides }));
  t(`async-${label}`, () => crypto.argon2('argon2id', { ...base, ...overrides }, () => {}));
}
t('async-order-alg-first', () => crypto.argon2(123, 456, 789));
t('async-order-params-before-cb', () => crypto.argon2('argon2id', 456, 789));
t('async-bad-cb', () => crypto.argon2('argon2id', base, 789));
t('async-missing-cb', () => crypto.argon2('argon2id', base));

// Runtime derivation error (nonce detached by later getter) fails cleanly with plain Error.
{
  const ab = new ArrayBuffer(8);
  new Uint8Array(ab).fill(1);
  try {
    crypto.argon2Sync('argon2id', {
      ...base,
      nonce: ab,
      get secret() {
        structuredClone(ab, { transfer: [ab] });
        return undefined;
      },
    });
    console.log('runtime-err-sync', 'unexpected-ok');
  } catch (e) {
    console.log('runtime-err-sync', e instanceof Error, e.name, e.code === undefined);
  }
}

// Async callback semantics, ordering vs nextTick, setImmediate replacement resilience, promisify, async error.
const events = [];
const syncExpected = crypto.argon2Sync('argon2id', base).toString('hex');
{
  const ret = crypto.argon2('argon2id', base, (err, buf) => {
    events.push(['cb', err, buf instanceof Buffer, buf.buffer.byteLength, buf.toString('hex') === syncExpected]);
  });
  events.push(['ret', ret === undefined]);

  const constructedAsync = new crypto.argon2('argon2id', base, (err, buf) => {
    events.push(['new-cb', err, buf.toString('hex') === syncExpected]);
  });
  events.push(['new-async', typeof constructedAsync, constructedAsync instanceof crypto.argon2]);

  // Replacing globalThis.setImmediate must not stop crypto.argon2 callbacks.
  const origImmediate = globalThis.setImmediate;
  globalThis.setImmediate = () => events.push(['replaced-immediate']);
  crypto.argon2('argon2id', base, (err, buf) => {
    events.push(['immune-cb', err, buf.toString('hex') === syncExpected]);
  });
  globalThis.setImmediate = origImmediate;

  // Mutating input Buffer after async call must not affect the derived digest.
  const mutable = Buffer.from('password');
  crypto.argon2('argon2id', { ...base, message: mutable }, (err, buf) => {
    events.push(['snapshot-cb', err, buf.toString('hex') === syncExpected]);
  });
  mutable.fill(0x58);

  // Async runtime error passes Error as first arg and undefined as second.
  const abAsync = new ArrayBuffer(8);
  new Uint8Array(abAsync).fill(1);
  crypto.argon2(
    'argon2id',
    {
      ...base,
      nonce: abAsync,
      get secret() {
        structuredClone(abAsync, { transfer: [abAsync] });
        return undefined;
      },
    },
    (err, buf) => {
      events.push(['err-async', err instanceof Error, err?.name, err?.code === undefined, buf === undefined]);
    }
  );

  // util.promisify works out of the box.
  util.promisify(crypto.argon2)('argon2id', base).then((buf) => {
    events.push(['promisify', buf instanceof Buffer, buf.toString('hex') === syncExpected]);
  });

  // Async defined `secret`/`associatedData` also uses the second getter read.
  let asCount = 0;
  let aaCount = 0;
  const asyncSecondWant = crypto
    .argon2Sync('argon2id', { ...base, secret: 'asec-2', associatedData: 'aad-2' })
    .toString('hex');
  crypto.argon2(
    'argon2id',
    {
      ...base,
      get secret() {
        return ++asCount === 1 ? 'asec-1' : 'asec-2';
      },
      get associatedData() {
        return ++aaCount === 1 ? 'aad-1' : 'aad-2';
      },
    },
    (err, buf) => {
      events.push([
        'getter-second-async',
        err,
        asCount,
        aaCount,
        buf.toString('hex') === asyncSecondWant,
      ]);
    }
  );

  process.nextTick(() => events.push(['nextTick']));
}

process.on('exit', () => {
  // First 3 events are synchronous + nextTick; remaining async completions may finish in any pool order.
  console.log('sync-events', JSON.stringify(events.slice(0, 3)));
  const asyncEvents = events.slice(3).sort((a, b) => a[0].localeCompare(b[0]));
  console.log('async-events', JSON.stringify(asyncEvents));
});
