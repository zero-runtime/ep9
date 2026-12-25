// stress-every: 5
// `export { _default as default } from` a CommonJS file with that name (the form of @emotion/hash), alone
// and as a package.
import hash, * as ns from 'default-as';
import { createRequire } from 'node:module';
print(hash('abc'), Object.keys(ns).join());
print((await import('default-as')).default === hash, createRequire(import.meta.url)('default-as').default === hash);
