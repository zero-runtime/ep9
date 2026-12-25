// Ported for ep9 from Node.js lib/worker_threads.js (the exports), lib/internal/worker.js (the
// environment data, the argument checks of `new Worker`) and lib/internal/worker/messaging.js
// (postMessageToThread in a process with one thread), read from the sources of node v24.22.1 (the
// e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials and no internal modules; ep9 has no worker threads yet, so
// `new Worker` throws after node's checks of its arguments; moveMessagePortToContext and the
// functions of `locks` throw an error that names them; the file is one function expression.
//
// The completion value is a function (io, n) -> the module.exports of node:worker_threads.
// node/worker_threads.rs calls it at the first load of the module. io is the record of
// lib/worker_io.js; n holds load(id), errors(), process(), markAsUntransferable(v),
// markAsUncloneable(v) and isMarkedAsUntransferable(v).
(function (io, n) {
  'use strict';

  const errors = n.errors();
  const {
    codes: {
      ERR_INVALID_ARG_TYPE,
      ERR_INVALID_ARG_VALUE,
    },
    kEmptyObject,
    makeNodeErrorWithCode,
    validateNumber,
    validateString,
  } = errors;
  const EventEmitter = n.load('node:events');
  const {
    MessagePort,
    MessageChannel,
    BroadcastChannel,
    receiveMessageOnPort,
  } = io;

  const ERR_METHOD_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (name) => `The ${name} method is not implemented`);
  const INVALID_ARG = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_ARG_TYPE', (text) => text);
  const ERR_CLOSED_MESSAGE_PORT = makeNodeErrorWithCode(Error, 'ERR_CLOSED_MESSAGE_PORT',
    () => 'Cannot send data on closed MessagePort');
  const ERR_WORKER_MESSAGING_FAILED = makeNodeErrorWithCode(Error, 'ERR_WORKER_MESSAGING_FAILED',
    () => 'Cannot find the destination thread or listener');
  const ERR_WORKER_MESSAGING_SAME_THREAD = makeNodeErrorWithCode(Error, 'ERR_WORKER_MESSAGING_SAME_THREAD',
    () => 'Cannot sent a message to the same thread');
  const ERR_WORKER_PATH = makeNodeErrorWithCode(TypeError, 'ERR_WORKER_PATH', (filename) =>
    'The worker script or module filename must be an absolute path or a ' +
    'relative path starting with \'./\' or \'../\'.' +
    (filename.startsWith('file://') ? ' Wrap file:// URLs with `new URL`.' : '') +
    (filename.startsWith('data:text/javascript') ? ' Wrap data: URLs with `new URL`.' : '') +
    ` Received "${filename}"`);

  const SHARE_ENV = Symbol.for('nodejs.worker_threads.SHARE_ENV');
  // The main thread.
  const threadId = 0;

  const environmentData = new Map();

  function setEnvironmentData(key, value) {
    if (value === undefined)
      environmentData.delete(key);
    else
      environmentData.set(key, value);
  }

  function getEnvironmentData(key) {
    return environmentData.get(key);
  }

  // lib/internal/url.js isURL.
  function isURL(self) {
    return Boolean(self?.href && self.protocol && self.auth === undefined && self.path === undefined);
  }

  function validateArray(value, name) {
    if (!Array.isArray(value)) throw new ERR_INVALID_ARG_TYPE(name, 'Array', value);
  }

  // The class Worker. The real one of a later piece takes the place of this function.
  function makeWorker() {
    return class Worker extends EventEmitter {
      constructor(filename, options = kEmptyObject) {
        super();
        if (options.execArgv)
          validateArray(options.execArgv, 'options.execArgv');
        if (options.argv)
          validateArray(options.argv, 'options.argv');

        if (options.eval) {
          if (typeof filename !== 'string') {
            throw new ERR_INVALID_ARG_VALUE(
              'options.eval',
              options.eval,
              'must be false when \'filename\' is not a string',
            );
          }
        } else if (isURL(filename)) {
          if (filename.protocol !== 'data:') n.load('node:url').fileURLToPath(filename);
        } else if (typeof filename !== 'string') {
          throw new ERR_INVALID_ARG_TYPE('filename', ['string', 'URL'], filename);
        } else if (!n.load('node:path').isAbsolute(filename) && !/^\.\.?[\\/]/.test(filename)) {
          throw new ERR_WORKER_PATH(filename);
        }

        if (options.env != null && typeof options.env !== 'object' && options.env !== SHARE_ENV) {
          throw new ERR_INVALID_ARG_TYPE(
            'options.env',
            ['object', 'undefined', 'null', 'worker_threads.SHARE_ENV'],
            options.env);
        }
        if (options.name)
          validateString(options.name, 'options.name');

        const err = new Error('ep9 has no worker threads yet: `new Worker()` of node:worker_threads is not built');
        err.code = 'ERR_METHOD_NOT_IMPLEMENTED';
        throw err;
      }
    };
  }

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

    await undefined;
    throw new ERR_WORKER_MESSAGING_FAILED();
  }

  // The checks of MessagePort::MoveToContext (src/node_messaging.cc); the move is not built.
  function moveMessagePortToContext() {
    const { 0: port, 1: contextifiedSandbox } = arguments;
    const open = io.isOpen(port);
    if (open === undefined) throw new INVALID_ARG('The "port" argument must be a MessagePort instance');
    if (!open) throw new ERR_CLOSED_MESSAGE_PORT();
    if (contextifiedSandbox === null || typeof contextifiedSandbox !== 'object' ||
        !n.load('node:vm').isContext(contextifiedSandbox)) {
      throw new INVALID_ARG('Invalid context argument');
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
    isMainThread: true,
    MessagePort,
    MessageChannel,
    markAsUncloneable: n.markAsUncloneable,
    markAsUntransferable: n.markAsUntransferable,
    isMarkedAsUntransferable: n.isMarkedAsUntransferable,
    moveMessagePortToContext,
    receiveMessageOnPort,
    resourceLimits: {},
    postMessageToThread,
    threadId,
    threadName: '',
    SHARE_ENV,
    Worker: makeWorker(),
    parentPort: null,
    workerData: null,
    BroadcastChannel,
    setEnvironmentData,
    getEnvironmentData,
    locks: new LockManager(),
  };
})
