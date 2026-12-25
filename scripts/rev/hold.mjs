import { S, val } from './cdp.mjs';
const [bin] = process.argv.slice(2); const s = await S.launch(bin, [], 'p/idle.js'); let p = await s.start();
const o = (await s.send('Runtime.evaluate', { expression: '({ kept: 1 })', objectGroup: 'mine' })).result.result.objectId;
const show = async (w) => { const r = await s.send('Runtime.getProperties', { objectId: o, ownProperties: true }); console.log(w, r.error?.message ?? r.result.result.map((q) => q.name).join()); };
await show('at first'); await s.send('Debugger.disable'); await show('after Debugger.disable'); await s.send('Debugger.enable'); await s.send('Runtime.disable'); await show('after Runtime.disable'); await s.send('Runtime.enable'); await show('after Runtime.enable'); s.kill(); process.exit(0);
