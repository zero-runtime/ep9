// Ported for ep9 from Node.js lib/fs.js (watchFile, unwatchFile) and lib/internal/fs/watchers.js (the
// class StatWatcher), with the poll of libuv's src/fs-poll.c. Read from the sources of node v24.22.1 (the
// e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// ep9 changes: no primordials and no internal modules; the poll is in JS: a stat in the next POLL phase,
// then a timer.
//
// The completion value is a function (n, checks, m, more) -> { fs }.
(function (n, checks, m, more) {
  'use strict';

  const { errors, getValidatedPath, lazyPath, validateUint32 } = checks;
  const { op } = more.inner;
  const EventEmitter = m.load('node:events');
  const process = n.process();

  // libuv's uv_fs_poll_t: calls `change(status, now, before)` with the numbers of a stat after each change.
  // The status is 0, or below 0 for a file that is not there.
  class Poll {
    #timer;
    #open = true;
    #ref = true;

    constructor(path, interval, bigint, change) {
      const zero = Array(18).fill(bigint ? 0n : 0);
      interval ||= 1;
      // 0: no stat yet; 1: the last one had a result; else the number of its error
      let state = 0;
      let last = zero;
      let start;
      const poll = () => {
        start = Date.now();
        op(() => n.stat(path, false, false, bigint), (err, now) => {
          if (!this.#open) return;
          if (err) {
            if (state !== err.errno) {
              state = err.errno;
              change(state, zero, last);
            }
          } else {
            const before = last;
            const differs = state < 0 || (state === 1 && !same(before, now));
            last = now;
            state = 1;
            if (differs) change(0, now, before);
          }
          if (!this.#open) return;
          const wait = interval - Math.max(0, Date.now() - start) % interval;
          // (a timer of JS has no longer time)
          this.#timer = m.setTimeout(poll, Math.min(wait, 2 ** 31 - 1));
          if (!this.#ref) m.refTimeout(this.#timer, false);
        });
      };
      poll();
    }

    ref() {
      this.#ref = true;
      if (this.#timer) m.refTimeout(this.#timer, true);
    }

    unref() {
      this.#ref = false;
      if (this.#timer) m.refTimeout(this.#timer, false);
    }

    close() {
      this.#open = false;
      m.clearTimeout(this.#timer);
    }
  }

  // libuv's statbuf_eq: not the time of the last access, for one.
  const same = (a, b) => {
    for (let i = 0; i < 18; i++) {
      // (nlink, rdev, blksize, blocks, the 2 numbers of atime)
      if (![2, 5, 6, 9, 10, 11].includes(i) && a[i] !== b[i]) return false;
    }
    return true;
  };

  const kOldStatus = Symbol('kOldStatus');
  const kUseBigint = Symbol('kUseBigint');
  const kStart = Symbol('kFSStatWatcherStart');
  const kRefCount = Symbol('KFSStatWatcherRefCount');
  const kMaxRefCount = Symbol('KFSStatWatcherMaxRefCount');
  const kAddOrCleanRef = Symbol('kFSStatWatcherAddOrCleanRef');

  function emitStop(self) {
    self.emit('stop');
  }

  function StatWatcher(bigint) {
    EventEmitter.call(this);

    this._handle = null;
    this[kOldStatus] = -1;
    this[kUseBigint] = bigint;
    this[kRefCount] = 1;
    this[kMaxRefCount] = 1;
  }
  Object.setPrototypeOf(StatWatcher.prototype, EventEmitter.prototype);
  Object.setPrototypeOf(StatWatcher, EventEmitter);

  // This method is a noop if the watcher has already been started.
  StatWatcher.prototype[kStart] = function(filename, persistent, interval) {
    if (this._handle !== null)
      return;

    filename = getValidatedPath(filename, 'filename');
    validateUint32(interval, 'interval');
    this._handle = new Poll(filename, interval, !!this[kUseBigint], (status, now, before) => {
      if (this[kOldStatus] === -1 && status === -1 && now[2] === before[2]) return;
      this[kOldStatus] = status;
      this.emit('change', n.statsOf(now), n.statsOf(before));
    });
    if (!persistent)
      this.unref();
    this[kOldStatus] = -1;
  };

  // To maximize backward-compatibility for the end user,
  // a no-op stub method has been added instead of
  // totally removing StatWatcher.prototype.start.
  // This should not be documented.
  StatWatcher.prototype.start = () => {};

  // This method is a noop if the watcher has not been started.
  StatWatcher.prototype.stop = function() {
    if (this._handle === null)
      return;

    process.nextTick(emitStop, this);
    this._handle.close();
    this._handle = null;
  };

  // Clean up or add ref counters.
  StatWatcher.prototype[kAddOrCleanRef] = function(operate) {
    if (operate === 'add') {
      // Add a Ref
      this[kRefCount]++;
      this[kMaxRefCount]++;
    } else if (operate === 'clean') {
      // Clean up a single
      this[kMaxRefCount]--;
      this.unref();
    } else if (operate === 'cleanAll') {
      // Clean up all
      this[kMaxRefCount] = 0;
      this[kRefCount] = 0;
      this._handle?.unref();
    }
  };

  StatWatcher.prototype.ref = function() {
    // Avoid refCount calling ref multiple times causing unref to have no effect.
    if (this[kRefCount] === this[kMaxRefCount])
      return this;
    if (this._handle && this[kRefCount]++ === 0)
      this._handle.ref();
    return this;
  };

  StatWatcher.prototype.unref = function() {
    // Avoid refCount calling unref multiple times causing ref to have no effect.
    if (this[kRefCount] === 0) return this;
    if (this._handle && --this[kRefCount] === 0)
      this._handle.unref();
    return this;
  };

  const statWatchers = new Map();

  function watchFile(filename, options, listener) {
    filename = getValidatedPath(filename);
    filename = lazyPath().resolve(filename);

    if (options === null || typeof options !== 'object') {
      listener = options;
      options = null;
    }

    options = {
      // Poll interval in milliseconds. 5007 is what libev used to use. It's
      // a little on the slow side but let's stick with it for now to keep
      // behavioral changes to a minimum.
      interval: 5007,
      persistent: true,
      ...options,
    };

    errors().validateFunction(listener, 'listener');

    let stat = statWatchers.get(filename);
    if (stat === undefined) {
      stat = new StatWatcher(options.bigint);
      stat[kStart](filename, options.persistent, options.interval);
      statWatchers.set(filename, stat);
    } else {
      stat[kAddOrCleanRef]('add');
    }

    stat.addListener('change', listener);
    return stat;
  }

  function unwatchFile(filename, listener) {
    filename = getValidatedPath(filename);
    filename = lazyPath().resolve(filename);
    const stat = statWatchers.get(filename);

    if (stat === undefined) return;
    if (typeof listener === 'function') {
      const beforeListenerCount = stat.listenerCount('change');
      stat.removeListener('change', listener);
      if (stat.listenerCount('change') < beforeListenerCount)
        stat[kAddOrCleanRef]('clean');
    } else {
      stat.removeAllListeners('change');
      stat[kAddOrCleanRef]('cleanAll');
    }

    if (stat.listenerCount('change') === 0) {
      stat.stop();
      statWatchers.delete(filename);
    }
  }

  return { fs: { watchFile, unwatchFile } };
})
