// node:events: EventEmitter (embedded JS, lane L5 stage 3).
const EventEmitter = require('events');
const { once, EventEmitter: EE2, errorMonitor } = require('node:events');
print(EE2 === EventEmitter, typeof once, typeof errorMonitor, EventEmitter.defaultMaxListeners);
const e = new EventEmitter();
e.on('newListener', (name) => print('newListener', String(name)));
const f = (a, b) => print('f', a, b);
e.on('x', f);
e.prependListener('x', () => print('first'));
e.once('x', () => print('once'));
print('count', e.listenerCount('x'), e.eventNames().map(String).join(','));
print('emit', e.emit('x', 1, 2));
print('count', e.listenerCount('x'));
e.off('x', f);
print('emit', e.emit('x', 3, 4), e.emit('nobody'));
e.removeAllListeners('x');
print('count', e.listenerCount('x'), e.listeners('x').length);
try {
  e.emit('error', new Error('bad'));
} catch (err) {
  print('error thrown', err.message);
}
try {
  e.emit('error', 'text');
} catch (err) {
  print(err.code, err.message);
}
try {
  e.on('y', 5);
} catch (err) {
  print(err.name, err.code);
}
class Mine extends EventEmitter {
  constructor() {
    super();
    this.n = 0;
  }
}
const m = new Mine();
m.on('inc', function () {
  this.n += 1;
});
m.emit('inc');
m.emit('inc');
print('class', m.n, m instanceof EventEmitter, m.getMaxListeners());
once(m, 'ready').then((args) => print('once resolved', args.join(',')));
m.emit('ready', 'a', 'b');
