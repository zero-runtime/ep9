// node:crypto: the line of the function that a program called stays in the stack of an error, with the name
// of node's file (`at Hash.update (node:internal/crypto/hash:1:2)`). The place in the file is left out.
// node: 24.22.1
// stress-every: 20
'use strict';
const c = require('crypto'), net = require('net');
// The last line of the library, which is the first function below the program.
const line = (e) => e.stack.split('\n').filter((l) => /^ {4}at .*\(node:/.test(l) && !/node:internal\/(modules|main|process)|node:vm/.test(l)).pop()?.trim().replace(/(:\d+)+\)$/, ')');
const t = (f) => { try { f(); console.log('no error'); } catch (e) { console.log(e.stack.split('\n')[0], '|', line(e)); } };
const h = c.createHash('md5'); h.digest();
const Hash = h.constructor;
t(() => c.createHash());
t(() => c.createHash('nope'));
t(() => new Hash(5));
t(() => new Hash('md5', { outputLength: 1 }));
t(() => h.update('a'));
t(() => h.digest());
t(() => h.copy());
t(() => c.createHash('md5').update(5));
t(() => c.createHash('md5').update('abc', 'hex'));
t(() => c.hash('nope', 'a'));
t(() => c.hash('md5'));
t(() => c.hash('md5', 'a', 5));
t(() => c.randomBytes(-1));
t(() => c.randomBytes('a'));
t(() => c.randomBytes(1, 1));
t(() => c.randomFillSync(1));
t(() => c.randomFillSync(Buffer.alloc(2), 3));
t(() => c.randomFill(Buffer.alloc(2), 1));
t(() => c.randomInt(1, 1));
t(() => c.randomInt(1.5));
t(() => c.randomInt(1, 2, 3));
t(() => c.randomUUID(1));
t(() => c.randomUUIDv7({ disableEntropyCache: 1 }));
t(() => crypto.getRandomValues());
t(() => crypto.getRandomValues(5));
t(() => crypto.getRandomValues.call(5));
t(() => crypto.randomUUID.call(5));
t(() => Object.getPrototypeOf(crypto).subtle);
t(() => new crypto.constructor());
t(() => new crypto.subtle.constructor());
