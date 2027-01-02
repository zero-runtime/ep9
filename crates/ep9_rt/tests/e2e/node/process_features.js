// stress-every: 7
// process.features: the keys and their kinds of node 24, in its order (mocha reads require_module and
// typescript). The values say what ep9 has, so only those are here that both have. (openssl_is_boringssl differs: the crypto
// of ep9 is aws-lc, a fork of BoringSSL.)
const d = Object.getOwnPropertyDescriptor(process, 'features');
print(d.enumerable, d.configurable, d.writable, Object.prototype.toString.call(d.value));
const f = process.features;
for (const [key, own] of Object.entries(Object.getOwnPropertyDescriptors(f))) {
  print(key, Object.keys(own), typeof f[key], own.enumerable, own.configurable);
}
print(f.require_module, f.uv, f.ipv6, f.debug, f.quic, typeof f.openssl_is_boringssl);
try {
  'use strict';
  process.features = 1;
} catch (e) {
  print(e.name);
}
print(process.features === f);
