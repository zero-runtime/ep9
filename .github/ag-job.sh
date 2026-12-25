set -uo pipefail
mkdir -p kit out
cat > kit/p1.js <<'KIT_END_OF_FILE'
const wt = require('node:worker_threads');
console.log(Object.keys(wt));
console.log(wt);
const { MessageChannel, MessagePort } = wt;
console.log(MessageChannel === globalThis.MessageChannel, MessagePort === globalThis.MessagePort, wt.BroadcastChannel === globalThis.BroadcastChannel);
for (const n of ['MessageChannel','MessagePort','BroadcastChannel']) { const C = globalThis[n]; console.log(n, C.name, C.length, String(C).slice(0,60), Object.getOwnPropertyDescriptors(C)); 
 console.log(Object.getOwnPropertyDescriptor(globalThis, n));
 console.log(Object.getOwnPropertyDescriptors(C.prototype)); console.log(Object.getPrototypeOf(C), Object.getPrototypeOf(C.prototype)); }
const t = (f) => { try { console.log('ok', f()); } catch (e) { console.log(e.name, e.code, e.message, e.constructor.name, Object.keys(e), String(e), e.stack.split('\n')[0]); } };
t(() => new MessagePort()); t(() => MessagePort()); t(() => MessageChannel()); t(() => new BroadcastChannel()); t(() => BroadcastChannel('x'));
const { port1, port2 } = new MessageChannel();
console.log(port1);
console.log(Object.getOwnPropertyDescriptors(port1));
console.log(new MessageChannel());
t(() => port1.postMessage('x'));
t(() => port1.postMessage());
t(() => port1.postMessage.call({}, 1));
t(() => port1.start.call({}));
t(() => port1.close.call({}));
t(() => port1.close.call({}, () => {}));
t(() => port1.ref.call({}));
t(() => port1.unref.call({}));
t(() => port1.hasRef.call({}));
t(() => port1.ref()); t(() => port1.hasRef()); t(() => port1.unref()); t(() => port1.hasRef()); t(() => port1.start()); t(() => port1.close()); t(() => port1.hasRef());
t(() => port1.postMessage('after close'));
t(() => port1.postMessage(() => {}));
t(() => wt.receiveMessageOnPort(port2));
t(() => wt.receiveMessageOnPort(port2));
t(() => wt.receiveMessageOnPort(port1));
t(() => wt.receiveMessageOnPort({}));
t(() => wt.receiveMessageOnPort());
t(() => wt.receiveMessageOnPort(null));
setImmediate(() => { console.log(port1, port2); t(() => port1.hasRef()); t(() => port1.postMessage('z')); t(() => port1.postMessage(()=>{})); t(() => port1.ref()); t(() => port1.start()); t(() => port1.close());t(() => wt.receiveMessageOnPort(port1));
 t(() => structuredClone(port1)); t(() => structuredClone(port1, {transfer: [port1]}));
 setTimeout(() => { console.log(port2); }, 5) });
