// stress-every: 5
// exit: 3
// process.exit() in a listener: no other message.
const { port1, port2 } = new MessageChannel();
port2.on('message', (m) => { console.log(m); process.exit(3); });
port1.postMessage(1);
port1.postMessage(2);
