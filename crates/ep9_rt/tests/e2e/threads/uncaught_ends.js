// stress-every: 5
// exit: 1
// stderr: boom
// A listener that throws with nobody to take it ends the program before the next message.
const { port1, port2 } = new MessageChannel();
port2.on('message', (m) => { console.log(m); if (m === 1) throw new Error('boom'); });
process.on('exit', (code) => console.log('exit', code));
port1.postMessage(1);
port1.postMessage(2);
