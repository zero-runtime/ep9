// exit: 1
// stderr: AppError: boom
// The V8 stack API shim (map M4 W16 S1): an uncaught error whose `stack` is the accessor of
// captureStackTrace still ends the run with node's status 1 and its name and message on stderr.
'use strict';
class AppError extends Error {
  constructor(message) {
    super(message);
    this.name = 'AppError';
    Error.captureStackTrace(this, AppError);
  }
}
function work() { throw new AppError('boom'); }
print('before');
work();
print('not reached');
