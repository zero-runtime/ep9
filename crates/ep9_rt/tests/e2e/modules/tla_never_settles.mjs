// exit: 13
// stderr: Detected unsettled top-level await
// A top-level await that nothing settles: the loop ends, then node's warning and exit code 13
// (RT call R5); the 'exit' event sees 13.
process.on('exit', (code) => print('exit', code, process.exitCode));
print('waits');
await new Promise(() => {});
print('never');