KIT_END_OF_FILE
cat > kit/p2.js <<'KIT_END_OF_FILE'
// order of events
const { MessageChannel } = globalThis; const log = (...a) => console.log(...a);
function chan() { return new MessageChannel(); }
{ // A: message against tick, micro, immediate, timer
  const { port1, port2 } = chan();
  port2.on('message', (m) => { log('A msg', m); process.nextTick(() => log('A tick after', m)); Promise.resolve().then(() => log('A micro after', m)); setImmediate(() => log('A immediate after', m)); setTimeout(() => log('A timer after', m), 0); if (m === 3) port2.close(); });
  setTimeout(() => log('A timer0'), 0); setImmediate(() => log('A immediate0')); process.nextTick(() => log('A tick0')); Promise.resolve().then(() => log('A micro0'));
  port1.postMessage(1); port1.postMessage(2); port1.postMessage(3); port1.on('close', () => log('A port1 close')); port2.on('close', () => log('A port2 close'));
  log('A sync');
}
setTimeout(() => { // B: order of 2 channels, ports posting in both directions
  const a = chan(), b = chan();
  b.port2.on('message', (m) => { log('B b2', m); }); a.port2.on('message', (m) => { log('B a2', m); }); 
  b.port1.postMessage('first sent, later created'); a.port1.postMessage('second sent, first created');
  setTimeout(() => { a.port1.close(); b.port1.close(); a.port2.on('close', () => log('B a2 close')); b.port2.on('close', () => log('B b2 close')); a.port1.on('close', () => log('B a1 close')); b.port1.on('close', () => log('B b1 close')); setImmediate(() => log('B imm')); }, 5);
}, 20);
setTimeout(() => { // C: ping-pong with immediates
  const { port1, port2 } = chan(); let n = 0;
  port1.on('message', (m) => { log('C p1', m); setImmediate(() => log('C imm of p1', m)); if (m < 6) port1.postMessage(m + 1); else port1.close(); });
  port2.on('message', (m) => { log('C p2', m); setImmediate(() => log('C imm of p2', m)); port2.postMessage(m + 1); });
  port1.postMessage(1);
}, 60);
setTimeout(() => { // D: start in the wrong direction
  const { port1, port2 } = chan(); 
  port1.on('message', (m) => { log('D p1', m); setImmediate(() => log('D imm of p1', m)); if (m < 6) port1.postMessage(m + 1); else port1.close(); });
  port2.on('message', (m) => { log('D p2', m); setImmediate(() => log('D imm of p2', m)); port2.postMessage(m + 1); });
  port2.postMessage(2);
}, 100);
setTimeout(() => { // E: a throw
  const { port1, port2 } = chan(); process.on('uncaughtException', (e) => { log('E uncaught', e.message); setImmediate(() => log('E imm')); });
  port2.on('message', (m) => { log('E', m); process.nextTick(() => log('E tick', m)); Promise.resolve().then(() => log('E micro', m)); if (m === 2) throw new Error('two'); if (m === 4) port2.close(); });
  port2.on('message', (m) => { log('E second', m); });
  for (const i of [1, 2, 3, 4]) port1.postMessage(i);
}, 140);
setTimeout(() => { // F: a throw in a microtask / tick
  const { port1, port2 } = chan(); 
  port2.onmessage = ({ data: m }) => { log('F', m); if (m === 2) queueMicrotask(() => { throw new Error('F two'); }); if (m == 3) process.nextTick(() => { throw new Error('F three'); });  if (m === 5) port2.close(); };
  for (const i of [1, 2, 3, 4, 5]) port1.postMessage(i);
}, 180);
KIT_END_OF_FILE
cat > kit/p3.js <<'KIT_END_OF_FILE'
const wt = require('node:worker_threads'); const log = console.log;
const t = (f) => { try { log('ok', f()); } catch (e) { log(e.name, e.code, e.message, String(e.stack).split('\n').length > 1); } };
const later = (f, ms) => setTimeout(f, ms);
process.on('warning', (w) => log('warning', w.name, w.message)); process.on('beforeExit', () => log('beforeExit')); process.on('exit', () => log('exit'));
{ // transfer list forms
  const { port1, port2 } = new MessageChannel(); const ab = () => new ArrayBuffer(8);
  t(() => port1.postMessage(1, 5)); t(() => port1.postMessage(1, 'x')); t(() => port1.postMessage(1, null)); t(() => port1.postMessage(1, {})); t(() => port1.postMessage(1, { transfer: 5 })); t(() => port1.postMessage(1, { transfer: null }));
  t(() => port1.postMessage(1, { transfer: undefined })); t(() => port1.postMessage(1, [5])); t(() => port1.postMessage(1, [{}])); t(() => port1.postMessage(1, [port1])); t(() => port1.postMessage(1, new Set([ab()])));
  t(() => port1.postMessage(1, { transfer: new Set([ab()]) })); t(() => port1.postMessage(1, { [Symbol.iterator]: 5 })); t(() => port1.postMessage(1, { [Symbol.iterator]() { return 5; } })); t(() => port1.postMessage(1, { [Symbol.iterator]() { return { next: 1 }; } }));
  t(() => port1.postMessage(1, { [Symbol.iterator]() { return { next() { return 1; } }; } })); t(() => port1.postMessage(1, { transfer: { [Symbol.iterator]() { return { next() { return 1; } }; } } })); t(() => port1.postMessage(1, () => {})); t(() => port1.postMessage(1, true)); t(() => port1.postMessage(1, 0)); t(() => port1.postMessage(1, false));
  const a = ab(); t(() => port1.postMessage(a, [a, a])); t(() => port1.postMessage(a, [a])); t(() => port1.postMessage(a, [a])); t(() => port1.postMessage(a)); log(a.byteLength);
  const u = new Uint8Array(4); t(() => port1.postMessage(u, [u])); t(() => port1.postMessage(u, [new SharedArrayBuffer(4)]));
  const q = new MessageChannel(); t(() => port1.postMessage(q.port1)); t(() => port1.postMessage(1, [q.port1, q.port1])); t(() => port1.postMessage({ p: q.port1, a: [q.port1] }, [q.port1])); log(q.port1); t(() => port1.postMessage(q.port1, [q.port1])); t(() => port1.postMessage(q.port1)); t(() => q.port1.postMessage(1)); t(() => q.port1.postMessage(() => {}));t(() => q.port1.start()); t(() => q.port1.hasRef()); t(() => q.port1.close());
  t(() => port1.postMessage(1, [new WeakMap()])); t(() => port1.postMessage(1, [new Proxy({}, {})]));
  let m; let n = 0; while ((m = wt.receiveMessageOnPort(port2))) { n++; log(m); } log(n);
}
later(() => { // target in the transfer list
  const { port1, port2 } = new MessageChannel(); port2.on('close', () => log('G p2 close')); port1.on('close', () => log('G p1 close')); port1.on('message', () => {}); t(() => port1.postMessage(1, [port2])); log(port2.hasRef());
}, 10);
later(() => { // transferred with messages waiting, then listening
  const a = new MessageChannel(), b = new MessageChannel(); a.port1.postMessage('one'); a.port1.postMessage('two'); b.port1.postMessage({ p: a.port2 }, [a.port2]);
  a.port2.on('close', () => log('H old end closed')); a.port1.postMessage('three');
  b.port2.on('message', ({ p }) => { log('H got', p === a.port2, p instanceof MessagePort); p.on('message', (m) => { log('H', m); if (m === 'four') { p.close(); b.port2.close(); } }); a.port1.postMessage('four'); });
  a.port1.on('close', () => log('H a1 close')); b.port1.on('close', () => log('H b1 close'));
}, 30);
later(() => { // event form
  const { port1, port2 } = new MessageChannel(); const c = new MessageChannel();
  port2.onmessage = (e) => { log('I', e.constructor === MessageEvent, e.data, e.ports.length, e.ports[0] === e.data?.p, e.type, e.origin, e.lastEventId, e.source, e.target === port2, e.currentTarget === port2, Object.isFrozen(e.ports)); if (e.data === 'end') port2.close(); };
  port2.addEventListener('message', (e) => log('I2', e.data, e.isTrusted, e.cancelable, e.bubbles)); port2.on('message', (d) => log('I3', d)); port2.once('message', (d) => log('I4', d));
  port1.postMessage({ p: c.port1, b: 1 }, [c.port1]); port1.postMessage(undefined); port1.postMessage('end');
}, 50);
later(() => { // close while messages wait
  const { port1, port2 } = new MessageChannel(); port2.on('message', (m) => { log('J', m); if (m === 1) { port2.close(() => log('J cb')); log(port2.postMessage('x')); } }); for (const i of [1, 2, 3]) port1.postMessage(i); port2.on('close', (e) => log('J close', e)); port2.addEventListener('close', (e) => log('J close 2', e.type, e.constructor.name));
}, 70);
later(() => { // off and on again
  const { port1, port2 } = new MessageChannel(); const f = (m) => { log('K f', m); port2.off('message', f); log(port2.hasRef(), port2.listenerCount('message')); setTimeout(() => { port2.on('message', (m) => { log('K g', m); if (m === 3) port2.close(); }); }, 5); }; port2.on('message', f); for (const i of [1, 2, 3]) port1.postMessage(i);
}, 90);
later(() => { // unref: does not keep alive
  const { port1, port2 } = new MessageChannel(); port2.on('message', (m) => log('L', m)); port2.unref(); port1.postMessage('L seen because a timer runs'); log(port2.hasRef(), port2.eventNames(), port2.listenerCount('message'), port2.listenerCount('newListener'));
}, 110);
later(() => { // the last: sibling close with nobody ref'd
  const { port1, port2 } = new MessageChannel(); port2.on('close', () => log('M p2 close')); port1.on('close', () => log('M p1 close')); port1.close(); 
}, 130);
KIT_END_OF_FILE
cat > kit/p4.js <<'KIT_END_OF_FILE'
const wt = require('node:worker_threads'); const log = console.log; const { BroadcastChannel, markAsUntransferable, isMarkedAsUntransferable, markAsUncloneable, setEnvironmentData, getEnvironmentData, Worker } = wt;
const t = (f) => { try { log('ok', f()); } catch (e) { log(e.name, e.code, e.message, String(e), e instanceof DOMException); } };
const a = new BroadcastChannel('x'), b = new BroadcastChannel('x'), c = new BroadcastChannel('y'), d = new BroadcastChannel(5);
log(a, d.name, typeof d.name); t(() => { a.name = 4; return a.name; }); t(() => new BroadcastChannel(Symbol('s'))); t(() => new BroadcastChannel(undefined).name); t(() => new BroadcastChannel({ toString() { return 'Q'; } }).name);
t(() => a.postMessage()); t(() => a.postMessage(() => {})); t(() => a.postMessage(1)); t(() => c.postMessage(1)); t(() => BroadcastChannel.prototype.name); t(() => a.postMessage.call({}, 1)); t(() => a.close.call({})); t(() => a.ref() === a); t(() => a.unref() === a); t(() => a.ref.call({}));
for (const [n, x] of [['a', a], ['b', b], ['c', c]]) { x.onmessage = (e) => log(n, 'got', e.data, e.constructor.name, e.target === x, e.ports); x.onmessageerror = (e) => log(n, 'err', e.data); }
a.postMessage({ from: 'a' }); b.postMessage('from b'); c.postMessage('from c'); a.postMessage(new Error('boom').message);
t(() => wt.receiveMessageOnPort(b)); log(Object.keys(a), Object.getOwnPropertySymbols(a));
setTimeout(() => { a.close(); t(() => a.postMessage(1)); t(() => a.close()); t(() => a.name); log(a); t(() => a.ref() === a); b.close(); c.close(); d.close(); }, 10);
// marks
{ const { port1, port2 } = new MessageChannel(); const ab = new ArrayBuffer(4); t(() => markAsUntransferable(ab)); t(() => isMarkedAsUntransferable(ab)); t(() => port1.postMessage(ab, [ab])); t(() => structuredClone(ab, { transfer: [ab] })); t(() => structuredClone(ab).byteLength); t(() => ab.transfer()); t(() => ab.byteLength);
 t(() => isMarkedAsUntransferable(null)); t(() => isMarkedAsUntransferable(undefined)); t(() => isMarkedAsUntransferable(5)); t(() => isMarkedAsUntransferable(new ArrayBuffer(4))); t(() => markAsUntransferable(5)); t(() => markAsUntransferable());
 const q = new MessageChannel(); markAsUntransferable(q.port1); t(() => port1.postMessage(1, [q.port1])); t(() => port1.postMessage(q.port1)); t(() => port1.postMessage(q.port1, [q.port1])); 
 const o = { a: 1 }; markAsUncloneable(o); t(() => structuredClone(o)); t(() => structuredClone([o])); t(() => structuredClone(Object.create(o))); t(() => structuredClone(1, { transfer: [o] })); t(() => port1.postMessage(o));
 const arr = [1]; markAsUncloneable(arr); t(() => structuredClone(arr)); const m = new Map(); markAsUncloneable(m); t(() => structuredClone(m)); const f = () => {}; t(() => markAsUncloneable(f)); t(() => structuredClone(f)); const er = new Error('e'); markAsUncloneable(er); t(() => structuredClone(er).message); const de = new DOMException('q', 'AbortError'); markAsUncloneable(de); t(() => structuredClone(de).message); const dd = new Date(0); markAsUncloneable(dd); t(() => structuredClone(dd)); t(() => structuredClone(1, { transfer: [arr] })); t(() => structuredClone(1, { transfer: [er] })); 
 t(() => markAsUncloneable(5)); const fb = new ArrayBuffer(4); markAsUncloneable(fb); t(() => structuredClone(fb)); t(() => structuredClone(fb, { transfer: [fb] })); const mp = q.port2; markAsUncloneable(mp); t(() => structuredClone(mp, { transfer: [mp] }) instanceof MessagePort); class P { x = 1; } const p = new P(); markAsUncloneable(p); t(() => structuredClone(p)); t(() => structuredClone(new MessageEvent('x'))); t(() => structuredClone(new Event('x'))); t(() => structuredClone(new EventTarget()));
 t(() => structuredClone(new URL('http://a/'))); t(() => structuredClone(1, { transfer: [new URL('http://a/')] }));  t(() => structuredClone(1, { transfer: [de] })); t(() => structuredClone(new MessageChannel())); t(() => structuredClone(a)); t(() => structuredClone(new AbortController().signal)); t(() => structuredClone(1, { transfer: [new AbortController().signal] })); t(() => structuredClone(1, { transfer: [5] }));
 const ch = new MessageChannel(); t(() => structuredClone({ p: ch.port1 }, { transfer: [ch.port1] }).p instanceof MessagePort); t(() => structuredClone(ch.port2)); const r = structuredClone(ch.port2, { transfer: [ch.port2] }); t(() => r.postMessage(7)); 
}
t(() => setEnvironmentData('k', { a: 1 })); t(() => getEnvironmentData('k')); t(() => setEnvironmentData('k')); t(() => getEnvironmentData('k')); t(() => getEnvironmentData());
t(() => new Worker()); t(() => Worker('x')); t(() => new Worker('x')); t(() => new Worker('./nofile', { eval: 1 })); log(wt.isMainThread, wt.threadId, wt.parentPort, wt.workerData, wt.resourceLimits, wt.SHARE_ENV, wt.SHARE_ENV === Symbol.for('nodejs.worker_threads.SHARE_ENV'));
t(() => wt.moveMessagePortToContext()); t(() => wt.moveMessagePortToContext(new MessageChannel().port1)); t(() => wt.moveMessagePortToContext(new MessageChannel().port1, {})); 
wt.postMessageToThread(0, 1).catch((e) => log(e.name, e.code, e.message)); wt.postMessageToThread(1, 1).catch((e) => log(e.name, e.code, e.message)); wt.postMessageToThread('x', 1).catch((e) => log(e.name, e.code, e.message));
KIT_END_OF_FILE
cat > kit/p5.js <<'KIT_END_OF_FILE'
// closes: order, closes in a close, close with a signal that waits
const log = console.log; const later = (f, ms) => setTimeout(f, ms); const chan = () => new MessageChannel();
{ const a = chan(), b = chan(); for (const [n, p] of Object.entries({ a1: a.port1, a2: a.port2, b1: b.port1, b2: b.port2 })) p.on('close', () => log('N close', n)); a.port1.close(); b.port1.close(); setImmediate(() => log('N imm')); setTimeout(() => log('N timer'), 0); setTimeout(() => log('N timer 30'), 30); }
later(() => { const a = chan(), b = chan(); a.port1.on('close', () => { log('O a1'); b.port1.close(); setImmediate(() => log('O imm')); setTimeout(() => log('O timer'), 0); }); b.port1.on('close', () => log('O b1')); a.port1.close(); }, 50);
later(() => { const a = chan(), b = chan(); a.port2.on('close', () => log('P a2')); b.port2.on('close', () => log('P b2')); a.port1.postMessage(1); a.port2.on('message', (m) => log('P a2 msg', m)); a.port2.close(); b.port2.close(); }, 90);
later(() => { const a = chan(), b = chan(); a.port2.on('close', () => log('Q a2')); b.port2.on('close', () => log('Q b2')); a.port1.postMessage(1); a.port2.on('message', (m) => log('Q a2 msg', m)); b.port2.close(); a.port2.close();  }, 130);
later(() => { // 3 messages, close in the first, the sender posts in between
  const a = chan(); a.port2.on('message', (m) => { log('R', m); if (m === 1) { a.port2.close(); a.port1.postMessage(4); } }); a.port2.on('close', () => log('R a2 close')); a.port1.on('close', () => log('R a1 close')); for (const i of [1, 2, 3]) a.port1.postMessage(i); }, 170);
