// stress-every: 2000
// Large writes that the system does not take at once: their bytes stay in the buffer of the program until they are out.
'use strict';
const net = require('net');
const MIB = 1 << 20;
// (Windows takes all of a write at once, so there is nothing to cancel)
const win = process.platform === 'win32';

// The other side reads nothing until `go` is called, so the writes have to wait.
function pair(run) {
  return new Promise((done) => {
    const server = net.createServer({ pauseOnConnect: true, allowHalfOpen: true }, (peer) => {
      server.close();
      const seen = { bytes: 0, ends: 0 };
      const go = () => {
        peer.on('data', (d) => {
          seen.bytes += d.length;
        });
        peer.on('end', () => { seen.ends++; peer.end(); done(seen); });
        peer.on('error', (e) => done({ ...seen, error: e.code }));
        peer.resume();
      };
      run(client, go, peer);
    });
    let client;
    server.listen(0, '127.0.0.1', () => {
      client = net.connect({ port: server.address().port, host: '127.0.0.1', allowHalfOpen: true });
      client.on('error', (e) => console.log('client error', e.code));
    });
  });
}

(async () => {
  // One write after the other, each with its callback, in order.
  const order = [];
  let r = await pair((c, go) => {
    for (let i = 0; i < 6; i++) c.write(Buffer.alloc(2 * MIB, i + 1), (e) => order.push(e ? e.code : i));
    c.end(() => order.push('end'));
    setImmediate(go);
  });
  console.log('six', r.bytes, r.ends, order.join(' '));

  // Small texts and large buffers in one writev: the bytes keep their order.
  const parts = [];
  r = await pair((c, go, peer) => {
    peer.on('data', (d) => parts.push(d));
    c.write(Buffer.alloc(4 * MIB, 'a'));
    c.cork();
    c.write('small-1|');
    c.write(Buffer.alloc(3 * MIB, 'b'));
    c.write('\u00fc|', 'utf8');
    c.write(Buffer.alloc(100, 'c'));
    c.write(Buffer.alloc(3 * MIB, 'd'));
    c.write('last', () => console.log('writev is over', c.bytesWritten));
    c.uncork();
    c.end();
    setImmediate(go);
  });
  const all = Buffer.concat(parts);
  const want = Buffer.concat([
    Buffer.alloc(4 * MIB, 'a'), Buffer.from('small-1|'), Buffer.alloc(3 * MIB, 'b'), Buffer.from('\u00fc|'),
    Buffer.alloc(100, 'c'), Buffer.alloc(3 * MIB, 'd'), Buffer.from('last'),
  ]);
  console.log('mixed', all.length, all.equals(want));

  // A view into the middle of a larger buffer.
  const big = Buffer.alloc(8 * MIB, 1); big.fill(2, MIB, 7 * MIB);
  let wrong = 0;
  r = await pair((c, go, peer) => {
    const twos = Buffer.alloc(MIB, 2);
    peer.on('data', (d) => { if (!d.equals(twos.subarray(0, d.length))) wrong++; });
    c.end(big.subarray(MIB, 7 * MIB));
    setImmediate(go);
  });
  console.log('view', r.bytes, wrong);

  // The program changes the buffer while its write waits: the bytes that go out later are the new ones.
  const changed = Buffer.alloc(16 * MIB, 1);
  let ones = 0;
  let twos = 0;
  r = await pair((c, go, peer) => {
    peer.on('data', (d) => { ones += d.includes(1); twos += d.includes(2); });
    c.end(changed);
    setImmediate(() => { changed.fill(2); go(); });
  });
  console.log('changed', r.bytes, ones > 0, win || twos > 0);

  // The program gives the buffer away while its write waits: the bytes of the write still arrive.
  for (const how of ['structuredClone', 'transfer']) {
    const ab = new ArrayBuffer(8 * MIB);
    new Uint8Array(ab).fill(7);
    const sevens = Buffer.alloc(MIB, 7);
    let other = 0;
    let after;
    r = await pair((c, go, peer) => {
      peer.on('data', (d) => { if (!d.equals(sevens.subarray(0, d.length))) other++; });
      c.end(new Uint8Array(ab), () => { after = 'finish'; });
      setImmediate(() => {
        const moved = how === 'transfer' ? ab.transfer() : structuredClone(ab, { transfer: [ab] });
        // (node frees the bytes with the new buffer, also in the middle of the write: EFAULT)
        globalThis.kept = moved;
        console.log(how, ab.byteLength, moved.byteLength);
        go();
      });
    });
    console.log(how, r.bytes, other, after, r.error);
  }

  // destroy() in the middle: the callback hears of it once.
  let calls = 0;
  await new Promise((done) => {
    pair((c) => {
      c.write(Buffer.alloc(16 * MIB), (e) => { calls++; console.log('destroyed', win || e.code === 'ECANCELED'); });
      setImmediate(() => { c.destroy(); c.on('close', (had) => { console.log('close', had); done(); }); });
    });
  });
  setImmediate(() => { console.log('calls', calls); process.exit(0); });
})();
