// node:querystring and node:url (legacy): the called library function stays in error.stack with
// node's file name (`node:querystring`, `node:url`, `node:internal/url`). Line numbers omitted.
// node: 24.22.1
// stress-every: 20
'use strict';
const { Url, parse, format, resolve, fileURLToPathBuffer } = require('node:url');
const { escape, unescape } = require('node:querystring');

const line = (e) => e.stack
  .split('\n')
  .filter((l) => /^ {4}at .*\(node:/.test(l) && !/node:internal\/(modules|main|process)|node:vm/.test(l))
  .pop()?.trim().replace(/(:\d+)+\)$/, ')');
const t = (label, f) => {
  try { f(); console.log(label, 'no error'); }
  catch (e) { console.log(label, e.stack.split('\n')[0].replace(`on ${process.platform}`, 'on <os>'), '|', line(e)); }
};

t('qs.escape lone', () => escape('\ud800'));
t('qs.escape sym', () => escape(Symbol('x')));
t('qs.unescape sym', () => unescape(Symbol('x')));
t('url.parse arg', () => parse(123));
t('url.parse host', () => parse('http://a[b]/'));
t('url.parse auth', () => parse('http://u%zz@a/'));
t('Url.prototype.parse arg', () => new Url().parse(123));
t('Url() no new', () => (0, Url)());
t('url.format arg', () => format(123));
t('url.format opts', () => format(new URL('http://a/'), 1));
t('url.resolve arg', () => resolve(123, 'a'));
t('f2pb arg', () => fileURLToPathBuffer(123));
t('f2pb scheme', () => fileURLToPathBuffer('http://a/'));
t('f2pb host', () => fileURLToPathBuffer('file://h/a', { windows: false }));
t('f2pb win drive', () => fileURLToPathBuffer('file:///bad', { windows: true }));