later(() => { // many ports with one message each, posted in reverse
  const c = Array.from({ length: 5 }, chan); c.forEach((x, i) => x.port2.on('message', (m) => { log('S', i, m); if (m === 0 && i === 1) { c[3].port1.postMessage('late 3'); c[0].port1.postMessage('late 0'); } if (m !== 0) x.port2.close(); else setTimeout(() => x.port2.close(), 5); })); for (let i = 4; i >= 0; i--) c[i].port1.postMessage(0); setImmediate(() => log('S imm')); }, 210);
later(() => { // 2500 messages at once: does an immediate come in between
  const a = chan(); let n = 0, seen = []; a.port2.on('message', (m) => { n++; if (m === 'last') { log('T', n, seen); a.port2.close(); } else if (m === 5) { for (let i = 0; i < 2500; i++) a.port1.postMessage('x'); a.port1.postMessage('last'); } }); setImmediate(function f() { seen.push(n); if (n < 2600) setImmediate(f); }); for (let i = 0; i < 100; i++) a.port1.postMessage(i); }, 250);
later(() => { // each message posts one more: the limit of 1000
  const a = chan(); let n = 0, seen = []; a.port2.on('message', (m) => { n++; if (n < 3500) a.port1.postMessage(1); else { log('U', n, seen); a.port2.close(); } }); a.port1.postMessage(0); setImmediate(function f() { seen.push(n); if (n < 3500) setImmediate(f); }); }, 300);
