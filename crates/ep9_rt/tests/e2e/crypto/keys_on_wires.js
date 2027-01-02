// stress-every: 20
// Keys and TLS contexts in the three ways that a value leaves its program: a clone, `v8.serialize` and the channel of a
// child.
// node: 24.22.1
'use strict';
const crypto = require('crypto'), tls = require('tls'), v8 = require('v8');
const { fork } = require('child_process'), { MessageChannel, receiveMessageOnPort } = require('worker_threads');
const show = (name, f) => { try { console.log(name, f()); } catch (e) { console.log(name, e.name, e.message.split('\n')[0]); } };
class Own extends v8.DefaultSerializer { _writeHostObject(o) { print('  host object', o.constructor.name); this.writeUint32(7); } }

if (process.argv[2] === 'child') {
  process.on('message', (m) => { process.send([Object.prototype.toString.call(m), Object.keys(m).length]); process.disconnect(); });
} else {
  (async () => {
    const secret = crypto.createSecretKey(Buffer.from('a secret')), { publicKey } = crypto.generateKeyPairSync('ed25519');
    const web = await crypto.subtle.importKey('raw', Buffer.alloc(16), 'AES-GCM', false, ['encrypt']), context = tls.createSecureContext();
    for (const [name, v] of Object.entries({ secret, publicKey, web, context })) {
      show(`${name} clone`, () => { const c = structuredClone({ v }).v; return [c === v, c.constructor.name, c.type, c.equals?.(v)]; });
      show(`${name} port`, () => { const { port1, port2 } = new MessageChannel(); try { port1.postMessage([v, v]); const [a, b] = receiveMessageOnPort(port2).message; return [a === b, a.type]; } finally { port1.close(); } });
      show(`${name} serialize`, () => v8.serialize(v).length);
      show(`${name} own serializer`, () => { const s = new Own(); s.writeHeader(); s.writeValue({ v }); return s.releaseBuffer().toString('hex'); });
    }
    for (const serialization of ['json', 'advanced']) for (const [name, v] of Object.entries({ secret, web })) {
      await new Promise((done) => {
        const child = fork(__filename, ['child'], { serialization });
        child.on('message', (m) => console.log(serialization, name, m)); child.on('exit', done); child.send(v);
      });
    }
  })();
}
