// process.exit(undefined) sets exitCode as node does: it clears the 5 (Codex rt-s3 F8).
process.on('exit', (c) => print('exit', c, process.exitCode));
process.exitCode = 5;
process.exit(undefined);
