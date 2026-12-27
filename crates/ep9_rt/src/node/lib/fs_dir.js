// Ported for ep9 from Node.js lib/internal/fs/dir.js: the class Dir, opendir and opendirSync. Read from
// the source in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
// "Node.js"):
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
// ep9 changes: no primordials and no internal modules. An open folder is a number of node/fs/dir.rs. A
// Dir that the program forgets stays open until the end of the process, as a FileHandle does.
//
// The completion value is a function (n, checks, m, more) -> { fs, promises, classes }.
(function (n, checks, m, more) {
  'use strict';

  const { errors, getOptions, getValidatedPath, isText, lazyPath, validateUint32 } = checks;
  const { codes, makeNodeErrorWithCode, validateFunction } = errors();
  const { op } = more.inner;
  const process = n.process();

  const ERR_DIR_CLOSED = makeNodeErrorWithCode(Error, 'ERR_DIR_CLOSED', () => 'Directory handle was closed');
  const ERR_DIR_CONCURRENT_OPERATION = makeNodeErrorWithCode(Error, 'ERR_DIR_CONCURRENT_OPERATION', () =>
    'Cannot do synchronous work on directory handle with concurrent asynchronous operations');

  // An open folder; its names in the encoding of the caller.
  class Handle {
    #id;

    constructor(id) {
      this.#id = id;
    }

    // The next names and kinds in turn; null at the end.
    read(encoding, count) {
      const raw = !isText(encoding);
      const list = m.readDir(this.#id, count, raw);
      if (list === undefined) return null;
      if (raw && encoding !== 'buffer') {
        for (let i = 0; i < list.length; i += 2) list[i] = list[i].toString(encoding);
      }
      return list;
    }

    close() {
      m.closeDir(this.#id);
    }
  }

  // A promise of the result of `fn(callback)`.
  const promised = (fn) => new Promise((resolve, reject) => {
    fn((err, result) => err ? reject(err) : resolve(result));
  });

  class Dir {
    #handle;
    #path;
    #bufferedEntries = [];
    #closed = false;
    #options;
    #operationQueue = null;
    #handlerQueue = [];

    constructor(handle, path, options) {
      if (handle == null) throw new codes.ERR_MISSING_ARGS('handle');
      this.#handle = handle;
      this.#path = path;
      this.#options = {
        bufferSize: 32,
        ...getOptions(options, {
          encoding: 'utf8',
        }),
      };

      try {
        errors().validateInteger(this.#options.bufferSize, 'options.bufferSize', 1, 4_294_967_295);
      } catch (validationError) {
        // Userland won't be able to close handle if we throw, so we close it first
        this.#handle.close();
        throw validationError;
      }
    }

    get path() {
      if (!(#path in this))
        throw new codes.ERR_INVALID_THIS('Dir');
      return this.#path;
    }

    #processHandlerQueue() {
      while (this.#handlerQueue.length > 0) {
        const handler = this.#handlerQueue.shift();
        const { handle, path } = handler;

        const result = handle.read(
          this.#options.encoding,
          this.#options.bufferSize,
        );

        if (result !== null) {
          this.processReadResult(path, result);
          if (result.length > 0) {
            this.#handlerQueue.push(handler);
          }
        } else {
          handle.close();
        }

        if (this.#bufferedEntries.length > 0) {
          break;
        }
      }

      return this.#bufferedEntries.length > 0;
    }

    #readPromisified() {
      return promised((callback) => this.#readImpl(false, callback));
    }

    #closePromisified() {
      return promised((callback) => this.close(callback));
    }

    read(callback) {
      return arguments.length === 0 ? this.#readPromisified() : this.#readImpl(true, callback);
    }

    #readImpl(maybeSync, callback) {
      if (this.#closed === true) {
        throw new ERR_DIR_CLOSED();
      }

      if (callback === undefined) {
        return this.#readPromisified();
      }

      validateFunction(callback, 'callback');

      if (this.#operationQueue !== null) {
        this.#operationQueue.push(() => {
          this.#readImpl(maybeSync, callback);
        });
        return;
      }

      if (this.#processHandlerQueue()) {
        try {
          const dirent = this.#nextEntry();
          if (maybeSync)
            process.nextTick(callback, null, dirent);
          else
            callback(null, dirent);
          return;
        } catch (error) {
          return callback(error);
        }
      }

      this.#operationQueue = [];
      op(() => this.#handle.read(this.#options.encoding, this.#options.bufferSize), (err, result) => {
        process.nextTick(() => {
          const queue = this.#operationQueue;
          this.#operationQueue = null;
          for (const op of queue) op();
        });

        if (err || result === null) {
          return callback(err, result);
        }

        try {
          this.processReadResult(this.#path, result);
          callback(null, this.#nextEntry());
        } catch (error) {
          callback(error);
        }
      });
    }

    #nextEntry() {
      const dirent = this.#bufferedEntries.shift();
      if (this.#options.recursive && dirent.isDirectory()) {
        this.readSyncRecursive(dirent);
      }
      return dirent;
    }

    processReadResult(path, result) {
      for (const dirent of n.direntsOf(result, path)) this.#bufferedEntries.push(dirent);
    }

    readSyncRecursive(dirent) {
      const path = lazyPath().join(dirent.parentPath, dirent.name);
      const handle = new Handle(m.openDir(path, true));
      this.#handlerQueue.push({ handle, path });
    }

    readSync() {
      if (this.#closed === true) {
        throw new ERR_DIR_CLOSED();
      }

      if (this.#operationQueue !== null) {
        throw new ERR_DIR_CONCURRENT_OPERATION();
      }

      if (this.#processHandlerQueue()) {
        return this.#nextEntry();
      }

      const result = this.#handle.read(
        this.#options.encoding,
        this.#options.bufferSize,
      );

      if (result === null) {
        return result;
      }

      this.processReadResult(this.#path, result);
      return this.#nextEntry();
    }

    #closeHandlers() {
      while (this.#handlerQueue.length > 0) {
        this.#handlerQueue.shift().handle.close();
      }
    }

    close(callback) {
      if (callback === undefined) {
        if (this.#closed === true) {
          return Promise.reject(new ERR_DIR_CLOSED());
        }
        return this.#closePromisified();
      }

      validateFunction(callback, 'callback');

      if (this.#closed === true) {
        process.nextTick(callback, new ERR_DIR_CLOSED());
        return;
      }

      if (this.#operationQueue !== null) {
        this.#operationQueue.push(() => {
          this.close(callback);
        });
        return;
      }

      this.#closeHandlers();
      this.#closed = true;
      op(() => this.#handle.close(), callback);
    }

    closeSync() {
      if (this.#closed === true) {
        throw new ERR_DIR_CLOSED();
      }

      if (this.#operationQueue !== null) {
        throw new ERR_DIR_CONCURRENT_OPERATION();
      }

      this.#closeHandlers();
      this.#closed = true;
      this.#handle.close();
    }

    async* entries() {
      try {
        while (true) {
          const result = await this.#readPromisified();
          if (result === null) {
            break;
          }
          yield result;
        }
      } finally {
        await this.#closePromisified();
      }
    }

    [Symbol.dispose]() {
      if (this.#closed) return;
      this.closeSync();
    }

    async [Symbol.asyncDispose]() {
      if (this.#closed) return;
      await this.#closePromisified();
    }
  }

  Object.defineProperties(Dir.prototype, {
    [Symbol.asyncIterator]: {
      __proto__: null,
      enumerable: false,
      writable: true,
      configurable: true,
      value: Dir.prototype.entries,
    },
  });

  function opendir(path, options, callback) {
    callback = typeof options === 'function' ? options : callback;
    validateFunction(callback, 'callback');

    path = getValidatedPath(path);
    options = getOptions(options, {
      encoding: 'utf8',
    });

    op(() => m.openDir(path, true), (error, id) => {
      if (error) {
        callback(error);
      } else {
        callback(null, new Dir(new Handle(id), path, options));
      }
    });
  }

  function opendirSync(path, options) {
    path = getValidatedPath(path);
    options = getOptions(options, { encoding: 'utf8' });

    return new Dir(new Handle(m.openDir(path, false)), path, options);
  }

  return {
    fs: { opendir, opendirSync },
    promises: { opendir: async (path, options) => promised((callback) => opendir(path, options, callback)) },
    classes: { Dir },
  };
})
