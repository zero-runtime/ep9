// stress-every: 6
// The program ends after its last timer: what that one sends to a port with no reference does not come.
const log = console.log;
const { port1, port2 } = new MessageChannel();
port2.on('message', (m) => log('message', m));
port2.unref();
const a = new BroadcastChannel('x'), b = new BroadcastChannel('x');
b.onmessage = (e) => log('broadcast', e.data);
a.unref();
b.unref();
const send = (m) => { log('sends', m); port1.postMessage(m); a.postMessage(m); };
// In time for a POLL: an immediate and a timer behind it. (50 ms: the POLL comes first, also when a
// collection runs at each step.)
setTimeout(() => { send('from a timer'); setTimeout(() => { log('timer'); setImmediate(() => { send('from an immediate'); setTimeout(() => send('from the last timer'), 50); }); }, 5); }, 5);
let round = 0;
process.on('beforeExit', () => {
  log('beforeExit', ++round);
  if (round === 1) setTimeout(() => { send('from a timer of beforeExit'); }, 50);
  if (round === 2) setTimeout(() => { port1.close(); log('closes'); }, 50);
});
port2.on('close', () => log('close'));
process.on('exit', () => log('exit'));
