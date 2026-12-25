// Ported for ep9 from Node.js lib/internal/fs/utils.js: the classes Stats and Dirent of node:fs. Read
// from the source in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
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
// ep9 changes: no primordials and no internal modules. A file of its own: a program that only reads and
// writes files never runs it.
//
// The completion value is a function (isWindows) -> { Stats, Dirent, statsOf, direntsOf }.
(function (isWindows) {
  'use strict';

  const S_IFMT = 0o170000;
  const S_IFSOCK = 0o140000;
  const S_IFLNK = 0o120000;
  const S_IFREG = 0o100000;
  const S_IFBLK = 0o060000;
  const S_IFDIR = 0o040000;
  const S_IFCHR = 0o020000;
  const S_IFIFO = 0o010000;

  // Constructor for file stats.
  function StatsBase(dev, mode, nlink, uid, gid, rdev, blksize,
                     ino, size, blocks) {
    this.dev = dev;
    this.mode = mode;
    this.nlink = nlink;
    this.uid = uid;
    this.gid = gid;
    this.rdev = rdev;
    this.blksize = blksize;
    this.ino = ino;
    this.size = size;
    this.blocks = blocks;
  }

  StatsBase.prototype.isDirectory = function() {
    return this._checkModeProperty(S_IFDIR);
  };

  StatsBase.prototype.isFile = function() {
    return this._checkModeProperty(S_IFREG);
  };

  StatsBase.prototype.isBlockDevice = function() {
    return this._checkModeProperty(S_IFBLK);
  };

  StatsBase.prototype.isCharacterDevice = function() {
    return this._checkModeProperty(S_IFCHR);
  };

  StatsBase.prototype.isSymbolicLink = function() {
    return this._checkModeProperty(S_IFLNK);
  };

  StatsBase.prototype.isFIFO = function() {
    return this._checkModeProperty(S_IFIFO);
  };

  StatsBase.prototype.isSocket = function() {
    return this._checkModeProperty(S_IFSOCK);
  };

  function msFromTimeSpec(sec, nsec) {
    return sec * 1_000 + nsec / 1_000_000;
  }

  // The Date constructor performs Math.floor() on the absolute value
  // of the timestamp: https://tc39.es/ecma262/#sec-timeclip
  // Since there may be a precision loss when the timestamp is
  // converted to a floating point number, we manually round
  // the timestamp here before passing it to Date().
  // Refs: https://github.com/nodejs/node/pull/12607
  // Refs: https://github.com/nodejs/node/pull/43714
  function dateFromMs(ms) {
    return new Date(Math.round(Number(ms)));
  }

  function setOwnProperty(target, key, value) {
    Object.defineProperty(target, key, {
      __proto__: null,
      configurable: true,
      enumerable: true,
      value,
      writable: true,
    });
    return value;
  }

  const lazyDateField = (name) => ({
    __proto__: null,
    enumerable: true,
    configurable: true,
    get() {
      return setOwnProperty(this, name, dateFromMs(this[`${name}Ms`]));
    },
    set(value) {
      setOwnProperty(this, name, value);
    },
  });

  function Stats(dev, mode, nlink, uid, gid, rdev, blksize,
                 ino, size, blocks,
                 atimeMs, mtimeMs, ctimeMs, birthtimeMs) {
    Reflect.apply(StatsBase, this, [dev, mode, nlink, uid, gid, rdev,
                                    blksize, ino, size, blocks]);
    this.atimeMs = atimeMs;
    this.mtimeMs = mtimeMs;
    this.ctimeMs = ctimeMs;
    this.birthtimeMs = birthtimeMs;
  }

  Object.setPrototypeOf(Stats.prototype, StatsBase.prototype);
  Object.setPrototypeOf(Stats, StatsBase);
  const lazyDateFields = {
    atime: lazyDateField('atime'),
    mtime: lazyDateField('mtime'),
    ctime: lazyDateField('ctime'),
    birthtime: lazyDateField('birthtime'),
  };
  Object.defineProperties(Stats.prototype, lazyDateFields);

  Stats.prototype._checkModeProperty = function(property) {
    if (isWindows && (property === S_IFIFO || property === S_IFBLK ||
      property === S_IFSOCK)) {
      return false;  // Some types are not available on Windows
    }
    return (this.mode & S_IFMT) === property;
  };

  const kNsPerMsBigInt = 1_000_000n;
  const nsFromTimeSpecBigInt = (sec, nsec) => sec * 1_000_000_000n + nsec;

  function BigIntStats(dev, mode, nlink, uid, gid, rdev, blksize,
                       ino, size, blocks,
                       atimeNs, mtimeNs, ctimeNs, birthtimeNs) {
    Reflect.apply(StatsBase, this, [dev, mode, nlink, uid, gid, rdev,
                                    blksize, ino, size, blocks]);

    this.atimeMs = atimeNs / kNsPerMsBigInt;
    this.mtimeMs = mtimeNs / kNsPerMsBigInt;
    this.ctimeMs = ctimeNs / kNsPerMsBigInt;
    this.birthtimeMs = birthtimeNs / kNsPerMsBigInt;
    this.atimeNs = atimeNs;
    this.mtimeNs = mtimeNs;
    this.ctimeNs = ctimeNs;
    this.birthtimeNs = birthtimeNs;
  }

  Object.setPrototypeOf(BigIntStats.prototype, StatsBase.prototype);
  Object.setPrototypeOf(BigIntStats, StatsBase);
  Object.defineProperties(BigIntStats.prototype, lazyDateFields);

  BigIntStats.prototype._checkModeProperty = function(property) {
    if (isWindows && (property === S_IFIFO || property === S_IFBLK ||
      property === S_IFSOCK)) {
      return false;  // Some types are not available on Windows
    }
    return (this.mode & BigInt(S_IFMT)) === BigInt(property);
  };

  // The Stats of the 18 numbers of the binding, or the BigIntStats of 18 BigInts.
  function statsOf(s) {
    if (typeof s[0] === 'bigint') {
      return new BigIntStats(
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9],
        nsFromTimeSpecBigInt(s[10], s[11]),
        nsFromTimeSpecBigInt(s[12], s[13]),
        nsFromTimeSpecBigInt(s[14], s[15]),
        nsFromTimeSpecBigInt(s[16], s[17]),
      );
    }
    return new Stats(
      s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9],
      msFromTimeSpec(s[10], s[11]),
      msFromTimeSpec(s[12], s[13]),
      msFromTimeSpec(s[14], s[15]),
      msFromTimeSpec(s[16], s[17]),
    );
  }

  const kType = Symbol('type');
  const UV_DIRENT_FILE = 1;
  const UV_DIRENT_DIR = 2;
  const UV_DIRENT_LINK = 3;
  const UV_DIRENT_FIFO = 4;
  const UV_DIRENT_SOCKET = 5;
  const UV_DIRENT_CHAR = 6;
  const UV_DIRENT_BLOCK = 7;

  class Dirent {
    constructor(name, type, path) {
      this.name = name;
      this.parentPath = path;
      this[kType] = type;
    }

    isDirectory() {
      return this[kType] === UV_DIRENT_DIR;
    }

    isFile() {
      return this[kType] === UV_DIRENT_FILE;
    }

    isBlockDevice() {
      return this[kType] === UV_DIRENT_BLOCK;
    }

    isCharacterDevice() {
      return this[kType] === UV_DIRENT_CHAR;
    }

    isSymbolicLink() {
      return this[kType] === UV_DIRENT_LINK;
    }

    isFIFO() {
      return this[kType] === UV_DIRENT_FIFO;
    }

    isSocket() {
      return this[kType] === UV_DIRENT_SOCKET;
    }
  }

  // The Dirents of the names and kinds (in turn) of the folder `path`.
  function direntsOf(list, path) {
    const results = [];
    for (let i = 0; i < list.length; i += 2)
      results.push(new Dirent(list[i], list[i + 1], path));
    return results;
  }

  return { Stats, Dirent, statsOf, direntsOf };
})
