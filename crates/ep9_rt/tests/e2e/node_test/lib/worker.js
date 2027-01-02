'use strict';
const { test, describe, it } = require('node:test');
test('one', () => {});
describe('two', () => { it('x', async () => { await null; throw new Error('bad'); }); });
