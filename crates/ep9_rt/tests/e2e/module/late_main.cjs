// stress-every: 5
// The entry names neither `module` nor `require`: its module object is made when another module asks for one.
// node: 24.22.1
exports.first = 1;
this.second = 2;
const done = import('./lib/asks_main.mjs').then(({ show }) => { show('later'); });
exports.third = __filename.slice(-13) + typeof __dirname;
import('./lib/asks_main.mjs').then(({ show }) => { show('again'); }).then(() => done).then(() => console.log(Object.keys(exports)));
