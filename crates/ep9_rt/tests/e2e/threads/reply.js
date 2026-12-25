// stress-every: 5
// A port that is made or comes in a listener stands before the older ports that the pass has not reached.
const log = console.log;
const channel = (name, f = () => {}) => { const c = new MessageChannel(); c.port2.on('message', (m) => { log(name, typeof m === 'number' ? m : 'request'); f(m); }); return c; };
let replies = [];
const server = channel('server', ({ reply }) => { reply.on('message', (m) => { log('reply', m); reply.close(); }); });
const other = channel('other');
const ask = () => { const c = new MessageChannel(); replies.push(c.port1); server.port1.postMessage({ reply: c.port2 }, [c.port2]); };
// Two POLLs later no port has a mark that is left from its start.
const later = (f) => setImmediate(() => setImmediate(() => setImmediate(f)));
ask();
ask();
later(() => {
  // (the order of the sends is the order of the ports: the same in both forms of libuv)
  const now = replies.splice(0);
  ask();
  for (const r of now) r.postMessage(1);
  other.port1.postMessage(1);
  later(() => {
    for (const r of replies) r.postMessage(2);
    other.port1.postMessage(2);
    later(() => { server.port1.close(); other.port1.close(); });
  });
});
