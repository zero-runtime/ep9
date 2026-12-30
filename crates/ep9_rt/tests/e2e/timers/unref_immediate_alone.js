// An immediate with no reference alone does not run.
setImmediate(() => print('never')).unref();
setTimeout(() => print('never'), 1).unref();
print('end');
