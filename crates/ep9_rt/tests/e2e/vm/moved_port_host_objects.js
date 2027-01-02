// stress-every: 50
// moveMessagePortToContext: posting objects with private fields & host objects, and refusing host objects on receive.
'use strict';
const crypto = require('node:crypto');
const fs = require('node:fs');
const net = require('node:net');
const path = require('node:path');
const perf = require('node:perf_hooks');
const vm = require('node:vm');
const { MessageChannel, moveMessagePortToContext, receiveMessageOnPort } = require('node:worker_threads');

(async () => {
  const certPem = fs.readFileSync(path.join(__dirname, '../tls/keys/self.crt'));
  const sk = crypto.createSecretKey(Buffer.from('0123456789abcdef'));
  const ck = await crypto.subtle.generateKey({ name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const x509 = new crypto.X509Certificate(certPem);
  const hist = perf.createHistogram();
  hist.record(42);
  const dom = new DOMException('hi', 'AbortError');
  const bl = new net.BlockList();
  bl.addAddress('1.2.3.4');
  const sa = new net.SocketAddress({ address: '127.0.0.1', port: 80 });

  // 1. Posting FROM moved port inside vm context
  {
    const { port1, port2 } = new MessageChannel();
    const ctx = vm.createContext({});
    const VmError = vm.runInContext('Error', ctx);
    const moved = moveMessagePortToContext(port2, ctx);
    Object.assign(ctx, { p: moved, url: new URL('https://example.com'), hdr: new Headers([['a', 'b']]), sk, bl });

    vm.runInContext('class A { #x = 1; }; p.postMessage(new A());', ctx);
    const gPriv = receiveMessageOnPort(port1);
    console.log('post_priv:', typeof gPriv?.message, gPriv?.message?.constructor?.name);

    for (const [label, code] of [
      ['post_url', 'p.postMessage(url)'],
      ['post_hdr', 'p.postMessage(hdr)'],
      ['post_global', 'p.postMessage(globalThis)'],
    ]) {
      try {
        vm.runInContext(code, ctx);
        console.log(label + ': OK');
      } catch (e) {
        console.log(label + ':', e.name, e instanceof VmError);
      }
    }

    vm.runInContext('p.postMessage({ sk, bl })', ctx);
    const gHost = receiveMessageOnPort(port1);
    console.log('post_hosts:', gHost.message.sk.type, gHost.message.bl instanceof net.BlockList && gHost.message.bl.check('1.2.3.4'));

    port1.close();
    moved.close();
  }

  // 2. Receiving host objects via receiveMessageOnPort on a moved port -> ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE (VM realm)
  for (const [name, val] of Object.entries({ sk, ck, x509, hist, dom, bl, sa })) {
    const ctx = vm.createContext({});
    const VmError = vm.runInContext('Error', ctx);
    const { port1, port2 } = new MessageChannel();
    const moved = moveMessagePortToContext(port1, ctx);
    port2.postMessage(val);
    let out = 'NONE';
    try {
      receiveMessageOnPort(moved);
      out = 'OK';
    } catch (e) {
      out = 'ERR:' + e.code + ':' + (e instanceof VmError);
    }
    port2.close();
    moved.close();
    console.log('recv_' + name + ':', out);
  }

  // 3. Receiving via onmessage / onmessageerror on a moved port
  for (const [name, val] of Object.entries({ sk, ck, x509, hist, dom, bl, sa, buf: Buffer.from('abc') })) {
    const ctx = vm.createContext({});
    const VmError = vm.runInContext('Error', ctx);
    const { port1, port2 } = new MessageChannel();
    const moved = moveMessagePortToContext(port1, ctx);
    const got = await new Promise((resolve) => {
      moved.onmessage = (ev) => resolve('MSG:' + ev.data?.constructor?.name + ':' + ev.data?.length);
      moved.onmessageerror = (ev) => resolve('MSGERR:' + ev.data?.code + ':' + (ev.data instanceof VmError));
      moved.start();
      port2.postMessage(val);
    });
    port2.close();
    moved.close();
    console.log('ev_' + name + ':', got);
  }
})();
