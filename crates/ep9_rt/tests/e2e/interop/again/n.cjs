exports.early = 1;
tell('n first', () => require('./o.mjs').o);
tell('n second', () => require('./o.mjs').o);
exports.late = 2;
