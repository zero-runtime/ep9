// node:fs finds the path of a file URL with its own copy of the function of node:url: before the program loads that
// module, from the code of another realm, and after the program put another function there.
// node: 24.22.1
'use strict';
const fs = require('node:fs');
const vm = require('node:vm');
const here = new URL(`file:///${__filename.replaceAll('\\', '/').replace(/^\//, '')}`);
const look = () => [vm.runInNewContext('fs.existsSync(here)', { fs, here }), fs.existsSync(here), fs.statSync(here).isFile()].join();
const fail = () => { try { fs.readFileSync(new URL('http://h/a')); } catch (err) { return `${err.name} ${err.code} ${err.message}`; } };
console.log(look(), fail());
const url = require('node:url');
const { fileURLToPath } = url;
for (const v of [() => 'no such file', undefined, 1]) {
  url.fileURLToPath = v;
  console.log(look(), fail());
}
delete url.fileURLToPath;
console.log(look(), fail(), fileURLToPath(here) === __filename);
