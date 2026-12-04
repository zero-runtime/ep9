// A require cycle gives the partial exports (node's example in the modules documentation).
const a = require('./cycle/a.js');
const b = require('./cycle/b.js');
print('in main, a.done =', a.done, 'b.done =', b.done);
