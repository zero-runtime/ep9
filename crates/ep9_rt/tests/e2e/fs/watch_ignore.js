// The option `ignore` of fs.watch: patterns of minimatch, RegExp and functions on a table of names.
// node: 24.22.1
// stress-every: 300
'use strict';
const fs = require('fs'); const { dir, p, say, t } = require('./lib/kit')('fs watch_ignore'); const { see, wait } = require('./lib/watch');
const names = ['a', 'b', 'ab', 'a.js', '.a', '.', '..', 'a/b', 'a/.b', 'x/a.js', 'a/', 'a/x/b', 'a/x/y/b', 'a/b/a/b', '1', '3', '03', '{a,b}', 'node_modules/x/y.js', 'a b', 'é', '😀'];
const row = (ignore) => { const w = fs.watch(dir, { ignore }); const f = w._ignoreMatcher; w.close(); return names.map((n) => (f(n) ? '1' : '.')).join(''); };
for (const v of ['*.js', '**/*.js', 'node_modules', '**/node_modules/**', 'a/*', 'a/**/b', '**/a/**/b/**', '**/a/**/x/**/b/**', '**', '*', '.*', '*.*', '?', '??', '[ab]', '[!a]', '[]a]', '[a', '[[:alpha:]]*', '[[:digit:]]', '[b-a]', '[a-]', '{a,b}', '{a,{1..3}}', '{01..3}', '{c..a}', '{}', '{a},b}', '${a,b}', '{a', '!(a)', '!(a|b)*', '@(a|.a)', '+(a|b)', '*(a|*(b))', '?(!(a))', '!(!(a))', 'a!(b)c', '@()', '+(a', '**/../a/b', 'a/./b', 'a//b', 'a/x/../b', './a', '..', 'a\\b', '#a', '!a', 'a b', '😀', '[😀]']) say(v, row(v));
say('RegExp', row(/a/)); const g = /a/g; say('its lastIndex', row(g), g.lastIndex); say('function', row((n) => n.length > 3)); say('list', row(['*.js', /^b/, (n) => n === '1']), row([]));
t('a class and a comma', () => { try { row('[[:alpha:]],a'); } catch (e) { e.message = e.message.replace('/iu:', '/u:'); throw e; } }); const w = fs.watch(dir, { ignore: '*', encoding: 'buffer' }), m = w._ignoreMatcher; w.close(); // (the text has the short name of a variable of minimatch: another one on Windows)
t('a Buffer', () => { try { m(Buffer.from('a')); } catch (e) { e.message = e.message.replace('f.split', 'p.split'); throw e; } });
t('too long', () => row('a'.repeat(70000))); t('deep', () => row('*(a|'.repeat(9000))); say('many', row('{1..3}'.repeat(4)));
(async () => {
  const seen = []; const x = fs.watch(dir, { ignore: ['*.log', /^tmp/] }); x.on('change', (type, name) => seen.push(name)); await wait(20); let n = 0;
  await see(x, (type, name) => name === 'yes.txt', () => { fs.writeFileSync(p('no.log'), String(n)); fs.writeFileSync(p('tmp1'), String(n)); fs.writeFileSync(p('yes.txt'), String(n++)); });
  say('seen', [...new Set(seen)].filter((s) => /log|tmp|yes/.test(s))); x.close();
})();
