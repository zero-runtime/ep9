// stress-every: 50
// structuredClone (BlockList, SocketAddress, Headers/Request/Response) and v8.serialize on detached views.
'use strict';
const net = require('node:net');
const v8 = require('node:v8');
const { Worker, markAsUncloneable } = require('node:worker_threads');

(async () => {
  // 1. BlockList structuredClone (shares underlying rules), clear, markAsUncloneable, v8.serialize
  {
    const bl = new net.BlockList();
    bl.addAddress('1.2.3.4');
    bl.addSubnet('10.0.0.0', 8);
    bl.addRange('192.168.1.1', '192.168.1.10');
    bl.addAddress('::1', 'ipv6');
    const bl2 = structuredClone(bl);
    console.log(
      'bl_clone:',
      bl2 instanceof net.BlockList,
      net.BlockList.isBlockList(bl2),
      bl2.check('1.2.3.4'),
      bl2.check('10.9.8.7'),
      bl2.check('192.168.1.5'),
      bl2.check('::1', 'ipv6'),
      bl2.check('8.8.8.8'),
    );
    bl2.addAddress('5.6.7.8');
    console.log('bl_shared:', bl.check('5.6.7.8'), bl2.check('5.6.7.8'), bl.size, bl2.size);
    bl2.clear();
    console.log('bl_cleared:', bl.size, bl2.size, bl.check('1.2.3.4'));

    const blV8 = v8.deserialize(v8.serialize(bl));
    console.log('bl_v8:', blV8.constructor.name);

    const blU = new net.BlockList();
    markAsUncloneable(blU);
    let uRes = 'OK';
    try { structuredClone(blU); } catch (e) { uRes = 'ERR:' + e.name; }
    console.log('bl_uncloneable:', uRes);
  }

  // 2. SocketAddress structuredClone, markAsUncloneable, v8.serialize
  {
    const sa4 = new net.SocketAddress({ address: '127.0.0.1', port: 80 });
    const sa4c = structuredClone(sa4);
    console.log('sa4_clone:', sa4c instanceof net.SocketAddress, sa4c.address, sa4c.family, sa4c.port, sa4c.flowlabel);

    const sa6 = new net.SocketAddress({ address: '::1', family: 'ipv6', port: 8080, flowlabel: 123 });
    const sa6c = structuredClone(sa6);
    console.log('sa6_clone:', sa6c instanceof net.SocketAddress, sa6c.address, sa6c.family, sa6c.port, sa6c.flowlabel);

    const saV8 = v8.deserialize(v8.serialize(sa4));
    console.log('sa_v8:', saV8.constructor.name);

    const saU = new net.SocketAddress();
    markAsUncloneable(saU);
    let uRes = 'OK';
    try { structuredClone(saU); } catch (e) { uRes = 'ERR:' + e.name; }
    console.log('sa_uncloneable:', uRes);
  }

  // 3. Cross-worker postMessage for BlockList (shared) and SocketAddress
  {
    const bl = new net.BlockList();
    bl.addAddress('10.1.2.3');
    const sa = new net.SocketAddress({ address: '127.0.0.1', port: 443 });
    const w = new Worker(`
      const net = require('node:net');
      const { parentPort } = require('node:worker_threads');
      parentPort.once('message', ({ bl, sa }) => {
        bl.addAddress('10.4.5.6');
        parentPort.postMessage({
          bl: bl instanceof net.BlockList && bl.check('10.1.2.3'),
          sa: sa instanceof net.SocketAddress && sa.address === '127.0.0.1' && sa.port === 443,
        });
      });
    `, { eval: true });
    const m = await new Promise((r) => { w.once('message', r); w.postMessage({ bl, sa }); });
    await new Promise((r) => w.once('exit', r));
    console.log('worker_net_clone:', m.bl, bl.check('10.4.5.6'), m.sa);
  }

  // 4. Headers / Request / Response rejected by structuredClone, allowed by v8.serialize
  for (const [label, val] of [
    ['Headers', new Headers([['a', 'b']])],
    ['Request', new Request('http://example.com')],
    ['Response', new Response('hi')],
  ]) {
    let sc = 'OK', vs = 'OK';
    try { structuredClone(val); } catch (e) { sc = 'ERR:' + e.name; }
    try { vs = 'OK:' + v8.deserialize(v8.serialize(val)).constructor.name; } catch (e) { vs = 'ERR:' + e.name; }
    console.log('fetch_' + label + ':', sc, vs);
  }

  // 5. v8.serialize rejects detached TypedArray / Buffer / DataView and OOB resized DataView with TypeError
  for (const [label, make] of [
    ['det_ta', () => { const ab = new ArrayBuffer(8); const v = new Uint8Array(ab); ab.transfer(); return v; }],
    ['det_buf', () => { const ab = new ArrayBuffer(8); const v = Buffer.from(ab); ab.transfer(); return v; }],
    ['det_dv', () => { const ab = new ArrayBuffer(8); const v = new DataView(ab); ab.transfer(); return v; }],
    ['oob_dv', () => { const ab = new ArrayBuffer(16, { maxByteLength: 32 }); const v = new DataView(ab, 8, 4); ab.resize(4); return v; }],
  ]) {
    let res = 'OK';
    try { v8.serialize(make()); } catch (e) { res = 'ERR:' + e.name; }
    console.log('v8_' + label + ':', res);
  }
})();
