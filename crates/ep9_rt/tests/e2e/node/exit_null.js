// process.exit(null) clears exitCode as exit(undefined) does (Codex rt-s3 F8).
process.on('exit', (c) => print('exit', c, process.exitCode));
process.exitCode = 5;
process.exit(null);
