// util.parseEnv and process.loadEnvFile.
// node: 24.22.1
// stress-every: 20
'use strict';
const fs = require('fs');
const path = require('path');
const { parseEnv } = require('util');
const t = (label, f) => { try { console.log(label, f()); } catch (e) { console.log(label, e.name, e.code, e.message.replace(process.cwd() + path.sep, ''), Object.keys(e).join()); } };
t('forms', () => parseEnv(`
# a comment
A=1
B = two words   # with a comment
C="quoted # no comment" # a comment
D='single \\n "double" '
E=\`back 'a' "b"\`
F="line 1\\nline 2"
G="over
two lines"
export H=exported
export   I=more
J=
K="open
L='open
M=a=b=c
N=#
no equals sign
  O  =  3
A=last
2=two
1=one
é=ü
__proto__=own`));
t('ends of lines', () => JSON.stringify(parseEnv('A=1\r\nB="x\r\ny"\r\n\r\nC=\r\nD=4')));
for (const text of ['', '\n', '=', '=a', 'A', 'A=', 'A= ', 'A="', 'A=""', "A='b", 'A="b" c=d\nB=1', 'export A=', '#', '# a=b', ' # a=b', 'A=1\n # b=2', 'A= \nB=2', 'A="a"\n # b=2']) t(JSON.stringify(text), () => JSON.stringify(parseEnv(text)));
for (const value of [undefined, null, 5, {}, Buffer.from('A=1')]) t('type', () => parseEnv(value));
{
  const file = path.join(process.env.TMPDIR || process.env.TEMP || '/tmp', `ep9-env-${process.pid}`);
  fs.writeFileSync(file, 'EP9_T_A=from the file\nEP9_T_B="x\\ny"\n');
  process.env.EP9_T_A = 'first';
  t('load', () => process.loadEnvFile(file));
  console.log(process.env.EP9_T_A, process.env.EP9_T_B);
  delete process.env.EP9_T_B;
  t('load', () => process.loadEnvFile(Buffer.from(file)));
  console.log(process.env.EP9_T_B);
  fs.unlinkSync(file);
  delete process.env.EP9_T_B;
  fs.writeFileSync(file, 'EP9_T_B=3');
  t('load', () => process.loadEnvFile(require('url').pathToFileURL(file)));
  console.log(process.env.EP9_T_B);
  fs.unlinkSync(file);
}
t('missing', () => process.loadEnvFile('ep9-no-such-file')); t('missing', () => process.loadEnvFile());
for (const value of [5, {}, true]) t('type', () => process.loadEnvFile(value));
console.log(parseEnv.name, parseEnv.length, process.loadEnvFile.name, process.loadEnvFile.length);
