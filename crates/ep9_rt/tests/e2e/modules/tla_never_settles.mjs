// exit: 1
// stderr: never settled
// A top-level await that nothing settles: the loop ends, then status 1.
print('waits');
await new Promise(() => {});
print('never');
