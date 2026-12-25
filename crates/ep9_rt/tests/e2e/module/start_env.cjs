// stress-every: 5
// `Module.globalPaths` comes from the environment at the start of the program, `Module._initPaths()` from that of
// the call.
'use strict';
process.env.HOME = process.env.USERPROFILE = '/nm-changed-home';
process.env.NODE_PATH = '/nm-changed-path';
const Module = require('node:module');
const show = (what) => print(what, Module.globalPaths.map((folder) => /nm-changed-\w+/.exec(folder)?.[0] ?? 'other').join());
show('start');
Module._initPaths();
show('changed');
