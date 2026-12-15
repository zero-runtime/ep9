// exit: 1
// stderr: Uncaught Error: bad module
// A module that throws: the jobs it queued run, its timer does not, and the run ends with
// status 1.
import './lib/bad.mjs';
print('never');
