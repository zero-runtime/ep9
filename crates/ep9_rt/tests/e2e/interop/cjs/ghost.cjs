if (0) exports.ghost = 1; exports.real = 2; Object.defineProperty(exports, 'boom', { enumerable: true, get: function () { throw new Error('boom') } })
exports['a-b'] = 5;
