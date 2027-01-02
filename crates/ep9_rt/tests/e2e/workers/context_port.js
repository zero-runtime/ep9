// node: 24.22.1
// stress-every: 10
// moveMessagePortToContext: the port and its messages are of the other context.
const { MessageChannel, moveMessagePortToContext, receiveMessageOnPort } = require('worker_threads');
const vm = require('vm');
const show = (f) => {
  try {
    console.log(f());
  } catch (e) {
    console.log(e?.name, e?.code, e?.message);
  }
};
const context = vm.createContext({ console, got: [] });
const { port1, port2 } = new MessageChannel();
const moved = moveMessagePortToContext(port2, context);
context.port = moved;
console.log(moved === port2, moved instanceof Object, vm.runInContext('port instanceof Object', context));
console.log(
  ['postMessage', 'start', 'close', 'drain', 'ref', 'unref', 'hasRef', 'on', 'addEventListener'].filter((k) =>
    k in moved
  ).join(),
  moved.constructor.name,
);
show(() => vm.runInContext('port.postMessage(() => 1)', context));
console.log(
  vm.runInContext(
    'try { port.postMessage(Symbol("q")) } catch (e) { [e instanceof Error, e.name, e.code, e.message].join() }',
    context,
  ),
);
show(() => moveMessagePortToContext(port1, {}));
show(() => moveMessagePortToContext({}, context));
port1.postMessage([1]);
console.log(receiveMessageOnPort(moved).message instanceof Array, vm.runInContext('Array', context).name);
vm.runInContext(
  `port.onmessage = (e) => {
  got.push([e.data instanceof Object, JSON.stringify(e.data), e.ports.length, e.target === port, e.type].join());
  if (e.data === 'end') { port.postMessage(got); port.close(); }
};
port.start();`,
  context,
);
const other = new MessageChannel();
port1.postMessage({ a: new Map([[1, 2]]) });
port1.postMessage({ p: other.port1 }, [other.port1]);
port1.postMessage('end');
port1.on('message', (m) => {
  console.log(m, m instanceof Array);
  other.port2.close();
});
port1.on('close', () => console.log('closed'));
