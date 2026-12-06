// node-flag: --expose-internals
// Ported from node v26.14.0 test/parallel/test-eventtarget-brandcheck.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';

require('./lib/common');
const assert = require('./lib/assert');

const {
  Event,
  CustomEvent,
  EventTarget,
  NodeEventTarget,
} = require('./lib/internals');

[
  'target',
  'currentTarget',
  'srcElement',
  'type',
  'cancelable',
  'defaultPrevented',
  'timeStamp',
  'returnValue',
  'bubbles',
  'composed',
  'eventPhase',
].forEach((i) => {
  assert.throws(() => Reflect.get(Event.prototype, i, {}), {
    code: 'ERR_INVALID_THIS',
  });
});

[
  'stopImmediatePropagation',
  'preventDefault',
  'composedPath',
  'cancelBubble',
  'stopPropagation',
].forEach((i) => {
  assert.throws(() => Reflect.apply(Event.prototype[i], [], {}), {
    code: 'ERR_INVALID_THIS',
  });
});

[
  'target',
  'currentTarget',
  'srcElement',
  'type',
  'cancelable',
  'defaultPrevented',
  'timeStamp',
  'returnValue',
  'bubbles',
  'composed',
  'eventPhase',
  'detail',
].forEach((i) => {
  assert.throws(() => Reflect.get(CustomEvent.prototype, i, {}), {
    code: 'ERR_INVALID_THIS',
  });
});

[
  'stopImmediatePropagation',
  'preventDefault',
  'composedPath',
  'cancelBubble',
  'stopPropagation',
].forEach((i) => {
  assert.throws(() => Reflect.apply(CustomEvent.prototype[i], [], {}), {
    code: 'ERR_INVALID_THIS',
  });
});

['addEventListener', 'removeEventListener', 'dispatchEvent'].forEach((i) => {
  assert.throws(() => Reflect.apply(EventTarget.prototype[i], [], {}), {
    code: 'ERR_INVALID_THIS',
  });
});

[
  'setMaxListeners',
  'getMaxListeners',
  'eventNames',
  'listenerCount',
  'off',
  'removeListener',
  'on',
  'addListener',
  'once',
  'emit',
  'removeAllListeners',
].forEach((i) => {
  assert.throws(() => Reflect.apply(NodeEventTarget.prototype[i], [], {}), {
    code: 'ERR_INVALID_THIS',
  });
});
