// stress-every: 1000
// The resolvers of node:dns against a name server that this program is: each kind of record, the codes, answers that
// were cut (UDP, then TCP), answers that are broken or not for the question, times, cancel, and the lists of servers.
'use strict';
const assert = require('assert');
const hooks = require('async_hooks');
const dgram = require('dgram');
const dns = require('dns');
const net = require('net');

const u16 = (n) => [(n >> 8) & 255, n & 255];
const u32 = (n) => [...u16(n >>> 16), ...u16(n & 65535)];
const str = (s) => [s.length, ...Buffer.from(s, 'latin1')];
const name = (s) => (s === '' ? [0] : [...s.split('.').flatMap(str), 0]);
const rec = (type, data, ttl = 60, cls = 1) =>
  [0xc0, 12, ...u16(type), ...u16(cls), ...u32(ttl), ...u16(data.length), ...data];

const A = rec(1, [1, 2, 3, 4], 0x80000001);
const A2 = rec(1, [5, 6, 7, 8], 7);
const AAAA = rec(28, [0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
const CNAME = rec(5, [...str('c'), 0xc0, 12], 30);
const MX = rec(15, [...u16(7), ...name('mx.x')]);
const NS = rec(2, name('ns.x'));
const TXT = rec(16, [...str('a\xe9'), ...str(''), ...str('b')]);
const SRV = rec(33, [...u16(1), ...u16(2), ...u16(3), ...name('srv.x')]);
const PTR = rec(12, [...str('a.b'), ...str('\xff$'), 0]);
const NAPTR = rec(35, [...u16(4), ...u16(5), ...str('S'), ...str('sip'), ...str('!^.*$!x!'), ...name('r.x')]);
const SOA = rec(6, [...name('ns.x'), ...name('host.x'), ...u32(4000000000), ...u32(3000000000), ...u32(3), ...u32(4),
                    ...u32(4000000001)]);
const TLSA = rec(52, [1, 2, 3, 9, 8]);
const CAA = rec(257, [128, ...str('issue'), ...Buffer.from('ca\0z')]);
const zone = {
  a: [A, A2], aaaa: [AAAA], mx: [MX, MX], ns: [NS], txt: [TXT, TXT], srv: [SRV], ptr: [PTR], naptr: [NAPTR],
  soa: [SOA], tlsa: [TLSA, A, TLSA], caa: [CAA], cname: [CNAME, A],
  all: [A, AAAA, CNAME, MX, NS, TXT, SRV, PTR, NAPTR, SOA, TLSA, CAA],
  other: [rec(99, [1])], none: [], chaos: [rec(1, [1, 2, 3, 4], 1, 3), rec(16, str('c'), 1, 3)],
};
// A pointer that points at itself, a length past the end, a name of the wrong form.
const broken = {
  loop: rec(5, [0xc0, 33]), long: [...rec(1, [1, 2, 3, 4]).slice(0, -5), 200, 1, 2, 3, 4], label: rec(2, [0x80, 0]),
};

let silent = 0;
// What the server says to the question `q`: a list of messages.
function answers(q, isTcp) {
  const labels = [];
  let at = 12;
  while (q[at]) {
    labels.push(q.toString('latin1', at + 1, at + 1 + q[at]));
    at += q[at] + 1;
  }
  const head = q.subarray(0, at + 5);
  const key = labels[0] ?? '';
  const message = (records, flags = 0) => {
    const m = Buffer.concat([head, ...records.map((r) => Buffer.from(r))]);
    m.writeUInt16BE(0x8000 | flags, 2);
    m.writeUInt16BE(records.length, 6);
    return m;
  };
  if (key === 'cut') return [isTcp ? message([A]) : message([], 0x200)];
  if (key === 'big') return [isTcp ? message(Array(3000).fill(A2)) : message([], 0x200)];
  if (key === 'silent') silent++;
  if (key === 'silent' || key === 'held') return [];
  if (key === 'case') {
    const m = message([A]);
    m.write('CASE', 13);
    return [m];
  }
  // Not answers to this question: another id, another name, another type. Then the right one.
  if (key === 'noise') {
    const other = [0, 1, 2].map(() => message([A2]));
    other[0][1] ^= 1;
    other[1][13] ^= 1;
    other[2][at + 2] ^= 1;
    return [Buffer.alloc(0), ...other, message([A])];
  }
  if (key in broken) return [message([broken[key]])];
  if (key === 'count') { const m = message([A]); m.writeUInt16BE(9000, 6); return [m]; }
  if (key === 'short') return [message([A]).subarray(0, 30)];
  if (/^rc\d+$/.test(key)) return [message([], Number(key.slice(2)))];
  if (labels.at(-1) === 'arpa') return [message(labels.at(0) === '9' ? [] : [PTR, rec(12, name('two.x'))])];
  return [message(zone[key] ?? [], zone[key] ? 0 : 3)];
}

const udp = dgram.createSocket('udp4');
udp.on('message', (q, from) => {
  for (const m of answers(q, false)) udp.send(m, from.port, from.address);
});
const tcp = net.createServer((s) => {
  let all = Buffer.alloc(0);
  s.on('error', () => {});
  s.on('data', (d) => {
    all = Buffer.concat([all, d]);
    while (all.length >= 2 && all.length >= 2 + all.readUInt16BE(0)) {
      const q = all.subarray(2, 2 + all.readUInt16BE(0));
      all = all.subarray(2 + q.length);
      for (const m of answers(q, true)) {
        // In two parts: a length and its message can come apart.
        s.write(Buffer.from([m.length >> 8]));
        s.write(Buffer.concat([Buffer.from([m.length & 255]), m]));
      }
    }
  });
});

const show = (label, v) => console.log(label, v);
const shown = (e) => `${e.name}: ${e.message} | ${e.code} ${typeof e.errno} ${e.syscall} ${e.hostname}`;
const ask = (r, method, ...args) => new Promise((done) => {
  r[method](...args, (e, v) => done(e ? shown(e) : v));
});
const throws = (label, f) => {
  try {
    f();
    show(label, 'no error');
  } catch (e) {
    show(label, `${e.name} ${e.code}: ${e.message}`);
  }
};

// One port for both protocols: another program can have the port at the other one, so more than one try.
function listen(done) {
  tcp.once('error', () => listen(done));
  tcp.listen(0, '127.0.0.1', () => {
    const { port } = tcp.address();
    const again = () => tcp.close(() => listen(done));
    udp.once('error', again);
    udp.bind(port, '127.0.0.1', () => {
      udp.off('error', again);
      done(port);
    });
  });
}

async function main(port) {
  const here = `127.0.0.1:${port}`;
  // The time for an answer gets short (250 ms) when answers come fast, so a slow machine needs many tries.
  const r = new dns.Resolver({ timeout: 20000, tries: 10, maxTimeout: 20000 });
  show('new', r);
  r.setServers([here]);
  assert.deepStrictEqual(r.getServers(), [here]);

  const rows = [
    ['resolve4', 'a'], ['resolve4', 'a', { ttl: true }], ['resolve4', 'cname', { ttl: true }], ['resolve6', 'aaaa'],
    ['resolve6', 'aaaa', { ttl: true }], ['resolveMx', 'mx'], ['resolveNs', 'ns'], ['resolveTxt', 'txt'],
    ['resolveSrv', 'srv'], ['resolvePtr', 'ptr'], ['resolveNaptr', 'naptr'], ['resolveSoa', 'soa'],
    ['resolveTlsa', 'tlsa'], ['resolveCaa', 'caa'], ['resolveCname', 'cname'], ['resolveCname', 'a'],
    ['resolveAny', 'all'], ['resolveAny', 'a'], ['resolveAny', 'other'], ['resolveMx', 'other'],
    ['resolveNs', 'other'], ['resolveSoa', 'other'], ['resolve4', 'other'], ['resolve4', 'aaaa'],
    ['resolve4', 'none'], ['resolve4', 'chaos'], ['resolveTxt', 'chaos'], ['resolve4', 'nobody.example'],
    ['resolve4', 'CASE'], ['resolve4', 'noise'], ['resolve4', 'cut'],
    ['resolve', 'a'], ['resolve', 'mx', 'MX'], ['reverse', '1.2.3.4'], ['reverse', '2001:db8::1'],
    ['reverse', '1.2.3.9'],
    ['resolve4', 'bad name'], ['resolve4', 'a..b'], ['resolve4', 'x'.repeat(64)], ['resolve4', ''],
    ['resolve4', 'm\xfcnchen.example'],
    // (RFC 7686: no name server gets these)
    ['resolve4', 'a.onion'], ['resolveTxt', 'a.ONION.'], ['resolve4', 'a.onion.x'],
    ...[1, 2, 3, 4, 5, 6, 9, 12].map((n) => ['resolve4', `rc${n}`]),
    ...['loop', 'long', 'label', 'count', 'short'].map((n) => ['resolveAny', n]),
  ];
  for (const [method, ...args] of rows) show(`${method}(${args[0].slice(0, 20)})`, await ask(r, method, ...args));
  show('big', (await ask(r, 'resolve4', 'big')).length);

  // The promises have the same answers.
  const p = new dns.promises.Resolver({ timeout: 20000, tries: 10 });
  p.setServers([here]);
  for (const [method, ...args] of rows.slice(0, 24)) {
    const [one, two] = [await ask(r, method, ...args), await p[method](...args).catch(shown)];
    assert.deepStrictEqual(two, one);
  }
  show('p', [await p.resolve('mx', 'MX'), await p.resolve('a'), await p.reverse('1.2.3.4')]);
  await p.reverse('x').catch((e) => show('p.reverse', shown(e)));

  // Many questions at one time come back to their own callbacks.
  const names = Object.keys(zone).filter((n) => n.length < 3);
  const many = Array.from({ length: 300 }, (_, i) => names[i % names.length]);
  const got = await Promise.all(many.map((n) => p.resolveAny(n).catch((e) => e.code)));
  assert.ok(got.every((v, i) => JSON.stringify(v) === JSON.stringify(got[i % names.length])));

  // cancel: each open question, and none that comes later.
  const waiting = ['held', 'held', 'a b'].map((n) => ask(r, 'resolve4', n));
  const open = p.resolve4('held').catch(shown);
  throws('setServers', () => r.setServers(['127.0.0.1']));
  r.cancel();
  show('cancelled', await Promise.all(waiting));
  p.cancel();
  show('p cancelled', await open);
  show('after', await ask(r, 'resolve4', 'a'));
  r.cancel();

  // No answer: each server is asked `tries` times.
  const t = new dns.Resolver({ timeout: 250, tries: 2, maxTimeout: 250 });
  t.setServers([here]);
  const start = performance.now();
  show('silent', await ask(t, 'resolve4', 'silent'));
  assert.ok(performance.now() - start >= 480);
  // (an answer to a later question: the server has read the two)
  await ask(r, 'resolve4', 'a');
  assert.strictEqual(silent, 2);

  // Nobody at the port: the next server, at once. (A socket that is connected to itself keeps the port, and the
  // system says to all others that nobody is there. Windows drops their datagrams, so the port is free there.)
  const none = dgram.createSocket('udp4');
  const { port: gone } = none.bindSync({ address: '127.0.0.1' });
  if (process.platform === 'win32') await new Promise((done) => none.close(done));
  else none.connectSync(gone, '127.0.0.1');
  const two = new dns.Resolver({ timeout: 60000, tries: 1 });
  two.setServers([`127.0.0.1:${gone}`, here]);
  const before = performance.now();
  show('next server', await ask(two, 'resolve4', 'a'));
  assert.ok(performance.now() - before < 30000);
  if (process.platform !== 'win32') none.close();
  two.setServers([]);
  show('no server', [two.getServers(), await ask(two, 'resolve4', 'a'), await ask(two, 'reverse', '1.2.3.4')]);

  // The hooks see a resolver and its questions.
  const seen = [];
  const hook = hooks.createHook({ init: (id, type) => seen.push(type) }).enable();
  const h = new dns.Resolver();
  h.setServers([here]);
  await ask(h, 'resolve4', 'a');
  hook.disable();
  show('hooks', seen.filter((type) => /^(DNS|QUERY)/.test(type)));

  // Lists of servers.
  two.setServers(['[::1]:99', '::1', '1.2.3.4:53', '1.2.3.4', '[::2]', '1.2.3.5:0', '[::3]x:7', '::ffff:1.2.3.4']);
  show('servers', two.getServers());
  for (const bad of [['x'], ['1.2.3.4:x'], ['[1.2.3]'], [1], ['1.2.3.4:70000'], '1.2.3.4', ['']]) {
    throws(`setServers(${JSON.stringify(bad)})`, () => two.setServers(bad));
  }
  for (const bad of [{ timeout: -2 }, { timeout: '1' }, { tries: 0 }, { tries: 1.5 }, { maxTimeout: -1 }]) {
    throws(JSON.stringify(bad), () => new dns.Resolver(bad));
  }
  throws('call', () => dns.Resolver());
  throws('name', () => r.resolve4(1, () => {}));
  throws('null byte', () => r.resolve4('a\0b', () => {}));
  throws('callback', () => r.resolve4('a'));
  throws('type', () => r.resolve('a', 'B', () => {}));
  throws('type 2', () => r.resolve('a', 1, () => {}));
  throws('p type', () => p.resolve('a', 'B'));
  throws('reverse', () => r.reverse('x', () => {}));
  throws('local', () => r.setLocalAddress('x'));
  throws('local 2', () => r.setLocalAddress('127.0.0.1', '127.0.0.1'));
  throws('local 3', () => r.setLocalAddress('::1', '::1'));
  throws('local 4', () => r.setLocalAddress(1));
  r.setLocalAddress('127.0.0.1');
  show('from', await ask(r, 'resolve4', 'a'));

  // The default resolver: a function that a program has keeps its servers.
  const { resolve4 } = dns;
  dns.setServers([here]);
  show('dns', [dns.getServers().length, dns.promises.getServers().length, dns.resolve4 === resolve4,
               dns.resolve4.name, dns.resolve4.length, dns.resolve.length, dns.promises.resolve.length]);
  show('dns.resolveMx', await ask(dns, 'resolveMx', 'mx'));
  show('dns.promises', await dns.promises.resolveCaa('caa'));
  dns.promises.setServers(['1.2.3.4']);
  assert.deepStrictEqual([dns.getServers(), dns.promises.getServers()], [[here], ['1.2.3.4']]);
  const proto = dns.Resolver.prototype;
  show('names', Object.getOwnPropertyNames(proto).join());
  show('above', Object.getOwnPropertyNames(Object.getPrototypeOf(proto)).join());

  udp.close();
  tcp.close();
}
listen((port) => main(port));
