// Ported for ep9 from Node.js lib/internal/streams/{duplex,transform,passthrough}.js,
// lib/stream.js and lib/stream/consumers.js. Read from the sources in the node v24.22.1 binary
// (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// Legacy Stream, utils, addAbortSignal, state, WritableState, ReadableState, destroy, finished
// (eos), Writable, fastWrites and Readable (with lazy lib/stream_iter.ts) live in Rust
// (crates/ep9_rt/src/node/stream.rs and stream/*.rs).
// This file holds Duplex, Transform, PassThrough, text(), and the lazy more() bridge for sr-stream-3.
(function (n) {
  'use strict';

  const EE = n.load('node:events');
  const process = n.load('node:process');
  const { makeNodeErrorWithCode } = n.errors();
  const { addAbortListener } = EE;

  const {
    Stream,
    Writable,
    Readable,
    kOnConstructed,
    construct,
    destroyer,
    eos,
    addAbortSignal,
    getHighWaterMark,
    inherit,
    aggregateTwoErrors,
    once,
    isNodeStream,
    isReadable,
    isReadableFinished,
    isReadableNodeStream,
    isReadableStream,
    isTransformStream,
    isWebStream,
  } = n;

  const coded = (Base, key, text) =>
    makeNodeErrorWithCode(Base, key, (arg) => (arg === undefined ? text : text.replace('%s', () => String(arg))));
  const ERR_METHOD_NOT_IMPLEMENTED =
    coded(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The %s method is not implemented');
  const ERR_STREAM_DESTROYED =
    coded(Error, 'ERR_STREAM_DESTROYED', 'Cannot call %s after a stream was destroyed');
  const ERR_STREAM_NULL_VALUES =
    coded(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
  const ERR_STREAM_PREMATURE_CLOSE = coded(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close');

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

  // ---- lib/stream_more.js lazy bridge & promises ----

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
  function readableFrom(iterable, opts) {
    return more().from(Readable, iterable, opts);
  }
  // The exports of node:stream/promises.
  const promises = {
    finished(stream, opts) {
      return more().finished(stream, opts);
    },
    pipeline(...streams) {
      return more().pipelinePromise(...streams);
    },
  };

  return { Duplex, Transform, PassThrough, pipeline, promises, text, readableFrom };
})
