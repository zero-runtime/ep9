import { S } from './cdp.mjs'; import { execFileSync } from 'node:child_process'; import { resolve } from 'node:path';
const [bin, seed0, count, file, R, ...args] = process.argv.slice(2);
// On macOS the client of node throws this out of every reach when the program is gone before its first byte.
let tos = 0; process.on('uncaughtException', (e) => { if (e.syscall !== 'setTypeOfService') { console.log('CLIENT', e.stack); process.exit(1); } tos++; });
const want = execFileSync(bin, ['run', ...args, resolve(file), R]).toString(); let bad = 0; const kinds = {};
for (let seed = +seed0; seed < +seed0 + +count; seed++) {
  let x = (seed * 2654435761) >>> 0 || 1; const rnd = (n) => { x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x >>>= 0; return x % n; };
  let s; const brk = rnd(3) !== 0;
  try { s = await S.launch(bin, args, file, brk, [R]); } catch (e) {
    // The program can end before the client is there, if nothing makes it wait. Its end and its output must be right.
    s = e.s; const r = s && await Promise.race([s.done, new Promise((ok) => setTimeout(() => ok(null), 20000))]); await new Promise((ok) => setTimeout(ok, 100));
    if (!brk && r?.c === 0 && s.out === want) { kinds.ended = (kinds.ended ?? 0) + 1; continue; }
    bad++; console.log('SEED', seed, 'no connection', e.message, JSON.stringify(r), (s?.err ?? '').slice(-300)); s?.kill(); continue;
  }
  s.stay = false; const trace = []; const nopause = process.env.NOPAUSE; let paused = null; const bps = []; let locs = [];
  const send = async (m, p) => { trace.push(m.replace('Debugger.', 'D.') + (p?.lineNumber !== undefined ? '@' + (p.lineNumber + 1) + ':' + p.columnNumber : '') + (p?.expression ? '(' + p.expression + ')' : '')); const r = await Promise.race([s.send(m, p), new Promise((ok) => setTimeout(() => ok({ error: { message: 'TIMEOUT ' + m } }), 15000))]); if (/^TIMEOUT/.test(r.error?.message ?? '') || /process exited/.test(r.error?.message ?? '')) throw new Error(r.error.message); return r; };
  const pump = () => { for (let i; (i = s.events.findIndex((e) => e.method === 'Debugger.paused')) >= 0;) { paused = s.events.splice(i, 1)[0].params; } };
  try {
    const setup = async () => { await send('Runtime.enable'); await send('Debugger.enable'); const sc = [...s.scripts.values()].find((q) => q.url === s.url); if (sc) { const r = await send('Debugger.getPossibleBreakpoints', { start: { scriptId: sc.scriptId, lineNumber: 0, columnNumber: 0 } }); locs = r.result?.locations ?? []; } };
    await setup(); await send('Runtime.runIfWaitingForDebugger');
    const steps = 20 + rnd(60);
    for (let i = 0; i < steps && !s.exited && !s.closed; i++) {
      if (rnd(3) === 0) await new Promise((ok) => setTimeout(ok, rnd(12))); pump();
      if (!locs.length) { const sc = [...s.scripts.values()].find((q) => q.url === s.url); if (sc) { const r = await send('Debugger.getPossibleBreakpoints', { start: { scriptId: sc.scriptId, lineNumber: 0, columnNumber: 0 } }); locs = r.result?.locations ?? []; } }
      if (paused) {
        const f = paused.callFrames[rnd(paused.callFrames.length)];
        switch (rnd(12)) {
          case 0: await send('Runtime.getProperties', { objectId: f.scopeChain[rnd(f.scopeChain.length)].object.objectId, ownProperties: true }); break;
          case 1: await send('Debugger.evaluateOnCallFrame', { callFrameId: f.callFrameId, expression: ['typeof i + typeof x', '(function(){ return [1,2,3].map(x => x * 2) })()', 'this', 'try { y.z } catch (e) { e }', 'gen(3).next()', 'fib(6)', 'new Der(1).add(3).v'][rnd(7)] }); break;
          case 2: if (locs.length) { const l = locs[rnd(locs.length)]; const r = await send('Debugger.setBreakpointByUrl', { url: s.url, lineNumber: l.lineNumber, columnNumber: l.columnNumber, condition: rnd(3) ? undefined : ['true', 'false', 'typeof i === "number" && i > 3', 'nope.x'][rnd(4)] }); if (r.result) bps.push(r.result.breakpointId); } break;
          case 3: if (bps.length) await send('Debugger.removeBreakpoint', { breakpointId: bps.splice(rnd(bps.length), 1)[0] }); break;
          case 4: await send('Debugger.setPauseOnExceptions', { state: ['none', 'all', 'uncaught', 'caught'][rnd(4)] }); break;
          case 5: await send('Debugger.pause'); break;
          default: { paused = null; await send('Debugger.' + ['stepInto', 'stepInto', 'stepOver', 'stepOver', 'stepOut', 'resume'][rnd(6)]); }
        }
      } else {
        switch (rnd(9)) {
          case 0: case 1: if (!nopause) await send('Debugger.pause'); break;
          case 2: case 3: if (!nopause && locs.length) { const l = locs[rnd(locs.length)]; const r = await send('Debugger.setBreakpointByUrl', { url: s.url, lineNumber: l.lineNumber, columnNumber: l.columnNumber }); if (r.result) bps.push(r.result.breakpointId); } break;
          case 4: if (bps.length) await send('Debugger.removeBreakpoint', { breakpointId: bps.splice(rnd(bps.length), 1)[0] }); break;
          case 5: await send('Runtime.evaluate', { expression: ['fib(5)', '1+1', 'cnt', '[...gen(3)].length'][rnd(4)] }); break;
          case 6: if (rnd(3) === 0) { trace.push('RECONNECT'); s.ws.close(); await new Promise((ok) => setTimeout(ok, 60)); if (s.exited) break; s.closed = false; paused = null; s.events.length = 0; bps.length = 0; await s.connect(); await setup(); } break;
          case 7: if (rnd(4) === 0) { await send('Debugger.disable'); paused = null; bps.length = 0; await send('Debugger.enable'); } break;
          default: await new Promise((ok) => setTimeout(ok, rnd(10)));
        }
      }
    }
    if (!s.exited && !s.closed) { trace.push('CLOSE'); s.ws.close(); }
    const r = await Promise.race([s.done, new Promise((ok) => setTimeout(() => ok(null), 20000))]);
    if (!r) throw new Error('HANG at the end'); if (r.c !== 0 || s.out !== want) throw new Error('RESULT ' + JSON.stringify(r) + ' out ' + s.out.slice(0, 200));
  } catch (e) {
    await Promise.race([s.done, new Promise((ok) => setTimeout(ok, 1500))]);
    if (s.exited?.c === 0 && s.out === want) { s.kill(); continue; }
    if (/ws error|409/.test(e.message)) { kinds.ws = (kinds.ws ?? 0) + 1; s.kill(); continue; }
    bad++; const why = (/internal error.*|panicked.*/.exec(s.err)?.[0] ?? e.message).slice(0, 220); kinds[why] = (kinds[why] ?? 0) + 1; if (kinds[why] <= 2) console.log('SEED', seed, why, '| exit', JSON.stringify(s.exited), '| ... ', trace.slice(-6).join(' '));
  }
  s.kill();
}
if (tos) kinds.setTypeOfService = tos; console.log('done', count, 'bad', bad, JSON.stringify(kinds, null, 1)); process.exit(0);