later(() => { // fs results against messages
  const fs = require('fs'); const a = chan(); a.port2.on('message', (m) => { log('V msg', m); }); fs.stat('.', () => log('V stat')); a.port1.postMessage(1); setImmediate(() => log('V imm')); setTimeout(() => a.port2.close(), 20); }, 400);
KIT_END_OF_FILE
X=; [ "$RUNNER_OS" = Windows ] && X=.exe; type timeout > /dev/null 2>&1 || timeout() { shift; "$@"; }
node -v; E=$PWD/target/release/ep9$X
C="cargo --config .github/ci-debug-fast.toml"
$C build --locked -p ep9_rt --bins > out/build.txt 2>&1; echo "rc build $?"; grep -aE "^(error|warning)" -A9 out/build.txt | head -80
R=$PWD/target/debug/ep9rt$X; K=$PWD/kit; O=$PWD/out
for p in p1 p2 p3 p4 p5; do node $K/$p.js > $O/n.txt 2> /dev/null; timeout 60 "$R" $K/$p.js > $O/o.txt 2> $O/e.txt; rc=$?; cmp -s $O/n.txt $O/o.txt && echo "probe ok $p" || { echo "probe BAD rc $rc $p"; diff -a $O/o.txt $O/n.txt | head -30 | cut -c1-200; head -c 400 $O/e.txt; }; done
cd crates/ep9_rt
for f in tests/e2e/threads/*.*js tests/e2e/clone/*.js; do timeout 60 "$R" $f > $O/o.txt 2> $O/e.txt; rc=$?; cmp -s $O/o.txt ${f%.*}.out && r=ok || { r=BAD; diff -a $O/o.txt ${f%.*}.out | head -30 | cut -c1-300; head -c 600 $O/e.txt; }
 node --require ./tests/node_driver.cjs $f > $O/n.txt 2>/dev/null; cmp -s $O/n.txt ${f%.*}.out || r="$r NODE-DIFFERS"; echo "$r rc $rc $f $( [ "$RUNNER_OS" = Linux ] && timeout 100 "$R" --gc-stress --gc-stats $f 2>&1 > /dev/null | grep -i collect | head -2 | tr '\n' ' ' | cut -c1-160)"; done
cd ../..; $C test --locked -p ep9_rt --test modules > out/modules.txt 2>&1; echo "rc modules $?"; grep -aE "^test result|FAILED|panicked|left:|right:|^error" -A2 out/modules.txt | head -60
$C test --locked -p ep9_rt --lib > out/unit.txt 2>&1; echo "rc unit $?"; grep -aE "^test result|FAILED|panicked|left:|right:|^error" -A2 out/unit.txt | head -60
