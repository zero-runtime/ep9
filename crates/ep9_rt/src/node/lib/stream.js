// Ported for ep9 from Node.js lib/internal/streams/{utils,state,legacy,destroy,add-abort-signal,
// end-of-stream,readable,writable,duplex,transform,passthrough}.js, lib/stream.js and
// lib/stream/consumers.js. Read from the sources in the node v24.22.1 binary (the e2e reference
// node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
//
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// ep9 changes: no primordials, no internal modules and no debug log. Only the parts that the
// programs of the M4 gate use are here. In lib/stream_more.js: pipeline, Readable.from and
// stream/promises. Not here: compose, Duplex.from, the iterator helpers (map, filter, ...),
// duplexPair, the web stream adapters (fromWeb, toWeb) and stream/iter; of stream/consumers only text(). An encoding other than null (setEncoding, the
// option `encoding`) loads node:string_decoder: it throws while ep9 has none. The callback of
// finished() has no async resource (ep9 has no async_hooks).
//
// The completion value is a function (n) -> { Stream, text }: the exports of node:stream and
// stream/consumers.
(function (n) {
  'use strict';

  const EE = n.load('node:events');
  const { Buffer } = n.load('node:buffer');
  const process = n.load('node:process');
  const {
    AbortError,
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_OUT_OF_RANGE },
    kEmptyObject,
    makeNodeErrorWithCode,
    validateAbortSignal,
    validateFunction,
    validateInteger,
    validateObject,
  } = n.errors();
  const { isArrayBufferView, isUint8Array } = n.types;
  const { addAbortListener } = EE;
  const kRejection = Symbol.for('nodejs.rejection');
  const FastBuffer = Buffer[Symbol.species];

  const coded = (Base, key, text) =>
    makeNodeErrorWithCode(Base, key, (arg) => (arg === undefined ? text : text.replace('%s', () => String(arg))));
  const ERR_METHOD_NOT_IMPLEMENTED =
    coded(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The %s method is not implemented');
  const ERR_MULTIPLE_CALLBACK = coded(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times');
  const ERR_STREAM_ALREADY_FINISHED =
    coded(Error, 'ERR_STREAM_ALREADY_FINISHED', 'Cannot call %s after a stream was finished');
  const ERR_STREAM_CANNOT_PIPE = coded(Error, 'ERR_STREAM_CANNOT_PIPE', 'Cannot pipe, not readable');
  const ERR_STREAM_DESTROYED =
    coded(Error, 'ERR_STREAM_DESTROYED', 'Cannot call %s after a stream was destroyed');
  const ERR_STREAM_NULL_VALUES =
    coded(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
  const ERR_STREAM_PREMATURE_CLOSE = coded(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close');
  const ERR_STREAM_PUSH_AFTER_EOF = coded(Error, 'ERR_STREAM_PUSH_AFTER_EOF', 'stream.push() after EOF');
  const ERR_STREAM_UNSHIFT_AFTER_END_EVENT =
    coded(Error, 'ERR_STREAM_UNSHIFT_AFTER_END_EVENT', 'stream.unshift() after end event');
  const ERR_STREAM_WRITE_AFTER_END = coded(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end');
  const ERR_UNKNOWN_ENCODING = makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_ENCODING',
    (encoding) => n.load('node:util').format('Unknown encoding: %s', encoding));

  // node:internal/errors aggregateTwoErrors.
  const aggregateTwoErrors = (innerError, outerError) => {
    if (innerError && outerError && innerError !== outerError) {
      if (Array.isArray(outerError.errors)) {
        // If `outerError` is already an `AggregateError`.
        outerError.errors.push(innerError);
        return outerError;
      }
      const err = new AggregateError([outerError, innerError], outerError.message);
      err.code = outerError.code;
      return err;
    }
    return innerError || outerError;
  };

  // node:internal/util once.
  function once(callback) {
    let called = false;
    return function(...args) {
      if (called) return;
      called = true;
      return Reflect.apply(callback, this, args);
    };
  }

  // ---- lib/internal/streams/utils.js ----

  // We need to use Symbol.for to make these globally available
  // for interoperability with readable-stream, i.e. readable-stream
  // and node core needs to be able to read/write private state
  // from each other for proper interoperability.
  const kIsDestroyed = Symbol.for('nodejs.stream.destroyed');
  const kIsErrored = Symbol.for('nodejs.stream.errored');
  const kIsReadable = Symbol.for('nodejs.stream.readable');
  const kIsWritable = Symbol.for('nodejs.stream.writable');
  const kIsDisturbed = Symbol.for('nodejs.stream.disturbed');

  const kOnConstructed = Symbol('kOnConstructed');

  const kIsClosedPromise = Symbol.for('nodejs.webstream.isClosedPromise');
  const kControllerErrorFunction = Symbol.for('nodejs.webstream.controllerErrorFunction');

  const kState = Symbol('kState');
  const kObjectMode = 1 << 0;
  const kErrorEmitted = 1 << 1;
  const kAutoDestroy = 1 << 2;
  const kEmitClose = 1 << 3;
  const kDestroyed = 1 << 4;
  const kClosed = 1 << 5;
  const kCloseEmitted = 1 << 6;
  const kErrored = 1 << 7;
  const kConstructed = 1 << 8;

  function isReadableNodeStream(obj, strict = false) {
    return !!(
      obj &&
      typeof obj.pipe === 'function' &&
      typeof obj.on === 'function' &&
      (
        !strict ||
        (typeof obj.pause === 'function' && typeof obj.resume === 'function')
      ) &&
      (!obj._writableState || obj._readableState?.readable !== false) && // Duplex
      (!obj._writableState || obj._readableState) // Writable has .pipe.
    );
  }

  function isWritableNodeStream(obj) {
    return !!(
      obj &&
      typeof obj.write === 'function' &&
      typeof obj.on === 'function' &&
      (!obj._readableState || obj._writableState?.writable !== false) // Duplex
    );
  }

  function isNodeStream(obj) {
    return (
      obj &&
      (
        obj._readableState ||
        obj._writableState ||
        (typeof obj.write === 'function' && typeof obj.on === 'function') ||
        (typeof obj.pipe === 'function' && typeof obj.on === 'function')
      )
    );
  }

  function isReadableStream(obj) {
    return !!(
      obj &&
      !isNodeStream(obj) &&
      typeof obj.pipeThrough === 'function' &&
      typeof obj.getReader === 'function' &&
      typeof obj.cancel === 'function'
    );
  }

  function isWritableStream(obj) {
    return !!(
      obj &&
      !isNodeStream(obj) &&
      typeof obj.getWriter === 'function' &&
      typeof obj.abort === 'function'
    );
  }

  function isTransformStream(obj) {
    return !!(
      obj &&
      !isNodeStream(obj) &&
      typeof obj.readable === 'object' &&
      typeof obj.writable === 'object'
    );
  }

  function isWebStream(obj) {
    return isReadableStream(obj) || isWritableStream(obj) || isTransformStream(obj);
  }

  function isDestroyed(stream) {
    if (!isNodeStream(stream)) return null;
    const wState = stream._writableState;
    const rState = stream._readableState;
    const state = wState || rState;
    return !!(stream.destroyed || stream[kIsDestroyed] || state?.destroyed);
  }

  // Have been end():d.
  function isWritableEnded(stream) {
    if (!isWritableNodeStream(stream)) return null;
    if (stream.writableEnded === true) return true;
    const wState = stream._writableState;
    if (wState?.errored) return false;
    if (typeof wState?.ended !== 'boolean') return null;
    return wState.ended;
  }

  // Have emitted 'finish'.
  function isWritableFinished(stream, strict) {
    if (!isWritableNodeStream(stream)) return null;
    if (stream.writableFinished === true) return true;
    const wState = stream._writableState;
    if (wState?.errored) return false;
    if (typeof wState?.finished !== 'boolean') return null;
    return !!(
      wState.finished ||
      (strict === false && wState.ended === true && wState.length === 0)
    );
  }

  // Have been push(null):d.
  function isReadableEnded(stream) {
    if (!isReadableNodeStream(stream)) return null;
    if (stream.readableEnded === true) return true;
    const rState = stream._readableState;
    if (!rState || rState.errored) return false;
    if (typeof rState?.ended !== 'boolean') return null;
    return rState.ended;
  }

  // Have emitted 'end'.
  function isReadableFinished(stream, strict) {
    if (!isReadableNodeStream(stream)) return null;
    const rState = stream._readableState;
    if (rState?.errored) return false;
    if (typeof rState?.endEmitted !== 'boolean') return null;
    return !!(
      rState.endEmitted ||
      (strict === false && rState.ended === true && rState.length === 0)
    );
  }

  function isReadable(stream) {
    if (stream && stream[kIsReadable] != null) return stream[kIsReadable];
    if (typeof stream?.readable !== 'boolean') return null;
    if (isDestroyed(stream)) return false;
    return isReadableNodeStream(stream) &&
      stream.readable &&
      !isReadableFinished(stream);
  }

  function isWritable(stream) {
    if (stream && stream[kIsWritable] != null) return stream[kIsWritable];
    if (typeof stream?.writable !== 'boolean') return null;
    if (isDestroyed(stream)) return false;
    return isWritableNodeStream(stream) &&
      stream.writable &&
      !isWritableEnded(stream);
  }

  function isFinished(stream, opts) {
    if (!isNodeStream(stream)) {
      return null;
    }

    if (isDestroyed(stream)) {
      return true;
    }

    if (opts?.readable !== false && isReadable(stream)) {
      return false;
    }

    if (opts?.writable !== false && isWritable(stream)) {
      return false;
    }

    return true;
  }

  function isWritableErrored(stream) {
    if (!isNodeStream(stream)) {
      return null;
    }

    if (stream.writableErrored) {
      return stream.writableErrored;
    }

    return stream._writableState?.errored ?? null;
  }

  function isReadableErrored(stream) {
    if (!isNodeStream(stream)) {
      return null;
    }

    if (stream.readableErrored) {
      return stream.readableErrored;
    }

    return stream._readableState?.errored ?? null;
  }

  function isClosed(stream) {
    if (!isNodeStream(stream)) {
      return null;
    }

    if (typeof stream.closed === 'boolean') {
      return stream.closed;
    }

    const wState = stream._writableState;
    const rState = stream._readableState;

    if (
      typeof wState?.closed === 'boolean' ||
      typeof rState?.closed === 'boolean'
    ) {
      return wState?.closed || rState?.closed;
    }

    if (typeof stream._closed === 'boolean' && isOutgoingMessage(stream)) {
      return stream._closed;
    }

    return null;
  }

  function isOutgoingMessage(stream) {
    return (
      typeof stream._closed === 'boolean' &&
      typeof stream._defaultKeepAlive === 'boolean' &&
      typeof stream._removedConnection === 'boolean' &&
      typeof stream._removedContLen === 'boolean'
    );
  }

  function isServerResponse(stream) {
    return (
      typeof stream._sent100 === 'boolean' &&
      isOutgoingMessage(stream)
    );
  }

  function isServerRequest(stream) {
    return (
      typeof stream._consuming === 'boolean' &&
      typeof stream._dumped === 'boolean' &&
      stream.req?.upgradeOrConnect === undefined
    );
  }

  function willEmitClose(stream) {
    if (!isNodeStream(stream)) return null;

    const wState = stream._writableState;
    const rState = stream._readableState;
    const state = wState || rState;

    return (!state && isServerResponse(stream)) || !!(
      state?.autoDestroy &&
      state.emitClose &&
      state.closed === false
    );
  }

  function isDisturbed(stream) {
    return !!(stream && (
      stream[kIsDisturbed] ??
      (stream.readableDidRead || stream.readableAborted)
    ));
  }

  function isErrored(stream) {
    return !!(stream && (
      stream[kIsErrored] ??
      stream.readableErrored ??
      stream.writableErrored ??
      stream._readableState?.errorEmitted ??
      stream._writableState?.errorEmitted ??
      stream._readableState?.errored ??
      stream._writableState?.errored
    ));
  }

  // ---- lib/internal/streams/state.js ----

  // TODO (fix): For some reason Windows CI fails with bigger hwm.
  let defaultHighWaterMarkBytes = process.platform === 'win32' ? 16 * 1024 : 64 * 1024;
  let defaultHighWaterMarkObjectMode = 16;

  function highWaterMarkFrom(options, isDuplex, duplexKey) {
    return options.highWaterMark != null ? options.highWaterMark :
      isDuplex ? options[duplexKey] : null;
  }

  function getDefaultHighWaterMark(objectMode) {
    return objectMode ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes;
  }

  function setDefaultHighWaterMark(objectMode, value) {
    validateInteger(value, 'value', 0);
    if (objectMode) {
      defaultHighWaterMarkObjectMode = value;
    } else {
      defaultHighWaterMarkBytes = value;
    }
  }

  function getHighWaterMark(state, options, duplexKey, isDuplex) {
    const hwm = highWaterMarkFrom(options, isDuplex, duplexKey);
    if (hwm != null) {
      if (!Number.isInteger(hwm) || hwm < 0) {
        const name = isDuplex ? `options.${duplexKey}` : 'options.highWaterMark';
        throw new ERR_INVALID_ARG_VALUE(name, hwm);
      }
      return Math.floor(hwm);
    }

    // Default value
    return getDefaultHighWaterMark(state.objectMode);
  }

  // ep9: for node's Object.setPrototypeOf(C.prototype, P.prototype), with the same result. An object that has
  // its parent from its start keeps the fast form of an object, so reads of `stream.write` hit the inline cache.
  function inherit(C, P) {
    const constructor = { __proto__: null, value: C, writable: true, enumerable: false, configurable: true };
    C.prototype = Object.create(P.prototype, { __proto__: null, constructor });
    Object.setPrototypeOf(C, P);
  }

  // ---- lib/internal/streams/legacy.js ----

  function Stream(opts) {
    EE.call(this, opts);
  }
  inherit(Stream, EE);

  Stream.prototype.pipe = function(dest, options) {
    const source = this;

    function ondata(chunk) {
      if (dest.writable && dest.write(chunk) === false && source.pause) {
        source.pause();
      }
    }

    source.on('data', ondata);

    function ondrain() {
      if (source.readable && source.resume) {
        source.resume();
      }
    }

    dest.on('drain', ondrain);

    // If the 'end' option is not supplied, dest.end() will be called when
    // source gets the 'end' or 'close' events.  Only dest.end() once.
    if (!dest._isStdio && (!options || options.end !== false)) {
      source.on('end', onend);
      source.on('close', onclose);
    }

    let didOnEnd = false;
    function onend() {
      if (didOnEnd) return;
      didOnEnd = true;

      dest.end();
    }

    function onclose() {
      if (didOnEnd) return;
      didOnEnd = true;

      if (typeof dest.destroy === 'function') dest.destroy();
    }

    // Don't leave dangling pipes when there are errors.
    function onerror(er) {
      cleanup();
      // If we removed the last error handler, trigger an unhandled error event.
      if (this.listenerCount?.('error') === 0) {
        this.emit('error', er);
      }
    }

    prependListener(source, 'error', onerror);
    prependListener(dest, 'error', onerror);

    // Remove all the event listeners that were added.
    function cleanup() {
      source.removeListener('data', ondata);
      dest.removeListener('drain', ondrain);

      source.removeListener('end', onend);
      source.removeListener('close', onclose);

      source.removeListener('error', onerror);
      dest.removeListener('error', onerror);

      source.removeListener('end', cleanup);
      source.removeListener('close', cleanup);

      dest.removeListener('close', cleanup);
    }

    source.on('end', cleanup);
    source.on('close', cleanup);

    dest.on('close', cleanup);
    dest.emit('pipe', source);

    // Allow for unix-like usage: A.pipe(B).pipe(C)
    return dest;
  };

  Stream.prototype.eventNames = function eventNames() {
    const names = [];
    for (const key of Reflect.ownKeys(this._events)) {
      if (typeof this._events[key] === 'function' || (Array.isArray(this._events[key]) && this._events[key].length > 0)) {
        names.push(key);
      }
    }
    return names;
  };

  function prependListener(emitter, event, fn) {
    // Sadly this is not cacheable as some libraries bundle their own
    // event emitter implementation with them.
    if (typeof emitter.prependListener === 'function')
      return emitter.prependListener(event, fn);

    // This is a hack to make sure that our error handler is attached before any
    // userland ones.  NEVER DO THIS. This is here only because this code needs
    // to continue to work with older versions of Node.js that do not include
    // the prependListener() method. The goal is to eventually remove this hack.
    if (!emitter._events || !emitter._events[event])
      emitter.on(event, fn);
    else if (Array.isArray(emitter._events[event]))
      emitter._events[event].unshift(fn);
    else
      emitter._events[event] = [fn, emitter._events[event]];
  }

  // ---- lib/internal/streams/destroy.js ----

  const kDestroy = Symbol('kDestroy');
  const kConstruct = Symbol('kConstruct');

  function checkError(err, w, r) {
    if (err) {
      // Avoid V8 leak, https://github.com/nodejs/node/pull/34103#issuecomment-652002364
      err.stack; // eslint-disable-line no-unused-expressions

      if (w && !w.errored) {
        w.errored = err;
      }
      if (r && !r.errored) {
        r.errored = err;
      }
    }
  }

  // Backwards compat. cb() is undocumented and unused in core but
  // unfortunately might be used by modules.
  function streamDestroy(err, cb) {
    const r = this._readableState;
    const w = this._writableState;
    // With duplex streams we use the writable side for state.
    const s = w || r;

    if (
      (w && (w[kState] & kDestroyed) !== 0) ||
      (r && (r[kState] & kDestroyed) !== 0)
    ) {
      if (typeof cb === 'function') {
        cb();
      }

      return this;
    }

    // We set destroyed to true before firing error callbacks in order
    // to make it re-entrance safe in case destroy() is called within callbacks
    checkError(err, w, r);

    if (w) {
      w[kState] |= kDestroyed;
    }
    if (r) {
      r[kState] |= kDestroyed;
    }

    // If still constructing then defer calling _destroy.
    if ((s[kState] & kConstructed) === 0) {
      this.once(kDestroy, function(er) {
        _destroy(this, aggregateTwoErrors(er, err), cb);
      });
    } else {
      _destroy(this, err, cb);
    }

    return this;
  }

  function _destroy(self, err, cb) {
    let called = false;

    function onDestroy(err) {
      if (called) {
        return;
      }
      called = true;

      const r = self._readableState;
      const w = self._writableState;

      checkError(err, w, r);

      if (w) {
        w[kState] |= kClosed;
      }
      if (r) {
        r[kState] |= kClosed;
      }

      if (typeof cb === 'function') {
        cb(err);
      }

      if (err) {
        process.nextTick(emitErrorCloseNT, self, err);
      } else {
        process.nextTick(emitCloseNT, self);
      }
    }
    try {
      self._destroy(err || null, onDestroy);
    } catch (err) {
      onDestroy(err);
    }
  }

  function emitErrorCloseNT(self, err) {
    emitErrorNT(self, err);
    emitCloseNT(self);
  }

  function emitCloseNT(self) {
    const r = self._readableState;
    const w = self._writableState;

    if (w) {
      w[kState] |= kCloseEmitted;
    }
    if (r) {
      r[kState] |= kCloseEmitted;
    }

    if (
      (w && (w[kState] & kEmitClose) !== 0) ||
      (r && (r[kState] & kEmitClose) !== 0)
    ) {
      self.emit('close');
    }
  }

  function emitErrorNT(self, err) {
    const r = self._readableState;
    const w = self._writableState;

    if (
      (w && (w[kState] & kErrorEmitted) !== 0) ||
      (r && (r[kState] & kErrorEmitted) !== 0)
    ) {
      return;
    }

    if (w) {
      w[kState] |= kErrorEmitted;
    }
    if (r) {
      r[kState] |= kErrorEmitted;
    }

    self.emit('error', err);
  }

  function undestroy() {
    const r = this._readableState;
    const w = this._writableState;

    if (r) {
      r.constructed = true;
      r.closed = false;
      r.closeEmitted = false;
      r.destroyed = false;
      r.errored = null;
      r.errorEmitted = false;
      r.reading = false;
      r.ended = r.readable === false;
      r.endEmitted = r.readable === false;
    }

    if (w) {
      w.constructed = true;
      w.destroyed = false;
      w.closed = false;
      w.closeEmitted = false;
      w.errored = null;
      w.errorEmitted = false;
      w.finalCalled = false;
      w.prefinished = false;
      w.ended = w.writable === false;
      w.ending = w.writable === false;
      w.finished = w.writable === false;
    }
  }

  function errorOrDestroy(stream, err, sync) {
    // We have tests that rely on errors being emitted
    // in the same tick, so changing this is semver major.
    // For now when you opt-in to autoDestroy we allow
    // the error to be emitted nextTick. In a future
    // semver major update we should change the default to this.

    const r = stream._readableState;
    const w = stream._writableState;

    if (
      (w && (w[kState] ? (w[kState] & kDestroyed) !== 0 : w.destroyed)) ||
      (r && (r[kState] ? (r[kState] & kDestroyed) !== 0 : r.destroyed))
    ) {
      return this;
    }

    if (
      (r && (r[kState] & kAutoDestroy) !== 0) ||
      (w && (w[kState] & kAutoDestroy) !== 0)
    ) {
      stream.destroy(err);
    } else if (err) {
      // Avoid V8 leak, https://github.com/nodejs/node/pull/34103#issuecomment-652002364
      err.stack; // eslint-disable-line no-unused-expressions

      if (w && (w[kState] & kErrored) === 0) {
        w.errored = err;
      }
      if (r && (r[kState] & kErrored) === 0) {
        r.errored = err;
      }
      if (sync) {
        process.nextTick(emitErrorNT, stream, err);
      } else {
        emitErrorNT(stream, err);
      }
    }
  }

  function construct(stream, cb) {
    if (typeof stream._construct !== 'function') {
      return;
    }

    const r = stream._readableState;
    const w = stream._writableState;

    if (r) {
      r[kState] &= ~kConstructed;
    }
    if (w) {
      w[kState] &= ~kConstructed;
    }

    stream.once(kConstruct, cb);

    if (stream.listenerCount(kConstruct) > 1) {
      // Duplex
      return;
    }

    process.nextTick(constructNT, stream);
  }

  function constructNT(stream) {
    let called = false;

    function onConstruct(err) {
      if (called) {
        errorOrDestroy(stream, err ?? new ERR_MULTIPLE_CALLBACK());
        return;
      }
      called = true;

      const r = stream._readableState;
      const w = stream._writableState;
      const s = w || r;

      if (r) {
        r[kState] |= kConstructed;
      }
      if (w) {
        w[kState] |= kConstructed;
      }

      if (s.destroyed) {
        stream.emit(kDestroy, err);
      } else if (err) {
        errorOrDestroy(stream, err, true);
      } else {
        stream.emit(kConstruct);
      }
    }

    try {
      stream._construct((err) => {
        process.nextTick(onConstruct, err);
      });
    } catch (err) {
      process.nextTick(onConstruct, err);
    }
  }

  function isRequest(stream) {
    return stream?.setHeader && typeof stream.abort === 'function';
  }

  function emitCloseLegacy(stream) {
    stream.emit('close');
  }

  function emitErrorCloseLegacy(stream, err) {
    stream.emit('error', err);
    process.nextTick(emitCloseLegacy, stream);
  }

  // Normalize destroy for legacy.
  function destroyer(stream, err) {
    if (!stream || isDestroyed(stream)) {
      return;
    }

    if (!err && !isFinished(stream)) {
      err = new AbortError();
    }

    // TODO: Remove isRequest branches.
    if (isServerRequest(stream)) {
      stream.socket = null;
      stream.destroy(err);
    } else if (isRequest(stream)) {
      stream.abort();
    } else if (isRequest(stream.req)) {
      stream.req.abort();
    } else if (typeof stream.destroy === 'function') {
      stream.destroy(err);
    } else if (typeof stream.close === 'function') {
      // TODO: Don't lose err?
      stream.close();
    } else if (err) {
      process.nextTick(emitErrorCloseLegacy, stream, err);
    } else {
      process.nextTick(emitCloseLegacy, stream);
    }

    if (!stream.destroyed) {
      stream[kIsDestroyed] = true;
    }
  }

  // ---- lib/internal/streams/end-of-stream.js ----
  // (Ported from https://github.com/mafintosh/end-of-stream with permission from the author,
  // Mathias Buus.)

  function isAbortableRequest(stream) {
    return stream.setHeader && typeof stream.abort === 'function';
  }

  const nop = () => {};

  function getEosErrored(stream) {
    const errored = isWritableErrored(stream) || isReadableErrored(stream);
    return typeof errored !== 'boolean' && errored || null;
  }

  function getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished) {
    const errored = getEosErrored(stream);
    if (errored) {
      return errored;
    }

    if (readable && !readableFinished && isReadableNodeStream(stream, true)) {
      if (!isReadableFinished(stream, false)) {
        return new ERR_STREAM_PREMATURE_CLOSE();
      }
    }
    if (writable && !writableFinished) {
      if (!isWritableFinished(stream, false)) {
        return new ERR_STREAM_PREMATURE_CLOSE();
      }
    }

    return null;
  }

  function eos(stream, options, callback) {
    if (arguments.length === 2) {
      callback = options;
      options = kEmptyObject;
    } else if (options == null) {
      options = kEmptyObject;
    } else {
      validateObject(options, 'options');
    }
    validateFunction(callback, 'callback');
    validateAbortSignal(options.signal, 'options.signal');

    if (isReadableStream(stream) || isWritableStream(stream)) {
      return eosWeb(stream, options, callback);
    }

    if (!isNodeStream(stream)) {
      throw new ERR_INVALID_ARG_TYPE('stream', ['ReadableStream', 'WritableStream', 'Stream'], stream);
    }

    const readable = options.readable ?? isReadableNodeStream(stream);
    const writable = options.writable ?? isWritableNodeStream(stream);

    // TODO (ronag): Improve soft detection to include core modules and
    // common ecosystem modules that do properly emit 'close' but fail
    // this generic check.
    let willClose = (
      willEmitClose(stream) &&
      isReadableNodeStream(stream) === readable &&
      isWritableNodeStream(stream) === writable
    );
    let writableFinished = isWritableFinished(stream, false);
    let readableFinished = isReadableFinished(stream, false);

    const wState = stream._writableState;
    const rState = stream._readableState;

    let immediateResult;
    if (isClosed(stream)) {
      immediateResult = getEosOnCloseError(
        stream,
        readable,
        readableFinished,
        writable,
        writableFinished,
      );
    } else if (wState?.errorEmitted || rState?.errorEmitted) {
      if (!willClose) {
        immediateResult = getEosErrored(stream);
      }
    } else if (
      !readable &&
      (!willClose || isReadable(stream)) &&
      (writableFinished || isWritable(stream) === false) &&
      (wState == null || wState.pendingcb === undefined || wState.pendingcb === 0)
    ) {
      immediateResult = getEosErrored(stream);
    } else if (
      !writable &&
      (!willClose || isWritable(stream)) &&
      (readableFinished || isReadable(stream) === false)
    ) {
      immediateResult = getEosErrored(stream);
    } else if ((rState && stream.req && stream.aborted)) {
      immediateResult = getEosErrored(stream);
    }
    let cleanup = () => {
      callback = nop;
    };
    if (immediateResult !== undefined) {
      if (options.error !== false) {
        stream.on('error', nop);
        cleanup = () => {
          callback = nop;
          stream.removeListener('error', nop);
        };
      }
    } else if (options.signal?.aborted) {
      immediateResult = new AbortError(undefined, { cause: options.signal.reason });
    }

    if (immediateResult !== undefined) {
      process.nextTick(() => Reflect.apply(callback, stream, immediateResult === null ? [] : [immediateResult]));
      return cleanup;
    }

    callback = once(callback);

    const onlegacyfinish = () => {
      if (!stream.writable) {
        onfinish();
      }
    };

    const onfinish = () => {
      writableFinished = true;
      // Stream should not be destroyed here. If it is that
      // means that user space is doing something differently and
      // we cannot trust willClose.
      if (stream.destroyed) {
        willClose = false;
      }

      if (willClose && (!stream.readable || readable)) {
        return;
      }

      if (!readable || readableFinished) {
        callback.call(stream);
      }
    };

    const onend = () => {
      readableFinished = true;
      // Stream should not be destroyed here. If it is that
      // means that user space is doing something differently and
      // we cannot trust willClose.
      if (stream.destroyed) {
        willClose = false;
      }

      if (willClose && (!stream.writable || writable)) {
        return;
      }

      if (!writable || writableFinished) {
        callback.call(stream);
      }
    };

    const onerror = (err) => {
      callback.call(stream, err);
    };

    const onclose = () => {
      const error = getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished);
      if (error === null) {
        callback.call(stream);
      } else {
        callback.call(stream, error);
      }
    };

    const onrequest = () => {
      stream.req.on('finish', onfinish);
    };

    if (isAbortableRequest(stream)) {
      stream.on('complete', onfinish);
      if (!willClose) {
        stream.on('abort', onclose);
      }
      if (stream.req) {
        onrequest();
      } else {
        stream.on('request', onrequest);
      }
    } else if (writable && !wState) { // legacy streams
      stream.on('end', onlegacyfinish);
      stream.on('close', onlegacyfinish);
    }

    // Not all streams will emit 'close' after 'aborted'.
    if (!willClose && typeof stream.aborted === 'boolean') {
      stream.on('aborted', onclose);
    }

    stream.on('end', onend);
    stream.on('finish', onfinish);
    if (options.error !== false) {
      stream.on('error', onerror);
    }
    stream.on('close', onclose);

    cleanup = () => {
      callback = nop;
      stream.removeListener('aborted', onclose);
      stream.removeListener('complete', onfinish);
      stream.removeListener('abort', onclose);
      stream.removeListener('request', onrequest);
      if (stream.req) stream.req.removeListener('finish', onfinish);
      stream.removeListener('end', onlegacyfinish);
      stream.removeListener('close', onlegacyfinish);
      stream.removeListener('finish', onfinish);
      stream.removeListener('end', onend);
      stream.removeListener('error', onerror);
      stream.removeListener('close', onclose);
    };

    if (options.signal) {
      const abort = () => {
        // Keep it because cleanup removes it.
        const endCallback = callback;
        cleanup();
        endCallback.call(
          stream,
          new AbortError(undefined, { cause: options.signal.reason }));
      };
      const disposable = addAbortListener(options.signal, abort);
      const originalCallback = callback;
      callback = once((...args) => {
        disposable[Symbol.dispose]();
        Reflect.apply(originalCallback, stream, args);
      });
    }

    return cleanup;
  }

  function eosWeb(stream, options, callback) {
    callback = once(callback);

    let isAborted = false;
    let abort = nop;
    if (options.signal) {
      abort = () => {
        isAborted = true;
        callback.call(stream, new AbortError(undefined, { cause: options.signal.reason }));
      };
      if (options.signal.aborted) {
        process.nextTick(abort);
      } else {
        const disposable = addAbortListener(options.signal, abort);
        const originalCallback = callback;
        callback = once((...args) => {
          disposable[Symbol.dispose]();
          originalCallback.apply(stream, args);
        });
      }
    }
    const resolverFn = (...args) => {
      if (!isAborted) {
        process.nextTick(() => callback.apply(stream, args));
      }
    };
    stream[kIsClosedPromise].promise.then(resolverFn,
      resolverFn,
    );
    return nop;
  }

  // ---- lib/internal/streams/add-abort-signal.js ----

  function addAbortSignal(signal, stream) {
    // (node: its own check, for readable-stream; it also refuses a missing signal)
    if (typeof signal !== 'object' || !('aborted' in signal)) {
      throw new ERR_INVALID_ARG_TYPE('signal', 'AbortSignal', signal);
    }
    if (!isNodeStream(stream) && !isWebStream(stream)) {
      throw new ERR_INVALID_ARG_TYPE('stream', ['ReadableStream', 'WritableStream', 'Stream'], stream);
    }
    return addAbortSignalNoValidate(signal, stream);
  }

  function addAbortSignalNoValidate(signal, stream) {
    if (typeof signal !== 'object' || !('aborted' in signal)) {
      return stream;
    }
    const onAbort = isNodeStream(stream) ?
      () => {
        stream.destroy(new AbortError(undefined, { cause: signal.reason }));
      } :
      () => {
        stream[kControllerErrorFunction](new AbortError(undefined, { cause: signal.reason }));
      };
    if (signal.aborted) {
      onAbort();
    } else {
      const disposable = addAbortListener(signal, onAbort);
      eos(stream, disposable[Symbol.dispose]);
    }
    return stream;
  }

  // ---- lib/internal/streams/readable.js ----

  const Readable = (() => {
    Readable.ReadableState = ReadableState;

    inherit(Readable, Stream);
    const kErroredValue = Symbol('kErroredValue');
    const kDefaultEncodingValue = Symbol('kDefaultEncodingValue');
    const kDecoderValue = Symbol('kDecoderValue');
    const kEncodingValue = Symbol('kEncodingValue');

    const kEnded = 1 << 9;
    const kEndEmitted = 1 << 10;
    const kReading = 1 << 11;
    const kSync = 1 << 12;
    const kNeedReadable = 1 << 13;
    const kEmittedReadable = 1 << 14;
    const kReadableListening = 1 << 15;
    const kResumeScheduled = 1 << 16;
    const kMultiAwaitDrain = 1 << 17;
    const kReadingMore = 1 << 18;
    const kDataEmitted = 1 << 19;
    const kDefaultUTF8Encoding = 1 << 20;
    const kDecoder = 1 << 21;
    const kEncoding = 1 << 22;
    const kHasFlowing = 1 << 23;
    const kFlowing = 1 << 24;
    const kHasPaused = 1 << 25;
    const kPaused = 1 << 26;
    const kDataListening = 1 << 27;
    const kEndScheduled = 1 << 28;
    const kEofReadablePending = 1 << 29;

    // TODO(benjamingr) it is likely slower to do it this way than with free functions
    function makeBitMapDescriptor(bit) {
      return {
        enumerable: false,
        get() { return (this[kState] & bit) !== 0; },
        set(value) {
          if (value) this[kState] |= bit;
          else this[kState] &= ~bit;
        },
      };
    }
    Object.defineProperties(ReadableState.prototype, {
      objectMode: makeBitMapDescriptor(kObjectMode),
      ended: makeBitMapDescriptor(kEnded),
      endEmitted: makeBitMapDescriptor(kEndEmitted),
      reading: makeBitMapDescriptor(kReading),
      // Stream is still being constructed and cannot be
      // destroyed until construction finished or failed.
      // Async construction is opt in, therefore we start as
      // constructed.
      constructed: makeBitMapDescriptor(kConstructed),
      // A flag to be able to tell if the event 'readable'/'data' is emitted
      // immediately, or on a later tick.  We set this to true at first, because
      // any actions that shouldn't happen until "later" should generally also
      // not happen before the first read call.
      sync: makeBitMapDescriptor(kSync),
      // Whenever we return null, then we set a flag to say
      // that we're awaiting a 'readable' event emission.
      needReadable: makeBitMapDescriptor(kNeedReadable),
      emittedReadable: makeBitMapDescriptor(kEmittedReadable),
      readableListening: makeBitMapDescriptor(kReadableListening),
      resumeScheduled: makeBitMapDescriptor(kResumeScheduled),
      // True if the error was already emitted and should not be thrown again.
      errorEmitted: makeBitMapDescriptor(kErrorEmitted),
      emitClose: makeBitMapDescriptor(kEmitClose),
      autoDestroy: makeBitMapDescriptor(kAutoDestroy),
      // Has it been destroyed.
      destroyed: makeBitMapDescriptor(kDestroyed),
      // Indicates whether the stream has finished destroying.
      closed: makeBitMapDescriptor(kClosed),
      // True if close has been emitted or would have been emitted
      // depending on emitClose.
      closeEmitted: makeBitMapDescriptor(kCloseEmitted),
      multiAwaitDrain: makeBitMapDescriptor(kMultiAwaitDrain),
      // If true, a maybeReadMore has been scheduled.
      readingMore: makeBitMapDescriptor(kReadingMore),
      dataEmitted: makeBitMapDescriptor(kDataEmitted),

      // Indicates whether the stream has errored. When true no further
      // _read calls, 'data' or 'readable' events should occur. This is needed
      // since when autoDestroy is disabled we need a way to tell whether the
      // stream has failed.
      errored: {
        __proto__: null,
        enumerable: false,
        get() {
          return (this[kState] & kErrored) !== 0 ? this[kErroredValue] : null;
        },
        set(value) {
          if (value) {
            this[kErroredValue] = value;
            this[kState] |= kErrored;
          } else {
            this[kState] &= ~kErrored;
          }
        },
      },

      defaultEncoding: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kDefaultUTF8Encoding) !== 0 ? 'utf8' : this[kDefaultEncodingValue]; },
        set(value) {
          if (value === 'utf8' || value === 'utf-8') {
            this[kState] |= kDefaultUTF8Encoding;
          } else {
            this[kState] &= ~kDefaultUTF8Encoding;
            this[kDefaultEncodingValue] = value;
          }
        },
      },

      decoder: {
        __proto__: null,
        enumerable: false,
        get() {
          return (this[kState] & kDecoder) !== 0 ? this[kDecoderValue] : null;
        },
        set(value) {
          if (value) {
            this[kDecoderValue] = value;
            this[kState] |= kDecoder;
          } else {
            this[kState] &= ~kDecoder;
          }
        },
      },

      encoding: {
        __proto__: null,
        enumerable: false,
        get() {
          return (this[kState] & kEncoding) !== 0 ? this[kEncodingValue] : null;
        },
        set(value) {
          if (value) {
            this[kEncodingValue] = value;
            this[kState] |= kEncoding;
          } else {
            this[kState] &= ~kEncoding;
          }
        },
      },

      flowing: {
        __proto__: null,
        enumerable: false,
        get() {
          return (this[kState] & kHasFlowing) !== 0 ? (this[kState] & kFlowing) !== 0 : null;
        },
        set(value) {
          if (value == null) {
            this[kState] &= ~(kHasFlowing | kFlowing);
          } else if (value) {
            this[kState] |= (kHasFlowing | kFlowing);
          } else {
            this[kState] |= kHasFlowing;
            this[kState] &= ~kFlowing;
          }
        },
      },
    });

    function ReadableState(options, stream, isDuplex) {
      // Bit map field to store ReadableState more efficiently with 1 bit per field
      // instead of a V8 slot per field.
      this[kState] = kEmitClose | kAutoDestroy | kConstructed | kSync;

      // Object stream flag. Used to make read(n) ignore n and to
      // make all the buffer merging and length checks go away.
      if (options?.objectMode)
        this[kState] |= kObjectMode;

      if (isDuplex && options?.readableObjectMode)
        this[kState] |= kObjectMode;

      // The point at which it stops calling _read() to fill the buffer
      // Note: 0 is a valid value, means "don't call _read preemptively ever"
      this.highWaterMark = options ?
        getHighWaterMark(this, options, 'readableHighWaterMark', isDuplex) :
        getDefaultHighWaterMark(false);

      this.buffer = [];
      this.bufferIndex = 0;
      this.length = 0;
      this.pipes = [];

      // Should close be emitted on destroy. Defaults to true.
      if (options && options.emitClose === false) this[kState] &= ~kEmitClose;

      // Should .destroy() be called after 'end' (and potentially 'finish').
      if (options && options.autoDestroy === false) this[kState] &= ~kAutoDestroy;

      // Crypto is kind of old and crusty.  Historically, its default string
      // encoding is 'binary' so we have to make this configurable.
      // Everything else in the universe uses 'utf8', though.
      const defaultEncoding = options?.defaultEncoding;
      if (defaultEncoding == null || defaultEncoding === 'utf8' || defaultEncoding === 'utf-8') {
        this[kState] |= kDefaultUTF8Encoding;
      } else if (Buffer.isEncoding(defaultEncoding)) {
        this.defaultEncoding = defaultEncoding;
      } else {
        throw new ERR_UNKNOWN_ENCODING(defaultEncoding);
      }

      // Ref the piped dest which we need a drain event on it
      // type: null | Writable | Set<Writable>.
      this.awaitDrainWriters = null;

      if (options?.encoding) {
        this.decoder = new (n.load('node:string_decoder').StringDecoder)(options.encoding);
        this.encoding = options.encoding;
      }
    }

    ReadableState.prototype[kOnConstructed] = function onConstructed(stream) {
      if ((this[kState] & kNeedReadable) !== 0) {
        maybeReadMore(stream, this);
      }
    };

    function Readable(options) {
      if (!(this instanceof Readable))
        return new Readable(options);

      this._events ??= {
        close: undefined,
        error: undefined,
        data: undefined,
        end: undefined,
        readable: undefined,
      };

      this._readableState = new ReadableState(options, this, false);

      if (options) {
        if (typeof options.read === 'function')
          this._read = options.read;

        if (typeof options.destroy === 'function')
          this._destroy = options.destroy;

        if (typeof options.construct === 'function')
          this._construct = options.construct;

        if (options.signal)
          addAbortSignal(options.signal, this);
      }

      Stream.call(this, options);

      if (this._construct != null) {
        construct(this, () => {
          this._readableState[kOnConstructed](this);
        });
      }
    }

    Readable.prototype.destroy = streamDestroy;
    Readable.prototype._undestroy = undestroy;
    Readable.prototype._destroy = function(err, cb) {
      cb(err);
    };

    Readable.prototype[kRejection] = function(err) {
      this.destroy(err);
    };

    Readable.prototype[Symbol.asyncDispose] = async function() {
      let error;
      if (!this.destroyed) {
        error = this.readableEnded ? null : new AbortError();
        this.destroy(error);
      }
      await new Promise((resolve, reject) => eos(this, (err) => (err && err !== error ? reject(err) : resolve(null))));
    };

    // Manually shove something into the read() buffer.
    // This returns true if the highWaterMark has not been hit yet,
    // similar to how Writable.write() returns true if you should
    // write() some more.
    Readable.prototype.push = function(chunk, encoding) {

      const state = this._readableState;
      return (state[kState] & kObjectMode) === 0 ?
        readableAddChunkPushByteMode(this, state, chunk, encoding) :
        readableAddChunkPushObjectMode(this, state, chunk, encoding);
    };

    // Unshift should *always* be something directly out of read().
    Readable.prototype.unshift = function(chunk, encoding) {
      const state = this._readableState;
      return (state[kState] & kObjectMode) === 0 ?
        readableAddChunkUnshiftByteMode(this, state, chunk, encoding) :
        readableAddChunkUnshiftObjectMode(this, state, chunk);
    };

    function readableAddChunkUnshiftByteMode(stream, state, chunk, encoding) {
      if (chunk === null) {
        state[kState] &= ~kReading;
        onEofChunk(stream, state);

        return false;
      }

      if (typeof chunk === 'string') {
        encoding ||= state.defaultEncoding;
        if (state.encoding !== encoding) {
          if (state.encoding) {
            // When unshifting, if state.encoding is set, we have to save
            // the string in the BufferList with the state encoding.
            chunk = Buffer.from(chunk, encoding).toString(state.encoding);
          } else {
            chunk = Buffer.from(chunk, encoding);
          }
        }
      } else if (Stream._isArrayBufferView(chunk)) {
        chunk = Stream._uint8ArrayToBuffer(chunk);
      } else if (chunk !== undefined && !(chunk instanceof Buffer)) {
        errorOrDestroy(stream, new ERR_INVALID_ARG_TYPE(
          'chunk', ['string', 'Buffer', 'TypedArray', 'DataView'], chunk));
        return false;
      }

      if (!(chunk && chunk.length > 0)) {
        return canPushMore(state);
      }

      return readableAddChunkUnshiftValue(stream, state, chunk);
    }

    function readableAddChunkUnshiftObjectMode(stream, state, chunk) {
      if (chunk === null) {
        state[kState] &= ~kReading;
        onEofChunk(stream, state);

        return false;
      }

      return readableAddChunkUnshiftValue(stream, state, chunk);
    }

    function readableAddChunkUnshiftValue(stream, state, chunk) {
      if ((state[kState] & kEndEmitted) !== 0)
        errorOrDestroy(stream, new ERR_STREAM_UNSHIFT_AFTER_END_EVENT());
      else if ((state[kState] & (kDestroyed | kErrored)) !== 0)
        return false;
      else
        addChunk(stream, state, chunk, true);

      return canPushMore(state);
    }

    function readableAddChunkPushByteMode(stream, state, chunk, encoding) {
      if (chunk === null) {
        state[kState] &= ~kReading;
        onEofChunk(stream, state);
        return false;
      }

      if (typeof chunk === 'string') {
        encoding ||= state.defaultEncoding;
        if (state.encoding !== encoding) {
          chunk = Buffer.from(chunk, encoding);
          encoding = '';
        }
      } else if (chunk instanceof Buffer) {
        encoding = '';
      } else if (Stream._isArrayBufferView(chunk)) {
        chunk = Stream._uint8ArrayToBuffer(chunk);
        encoding = '';
      } else if (chunk !== undefined) {
        errorOrDestroy(stream, new ERR_INVALID_ARG_TYPE(
          'chunk', ['string', 'Buffer', 'TypedArray', 'DataView'], chunk));
        return false;
      }

      if (!chunk || chunk.length <= 0) {
        state[kState] &= ~kReading;
        maybeReadMore(stream, state);

        return canPushMore(state);
      }

      if ((state[kState] & kEnded) !== 0) {
        errorOrDestroy(stream, new ERR_STREAM_PUSH_AFTER_EOF());
        return false;
      }

      if ((state[kState] & (kDestroyed | kErrored)) !== 0) {
        return false;
      }

      state[kState] &= ~kReading;
      if ((state[kState] & kDecoder) !== 0 && !encoding) {
        chunk = state[kDecoderValue].write(chunk);
        if (chunk.length === 0) {
          maybeReadMore(stream, state);
          return canPushMore(state);
        }
      }

      addChunk(stream, state, chunk, false);
      return canPushMore(state);
    }

    function readableAddChunkPushObjectMode(stream, state, chunk, encoding) {
      if (chunk === null) {
        state[kState] &= ~kReading;
        onEofChunk(stream, state);
        return false;
      }

      if ((state[kState] & kEnded) !== 0) {
        errorOrDestroy(stream, new ERR_STREAM_PUSH_AFTER_EOF());
        return false;
      }

      if ((state[kState] & (kDestroyed | kErrored)) !== 0) {
        return false;
      }

      state[kState] &= ~kReading;

      if ((state[kState] & kDecoder) !== 0 && !encoding) {
        chunk = state[kDecoderValue].write(chunk);
      }

      addChunk(stream, state, chunk, false);
      return canPushMore(state);
    }

    function canPushMore(state) {
      // We can push more data if we are below the highWaterMark.
      // Also, if we have no data yet, we can stand some more bytes.
      // This is to work around cases where hwm=0, such as the repl.
      return (state[kState] & kEnded) === 0 &&
        (state.length < state.highWaterMark || state.length === 0);
    }

    function addChunk(stream, state, chunk, addToFront) {
      if ((state[kState] & (kFlowing | kSync | kDataListening)) === (kFlowing | kDataListening) && state.length === 0) {
        // Use the guard to avoid creating `Set()` repeatedly
        // when we have multiple pipes.
        if ((state[kState] & kMultiAwaitDrain) !== 0) {
          state.awaitDrainWriters.clear();
        } else {
          state.awaitDrainWriters = null;
        }

        state[kState] |= kDataEmitted;
        stream.emit('data', chunk);
      } else {
        // Update the buffer info.
        state.length += (state[kState] & kObjectMode) !== 0 ? 1 : chunk.length;
        if (addToFront) {
          if (state.bufferIndex > 0) {
            state.buffer[--state.bufferIndex] = chunk;
          } else {
            state.buffer.unshift(chunk); // Slow path
          }
        } else {
          state.buffer.push(chunk);
        }

        if ((state[kState] & kNeedReadable) !== 0)
          emitReadable(stream);
      }
      maybeReadMore(stream, state);
    }

    Readable.prototype.isPaused = function() {
      const state = this._readableState;
      return (state[kState] & kPaused) !== 0 || (state[kState] & (kHasFlowing | kFlowing)) === kHasFlowing;
    };

    // Backwards compatibility.
    Readable.prototype.setEncoding = function(enc) {
      const state = this._readableState;

      const decoder = new (n.load('node:string_decoder').StringDecoder)(enc);
      state.decoder = decoder;
      // If setEncoding(null), decoder.encoding equals utf8.
      state.encoding = state.decoder.encoding;

      // Iterate over current buffer to convert already stored Buffers:
      let content = '';
      for (const data of state.buffer.slice(state.bufferIndex)) {
        content += decoder.write(data);
      }
      if ((state[kState] & kEnded) !== 0)
        content += decoder.end();
      state.buffer.length = 0;
      state.bufferIndex = 0;

      if (content !== '')
        state.buffer.push(content);
      state.length = content.length;
      return this;
    };

    // Don't raise the hwm > 1GB.
    const MAX_HWM = 0x40000000;
    function computeNewHighWaterMark(n) {
      if (n > MAX_HWM) {
        throw new ERR_OUT_OF_RANGE('size', '<= 1GiB', n);
      } else {
        // Get the next highest power of 2 to prevent increasing hwm excessively in
        // tiny amounts.
        n--;
        n |= n >>> 1;
        n |= n >>> 2;
        n |= n >>> 4;
        n |= n >>> 8;
        n |= n >>> 16;
        n++;
      }
      return n;
    }

    // This function is designed to be inlinable, so please take care when making
    // changes to the function body.
    function howMuchToRead(n, state) {
      if (n <= 0 || (state.length === 0 && (state[kState] & kEnded) !== 0))
        return 0;
      if ((state[kState] & kObjectMode) !== 0)
        return 1;
      if (Number.isNaN(n)) {
        // Only flow one buffer at a time.
        if ((state[kState] & kFlowing) !== 0 && state.length)
          return state.buffer[state.bufferIndex].length;
        return state.length;
      }
      if (n <= state.length)
        return n;
      return (state[kState] & kEnded) !== 0 ? state.length : 0;
    }

    // You can override either this method, or the async _read(n) below.
    Readable.prototype.read = function(n) {
      // Same as parseInt(undefined, 10), however V8 7.3 performance regressed
      // in this scenario, so we are doing it manually.
      if (n === undefined) {
        n = NaN;
      } else if (!Number.isInteger(n)) {
        n = Number.parseInt(n, 10);
      }
      const state = this._readableState;
      const nOrig = n;

      // If we're asking for more than the current hwm, then raise the hwm.
      if (n > state.highWaterMark)
        state.highWaterMark = computeNewHighWaterMark(n);

      if (n !== 0)
        state[kState] &= ~(kEmittedReadable | kEofReadablePending);

      // If we're doing read(0) to trigger a readable event, but we
      // already have a bunch of data in the buffer, then just trigger
      // the 'readable' event and move on. `state.length` cannot change
      // within this block, so it is loaded once instead of three times.
      const stateLength = state.length;
      if (n === 0 &&
          (state[kState] & kNeedReadable) !== 0 &&
          ((state.highWaterMark !== 0 ?
            stateLength >= state.highWaterMark :
            stateLength > 0) ||
           (state[kState] & kEnded) !== 0)) {
        if (stateLength === 0 && (state[kState] & kEnded) !== 0)
          endReadable(this);
        else
          emitReadable(this);
        return null;
      }

      n = howMuchToRead(n, state);

      // If we've ended, and we're now clear, then finish it up.
      if (n === 0 && (state[kState] & kEnded) !== 0) {
        if (state.length === 0)
          endReadable(this);
        return null;
      }

      // All the actual chunk generation logic needs to be
      // *below* the call to _read.  The reason is that in certain
      // synthetic stream cases, such as passthrough streams, _read
      // may be a completely synchronous operation which may change
      // the state of the read buffer, providing enough data when
      // before there was *not* enough.
      //
      // So, the steps are:
      // 1. Figure out what the state of things will be after we do
      // a read from the buffer.
      //
      // 2. If that resulting state will trigger a _read, then call _read.
      // Note that this may be asynchronous, or synchronous.  Yes, it is
      // deeply ugly to write APIs this way, but that still doesn't mean
      // that the Readable class should behave improperly, as streams are
      // designed to be sync/async agnostic.
      // Take note if the _read call is sync or async (ie, if the read call
      // has returned yet), so that we know whether or not it's safe to emit
      // 'readable' etc.
      //
      // 3. Actually pull the requested chunks out of the buffer and return.

      // if we need a readable event, then we need to do some reading.
      let doRead = (state[kState] & kNeedReadable) !== 0;

      // If we currently have less than the highWaterMark, then also read some.
      if (state.length === 0 || state.length - n < state.highWaterMark) {
        doRead = true;
      }

      // However, if we've ended, then there's no point, if we're already
      // reading, then it's unnecessary, if we're constructing we have to wait,
      // and if we're destroyed or errored, then it's not allowed,
      if ((state[kState] & (kReading | kEnded | kDestroyed | kErrored | kConstructed)) !== kConstructed) {
        doRead = false;
      } else if (doRead) {
        state[kState] |= kReading | kSync;
        // If the length is currently zero, then we *need* a readable event.
        if (state.length === 0)
          state[kState] |= kNeedReadable;

        // Call internal read method
        try {
          this._read(state.highWaterMark);
        } catch (err) {
          errorOrDestroy(this, err);
        }
        state[kState] &= ~kSync;

        // If _read pushed data synchronously, then `reading` will be false,
        // and we need to re-evaluate how much data we can return to the user.
        if ((state[kState] & kReading) === 0)
          n = howMuchToRead(nOrig, state);
      }

      let ret;
      if (n > 0)
        ret = fromList(n, state);
      else
        ret = null;

      if (ret === null) {
        state[kState] |= state.length <= state.highWaterMark ? kNeedReadable : 0;
        n = 0;
      } else {
        state.length -= n;
        if ((state[kState] & kMultiAwaitDrain) !== 0) {
          state.awaitDrainWriters.clear();
        } else {
          state.awaitDrainWriters = null;
        }
      }

      if (state.length === 0) {
        // If we have nothing in the buffer, then we want to know
        // as soon as we *do* get something into the buffer.
        if ((state[kState] & kEnded) === 0)
          state[kState] |= kNeedReadable;

        // If we tried to read() past the EOF, then emit end on the next tick.
        if (nOrig !== n && (state[kState] & kEnded) !== 0)
          endReadable(this);
      }

      if (ret !== null && (state[kState] & (kErrorEmitted | kCloseEmitted)) === 0) {
        state[kState] |= kDataEmitted;
        this.emit('data', ret);
      }

      return ret;
    };

    function onEofChunk(stream, state) {
      if ((state[kState] & kEnded) !== 0) return;
      const decoder = (state[kState] & kDecoder) !== 0 ? state[kDecoderValue] : null;
      if (decoder) {
        const chunk = decoder.end();
        if (chunk?.length) {
          state.buffer.push(chunk);
          state.length += (state[kState] & kObjectMode) !== 0 ? 1 : chunk.length;
        }
      }
      state[kState] |= kEnded;

      if ((state[kState] & kSync) !== 0) {
        // If we are sync, wait until next tick to emit the data.
        // Otherwise we risk emitting data in the flow()
        // the readable code triggers during a read() call.
        if ((state[kState] & (kFlowing | kNeedReadable)) !== 0 ||
            stream.listenerCount('readable') > 0) {
          emitReadable(stream);
        } else {
          // Nobody is observing the stream: do not schedule the 'readable'
          // emission at all. A 'readable' listener attached later redeems it
          // (see Readable.prototype.on), and read() and resume() reach the
          // end of the stream on their own.
          state[kState] |= kEofReadablePending;
        }
      } else {
        // Emit 'readable' now to make sure it gets picked up.
        state[kState] &= ~kNeedReadable;
        state[kState] |= kEmittedReadable;
        // We have to emit readable now that we are EOF. Modules
        // in the ecosystem (e.g. dicer) rely on this event being sync.
        emitReadable_(stream);
      }
    }

    // Don't emit readable right away in sync mode, because this can trigger
    // another read() call => stack overflow.  This way, it might trigger
    // a nextTick recursion warning, but that's not so bad.
    function emitReadable(stream) {
      const state = stream._readableState;
      state[kState] &= ~kNeedReadable;
      if ((state[kState] & kEmittedReadable) === 0) {
        state[kState] |= kEmittedReadable;
        process.nextTick(emitReadable_, stream);
      }
    }

    function emitReadable_(stream) {
      const state = stream._readableState;
      if ((state[kState] & (kDestroyed | kErrored)) === 0 && (state.length || (state[kState] & kEnded) !== 0)) {
        stream.emit('readable');
        state[kState] &= ~kEmittedReadable;
      }

      // The stream needs another readable event if:
      // 1. It is not flowing, as the flow mechanism will take
      //    care of it.
      // 2. It is not ended.
      // 3. It is below the highWaterMark, so we can schedule
      //    another readable later.
      state[kState] |=
        (state[kState] & (kFlowing | kEnded)) === 0 &&
        state.length <= state.highWaterMark ? kNeedReadable : 0;
      flow(stream);
    }

    // At this point, the user has presumably seen the 'readable' event,
    // and called read() to consume some data.  that may have triggered
    // in turn another _read(n) call, in which case reading = true if
    // it's in progress.
    // However, if we're not ended, or reading, and the length < hwm,
    // then go ahead and try to read some more preemptively.
    function maybeReadMore(stream, state) {
      if ((state[kState] & (kReadingMore | kReading | kConstructed)) === kConstructed) {
        state[kState] |= kReadingMore;
        process.nextTick(maybeReadMore_, stream, state);
      }
    }

    function maybeReadMore_(stream, state) {
      // Attempt to read more data if we should.
      //
      // The conditions for reading more data are (one of):
      // - Not enough data buffered (state.length < state.highWaterMark). The loop
      //   is responsible for filling the buffer with enough data if such data
      //   is available. If highWaterMark is 0 and we are not in the flowing mode
      //   we should _not_ attempt to buffer any extra data. We'll get more data
      //   when the stream consumer calls read() instead.
      // - No data in the buffer, and the stream is in flowing mode. In this mode
      //   the loop below is responsible for ensuring read() is called. Failing to
      //   call read here would abort the flow and there's no other mechanism for
      //   continuing the flow if the stream consumer has just subscribed to the
      //   'data' event.
      //
      // In addition to the above conditions to keep reading data, the following
      // conditions prevent the data from being read:
      // - The stream has ended (state.ended).
      // - There is already a pending 'read' operation (state.reading). This is a
      //   case where the stream has called the implementation defined _read()
      //   method, but they are processing the call asynchronously and have _not_
      //   called push() with new data. In this case we skip performing more
      //   read()s. The execution ends in this method again after the _read() ends
      //   up calling push() with more data.
      while ((state[kState] & (kReading | kEnded)) === 0 &&
             (state.length < state.highWaterMark ||
              ((state[kState] & kFlowing) !== 0 && state.length === 0))) {
        const len = state.length;
        stream.read(0);
        if (len === state.length)
          // Didn't get any data, stop spinning.
          break;
      }
      state[kState] &= ~kReadingMore;
    }

    // Abstract method.  to be overridden in specific implementation classes.
    // call cb(er, data) where data is <= n in length.
    // for virtual (non-string, non-buffer) streams, "length" is somewhat
    // arbitrary, and perhaps not very meaningful.
    Readable.prototype._read = function(n) {
      throw new ERR_METHOD_NOT_IMPLEMENTED('_read()');
    };

    Readable.prototype.pipe = function(dest, pipeOpts) {
      const src = this;
      const state = this._readableState;

      if (state.pipes.length === 1) {
        if ((state[kState] & kMultiAwaitDrain) === 0) {
          state[kState] |= kMultiAwaitDrain;
          state.awaitDrainWriters = new Set(
            state.awaitDrainWriters ? [state.awaitDrainWriters] : [],
          );
        }
      }

      state.pipes.push(dest);

      const doEnd = (!pipeOpts || pipeOpts.end !== false) &&
                  dest !== process.stdout &&
                  dest !== process.stderr;

      const endFn = doEnd ? onend : unpipe;
      if ((state[kState] & kEndEmitted) !== 0)
        process.nextTick(endFn);
      else
        src.once('end', endFn);

      dest.on('unpipe', onunpipe);
      function onunpipe(readable, unpipeInfo) {
        if (readable === src) {
          if (unpipeInfo && unpipeInfo.hasUnpiped === false) {
            unpipeInfo.hasUnpiped = true;
            cleanup();
          }
        }
      }

      function onend() {
        dest.end();
      }

      let ondrain;

      let cleanedUp = false;
      function cleanup() {
        // Cleanup event handlers once the pipe is broken.
        dest.removeListener('close', onclose);
        dest.removeListener('finish', onfinish);
        if (ondrain) {
          dest.removeListener('drain', ondrain);
        }
        dest.removeListener('error', onerror);
        dest.removeListener('unpipe', onunpipe);
        src.removeListener('end', onend);
        src.removeListener('end', unpipe);
        src.removeListener('data', ondata);

        cleanedUp = true;

        // If the reader is waiting for a drain event from this
        // specific writer, then it would cause it to never start
        // flowing again.
        // So, if this is awaiting a drain, then we just call it now.
        // If we don't know, then assume that we are waiting for one.
        if (ondrain && state.awaitDrainWriters &&
            (!dest._writableState || dest._writableState.needDrain))
          ondrain();
      }

      function pause() {
        // If the user unpiped during `dest.write()`, it is possible
        // to get stuck in a permanently paused state if that write
        // also returned false.
        // => Check whether `dest` is still a piping destination.
        if (!cleanedUp) {
          if (state.pipes.length === 1 && state.pipes[0] === dest) {
            state.awaitDrainWriters = dest;
            state[kState] &= ~kMultiAwaitDrain;
          } else if (state.pipes.length > 1 && state.pipes.includes(dest)) {
            state.awaitDrainWriters.add(dest);
          }
          src.pause();
        }
        if (!ondrain) {
          // When the dest drains, it reduces the awaitDrain counter
          // on the source.  This would be more elegant with a .once()
          // handler in flow(), but adding and removing repeatedly is
          // too slow.
          ondrain = pipeOnDrain(src, dest);
          dest.on('drain', ondrain);
        }
      }

      src.on('data', ondata);
      function ondata(chunk) {
        try {
          const ret = dest.write(chunk);

          if (ret === false) {
            pause();
          }
        } catch (error) {
          dest.destroy(error);
        }
      }

      // If the dest has an error, then stop piping into it.
      // However, don't suppress the throwing behavior for this.
      function onerror(er) {
        unpipe();
        dest.removeListener('error', onerror);
        if (dest.listenerCount('error') === 0) {
          const s = dest._writableState || dest._readableState;
          if (s && !s.errorEmitted) {
            // User incorrectly emitted 'error' directly on the stream.
            errorOrDestroy(dest, er);
          } else {
            dest.emit('error', er);
          }
        }
      }

      // Make sure our error handler is attached before userland ones.
      prependListener(dest, 'error', onerror);

      // Both close and finish should trigger unpipe, but only once.
      function onclose() {
        dest.removeListener('finish', onfinish);
        unpipe();
      }
      dest.once('close', onclose);
      function onfinish() {
        dest.removeListener('close', onclose);
        unpipe();
      }
      dest.once('finish', onfinish);

      function unpipe() {
        src.unpipe(dest);
      }

      // Tell the dest that it's being piped to.
      dest.emit('pipe', src);

      // Start the flow if it hasn't been started already.

      if (dest.writableNeedDrain === true) {
        pause();
      } else if ((state[kState] & kFlowing) === 0) {
        src.resume();
      }

      return dest;
    };

    function pipeOnDrain(src, dest) {
      return function pipeOnDrainFunctionResult() {
        const state = src._readableState;

        // `ondrain` will call directly,
        // `this` maybe not a reference to dest,
        // so we use the real dest here.
        if (state.awaitDrainWriters === dest) {
          state.awaitDrainWriters = null;
        } else if ((state[kState] & kMultiAwaitDrain) !== 0) {
          state.awaitDrainWriters.delete(dest);
        }

        if ((!state.awaitDrainWriters || state.awaitDrainWriters.size === 0) &&
          (state[kState] & kDataListening) !== 0) {
          src.resume();
        }
      };
    }

    Readable.prototype.unpipe = function(dest) {
      const state = this._readableState;
      const unpipeInfo = { hasUnpiped: false };

      // If we're not piping anywhere, then do nothing.
      if (state.pipes.length === 0)
        return this;

      if (!dest) {
        // remove all.
        const dests = state.pipes;
        state.pipes = [];
        this.pause();

        for (let i = 0; i < dests.length; i++)
          dests[i].emit('unpipe', this, { hasUnpiped: false });
        return this;
      }

      // Try to find the right one.
      const index = state.pipes.indexOf(dest);
      if (index === -1)
        return this;

      state.pipes.splice(index, 1);
      if (state.pipes.length === 0)
        this.pause();

      dest.emit('unpipe', this, unpipeInfo);

      return this;
    };

    // Set up data events if they are asked for
    // Ensure readable listeners eventually get something.
    Readable.prototype.on = function(ev, fn) {
      const res = Stream.prototype.on.call(this, ev, fn);
      const state = this._readableState;

      if (ev === 'data') {
        state[kState] |= kDataListening;

        // Update readableListening so that resume() may be a no-op
        // a few lines down. This is needed to support once('readable').
        state[kState] |= this.listenerCount('readable') > 0 ? kReadableListening : 0;

        // Try start flowing on next tick if stream isn't explicitly paused.
        if ((state[kState] & (kHasFlowing | kFlowing)) !== kHasFlowing) {
          this.resume();
        }
      } else if (ev === 'readable') {
        if ((state[kState] & (kEndEmitted | kReadableListening)) === 0) {
          state[kState] |= kReadableListening | kNeedReadable | kHasFlowing;
          state[kState] &= ~(kFlowing | kEmittedReadable);
          if (state.length) {
            emitReadable(this);
          } else {
            if ((state[kState] & kEofReadablePending) !== 0) {
              // The end-of-stream 'readable' emission was skipped because
              // nobody was listening when the stream ended (see onEofChunk):
              // emit it now.
              state[kState] &= ~kEofReadablePending;
              emitReadable(this);
            }
            if ((state[kState] & kReading) === 0) {
              process.nextTick(nReadingNextTick, this);
            }
          }
        }
      }

      return res;
    };
    Readable.prototype.addListener = Readable.prototype.on;

    Readable.prototype.removeListener = function(ev, fn) {
      const state = this._readableState;

      const res = Stream.prototype.removeListener.call(this,
                                                       ev, fn);

      if (ev === 'readable') {
        // We need to check if there is someone still listening to
        // readable and reset the state. However this needs to happen
        // after readable has been emitted but before I/O (nextTick) to
        // support once('readable', fn) cycles. This means that calling
        // resume within the same tick will have no
        // effect.
        process.nextTick(updateReadableListening, this);
      } else if (ev === 'data' && this.listenerCount('data') === 0) {
        state[kState] &= ~kDataListening;
      }

      return res;
    };
    Readable.prototype.off = Readable.prototype.removeListener;

    Readable.prototype.removeAllListeners = function(ev) {
      const res = Stream.prototype.removeAllListeners.apply(this,
                                                            arguments);

      if (ev === 'readable' || ev === undefined) {
        // We need to check if there is someone still listening to
        // readable and reset the state. However this needs to happen
        // after readable has been emitted but before I/O (nextTick) to
        // support once('readable', fn) cycles. This means that calling
        // resume within the same tick will have no
        // effect.
        process.nextTick(updateReadableListening, this);
      }

      return res;
    };

    function updateReadableListening(self) {
      const state = self._readableState;

      if (self.listenerCount('readable') > 0) {
        state[kState] |= kReadableListening;
      } else {
        state[kState] &= ~kReadableListening;
      }

      if ((state[kState] & (kHasPaused | kPaused | kResumeScheduled)) === (kHasPaused | kResumeScheduled)) {
        // Flowing needs to be set to true now, otherwise
        // the upcoming resume will not flow.
        state[kState] |= kHasFlowing | kFlowing;

        // Crude way to check if we should resume.
      } else if ((state[kState] & kDataListening) !== 0) {
        self.resume();
      } else if ((state[kState] & kReadableListening) === 0) {
        state[kState] &= ~(kHasFlowing | kFlowing);
      }
    }

    function nReadingNextTick(self) {
      self.read(0);
    }

    // pause() and resume() are remnants of the legacy readable stream API
    // If the user uses them, then switch into old mode.
    Readable.prototype.resume = function() {
      const state = this._readableState;
      if ((state[kState] & kFlowing) === 0) {
        // We flow only if there is no one listening
        // for readable, but we still have to call
        // resume().
        state[kState] |= kHasFlowing;
        if ((state[kState] & kReadableListening) === 0) {
          state[kState] |= kFlowing;
        } else {
          state[kState] &= ~kFlowing;
        }
        resume(this, state);
      }
      state[kState] |= kHasPaused;
      state[kState] &= ~kPaused;
      return this;
    };

    function resume(stream, state) {
      if ((state[kState] & kResumeScheduled) === 0) {
        state[kState] |= kResumeScheduled;
        process.nextTick(resume_, stream, state);
      }
    }

    function resume_(stream, state) {
      if ((state[kState] & kReading) === 0) {
        stream.read(0);
      }

      state[kState] &= ~kResumeScheduled;
      stream.emit('resume');
      flow(stream);
      if ((state[kState] & (kFlowing | kReading)) === kFlowing)
        stream.read(0);
    }

    Readable.prototype.pause = function() {
      const state = this._readableState;
      if ((state[kState] & (kHasFlowing | kFlowing)) !== kHasFlowing) {
        state[kState] |= kHasFlowing;
        state[kState] &= ~kFlowing;
        this.emit('pause');
      }
      state[kState] |= kHasPaused | kPaused;
      return this;
    };

    function flow(stream) {
      const state = stream._readableState;
      while ((state[kState] & kFlowing) !== 0 && stream.read() !== null);
    }

    // Wrap an old-style stream as the async data source.
    // This is *not* part of the readable stream interface.
    // It is an ugly unfortunate mess of history.
    Readable.prototype.wrap = function(stream) {
      let paused = false;

      // TODO (ronag): Should this.destroy(err) emit
      // 'error' on the wrapped stream? Would require
      // a static factory method, e.g. Readable.wrap(stream).

      stream.on('data', (chunk) => {
        if (!this.push(chunk) && stream.pause) {
          paused = true;
          stream.pause();
        }
      });

      stream.on('end', () => {
        this.push(null);
      });

      stream.on('error', (err) => {
        errorOrDestroy(this, err);
      });

      stream.on('close', () => {
        this.destroy();
      });

      stream.on('destroy', () => {
        this.destroy();
      });

      this._read = () => {
        if (paused && stream.resume) {
          paused = false;
          stream.resume();
        }
      };

      // Proxy all the other methods. Important when wrapping filters and duplexes.
      const streamKeys = Object.keys(stream);
      for (let j = 0; j < streamKeys.length; j++) {
        const i = streamKeys[j];
        if (this[i] === undefined && typeof stream[i] === 'function') {
          this[i] = stream[i].bind(stream);
        }
      }

      return this;
    };

    Readable.prototype[Symbol.asyncIterator] = function() {
      return streamToAsyncIterator(this);
    };

    Readable.prototype.iterator = function(options) {
      if (options !== undefined) {
        validateObject(options, 'options');
      }
      return streamToAsyncIterator(this, options);
    };

    function streamToAsyncIterator(stream, options) {
      if (typeof stream.read !== 'function') {
        stream = Readable.wrap(stream, { objectMode: true });
      }

      const iter = createAsyncIterator(stream, options);
      iter.stream = stream;
      return iter;
    }

    async function* createAsyncIterator(stream, options) {
      let callback = nop;

      function next(resolve) {
        if (this === stream) {
          callback();
          callback = nop;
        } else {
          callback = resolve;
        }
      }

      stream.on('readable', next);

      let error;
      const cleanup = eos(stream, { writable: false }, (err) => {
        error = err ? aggregateTwoErrors(error, err) : null;
        callback();
        callback = nop;
      });

      try {
        while (true) {
          const chunk = stream.destroyed ? null : stream.read();
          if (chunk !== null) {
            yield chunk;
          } else if (error) {
            throw error;
          } else if (error === null) {
            return;
          } else {
            await new Promise(next);
          }
        }
      } catch (err) {
        error = aggregateTwoErrors(error, err);
        throw error;
      } finally {
        const preserveHalfOpenDuplex =
          error === null &&
          stream.allowHalfOpen === true &&
          stream.writable === true &&
          stream.writableEnded !== true;

        if (
          (error || options?.destroyOnReturn !== false) &&
          (error === undefined || stream._readableState.autoDestroy) &&
          !preserveHalfOpenDuplex
        ) {
          destroyer(stream, null);
        } else {
          stream.off('readable', next);
          cleanup();
        }
      }
    }

    // Making it explicit these properties are not enumerable
    // because otherwise some prototype manipulation in
    // userland will fail.
    Object.defineProperties(Readable.prototype, {
      readable: {
        __proto__: null,
        get() {
          const r = this._readableState;
          // r.readable === false means that this is part of a Duplex stream
          // where the readable side was disabled upon construction.
          // Compat. The user might manually disable readable side through
          // deprecated setter.
          return !!r && r.readable !== false && !r.destroyed && !r.errorEmitted &&
            !r.endEmitted;
        },
        set(val) {
          // Backwards compat.
          if (this._readableState) {
            this._readableState.readable = !!val;
          }
        },
      },

      readableDidRead: {
        __proto__: null,
        enumerable: false,
        get: function() {
          return this._readableState.dataEmitted;
        },
      },

      readableAborted: {
        __proto__: null,
        enumerable: false,
        get: function() {
          return !!(
            this._readableState.readable !== false &&
            (this._readableState.destroyed || this._readableState.errored) &&
            !this._readableState.endEmitted
          );
        },
      },

      readableHighWaterMark: {
        __proto__: null,
        enumerable: false,
        get: function() {
          return this._readableState.highWaterMark;
        },
      },

      readableBuffer: {
        __proto__: null,
        enumerable: false,
        get: function() {
          return this._readableState?.buffer;
        },
      },

      readableFlowing: {
        __proto__: null,
        enumerable: false,
        get: function() {
          return this._readableState.flowing;
        },
        set: function(state) {
          if (this._readableState) {
            this._readableState.flowing = state;
          }
        },
      },

      readableLength: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState.length;
        },
      },

      readableObjectMode: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState ? this._readableState.objectMode : false;
        },
      },

      readableEncoding: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState ? this._readableState.encoding : null;
        },
      },

      errored: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState ? this._readableState.errored : null;
        },
      },

      closed: {
        __proto__: null,
        get() {
          return this._readableState ? this._readableState.closed : false;
        },
      },

      destroyed: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState ? this._readableState.destroyed : false;
        },
        set(value) {
          // We ignore the value if the stream
          // has not been initialized yet.
          if (!this._readableState) {
            return;
          }

          // Backward compatibility, the user is explicitly
          // managing destroyed.
          this._readableState.destroyed = value;
        },
      },

      readableEnded: {
        __proto__: null,
        enumerable: false,
        get() {
          return this._readableState ? this._readableState.endEmitted : false;
        },
      },

    });

    Object.defineProperties(ReadableState.prototype, {
      // Legacy getter for `pipesCount`.
      pipesCount: {
        __proto__: null,
        get() {
          return this.pipes.length;
        },
      },

      // Legacy property for `paused`.
      paused: {
        __proto__: null,
        get() {
          return (this[kState] & kPaused) !== 0;
        },
        set(value) {
          this[kState] |= kHasPaused;
          if (value) {
            this[kState] |= kPaused;
          } else {
            this[kState] &= ~kPaused;
          }
        },
      },
    });

    // Pluck off n bytes from an array of buffers.
    // Length is the combined lengths of all the buffers in the list.
    // This function is designed to be inlinable, so please take care when making
    // changes to the function body.
    function fromList(n, state) {
      // `state.length` cannot change while this function runs (only the
      // caller updates it, after this returns) and the chunk lengths feeding
      // the copy loops cannot change across the copy calls, so every
      // repeated property load below is hoisted into a local.
      const stateLength = state.length;

      // nothing buffered.
      if (stateLength === 0)
        return null;

      let idx = state.bufferIndex;
      let ret;

      const buf = state.buffer;
      const len = buf.length;

      if ((state[kState] & kObjectMode) !== 0) {
        ret = buf[idx];
        buf[idx++] = null;
      } else if (!n || n >= stateLength) {
        // Read it all, truncate the list.
        if ((state[kState] & kDecoder) !== 0) {
          ret = '';
          while (idx < len) {
            ret += buf[idx];
            buf[idx++] = null;
          }
        } else if (len - idx === 0) {
          ret = new FastBuffer();
        } else if (len - idx === 1) {
          ret = buf[idx];
          buf[idx++] = null;
        } else {
          ret = Buffer.allocUnsafe(stateLength);

          let i = 0;
          while (idx < len) {
            const data = buf[idx];
            ret.set(data, i);
            i += data.length;
            buf[idx++] = null;
          }
        }
      } else {
        const first = buf[idx];
        const firstLength = first.length;
        if (n < firstLength) {
          // `slice` is the same for buffers and strings.
          ret = first.slice(0, n);
          buf[idx] = first.slice(n);
        } else if (n === firstLength) {
          // First chunk is a perfect match.
          ret = first;
          buf[idx++] = null;
        } else if ((state[kState] & kDecoder) !== 0) {
          ret = '';
          while (idx < len) {
            const str = buf[idx];
            const strLength = str.length;
            if (n > strLength) {
              ret += str;
              n -= strLength;
              buf[idx++] = null;
            } else {
              if (n === strLength) {
                ret += str;
                buf[idx++] = null;
              } else {
                ret += str.slice(0, n);
                buf[idx] = str.slice(n);
              }
              break;
            }
          }
        } else {
          ret = Buffer.allocUnsafe(n);

          const retLen = n;
          while (idx < len) {
            const data = buf[idx];
            const dataLength = data.length;
            if (n > dataLength) {
              ret.set(data, retLen - n);
              n -= dataLength;
              buf[idx++] = null;
            } else {
              if (n === dataLength) {
                ret.set(data, retLen - n);
                buf[idx++] = null;
              } else {
                ret.set(new FastBuffer(data.buffer, data.byteOffset, n), retLen - n);
                buf[idx] = new FastBuffer(data.buffer, data.byteOffset + n, dataLength - n);
              }
              break;
            }
          }
        }
      }

      if (idx === len) {
        state.buffer.length = 0;
        state.bufferIndex = 0;
      } else if (idx > 1024) {
        state.buffer.splice(0, idx);
        state.bufferIndex = 0;
      } else {
        state.bufferIndex = idx;
      }

      return ret;
    }

    function endReadable(stream) {
      const state = stream._readableState;

      if ((state[kState] & (kEndEmitted | kEndScheduled)) === 0) {
        state[kState] |= kEnded | kEndScheduled;
        process.nextTick(endReadableNT, state, stream);
      }
    }

    function endReadableNT(state, stream) {

      // The scheduled tick is running; allow endReadable() to schedule again.
      // This matters both when the 'end' emission is skipped below (e.g. after
      // an unshift()) and when the stream is later reset for reuse
      // (see undestroy()), which clears kEndEmitted but not this flag.
      state[kState] &= ~kEndScheduled;

      // Check that we didn't get one last unshift.
      if ((state[kState] & (kErrored | kCloseEmitted | kEndEmitted)) === 0 && state.length === 0) {
        state[kState] |= kEndEmitted;
        stream.emit('end');

        if (stream.writable && stream.allowHalfOpen === false) {
          process.nextTick(endWritableNT, stream);
        } else if (state.autoDestroy) {
          // In case of duplex streams we need a way to detect
          // if the writable side is ready for autoDestroy as well.
          const wState = stream._writableState;
          const autoDestroy = !wState || (
            wState.autoDestroy &&
            // We don't expect the writable to ever 'finish'
            // if writable is explicitly set to false.
            (wState.finished || wState.writable === false)
          );

          if (autoDestroy) {
            stream.destroy();
          }
        }
      }
    }

    function endWritableNT(stream) {
      const writable = stream.writable && !stream.writableEnded &&
        !stream.destroyed;
      if (writable) {
        stream.end();
      }
    }

    Readable.wrap = function(src, options) {
      return new Readable({
        objectMode: src.readableObjectMode ?? src.objectMode ?? true,
        ...options,
        destroy(err, callback) {
          destroyer(src, err);
          callback(err);
        },
      }).wrap(src);
    };

    return Readable;
  })();

  // ---- lib/internal/streams/writable.js ----

  let fastWrites;
  const Writable = (() => {
    Writable.WritableState = WritableState;

    inherit(Writable, Stream);

    const kOnFinishedValue = Symbol('kOnFinishedValue');
    const kErroredValue = Symbol('kErroredValue');
    const kDefaultEncodingValue = Symbol('kDefaultEncodingValue');
    const kWriteCbValue = Symbol('kWriteCbValue');
    const kAfterWriteTickInfoValue = Symbol('kAfterWriteTickInfoValue');
    const kBufferedValue = Symbol('kBufferedValue');

    const kSync = 1 << 9;
    const kFinalCalled = 1 << 10;
    const kNeedDrain = 1 << 11;
    const kEnding = 1 << 12;
    const kFinished = 1 << 13;
    const kDecodeStrings = 1 << 14;
    const kWriting = 1 << 15;
    const kBufferProcessing = 1 << 16;
    const kPrefinished = 1 << 17;
    const kAllBuffers = 1 << 18;
    const kAllNoop = 1 << 19;
    const kOnFinished = 1 << 20;
    const kHasWritable = 1 << 21;
    const kWritable = 1 << 22;
    const kCorked = 1 << 23;
    const kDefaultUTF8Encoding = 1 << 24;
    const kWriteCb = 1 << 25;
    const kExpectWriteCb = 1 << 26;
    const kAfterWriteTickInfo = 1 << 27;
    const kAfterWritePending = 1 << 28;
    const kBuffered = 1 << 29;
    const kEnded = 1 << 30;

    // ep9: a stream of the process (lib/tty.js) whose file takes a text at once has this bit, and
    // state[kFastFile] = { own, write, tick }: write(chunk) is a host function that gives true if all of the
    // chunk is written, else false, and then _write goes its usual way with the same chunk. It is used while the
    // stream is quiet (kFastMask) and its _write is `own`: the state before and after such a write is the same,
    // so nobody can see that the steps of a write are left out. `tick`: what kAfterWriteTickInfoValue is for
    // the usual way, until the first write that goes that way.
    const kFast = 1 << 31;
    const kFastFile = Symbol('kFastFile');
    const kFastReady = kFast | kConstructed | kDefaultUTF8Encoding;
    const kFastMask = kFastReady | kObjectMode | kDestroyed | kErrored | kEnding | kWriting | kCorked |
      kBuffered | kNeedDrain;

    // TODO(benjamingr) it is likely slower to do it this way than with free functions
    function makeBitMapDescriptor(bit) {
      return {
        enumerable: false,
        get() { return (this[kState] & bit) !== 0; },
        set(value) {
          if (value) this[kState] |= bit;
          else this[kState] &= ~bit;
        },
      };
    }
    Object.defineProperties(WritableState.prototype, {
      // Object stream flag to indicate whether or not this stream
      // contains buffers or objects.
      objectMode: makeBitMapDescriptor(kObjectMode),

      // if _final has been called.
      finalCalled: makeBitMapDescriptor(kFinalCalled),

      // drain event flag.
      needDrain: makeBitMapDescriptor(kNeedDrain),

      // At the start of calling end()
      ending: makeBitMapDescriptor(kEnding),

      // When end() has been called, and returned.
      ended: makeBitMapDescriptor(kEnded),

      // When 'finish' is emitted.
      finished: makeBitMapDescriptor(kFinished),

      // Has it been destroyed.
      destroyed: makeBitMapDescriptor(kDestroyed),

      // Should we decode strings into buffers before passing to _write?
      // this is here so that some node-core streams can optimize string
      // handling at a lower level.
      decodeStrings: makeBitMapDescriptor(kDecodeStrings),

      // A flag to see when we're in the middle of a write.
      writing: makeBitMapDescriptor(kWriting),

      // A flag to be able to tell if the onwrite cb is called immediately,
      // or on a later tick.  We set this to true at first, because any
      // actions that shouldn't happen until "later" should generally also
      // not happen before the first write call.
      sync: makeBitMapDescriptor(kSync),

      // A flag to know if we're processing previously buffered items, which
      // may call the _write() callback in the same tick, so that we don't
      // end up in an overlapped onwrite situation.
      bufferProcessing: makeBitMapDescriptor(kBufferProcessing),

      // Stream is still being constructed and cannot be
      // destroyed until construction finished or failed.
      // Async construction is opt in, therefore we start as
      // constructed.
      constructed: makeBitMapDescriptor(kConstructed),

      // Emit prefinish if the only thing we're waiting for is _write cbs
      // This is relevant for synchronous Transform streams.
      prefinished: makeBitMapDescriptor(kPrefinished),

      // True if the error was already emitted and should not be thrown again.
      errorEmitted: makeBitMapDescriptor(kErrorEmitted),

      // Should close be emitted on destroy. Defaults to true.
      emitClose: makeBitMapDescriptor(kEmitClose),

      // Should .destroy() be called after 'finish' (and potentially 'end').
      autoDestroy: makeBitMapDescriptor(kAutoDestroy),

      // Indicates whether the stream has finished destroying.
      closed: makeBitMapDescriptor(kClosed),

      // True if close has been emitted or would have been emitted
      // depending on emitClose.
      closeEmitted: makeBitMapDescriptor(kCloseEmitted),

      allBuffers: makeBitMapDescriptor(kAllBuffers),
      allNoop: makeBitMapDescriptor(kAllNoop),

      // Indicates whether the stream has errored. When true all write() calls
      // should return false. This is needed since when autoDestroy
      // is disabled we need a way to tell whether the stream has failed.
      // This is/should be a cold path.
      errored: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kErrored) !== 0 ? this[kErroredValue] : null; },
        set(value) {
          if (value) {
            this[kErroredValue] = value;
            this[kState] |= kErrored;
          } else {
            this[kState] &= ~kErrored;
          }
        },
      },

      writable: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kHasWritable) !== 0 ? (this[kState] & kWritable) !== 0 : undefined; },
        set(value) {
          if (value == null) {
            this[kState] &= ~(kHasWritable | kWritable);
          } else if (value) {
            this[kState] |= (kHasWritable | kWritable);
          } else {
            this[kState] |= kHasWritable;
            this[kState] &= ~kWritable;
          }
        },
      },

      defaultEncoding: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kDefaultUTF8Encoding) !== 0 ? 'utf8' : this[kDefaultEncodingValue]; },
        set(value) {
          if (value === 'utf8' || value === 'utf-8') {
            this[kState] |= kDefaultUTF8Encoding;
          } else {
            this[kState] &= ~kDefaultUTF8Encoding;
            this[kDefaultEncodingValue] = value;
          }
        },
      },

      // The callback that the user supplies to write(chunk, encoding, cb).
      writecb: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kWriteCb) !== 0 ? this[kWriteCbValue] : nop; },
        set(value) {
          this[kWriteCbValue] = value;
          if (value) {
            this[kState] |= kWriteCb;
          } else {
            this[kState] &= ~kWriteCb;
          }
        },
      },

      // Storage for data passed to the afterWrite() callback in case of
      // synchronous _write() completion.
      afterWriteTickInfo: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kAfterWriteTickInfo) !== 0 ? this[kAfterWriteTickInfoValue] : null; },
        set(value) {
          this[kAfterWriteTickInfoValue] = value;
          if (value) {
            this[kState] |= kAfterWriteTickInfo;
          } else {
            this[kState] &= ~kAfterWriteTickInfo;
          }
        },
      },

      buffered: {
        __proto__: null,
        enumerable: false,
        get() { return (this[kState] & kBuffered) !== 0 ? this[kBufferedValue] : []; },
        set(value) {
          this[kBufferedValue] = value;
          if (value) {
            this[kState] |= kBuffered;
          } else {
            this[kState] &= ~kBuffered;
          }
        },
      },

    });

    function WritableState(options, stream, isDuplex) {
      // Bit map field to store WritableState more efficiently with 1 bit per field
      // instead of a V8 slot per field.
      this[kState] = kSync | kConstructed | kEmitClose | kAutoDestroy;

      if (options?.objectMode)
        this[kState] |= kObjectMode;

      if (isDuplex && options?.writableObjectMode)
        this[kState] |= kObjectMode;

      // The point at which write() starts returning false
      // Note: 0 is a valid value, means that we always return false if
      // the entire buffer is not flushed immediately on write().
      this.highWaterMark = options ?
        getHighWaterMark(this, options, 'writableHighWaterMark', isDuplex) :
        getDefaultHighWaterMark(false);

      if (!options || options.decodeStrings !== false) this[kState] |= kDecodeStrings;

      // Should close be emitted on destroy. Defaults to true.
      if (options && options.emitClose === false) this[kState] &= ~kEmitClose;

      // Should .destroy() be called after 'end' (and potentially 'finish').
      if (options && options.autoDestroy === false) this[kState] &= ~kAutoDestroy;

      // Crypto is kind of old and crusty.  Historically, its default string
      // encoding is 'binary' so we have to make this configurable.
      // Everything else in the universe uses 'utf8', though.
      const defaultEncoding = options ? options.defaultEncoding : null;
      if (defaultEncoding == null || defaultEncoding === 'utf8' || defaultEncoding === 'utf-8') {
        this[kState] |= kDefaultUTF8Encoding;
      } else if (Buffer.isEncoding(defaultEncoding)) {
        this[kState] &= ~kDefaultUTF8Encoding;
        this[kDefaultEncodingValue] = defaultEncoding;
      } else {
        throw new ERR_UNKNOWN_ENCODING(defaultEncoding);
      }

      // Not an actual buffer we keep track of, but a measurement
      // of how much we're waiting to get pushed to some underlying
      // socket or file.
      this.length = 0;

      // When true all writes will be buffered until .uncork() call.
      this.corked = 0;

      // The callback that's passed to _write(chunk, cb).
      this.onwrite = (er) => onwrite(stream, er);

      // The amount that is being written when _write is called.
      this.writelen = 0;

      resetBuffer(this);

      // Number of pending user-supplied write callbacks
      // this must be 0 before 'finish' can be emitted.
      this.pendingcb = 0;
    }

    function resetBuffer(state) {
      state[kBufferedValue] = null;
      state.bufferedIndex = 0;
      state[kState] |= kAllBuffers | kAllNoop;
      state[kState] &= ~kBuffered;
    }

    WritableState.prototype.getBuffer = function getBuffer() {
      return (this[kState] & kBuffered) === 0 ? [] : this.buffered.slice(this.bufferedIndex);
    };

    Object.defineProperty(WritableState.prototype, 'bufferedRequestCount', {
      __proto__: null,
      get() {
        return (this[kState] & kBuffered) === 0 ? 0 : this[kBufferedValue].length - this.bufferedIndex;
      },
    });

    WritableState.prototype[kOnConstructed] = function onConstructed(stream) {
      if ((this[kState] & kWriting) === 0) {
        clearBuffer(stream, this);
      }

      if ((this[kState] & kEnding) !== 0) {
        finishMaybe(stream, this);
      }
    };

    function Writable(options) {
      if (!(this instanceof Writable))
        return new Writable(options);

      this._events ??= {
        close: undefined,
        error: undefined,
        prefinish: undefined,
        finish: undefined,
        drain: undefined,
      };

      this._writableState = new WritableState(options, this, false);

      if (options) {
        if (typeof options.write === 'function')
          this._write = options.write;

        if (typeof options.writev === 'function')
          this._writev = options.writev;

        if (typeof options.destroy === 'function')
          this._destroy = options.destroy;

        if (typeof options.final === 'function')
          this._final = options.final;

        if (typeof options.construct === 'function')
          this._construct = options.construct;

        if (options.signal)
          addAbortSignal(options.signal, this);
      }

      Stream.call(this, options);

      if (this._construct != null) {
        construct(this, () => {
          this._writableState[kOnConstructed](this);
        });
      }
    }

    Object.defineProperty(Writable, Symbol.hasInstance, {
      __proto__: null,
      value: {
        [Symbol.hasInstance](instance) {
          if (Function.prototype[Symbol.hasInstance].call(this, instance)) return true;
          if (this !== Writable) return false;

          return instance && instance._writableState instanceof WritableState;
        },
      }[Symbol.hasInstance],
    });

    // Otherwise people can pipe Writable streams, which is just wrong.
    Writable.prototype.pipe = function() {
      errorOrDestroy(this, new ERR_STREAM_CANNOT_PIPE());
    };

    function _write(stream, chunk, encoding, cb) {
      const state = stream._writableState;

      if (cb == null || typeof cb !== 'function') {
        cb = nop;
      }

      if (chunk === null) {
        throw new ERR_STREAM_NULL_VALUES();
      }

      if ((state[kState] & kObjectMode) === 0) {
        if (!encoding) {
          encoding = (state[kState] & kDefaultUTF8Encoding) !== 0 ? 'utf8' : state.defaultEncoding;
        } else if (encoding !== 'buffer' && !Buffer.isEncoding(encoding)) {
          throw new ERR_UNKNOWN_ENCODING(encoding);
        }

        if (typeof chunk === 'string') {
          if (encoding === 'buffer') {
            throw new ERR_UNKNOWN_ENCODING(encoding);
          }
          if ((state[kState] & kDecodeStrings) !== 0) {
            chunk = Buffer.from(chunk, encoding);
            encoding = 'buffer';
          }
        } else if (chunk instanceof Buffer) {
          encoding = 'buffer';
        } else if (Stream._isArrayBufferView(chunk)) {
          chunk = Stream._uint8ArrayToBuffer(chunk);
          encoding = 'buffer';
        } else {
          throw new ERR_INVALID_ARG_TYPE(
            'chunk', ['string', 'Buffer', 'TypedArray', 'DataView'], chunk);
        }
      }

      let err;
      if ((state[kState] & kEnding) !== 0) {
        err = new ERR_STREAM_WRITE_AFTER_END();
      } else if ((state[kState] & kDestroyed) !== 0) {
        err = new ERR_STREAM_DESTROYED('write');
      }

      if (err) {
        process.nextTick(cb, err);
        errorOrDestroy(stream, err, true);
        return err;
      }

      if ((state[kState] & kFast) !== 0 && state[kFastFile].tick !== undefined) {
        state[kAfterWriteTickInfoValue] = state[kFastFile].tick;
        state[kFastFile].tick = undefined;
        state[kState] |= (kAfterWritePending | kAfterWriteTickInfo);
      }

      state.pendingcb++;
      return writeOrBuffer(stream, state, chunk, encoding, cb);
    }

    Writable.prototype.write = function(chunk, encoding, cb) {
      const state = this._writableState;
      if ((state?.[kState] & kFastMask) === kFastReady && (typeof chunk === 'string' || typeof chunk === 'object') &&
          (encoding === undefined || encoding === 'utf8' || typeof encoding === 'function')) {
        const file = state[kFastFile];
        if (this._write === file.own && file.write(chunk)) {
          if (typeof encoding === 'function') cb = encoding;
          if (typeof cb === 'function') afterFastWrite(this, state, file, cb);
          return true;
        }
      }

      if (encoding != null && typeof encoding === 'function') {
        cb = encoding;
        encoding = null;
      }

      return _write(this, chunk, encoding, cb) === true;
    };

    Writable.prototype.cork = function() {
      const state = this._writableState;

      state[kState] |= kCorked;
      state.corked++;
    };

    Writable.prototype.uncork = function() {
      const state = this._writableState;

      if (state.corked) {
        state.corked--;

        if (!state.corked) {
          state[kState] &= ~kCorked;
        }

        if ((state[kState] & kWriting) === 0)
          clearBuffer(this, state);
      }
    };

    Writable.prototype.setDefaultEncoding = function setDefaultEncoding(encoding) {
      // node::ParseEncoding() requires lower case.
      if (typeof encoding === 'string')
        encoding = encoding.toLowerCase();
      if (!Buffer.isEncoding(encoding))
        throw new ERR_UNKNOWN_ENCODING(encoding);
      this._writableState.defaultEncoding = encoding;
      return this;
    };

    // If we're already writing something, then just put this
    // in the queue, and wait our turn.  Otherwise, call _write
    // If we return false, then we need a drain event, so set that flag.
    function writeOrBuffer(stream, state, chunk, encoding, callback) {
      const len = (state[kState] & kObjectMode) !== 0 ? 1 : chunk.length;

      state.length += len;

      if ((state[kState] & (kWriting | kErrored | kCorked | kConstructed)) !== kConstructed) {
        if ((state[kState] & kBuffered) === 0) {
          state[kState] |= kBuffered;
          state[kBufferedValue] = [];
        }

        state[kBufferedValue].push({ chunk, encoding, callback });
        if ((state[kState] & kAllBuffers) !== 0 && encoding !== 'buffer') {
          state[kState] &= ~kAllBuffers;
        }
        if ((state[kState] & kAllNoop) !== 0 && callback !== nop) {
          state[kState] &= ~kAllNoop;
        }
      } else {
        state.writelen = len;
        if (callback !== nop) {
          state.writecb = callback;
        }
        state[kState] |= kWriting | kSync | kExpectWriteCb;
        stream._write(chunk, encoding, state.onwrite);
        state[kState] &= ~kSync;
      }

      const ret = state.length < state.highWaterMark || state.length === 0;

      if (!ret) {
        state[kState] |= kNeedDrain;
      }

      // Return false if errored or destroyed in order to break
      // any synchronous while(stream.write(data)) loops.
      return ret && (state[kState] & (kDestroyed | kErrored)) === 0;
    }

    function doWrite(stream, state, writev, len, chunk, encoding, cb) {
      state.writelen = len;
      if (cb !== nop) {
        state.writecb = cb;
      }
      state[kState] |= kWriting | kSync | kExpectWriteCb;
      if ((state[kState] & kDestroyed) !== 0)
        state.onwrite(new ERR_STREAM_DESTROYED('write'));
      else if (writev)
        stream._writev(chunk, state.onwrite);
      else
        stream._write(chunk, encoding, state.onwrite);
      state[kState] &= ~kSync;
    }

    function onwriteError(stream, state, er, cb) {
      --state.pendingcb;

      cb(er);
      // Ensure callbacks are invoked even when autoDestroy is
      // not enabled. Passing `er` here doesn't make sense since
      // it's related to one specific write, not to the buffered
      // writes.
      errorBuffer(state);
      // This can emit error, but error must always follow cb.
      errorOrDestroy(stream, er);
    }

    function onwrite(stream, er) {
      const state = stream._writableState;

      if ((state[kState] & kExpectWriteCb) === 0) {
        errorOrDestroy(stream, new ERR_MULTIPLE_CALLBACK());
        return;
      }

      const sync = (state[kState] & kSync) !== 0;
      const cb = (state[kState] & kWriteCb) !== 0 ? state[kWriteCbValue] : nop;

      state.writecb = null;
      state[kState] &= ~(kWriting | kExpectWriteCb);
      state.length -= state.writelen;
      state.writelen = 0;

      if (er) {
        // Avoid V8 leak, https://github.com/nodejs/node/pull/34103#issuecomment-652002364
        er.stack; // eslint-disable-line no-unused-expressions

        if ((state[kState] & kErrored) === 0) {
          state[kErroredValue] = er;
          state[kState] |= kErrored;
        }

        // In case of duplex streams we need to notify the readable side of the
        // error.
        if (stream._readableState && !stream._readableState.errored) {
          stream._readableState.errored = er;
        }

        if (sync) {
          process.nextTick(onwriteError, stream, state, er, cb);
        } else {
          onwriteError(stream, state, er, cb);
        }
      } else {
        if ((state[kState] & kBuffered) !== 0) {
          clearBuffer(stream, state);
        }

        if (sync) {
          const needDrain = (state[kState] & kNeedDrain) !== 0 && state.length === 0;
          const needTick = needDrain || (state[kState] & kDestroyed !== 0) || cb !== nop;

          // It is a common case that the callback passed to .write() is always
          // the same. In that case, we do not schedule a new nextTick(), but
          // rather just increase a counter, to improve performance and avoid
          // memory allocations.
          if (cb === nop) {
            if ((state[kState] & kAfterWritePending) === 0 && needTick) {
              process.nextTick(afterWrite, stream, state, 1, cb);
              state[kState] |= kAfterWritePending;
            } else {
              state.pendingcb--;
              if ((state[kState] & kEnding) !== 0) {
                finishMaybe(stream, state, true);
              }
            }
          } else if ((state[kState] & kAfterWriteTickInfo) !== 0 &&
                     state[kAfterWriteTickInfoValue].cb === cb) {
            state[kAfterWriteTickInfoValue].count++;
          } else if (needTick) {
            state[kAfterWriteTickInfoValue] = { count: 1, cb, stream, state };
            process.nextTick(afterWriteTick, state[kAfterWriteTickInfoValue]);
            state[kState] |= (kAfterWritePending | kAfterWriteTickInfo);
          } else {
            state.pendingcb--;
            if ((state[kState] & kEnding) !== 0) {
              finishMaybe(stream, state, true);
            }
          }
        } else {
          afterWrite(stream, state, 1, cb);
        }
      }
    }

    // ep9: what onwrite does for a write that ended at once and has a callback.
    function afterFastWrite(stream, state, file, cb) {
      state.pendingcb++;
      let { tick } = file;
      if (tick === undefined && (state[kState] & kAfterWriteTickInfo) !== 0) tick = state[kAfterWriteTickInfoValue];
      if (tick !== undefined && tick.cb === cb) {
        tick.count++;
      } else {
        tick = { count: 1, cb, stream, state, file };
        file.tick = tick;
        process.nextTick(afterFastTick, tick);
      }
    }

    function afterFastTick(tick) {
      const { stream, state, file, cb } = tick;
      file.tick = undefined;
      if ((state[kState] & (kAfterWritePending | kNeedDrain)) !== 0) {
        afterWriteTick(tick);
        return;
      }
      let { count } = tick;
      while (count-- > 0) {
        state.pendingcb--;
        cb(null);
      }
      if ((state[kState] & (kDestroyed | kEnding)) !== 0) afterWrite(stream, state, 0, cb);
    }

    // ep9: for the streams of the process (lib/tty.js, lib/process.js).
    fastWrites = {
      inherit,
      kState,
      kFastFile,
      kFastMask,
      kFastReady,
      write: Writable.prototype.write,
      // Texts for `stream` go to the host function `write` from now on; undefined: no longer.
      set(stream, write) {
        const state = stream._writableState;
        if (write === undefined) {
          state[kState] &= ~kFast;
          return;
        }
        Object.defineProperty(state, kFastFile, { __proto__: null, value: { own: stream._write, write, tick: undefined }, writable: true });
        state[kState] |= kFast;
      },
      // Takes out the chunks that wait in `stream`: the caller writes them, and their callbacks do not run.
      rest(stream) {
        const state = stream._writableState;
        if ((state[kState] & (kBuffered | kDestroyed | kErrored)) !== kBuffered || stream._write !== state[kFastFile]?.own) return [];
        const rest = state[kBufferedValue].slice(state.bufferedIndex);
        resetBuffer(state);
        return rest;
      },
      // True if the program has put another function in the place of write().
      changed: () => Writable.prototype.write !== fastWrites.write || Duplex.prototype.write !== fastWrites.write,
    };

    function afterWriteTick({ stream, state, count, cb }) {
      if ((state[kState] & kFast) !== 0) state[kFastFile].tick = undefined;
      state[kState] &= ~kAfterWriteTickInfo;
      state[kAfterWriteTickInfoValue] = null;
      return afterWrite(stream, state, count, cb);
    }

    function afterWrite(stream, state, count, cb) {
      state[kState] &= ~kAfterWritePending;

      const needDrain = (state[kState] & (kEnding | kNeedDrain | kDestroyed)) === kNeedDrain && state.length === 0;
      if (needDrain) {
        state[kState] &= ~kNeedDrain;
        stream.emit('drain');
      }

      while (count-- > 0) {
        state.pendingcb--;
        cb(null);
      }

      if ((state[kState] & kDestroyed) !== 0) {
        errorBuffer(state);
      }

      if ((state[kState] & kEnding) !== 0) {
        finishMaybe(stream, state, true);
      }
    }

    // If there's something in the buffer waiting, then invoke callbacks.
    function errorBuffer(state) {
      if ((state[kState] & kWriting) !== 0) {
        return;
      }

      if ((state[kState] & kBuffered) !== 0) {
        for (let n = state.bufferedIndex; n < state.buffered.length; ++n) {
          const { chunk, callback } = state[kBufferedValue][n];
          const len = (state[kState] & kObjectMode) !== 0 ? 1 : chunk.length;
          state.length -= len;
          callback(state.errored ?? new ERR_STREAM_DESTROYED('write'));
        }
      }

      callFinishedCallbacks(state, state.errored ?? new ERR_STREAM_DESTROYED('end'));

      resetBuffer(state);
    }

    // If there's something in the buffer waiting, then process it.
    function clearBuffer(stream, state) {
      if ((state[kState] & (kDestroyed | kBufferProcessing | kCorked | kBuffered | kConstructed)) !==
          (kBuffered | kConstructed)) {
        return;
      }

      const objectMode = (state[kState] & kObjectMode) !== 0;
      const { [kBufferedValue]: buffered, bufferedIndex } = state;
      const bufferedLength = buffered.length - bufferedIndex;

      if (!bufferedLength) {
        return;
      }

      let i = bufferedIndex;

      state[kState] |= kBufferProcessing;
      if (bufferedLength > 1 && stream._writev) {
        state.pendingcb -= bufferedLength - 1;

        const callback = (state[kState] & kAllNoop) !== 0 ? nop : (err) => {
          for (let n = i; n < buffered.length; ++n) {
            buffered[n].callback(err);
          }
        };
        // Make a copy of `buffered` if it's going to be used by `callback` above,
        // since `doWrite` will mutate the array.
        const chunks = (state[kState] & kAllNoop) !== 0 && i === 0 ?
          buffered : buffered.slice(i);
        chunks.allBuffers = (state[kState] & kAllBuffers) !== 0;

        doWrite(stream, state, true, state.length, chunks, '', callback);

        resetBuffer(state);
      } else {
        do {
          const { chunk, encoding, callback } = buffered[i];
          buffered[i++] = null;
          const len = objectMode ? 1 : chunk.length;
          doWrite(stream, state, false, len, chunk, encoding, callback);
        } while (i < buffered.length && (state[kState] & kWriting) === 0);

        if (i === buffered.length) {
          resetBuffer(state);
        } else if (i > 256 && i * 2 >= buffered.length) {
          buffered.splice(0, i);
          state.bufferedIndex = 0;
        } else {
          state.bufferedIndex = i;
        }
      }
      state[kState] &= ~kBufferProcessing;
    }

    Writable.prototype._write = function(chunk, encoding, cb) {
      if (this._writev) {
        this._writev([{ chunk, encoding }], cb);
      } else {
        throw new ERR_METHOD_NOT_IMPLEMENTED('_write()');
      }
    };

    Writable.prototype._writev = null;

    Writable.prototype.end = function(chunk, encoding, cb) {
      const state = this._writableState;

      if (typeof chunk === 'function') {
        cb = chunk;
        chunk = null;
        encoding = null;
      } else if (typeof encoding === 'function') {
        cb = encoding;
        encoding = null;
      }

      let err;

      if (chunk != null) {
        const ret = _write(this, chunk, encoding);
        if (ret instanceof Error) {
          err = ret;
        }
      }

      // .end() fully uncorks.
      if ((state[kState] & kCorked) !== 0) {
        state.corked = 1;
        this.uncork();
      }

      if (err) {
        // Do nothing...
      } else if ((state[kState] & (kEnding | kErrored)) === 0) {
        // This is forgiving in terms of unnecessary calls to end() and can hide
        // logic errors. However, usually such errors are harmless and causing a
        // hard error can be disproportionately destructive. It is not always
        // trivial for the user to determine whether end() needs to be called
        // or not.

        state[kState] |= kEnding;
        finishMaybe(this, state, true);
        state[kState] |= kEnded;
      } else if ((state[kState] & kFinished) !== 0) {
        err = new ERR_STREAM_ALREADY_FINISHED('end');
      } else if ((state[kState] & kDestroyed) !== 0) {
        err = new ERR_STREAM_DESTROYED('end');
      }

      if (typeof cb === 'function') {
        if (err) {
          process.nextTick(cb, err);
        } else if ((state[kState] & kErrored) !== 0) {
          process.nextTick(cb, state[kErroredValue]);
        } else if ((state[kState] & kFinished) !== 0) {
          process.nextTick(cb, null);
        } else {
          state[kState] |= kOnFinished;
          state[kOnFinishedValue] ??= [];
          state[kOnFinishedValue].push(cb);
        }
      }

      return this;
    };

    function needFinish(state) {
      return (
        // State is ended && constructed but not destroyed, finished, writing, errorEmitted or closedEmitted
        (state[kState] & (
          kEnding |
              kDestroyed |
              kConstructed |
              kFinished |
              kWriting |
              kErrorEmitted |
              kCloseEmitted |
              kErrored |
              kBuffered
        )) === (kEnding | kConstructed) && state.length === 0);
    }

    function onFinish(stream, state, err) {
      if ((state[kState] & kPrefinished) !== 0) {
        errorOrDestroy(stream, err ?? new ERR_MULTIPLE_CALLBACK());
        return;
      }
      state.pendingcb--;
      if (err) {
        callFinishedCallbacks(state, err);
        errorOrDestroy(stream, err, (state[kState] & kSync) !== 0);
      } else if (needFinish(state)) {
        state[kState] |= kPrefinished;
        stream.emit('prefinish');
        // Backwards compat. Don't check state.sync here.
        // Some streams assume 'finish' will be emitted
        // asynchronously relative to _final callback.
        state.pendingcb++;
        process.nextTick(finish, stream, state);
      }
    }

    function prefinish(stream, state) {
      if ((state[kState] & (kPrefinished | kFinalCalled)) !== 0) {
        return;
      }

      if (typeof stream._final === 'function' && (state[kState] & kDestroyed) === 0) {
        state[kState] |= kFinalCalled | kSync;
        state.pendingcb++;

        try {
          stream._final((err) => onFinish(stream, state, err));
        } catch (err) {
          onFinish(stream, state, err);
        }

        state[kState] &= ~kSync;
      } else {
        state[kState] |= kFinalCalled | kPrefinished;
        stream.emit('prefinish');
      }
    }

    function finishMaybe(stream, state, sync) {
      if (needFinish(state)) {
        prefinish(stream, state);
        if (state.pendingcb === 0) {
          if (sync) {
            state.pendingcb++;
            process.nextTick((stream, state) => {
              if (needFinish(state)) {
                finish(stream, state);
              } else {
                state.pendingcb--;
              }
            }, stream, state);
          } else if (needFinish(state)) {
            state.pendingcb++;
            finish(stream, state);
          }
        }
      }
    }

    function finish(stream, state) {
      state.pendingcb--;
      state[kState] |= kFinished;

      callFinishedCallbacks(state, null);

      stream.emit('finish');

      if ((state[kState] & kAutoDestroy) !== 0) {
        // In case of duplex streams we need a way to detect
        // if the readable side is ready for autoDestroy as well.
        const rState = stream._readableState;
        const autoDestroy = !rState || (
          rState.autoDestroy &&
          // We don't expect the readable to ever 'end'
          // if readable is explicitly set to false.
          (rState.endEmitted || rState.readable === false)
        );
        if (autoDestroy) {
          stream.destroy();
        }
      }
    }

    function callFinishedCallbacks(state, err) {
      if ((state[kState] & kOnFinished) === 0) {
        return;
      }

      const onfinishCallbacks = state[kOnFinishedValue];
      state[kOnFinishedValue] = null;
      state[kState] &= ~kOnFinished;
      for (let i = 0; i < onfinishCallbacks.length; i++) {
        onfinishCallbacks[i](err);
      }
    }

    Object.defineProperties(Writable.prototype, {
      closed: {
        __proto__: null,
        get() {
          return this._writableState ? (this._writableState[kState] & kClosed) !== 0 : false;
        },
      },

      destroyed: {
        __proto__: null,
        get() {
          return this._writableState ? (this._writableState[kState] & kDestroyed) !== 0 : false;
        },
        set(value) {
          // Backward compatibility, the user is explicitly managing destroyed.
          if (!this._writableState) return;

          if (value) this._writableState[kState] |= kDestroyed;
          else this._writableState[kState] &= ~kDestroyed;
        },
      },

      writable: {
        __proto__: null,
        get() {
          const w = this._writableState;
          // w.writable === false means that this is part of a Duplex stream
          // where the writable side was disabled upon construction.
          // Compat. The user might manually disable writable side through
          // deprecated setter.
          return !!w && w.writable !== false &&
            (w[kState] & (kEnding | kEnded | kDestroyed | kErrored)) === 0;
        },
        set(val) {
          // Backwards compatible.
          if (this._writableState) {
            this._writableState.writable = !!val;
          }
        },
      },

      writableFinished: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state ? (state[kState] & kFinished) !== 0 : false;
        },
      },

      writableObjectMode: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state ? (state[kState] & kObjectMode) !== 0 : false;
        },
      },

      writableBuffer: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state && state.getBuffer();
        },
      },

      writableEnded: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state ? (state[kState] & kEnding) !== 0 : false;
        },
      },

      writableNeedDrain: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state ? (state[kState] & (kDestroyed | kEnding | kNeedDrain)) === kNeedDrain : false;
        },
      },

      writableHighWaterMark: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state?.highWaterMark;
        },
      },

      writableCorked: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state ? state.corked : 0;
        },
      },

      writableLength: {
        __proto__: null,
        get() {
          const state = this._writableState;
          return state?.length;
        },
      },

      errored: {
        __proto__: null,
        enumerable: false,
        get() {
          const state = this._writableState;
          return state ? state.errored : null;
        },
      },

      writableAborted: {
        __proto__: null,
        get: function() {
          const state = this._writableState;
          return (
            (state[kState] & (kHasWritable | kWritable)) !== kHasWritable &&
            (state[kState] & (kDestroyed | kErrored)) !== 0 &&
            (state[kState] & kFinished) === 0
          );
        },
      },
    });

    Writable.prototype.destroy = function(err, cb) {
      const state = this._writableState;

      // Invoke pending callbacks.
      if ((state[kState] & (kBuffered | kOnFinished)) !== 0 && (state[kState] & kDestroyed) === 0) {
        process.nextTick(errorBuffer, state);
      }

      streamDestroy.call(this, err, cb);
      return this;
    };

    Writable.prototype._undestroy = undestroy;
    Writable.prototype._destroy = function(err, cb) {
      cb(err);
    };

    Writable.prototype[kRejection] = function(err) {
      this.destroy(err);
    };

    Writable.prototype[Symbol.asyncDispose] = async function() {
      let error;
      if (!this.destroyed) {
        error = this.writableFinished ? null : new AbortError();
        this.destroy(error);
      }
      await new Promise((resolve, reject) =>
        eos(this, (err) => (err && err.name !== 'AbortError' ? reject(err) : resolve(null))),
      );
    };

    return Writable;
  })();

  // ---- lib/internal/streams/duplex.js ----

  inherit(Duplex, Readable);

  {
    const keys = Object.keys(Writable.prototype);
    // Allow the keys array to be GC'ed.
    for (let i = 0; i < keys.length; i++) {
      const method = keys[i];
      Duplex.prototype[method] ||= Writable.prototype[method];
    }
  }

  // Use the `destroy` method of `Writable`.
  Duplex.prototype.destroy = Writable.prototype.destroy;

  function Duplex(options) {
    if (!(this instanceof Duplex))
      return new Duplex(options);

    this._events ??= {
      close: undefined,
      error: undefined,
      prefinish: undefined,
      finish: undefined,
      drain: undefined,
      data: undefined,
      end: undefined,
      readable: undefined,
    };

    this._readableState = new Readable.ReadableState(options, this, true);
    this._writableState = new Writable.WritableState(options, this, true);

    if (options) {
      this.allowHalfOpen = options.allowHalfOpen !== false;

      if (options.readable === false) {
        this._readableState.readable = false;
        this._readableState.ended = true;
        this._readableState.endEmitted = true;
      }

      if (options.writable === false) {
        this._writableState.writable = false;
        this._writableState.ending = true;
        this._writableState.ended = true;
        this._writableState.finished = true;
      }

      if (typeof options.read === 'function')
        this._read = options.read;

      if (typeof options.write === 'function')
        this._write = options.write;

      if (typeof options.writev === 'function')
        this._writev = options.writev;

      if (typeof options.destroy === 'function')
        this._destroy = options.destroy;

      if (typeof options.final === 'function')
        this._final = options.final;

      if (typeof options.construct === 'function')
        this._construct = options.construct;

      if (options.signal)
        addAbortSignal(options.signal, this);
    } else {
      this.allowHalfOpen = true;
    }

    Stream.call(this, options);

    if (this._construct != null) {
      construct(this, () => {
        this._readableState[kOnConstructed](this);
        this._writableState[kOnConstructed](this);
      });
    }
  }

  Object.defineProperties(Duplex.prototype, {
    writable:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writable') },
    writableHighWaterMark:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableHighWaterMark') },
    writableObjectMode:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableObjectMode') },
    writableBuffer:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableBuffer') },
    writableLength:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableLength') },
    writableFinished:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableFinished') },
    writableCorked:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableCorked') },
    writableEnded:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableEnded') },
    writableNeedDrain:
      { __proto__: null, ...Object.getOwnPropertyDescriptor(Writable.prototype, 'writableNeedDrain') },

    destroyed: {
      __proto__: null,
      get() {
        if (this._readableState === undefined ||
          this._writableState === undefined) {
          return false;
        }
        return this._readableState.destroyed && this._writableState.destroyed;
      },
      set(value) {
        // Backward compatibility, the user is explicitly
        // managing destroyed.
        if (this._readableState && this._writableState) {
          this._readableState.destroyed = value;
          this._writableState.destroyed = value;
        }
      },
    },
  });

  // ---- lib/internal/streams/transform.js ----

  Object.setPrototypeOf(Transform.prototype, Duplex.prototype);
  Object.setPrototypeOf(Transform, Duplex);

  const kCallback = Symbol('kCallback');

  function Transform(options) {
    if (!(this instanceof Transform))
      return new Transform(options);

    // TODO (ronag): This should preferably always be
    // applied but would be semver-major. Or even better;
    // make Transform a Readable with the Writable interface.
    const readableHighWaterMark = options ? getHighWaterMark(this, options, 'readableHighWaterMark', true) : null;
    if (readableHighWaterMark === 0) {
      // A Duplex will buffer both on the writable and readable side while
      // a Transform just wants to buffer hwm number of elements. To avoid
      // buffering twice we disable buffering on the writable side.
      options = {
        ...options,
        highWaterMark: null,
        readableHighWaterMark,
        writableHighWaterMark: options.writableHighWaterMark || 0,
      };
    }

    Duplex.call(this, options);

    // We have implemented the _read method, and done the other things
    // that Readable wants before the first _read call, so unset the
    // sync guard flag.
    this._readableState.sync = false;

    this[kCallback] = null;

    if (options) {
      if (typeof options.transform === 'function')
        this._transform = options.transform;

      if (typeof options.flush === 'function')
        this._flush = options.flush;
    }

    // When the writable side finishes, then flush out anything remaining.
    // Backwards compat. Some Transform streams incorrectly implement _final
    // instead of or in addition to _flush. By using 'prefinish' instead of
    // implementing _final we continue supporting this unfortunate use case.
    this.on('prefinish', prefinish);
  }

  function final(cb) {
    if (typeof this._flush === 'function' && !this.destroyed) {
      this._flush((er, data) => {
        if (er) {
          if (cb) {
            cb(er);
          } else {
            this.destroy(er);
          }
          return;
        }

        if (data != null) {
          this.push(data);
        }
        this.push(null);
        if (cb) {
          cb();
        }
      });
    } else {
      this.push(null);
      if (cb) {
        cb();
      }
    }
  }

  function prefinish() {
    if (this._final !== final) {
      final.call(this);
    }
  }

  Transform.prototype._final = final;

  Transform.prototype._transform = function(chunk, encoding, callback) {
    throw new ERR_METHOD_NOT_IMPLEMENTED('_transform()');
  };

  Transform.prototype._write = function(chunk, encoding, callback) {
    const rState = this._readableState;
    const wState = this._writableState;
    const length = rState.length;

    this._transform(chunk, encoding, (err, val) => {
      if (err) {
        callback(err);
        return;
      }

      if (val != null) {
        this.push(val);
      }

      if (rState.ended) {
        // If user has called this.push(null) we have to
        // delay the callback to properly propagate the new
        // state.
        process.nextTick(callback);
      } else if (
        wState.ended || // Backwards compat.
        length === rState.length || // Backwards compat.
        rState.length < rState.highWaterMark
      ) {
        callback();
      } else {
        this[kCallback] = callback;
      }
    });
  };

  Transform.prototype._read = function() {
    if (this[kCallback]) {
      const callback = this[kCallback];
      this[kCallback] = null;
      callback();
    }
  };

  // ---- lib/internal/streams/passthrough.js ----

  Object.setPrototypeOf(PassThrough.prototype, Transform.prototype);
  Object.setPrototypeOf(PassThrough, Transform);

  function PassThrough(options) {
    if (!(this instanceof PassThrough))
      return new PassThrough(options);

    Transform.call(this, options);
  }

  PassThrough.prototype._transform = function(chunk, encoding, cb) {
    cb(null, chunk);
  };

  // ---- lib/stream/consumers.js ----

  async function text(stream) {
    const dec = new n.TextDecoder();
    let str = '';
    for await (const chunk of stream) {
      if (typeof chunk === 'string')
        str += chunk;
      else
        str += dec.decode(chunk, { stream: true });
    }
    // Flush the streaming TextDecoder so that any pending
    // incomplete multibyte characters are handled.
    str += dec.decode(undefined, { stream: false });
    return str;
  }

  // ---- lib/stream.js ----

  Stream.isDestroyed = isDestroyed;
  Stream.isDisturbed = isDisturbed;
  Stream.isErrored = isErrored;
  Stream.isReadable = isReadable;
  Stream.isWritable = isWritable;
  Stream.Readable = Readable;
  Stream.Writable = Writable;
  Stream.Duplex = Duplex;
  Stream.Transform = Transform;
  Stream.PassThrough = PassThrough;
  // lib/stream_more.js, at the first use of one of its parts.
  let moreRecord;
  function more() {
    moreRecord ??= n.more({
      ERR_METHOD_NOT_IMPLEMENTED,
      ERR_STREAM_DESTROYED,
      ERR_STREAM_NULL_VALUES,
      ERR_STREAM_PREMATURE_CLOSE,
      PassThrough,
      Readable,
      addAbortListener,
      aggregateTwoErrors,
      destroyer,
      eos,
      isNodeStream,
      isReadable,
      isReadableFinished,
      isReadableNodeStream,
      isReadableStream,
      isTransformStream,
      isWebStream,
      once,
    });
    return moreRecord;
  }
  function pipeline(...streams) {
    return more().pipeline(...streams);
  }
  Readable.from = function(iterable, opts) {
    return more().from(Readable, iterable, opts);
  };
  // The exports of node:stream/promises.
  const promises = {
    finished(stream, opts) {
      return more().finished(stream, opts);
    },
    pipeline(...streams) {
      return more().pipelinePromise(...streams);
    },
  };

  Stream.pipeline = pipeline;
  Stream.addAbortSignal = addAbortSignal;
  Stream.finished = eos;
  Stream.destroy = destroyer;
  Stream.setDefaultHighWaterMark = setDefaultHighWaterMark;
  Stream.getDefaultHighWaterMark = getDefaultHighWaterMark;

  Object.defineProperty(Stream, 'promises', {
    __proto__: null,
    configurable: true,
    enumerable: true,
    get() {
      return promises;
    },
  });
  const customPromisify = Symbol.for('nodejs.util.promisify.custom');
  for (const [fn, name] of [[pipeline, 'pipeline'], [eos, 'finished']]) {
    Object.defineProperty(fn, customPromisify, {
      __proto__: null,
      enumerable: true,
      get() {
        return promises[name];
      },
    });
  }

  // Backwards-compat with node 0.4.x
  Stream.Stream = Stream;

  Stream._isArrayBufferView = isArrayBufferView;
  Stream._isUint8Array = isUint8Array;
  Stream._uint8ArrayToBuffer = function _uint8ArrayToBuffer(chunk) {
    return new FastBuffer(chunk.buffer, chunk.byteOffset, chunk.byteLength);
  };

  return { Stream, text, fastWrites };
})
