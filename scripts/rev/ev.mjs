// ev.mjs <bin> <file> <line:col> <expr>... : evaluates the expressions at the first hit
import { S, val } from './cdp.mjs';
const [bin, file, where, ...ex] = process.argv.slice(2); const s = await S.launch(bin, (process.env.ARGS ?? '').split(' ').filter(Boolean), file); await s.start(); const [l, c] = where.split(':');
const r = await s.bp(+l, +(c ?? 0)); await s.go(); const p = await s.next('Debugger.paused'); console.log(s.at(p), 'this', JSON.stringify(p.callFrames[0].this));
for (const e of ex) console.log(' ', e, '=>', val(await s.ev(p, e))); await s.send('Debugger.removeBreakpoint', { breakpointId: r.result.breakpointId }); await s.go(); await new Promise((o) => setTimeout(o, 300)); console.log(s.out.trim()); s.kill(); process.exit(0);
