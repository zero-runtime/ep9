// The module of the cycle uses `config` when it runs: too early on both tries.
tell('p first', () => require('./q.mjs').port);
require('./helper.cjs').again();
exports.config = { port: 80 };
