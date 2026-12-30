for (const n of ['zz','aa','mm']) ; Object.defineProperty(exports, 'zz', { enumerable: true, get: function () { print('get zz'); return 1 } }); Object.defineProperty(exports, 'aa', { enumerable: true, get: function () { print('get aa'); return 2 } });
print('order runs')
