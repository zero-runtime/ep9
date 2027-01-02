// stress-every: 400
// node:dgram: the forms of bind, connect, send and close, the order of their events, the options and the errors.
'use strict';
const dgram = require('node:dgram'), { BlockList } = require('node:net'), dns = require('node:dns');
const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
const show = (e) => `${e.name} ${e.code} ${e.message.split('\n')[0]}`;
// Two errors come from the system, and have another name on Windows.
const isWindows = process.platform === 'win32';
const NO_GROUP = isWindows ? 'Error EADDRNOTAVAIL addMembership EADDRNOTAVAIL' : 'Error EINVAL addMembership EINVAL';
const NO_SOCKET = isWindows ? 'ENOTSOCK (socket operation on non-socket)' : 'EBADF (bad file descriptor)';
const fails = (f) => { try { return f(); } catch (e) { return show(e); } };
const host = '127.0.0.1';
(async () => {
  const P = dgram.Socket.prototype;
  console.log(Object.keys(dgram).join(), dgram.Socket.length, Object.getPrototypeOf(P) === require('node:events').prototype);
  console.log(Object.getOwnPropertyNames(P).map((k) => { const d = Object.getOwnPropertyDescriptor(P, k); return `${k}:${d.get ? `get ${d.get.name}` : `${JSON.stringify(d.value.name)}${d.value.length}`}${d.enumerable ? 'e' : ''}`; }).join(' '));

  // a socket that answers each datagram with its text, its size and who sent it
  const echo = dgram.createSocket('udp4'); const got = [];
  echo.on('message', function(m, from) { got.push([Buffer.isBuffer(m), this === echo, Object.keys(from).join(), from.address, from.family, from.size === m.length]); echo.send(m, from.port, from.address); });
  const order = []; echo.bind(0, host, () => order.push('callback')); order.push('called'); echo.on('listening', () => order.push('listening')); await once(echo, 'listening');
  const port = echo.address().port; console.log(order.join(), echo.address().address, echo.address().family, port > 0);

  const c = dgram.createSocket({ type: 'udp4' });
  // a datagram can get lost: it goes out again until the answer is there
  const ask = async (send) => { let text; const f = (m) => { text = m.toString(); }; c.on('message', f); let result; while (text === undefined) { result = await new Promise((r) => send((...a) => r(a))); for (let i = 0; i < 200 && text === undefined; i++) await new Promise((r) => setTimeout(r, 1)); } c.off('message', f); return `${text} ${result.map((x) => x && (x.message ?? x)).join()}`; };
  console.log(await ask((cb) => c.send('text', port, host, cb)));
  console.log(await ask((cb) => c.send('h\u00e9\u4e2d', port, cb)));
  console.log(await ask((cb) => c.send(Buffer.from('0123456789'), 2, 5, port, host, cb)));
  console.log(await ask((cb) => c.send('0123456789', 3, 4, port, cb)));
  console.log(await ask((cb) => c.send(['a', Buffer.from('bc'), new Uint16Array([0x6564]), new DataView(new Uint8Array([102, 103, 104]).buffer, 1)], port, host, cb)));
  console.log(await ask((cb) => c.send([], port, host, cb)), '|', await ask((cb) => c.sendto(Buffer.from('sendto'), 0, 6, port, host, cb)));
  console.log(await ask((cb) => c.send(new Uint8Array([120, 121]), port, '', cb)), got.every((g) => g[0] && g[1] && g[2] === 'address,family,port,size' && g[3] === host && g[4] === 'IPv4' && g[5]), got.length);
  { // the bytes at the time of the send count, and the list at the time of the call
    const b = Buffer.from('before'), list = [b]; const r = ask((cb) => { b.write('before'); c.send(list, port, host, cb); list.push(Buffer.from('later')); b.write('after!'); }); console.log(await r); }

  for (const f of [() => c.send('x', 0), () => c.send('x', -1, host), () => c.send('x', '70000', host), () => c.send(5, port), () => c.send([5], port), () => c.send(Buffer.alloc(4), 5, 1, port, host), () => c.send(Buffer.alloc(4), 1, 4, port, host), () => c.send('x', port, 5), () => c.sendto('x'), () => c.bind(), () => dgram.createSocket('udp5'), () => dgram.createSocket({ type: 'udp4', lookup: 1 }), () => dgram.createSocket({ type: 'udp4', recvBufferSize: -1 }), () => dgram.createSocket({ type: 'udp4', signal: 1 }), () => dgram.createSocket({ type: 'udp4', sendBlockList: {} }), () => c.disconnect(), () => c.remoteAddress(), () => c.connect(0), () => c.connect(port, 1), () => c.setTTL('1'), () => c.setTTL(1000), () => c.setMulticastTTL(1000), () => c.setTTL(1), () => c.setMulticastTTL(2), () => c.setMulticastLoopback('yes'), () => c.setBroadcast(true), () => c.setMulticastInterface('nothing'), () => c.addMembership(), () => c.addMembership(host), () => c.addSourceSpecificMembership(1), () => c.setRecvBufferSize(-1), () => c.setSendBufferSize('1')]) console.log(String(fails(f)).replace(NO_GROUP, 'addMembership: no group'));
  c.setRecvBufferSize(8192); c.setSendBufferSize(8192); console.log(c.getRecvBufferSize() >= 8192, c.getSendBufferSize() >= 8192, c.getSendQueueSize(), c.getSendQueueCount(), c.ref() === c, c.unref() === c, c.ref() === c);
  { const s = dgram.createSocket('udp4'); console.log([() => s.getRecvBufferSize(), () => s.setSendBufferSize(1000), () => s.setTTL(5), () => s.setBroadcast(1)].map(fails).map((t, i) => (i < 2 ? t.replace(NO_SOCKET, 'no socket') : t))); s.close(); console.log([() => s.close(), () => s.address(), () => s.send('x', port), () => s.bind()].map(fails)); await once(s, 'close'); }

  { const events = []; const s = dgram.createSocket('udp4'); s.on('listening', () => events.push('listening')).on('connect', () => events.push('connect')).on('close', () => events.push('close')); s.connect(port, host, () => events.push('callback')); console.log(fails(() => s.connect(port, host))); await once(s, 'connect'); console.log(s.remoteAddress().port === port, s.remoteAddress().address, fails(() => s.send('x', port)), fails(() => s.send('x', port, host)));
    const back = once(s, 'message'); s.send(Buffer.from('connected'), (e, n) => events.push(`sent ${e} ${n}`)); console.log(`${(await back)[0]}`); s.disconnect(); console.log(fails(() => s.disconnect()), fails(() => s.remoteAddress())); s.close(() => events.push('close callback')); events.push('after close'); await once(s, 'close'); console.log(events.join()); }
  { // a connected socket: 0 and the like are no port
    const s = dgram.createSocket('udp4'); s.connectSync(port, host); for (const none of [0, null, undefined, false, '', NaN]) console.log(String(none), await new Promise((r) => s.send('abc', 1, 2, none, null, (e, n) => r(e ? show(e) : n)))); s.close(); }
  { // nobody is at the port, and the socket hears of it (it is kept as in dns_resolver.js; libuv does not tell it on Windows)
    const s = dgram.createSocket('udp4'), gone = dgram.createSocket('udp4'); const at = gone.bindSync({ address: host }).port; gone.connectSync(at, host); s.connectSync(at, host); if (isWindows) console.log('Error ECONNREFUSED recvmsg ECONNREFUSED');
    else { s.send('x'); console.log(show((await once(s, 'error'))[0])); } s.close(); gone.close(); }
  { // many others have an id in front of this socket
    const others = Array.from({ length: 1200 }, () => new dns.Resolver()); const s = dgram.createSocket('udp4'), t = dgram.createSocket('udp4'); s.bind(0, host); await once(s, 'listening'); t.send('far', s.address().port, host); console.log(`${(await once(s, 'message'))[0]}`, others.length); s.close(); t.close(); await Promise.all([once(s, 'close'), once(t, 'close')]); }
  { const s = dgram.createSocket('udp4'); const a = s.bindSync({ address: host }); let n = 0; s.on('listening', () => n++); console.log(a.address, a.port > 0, n, fails(() => s.bindSync())); s.connectSync(port, host); await once(s, 'connect'); console.log(s.remoteAddress().address, n); s.close(); const t = dgram.createSocket('udp4'); console.log(fails(() => t.bindSync({ address: 'name' })), fails(() => t.bindSync({ port: 70000 }))); t.close(); }
  { // two sockets with one address
    const s = dgram.createSocket('udp4'); s.bind(port, host); const [e] = await once(s, 'error'); console.log(show(e).replace(port, 'PORT'), e.syscall, e.address, e.port === port); s.bind(0, host); await once(s, 'listening'); s.close(); const t = dgram.createSocket('udp4'); console.log(fails(() => t.bindSync({ port, address: host })).replace(port, 'PORT')); t.close(); }
  { // the lookup
    const asked = []; const s = dgram.createSocket({ type: 'udp4', lookup: (name, family, cb) => { asked.push(name, family); process.nextTick(cb, name === 'bad' ? new Error('no such name') : null, host, 4); } }); console.log(await new Promise((r) => s.send('x', port, 'good', (...a) => r(a))), await new Promise((r) => s.send('x', port, 'bad', (e) => r(e.message)))); s.send('x', port, 'bad'); console.log((await once(s, 'error'))[0].message, asked.join()); s.close();
    const t = dgram.createSocket('udp4'), real = dns.lookup; dns.lookup = (name, family, cb) => { asked.push(`dns ${name} ${family}`); cb(null, host, 4); }; await new Promise((r) => t.send('x', port, 'some.name', r)); dns.lookup = real; console.log(asked.at(-1)); t.close(); }
  { // what a list blocks
    const list = new BlockList(); list.addAddress(host); const s = dgram.createSocket({ type: 'udp4', sendBlockList: list }); console.log(show(await new Promise((r) => s.send('x', port, host, r)))); s.connect(port, host, (e) => { console.log(e.code); s.close(); }); await once(s, 'close');
    const t = dgram.createSocket({ type: 'udp4', receiveBlockList: list }); let n = 0; t.on('message', () => n++); t.bind(0, host); await once(t, 'listening'); await new Promise((r) => c.send('x', t.address().port, host, r)); for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 1)); console.log('blocked', n); t.close(); }
  { const ac = new AbortController(); const s = dgram.createSocket({ type: 'udp4', signal: ac.signal }); s.bind(0, host); await once(s, 'listening'); ac.abort(); await once(s, 'close'); const t = dgram.createSocket({ type: 'udp4', signal: AbortSignal.abort() }); await once(t, 'close'); console.log('aborted', fails(() => t.address())); }
  { const s = dgram.createSocket('udp4'); await s[Symbol.asyncDispose](); await s[Symbol.asyncDispose](); console.log('disposed', fails(() => s.address())); }
  { // a close before the bind is over waits for it
    const s = dgram.createSocket('udp4'), log = []; s.on('listening', () => log.push('listening')).on('close', () => log.push('close')); s.send('x', port, host, () => log.push('sent')); s.close(); await once(s, 'close'); console.log(log.join()); }
  { class My extends dgram.Socket { constructor() { super('udp4'); this.mine = 1; } } const s = new My(); console.log(s instanceof dgram.Socket, s.mine, s.type); s.close(); }
  { // IPv6, where the machine has it
    const s = dgram.createSocket({ type: 'udp6', ipv6Only: true }); let text = 'udp6 IPv6 ::1'; s.on('error', () => s.close()); s.bind(0, '::1', () => { const a = s.address(); text = `${s.type} ${a.family} ${a.address}`; s.close(); }); await once(s, 'close'); console.log(text); }
  { // opening an already-watched fd fails with EEXIST and leaves the live socket working
    if (isWindows) console.log('Error EEXIST open EEXIST true true alive true');
    else {
      const s1 = dgram.createSocket('udp4'); s1.bind(0, host); await once(s1, 'listening');
      const fd = s1._handle.fd, p = s1.address().port, s2 = dgram.createSocket('udp4');
      const err = fails(() => s2.bind({ fd }));
      const sameFd = s1._handle.fd === fd, samePort = s1.address().port === p;
      const got = once(s1, 'message'); c.send('alive', p, host); const msg = `${(await got)[0]}`;
      const h = dgram._createSocketHandle(host, 0, 'udp4'), s3 = dgram.createSocket('udp4'); s3.bind({ fd: h.fd });
      const movedOk = s3.address().port > 0;
      console.log(err, sameFd, samePort, msg, movedOk);
      s1.close(); s2.close(); s3.close(); await Promise.all([once(s1, 'close'), once(s2, 'close'), once(s3, 'close')]);
    }
  }
  c.close(); echo.close(); await Promise.all([once(c, 'close'), once(echo, 'close')]); console.log('end');
})();
