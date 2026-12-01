// exit: 1
// stderr: [ERR_MODULE_NOT_FOUND]
// An import of a file that is not there fails the entry with status 1.
import './lib/nope.mjs';
print('never');
