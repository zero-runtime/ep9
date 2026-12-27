// Ported for ep9 from Node.js lib/worker_threads.js (the exports) and
// lib/internal/worker/messaging.js (postMessageToThread in a process with one thread), read from the
// sources of node v24.22.1 (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials and no internal modules; postMessageToThread while there is another
// thread, moveMessagePortToContext and the functions of `locks` throw an error that names them; the
// file is one function expression. `new Worker` is lib/worker.js.
//
// The completion value is a function (io, n) -> the module.exports of node:worker_threads.
// node/worker_threads.rs calls it at the first load of the module. io is the record of
// lib/worker_io.js; n holds load(id), errors(), self() (what the parent of a worker gave it, else
// undefined), markAsUntransferable(v), markAsUncloneable(v) and isMarkedAsUntransferable(v).
(function (io, n) {
  'use strict';

  const errors = n.errors();
  const {
    codedTypeError,
    makeNodeErrorWithCode,
    validateNumber,
  } = errors;
  const {
    MessagePort,
    MessageChannel,
    BroadcastChannel,
    receiveMessageOnPort,
  } = io;

  const ERR_METHOD_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (name) => `The ${name} method is not implemented`);
  const ERR_CLOSED_MESSAGE_PORT = makeNodeErrorWithCode(Error, 'ERR_CLOSED_MESSAGE_PORT',
    () => 'Cannot send data on closed MessagePort');
  const ERR_WORKER_MESSAGING_FAILED = makeNodeErrorWithCode(Error, 'ERR_WORKER_MESSAGING_FAILED',
    () => 'Cannot find the destination thread or listener');
  const ERR_WORKER_MESSAGING_SAME_THREAD = makeNodeErrorWithCode(Error, 'ERR_WORKER_MESSAGING_SAME_THREAD',
    () => 'Cannot sent a message to the same thread');
  const SHARE_ENV = Symbol.for('nodejs.worker_threads.SHARE_ENV');
  const {
    Worker,
    makeResourceLimits,
    setEnvironmentData,
    getEnvironmentData,
    assignEnvironmentData,
    hasWorkers,
  } = n.load('ep9:worker');
  // What the parent gave this thread; undefined in the main thread.
  const self = n.self();
  const threadId = self === undefined ? 0 : self.threadId;
  assignEnvironmentData(self?.environmentData);

  // node's steps for a process with no other thread: nobody has the id `threadId`.
  async function postMessageToThread(id, value, transferList, timeout) {
    if (typeof transferList === 'number' && typeof timeout === 'undefined') {
      timeout = transferList;
      transferList = [];
    }

    if (typeof timeout !== 'undefined') {
      validateNumber(timeout, 'timeout', 0);
    }

    if (id === threadId) {
      throw new ERR_WORKER_MESSAGING_SAME_THREAD();
    }
    if (self !== undefined || hasWorkers()) {
      throw new ERR_METHOD_NOT_IMPLEMENTED('postMessageToThread()');
    }

    await undefined;
    throw new ERR_WORKER_MESSAGING_FAILED();
  }

  // The checks of MessagePort::MoveToContext (src/node_messaging.cc); the move is not built.
  function moveMessagePortToContext() {
    const { 0: port, 1: contextifiedSandbox } = arguments;
    const open = io.isOpen(port);
    // (C++ makes this error in node: no code in its head)
    if (open === undefined) throw codedTypeError('The "port" argument must be a MessagePort instance', 'ERR_INVALID_ARG_TYPE');
    if (!open) throw new ERR_CLOSED_MESSAGE_PORT();
    if (contextifiedSandbox === null || typeof contextifiedSandbox !== 'object' ||
        !n.load('node:vm').isContext(contextifiedSandbox)) {
      throw codedTypeError('Invalid context argument', 'ERR_INVALID_ARG_TYPE');
    }
    throw new ERR_METHOD_NOT_IMPLEMENTED('moveMessagePortToContext()');
  }

  class LockManager {
    async request(name, options, callback = undefined) {
      throw new ERR_METHOD_NOT_IMPLEMENTED('locks.request()');
    }

    async query() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('locks.query()');
    }
  }

  return {
    isInternalThread: false,
    isMainThread: self === undefined,
    MessagePort,
    MessageChannel,
    markAsUncloneable: n.markAsUncloneable,
    markAsUntransferable: n.markAsUntransferable,
    isMarkedAsUntransferable: n.isMarkedAsUntransferable,
    moveMessagePortToContext,
    receiveMessageOnPort,
    resourceLimits: self === undefined ? {} : makeResourceLimits(self.limits),
    postMessageToThread,
    threadId,
    threadName: self === undefined ? '' : self.threadName,
    SHARE_ENV,
    Worker,
    parentPort: self === undefined ? null : self.publicPort,
    workerData: self === undefined ? null : self.workerData,
    BroadcastChannel,
    setEnvironmentData,
    getEnvironmentData,
    locks: new LockManager(),
  };
})
