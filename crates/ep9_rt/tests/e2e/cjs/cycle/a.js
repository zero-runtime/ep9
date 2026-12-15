print('a starting');
exports.done = false;
const b = require('./b.js');
print('in a, b.done =', b.done);
exports.done = true;
print('a done');
