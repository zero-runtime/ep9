// stress-every: 5
// The named imports of node:worker_threads that Rolldown uses, and the module with no prefix.
import wt, { isMainThread, MessageChannel, receiveMessageOnPort, Worker, parentPort } from 'node:worker_threads';
import * as all from 'worker_threads';
console.log(isMainThread, parentPort, typeof Worker, wt.MessageChannel === MessageChannel, all.default === wt);
console.log(Object.keys(all).sort().join());
const { port1, port2 } = new MessageChannel();
port1.postMessage({ from: 'port1' });
console.log(receiveMessageOnPort(port2), receiveMessageOnPort(port2));
const got = await new Promise((resolve) => { port1.on('message', resolve); port1.unref(); port2.postMessage('one'); setTimeout(() => {}, 1); });
console.log(got);
