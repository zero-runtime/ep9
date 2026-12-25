// stress-every: 97
// One POLL takes max(1000, what waits) messages of a port, then the immediates run.
const log = console.log;
{
  const { port1, port2 } = new MessageChannel();
  let n = 0;
  const seen = [];
  port2.on('message', (m) => {
    n++;
    if (m === 'last') { log('A', n, seen.join()); port2.close(); next(); }
    if (m === 5) { for (let i = 0; i < 1500; i++) port1.postMessage('x'); port1.postMessage('last'); }
  });
  setImmediate(function f() { seen.push(n); if (n < 1601) setImmediate(f); });
  for (let i = 0; i < 100; i++) port1.postMessage(i);
}
function next() {
  // Each message posts one more.
  const { port1, port2 } = new MessageChannel();
  let n = 0;
  const seen = [];
  port2.on('message', () => { n++; if (n < 2200) port1.postMessage(1); else { log('B', n, seen.join()); port2.close(); many(); } });
  port1.postMessage(0);
  setImmediate(function f() { seen.push(n); if (n < 2200) setImmediate(f); });
}
function many() {
  // More than 1000 that wait go in one POLL.
  const { port1, port2 } = new MessageChannel();
  let n = 0;
  const seen = [];
  port2.on('message', (m) => { n++; if (m === 'last') { log('C', n, seen.join()); port2.close(); } });
  for (let i = 0; i < 1300; i++) port1.postMessage(i);
  port1.postMessage('last');
  setImmediate(() => seen.push(n));
}
