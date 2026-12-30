// The stack of an error of node names the function of the library that the program called, with its module, for the
// classes of events, of abort signals and of the message ports. (Positions and inner helpers differ, so only the
// lines of functions that a program can call are shown, without the position.)
'use strict';
const { receiveMessageOnPort } = require('worker_threads');
const CALLED = /^    at (?:new |get |set )?(?:EventTarget|NodeEventTarget|Event|CustomEvent|AbortController|AbortSignal|MessagePort|BroadcastChannel|receiveMessageOnPort)[ .].*\(node:/;
const show = (label, f) => {
  let error = new Error('nothing was thrown');
  try { error = f() ?? error; } catch (e) { error = e; }
  const lines = error.stack.split('\n').filter((l) => CALLED.test(l) && !/validate|abortSignal|runAbort/.test(l));
  print(label, lines.map((l) => l.trim().replace(/:\d+:\d+\)$/, ')').replace(/\(node:([^)]*)\)/, '($1)')).join(' | '));
};
const t = new EventTarget(), c = new AbortController(), bc = new BroadcastChannel('lines');
const boom = () => { throw new Error('boom'); };
const event = Object.create(Event.prototype);
show('add', () => t.addEventListener('x'));
show('add', () => t.addEventListener('x', 5));
show('add', () => t.addEventListener('x', boom, { get once() { boom(); } }));
show('remove', () => t.removeEventListener('x'));
show('dispatch', () => t.dispatchEvent({}));
show('receiver', () => t.addEventListener.call({}, 'x', boom));
show('new Event', () => new Event());
show('new Event', () => new Event('x', { get bubbles() { boom(); } }));
show('new CustomEvent', () => new CustomEvent());
show('type', () => event.type);
show('preventDefault', () => event.preventDefault());
show('cancelBubble', () => { event.cancelBubble = 1; });
show('new AbortSignal', () => new AbortSignal());
show('timeout', () => AbortSignal.timeout('x'));
show('any', () => AbortSignal.any(5));
show('aborted', () => AbortSignal.prototype.aborted);
show('throwIfAborted', () => ({ __proto__: AbortSignal.prototype }).throwIfAborted());
show('close', () => MessagePort.prototype.close());
show('hasRef', () => MessagePort.prototype.hasRef());
show('receive', () => receiveMessageOnPort());
show('new BroadcastChannel', () => new BroadcastChannel());
show('postMessage', () => bc.postMessage());
bc.close();
show('closed', () => bc.postMessage(1));
let inside;
t.addEventListener('stack', () => { inside = new Error('inside'); });
t.dispatchEvent(new Event('stack'));
show('in a listener', () => inside);
c.signal.addEventListener('abort', () => { inside = new Error('inside'); });
c.abort();
show('in an abort listener', () => inside);
show('the reason', () => c.signal.reason);
show('the reason', () => AbortSignal.abort().reason);
