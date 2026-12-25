exports.early = 1;
tell('y', () => require('./z.mjs').z);
exports.late = 2;
