// stress-every: 6
// What keeps the process alive: a port with a listener, not one after unref(); 'beforeExit' and 'exit'.
const log = console.log;
const { port1, port2 } = new MessageChannel();
let round = 0;
process.on('beforeExit', () => {
  log('beforeExit', ++round, port1.hasRef(), port2.hasRef());
  if (round === 1) {
    port2.on('message', (m) => { log('message', m); if (m === 'b') port2.unref(); });
    port1.postMessage('a');
    port1.postMessage('b');
  }
  // The immediate keeps the loop alive for one iteration.
  if (round === 2) { port1.postMessage('c'); setImmediate(() => log('immediate')); }
  if (round === 3) { port2.ref(); setTimeout(() => { port2.unref(); log('timer'); }, 5); }
  if (round === 4) port1.close();
  if (round === 5) port1.postMessage('closed');
});
port1.on('close', () => log('port1 close'));
port2.on('close', () => log('port2 close'));
process.on('exit', (code) => log('exit', code));
new MessageChannel().port1.on('close', () => log('never'));
new BroadcastChannel('quiet').unref();
