// The V8 stack API shim (map M4 W16 S1): custom error classes in the forms of npm packages
// (a class with captureStackTrace(this, this.constructor); axios' function form that sets
// name and message after the capture; http-errors' form that captures an Error, then changes
// its prototype and name; yargs' guard). The head of `stack` is made at its first read, so
// it has the name and message set after the capture. The first frame kept is the caller of
// the constructor (a plain call, so its line is the same text in node and ep9rt).
'use strict';
const path = require('node:path');
const frame = (stack) => {
  const line = stack.split('\n')[1];
  return line === undefined ? 'none' : line.replace(__filename, path.basename(__filename));
};
const show = (e) => [e.name, e.message, String(e), e.stack.split('\n')[0], frame(e.stack)].join(' | ');

class AppError extends Error {
  constructor(message, code) {
    super(message);
    this.name = this.constructor.name;
    this.code = code;
    Error.captureStackTrace(this, this.constructor);
  }
}
class NotFound extends AppError {}
function makeApp() { return new AppError('app failed', 'E_APP'); }
function makeNotFound() { return new NotFound('no such thing'); }
const a = makeApp();
print('class', show(a), a instanceof AppError, a instanceof Error, a.code);
const nf = makeNotFound();
print('subclass', show(nf), nf instanceof AppError);
print('keys', Object.keys(a).join(','), JSON.stringify(a));

// axios' form: a function constructor, Error.call(this), the guard, then message and name.
function AxiosError(message, code) {
  Error.call(this);
  if (Error.captureStackTrace) {
    Error.captureStackTrace(this, this.constructor);
  } else {
    this.stack = new Error().stack;
  }
  this.message = message;
  this.name = 'AxiosError';
  if (code) this.code = code;
}
Object.setPrototypeOf(AxiosError.prototype, Error.prototype);
AxiosError.prototype.constructor = AxiosError;
function request() { return new AxiosError('Request failed with status code 404', 'ERR_BAD_REQUEST'); }
const ax = request();
print('axios', show(ax), ax instanceof Error, ax.code);

// http-errors' form: an Error captured to the constructor, then a new prototype, message and
// name defined on it.
function createServerError(className) {
  function ServerError(message) {
    const err = new Error(message != null ? message : 'Internal Server Error');
    Error.captureStackTrace(err, ServerError);
    Object.setPrototypeOf(err, ServerError.prototype);
    Object.defineProperty(err, 'message', { enumerable: true, configurable: true, value: err.message, writable: true });
    Object.defineProperty(err, 'name', { enumerable: false, configurable: true, value: className, writable: true });
    return err;
  }
  Object.setPrototypeOf(ServerError.prototype, Error.prototype);
  return ServerError;
}
const InternalServerError = createServerError('InternalServerError');
function fail() { return new InternalServerError(); }
const hs = fail();
print('http-errors', show(hs), hs instanceof InternalServerError, Object.keys(hs).join(','));
function failCalled() { return InternalServerError('called'); }
print('http-errors call', show(failCalled()));

// yargs' YError form, and a stack read before the name is set.
function YError(msg) {
  if (!(this instanceof YError)) return new YError(msg);
  this.name = 'YError';
  this.message = msg || 'yargs error';
  Error.captureStackTrace(this, YError);
}
YError.prototype = Object.create(Error.prototype);
YError.prototype.constructor = YError;
function parse() { return new YError('Not enough arguments'); }
print('yargs', show(parse()));
function early() {
  const e = {};
  Error.captureStackTrace(e, early);
  const before = e.stack;
  e.name = 'After';
  return [before.split('\n')[0], e.stack.split('\n')[0]].join(' ');
}
print('read before the name', early());

// The frames above and including fn go; a fn not on the stack leaves none; a bound fn or one
// that is not a function leaves the caller's frame first.
function top() { const o = {}; Error.captureStackTrace(o, top); return o; }
function callTop() { return top(); }
print('cut', frame(callTop().stack));
function notOnStack() {}
function noFrames() { const o = {}; Error.captureStackTrace(o, notOnStack); return o.stack; }
print('not on the stack', JSON.stringify(noFrames()));
function bound() { const o = {}; Error.captureStackTrace(o, bound.bind(null)); return frame(o.stack); }
print('bound', bound());
function notFn() { const o = {}; Error.captureStackTrace(o, 'notFn'); return frame(o.stack); }
print('not a function', notFn());
function rec(n) { if (n > 0) return rec(n - 1); const o = {}; Error.captureStackTrace(o, rec); return frame(o.stack); }
function callRec() { return rec(2); }
print('first frame of fn', callRec());

// http-errors renames each constructor (its nameFunc), and a class can have a static `name`
// getter: the cut still finds the function (node by identity, ep9rt by the name in its source).
const NotFoundError = createServerError('NotFoundError');
Object.defineProperty(NotFoundError, 'name', { value: 'NotFoundError' });
function lookup() { return new NotFoundError('no user'); }
print('renamed', NotFoundError.name, show(lookup()));
class Named extends Error {
  static get name() { return 'Other'; }
  constructor(m) { super(m); Error.captureStackTrace(this, this.constructor); }
}
function makeNamed() { return new Named('n'); }
print('name getter', show(makeNamed()));
