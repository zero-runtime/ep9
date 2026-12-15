// exit: 5
// The control of exit_undefined.js: process.exit() with no argument keeps exitCode 5.
process.on('exit', (c) => print('exit', c, process.exitCode));
process.exitCode = 5;
process.exit();
