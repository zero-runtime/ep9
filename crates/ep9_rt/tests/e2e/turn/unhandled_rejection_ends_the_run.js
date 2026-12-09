// exit: 1
// stderr: Uncaught Error: nobody caught this
// A promise that is rejected with no handler when the jobs of a callback are done ends the run
// with status 1; the next timer does not run.
setTimeout(() => {
  Promise.reject(new Error('nobody caught this'));
  Promise.resolve().then(() => print('job'));
  print('t1');
}, 1);
setTimeout(() => print('t2'), 1);
