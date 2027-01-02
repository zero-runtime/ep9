import { test } from 'node:test';
test('second', { tags: ['slow'] }, () => {});
test.only('only this', () => {});
test('args', () => { console.log('args', process.argv.length, process.env.NODE_TEST_CONTEXT); });
