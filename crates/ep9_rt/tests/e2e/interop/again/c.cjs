tell('c', () => Object.keys(require('./b.mjs')));
tell('c again', () => require('./b.mjs').b);
tell('d', () => require('./d.mjs').v);
