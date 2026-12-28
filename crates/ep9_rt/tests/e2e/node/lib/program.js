'use strict';
// The arguments in front of a file or of `-e` for a child that is this same program: none for node and ep9rt, `run` for
// ep9. It asks the program and not its name: with a copy of ep9 that had another name, each child of a test was the
// plain engine, which ended at once, and a write to it gave EPIPE by chance.
const { spawnSync } = require('child_process');
const runs = (...args) => spawnSync(process.execPath, [...args, '-e', "require('fs')"], { stdio: 'ignore' }).status === 0;
module.exports = process.versions.ep9 && runs('run') ? ['run'] : [];
