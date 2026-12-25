// stress-every: 7
// The event forms of a message: onmessage, addEventListener, on, once; ports, source, data; the class
// MessageEvent with ports; 'messageerror' has no reason here.
const log = console.log;
{
  const { port1, port2 } = new MessageChannel(), c = new MessageChannel();
  port2.onmessage = function(e) {
    log('A', this === port2, e.constructor === MessageEvent, e.type, e.ports.length, e.ports[0] === e.data?.p, JSON.stringify(e.origin), JSON.stringify(e.lastEventId), e.source, e.target === port2, e.currentTarget === port2, Object.isFrozen(e.ports), e.ports === e.ports);
    if (e.data === 'end') { port2.close(); setImmediate(byHand); }
  };
  port2.addEventListener('message', (e) => log('A listener', typeof e.data, e.isTrusted, e.cancelable, e.bubbles, e.timeStamp > 0));
  port2.on('message', (d) => log('A on', typeof d, d?.b));
  port2.once('message', (d) => log('A once', d.b));
  port1.postMessage({ p: c.port1, b: 1 }, [c.port1]);
  port1.postMessage(undefined);
  port1.postMessage(null);
  port1.postMessage('end');
}
function byHand() {
  // emit and dispatchEvent by hand.
  const { port1 } = new MessageChannel();
  port1.on('message', (d) => log('B', d?.type ?? d, d?.data));
  port1.on('other', (d) => log('B other', d));
  port1.addEventListener('message', (e) => log('B event', e.type, e.data, e.ports));
  log(port1.emit('message', 'by hand'), port1.emit('other', 5), port1.emit('nobody', 1));
  port1.dispatchEvent(new MessageEvent('message', { data: 'dispatched' }));
  port1.dispatchEvent(new Event('message'));
  port1.close();
}
{
  const { port1, port2 } = new MessageChannel();
  const e = new MessageEvent('x', { source: port1, ports: [port1, port2], data: 1 });
  log(e.source === port1, e.ports[1] === port2, e.ports.length);
  for (const init of [{ source: {} }, { ports: [{}] }, { ports: [port1, 1] }]) try { new MessageEvent('x', init); } catch (x) { log(x.name, x.message.split('(')[0]); }
  try { structuredClone(e); } catch (x) { log(x.name, x.message); }
  try { port1.postMessage(e); } catch (x) { log(x.name, x.message); }
}
