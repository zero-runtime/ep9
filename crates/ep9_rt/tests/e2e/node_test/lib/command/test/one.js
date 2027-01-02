'use strict';
const { test, describe, it } = require('node:test');
test('first', () => {});
describe('group', () => { it('inner', () => {}); it('fails', () => { throw new Error('boom'); }); });
