import { S } from './cdp.mjs';
const [bin, how, after = '100'] = process.argv.slice(2); const s = await S.launch(bin, [], 'p/starve2.js', false, [how]); s.stay = true; await new Promise((ok) => setTimeout(ok, +after));
await s.send('Debugger.enable'); const l = [...s.scripts.values()]; console.log(l.length, JSON.stringify(l.slice(0, 3)), JSON.stringify(l.at(-1)));
for (const x of [l[1], l.at(-1)]) console.log(JSON.stringify(await s.send('Debugger.getScriptSource', { scriptId: x.scriptId })).slice(0, 200)); s.kill(); process.exit(0);
