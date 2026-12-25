// Clients that come and go while the program runs: each sets breakpoints on many places at once, takes the pauses, and goes.
import { S } from './cdp.mjs'; import { execFileSync } from 'node:child_process'; import { resolve } from 'node:path';
const [bin, seed0, count, file, R, ...args] = process.argv.slice(2);
let tos = 0; process.on('uncaughtException', (e) => { if (e.syscall !== 'setTypeOfService') { console.log('CLIENT', e.stack); process.exit(1); } tos++; });
const want = execFileSync(bin, ['run', ...args, resolve(file), R]).toString(); let bad = 0, clients = 0, pauses = 0; const kinds = {};
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
for (let seed = +seed0; seed < +seed0 + +count; seed++) {
  let x = (seed * 2654435761) >>> 0 || 1; const rnd = (n) => { x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x >>>= 0; return x % n; };
  let s; const trace = [];
  try { s = await S.launch(bin, args, file, false, [R]); } catch (e) { s = e.s; const r = s && await Promise.race([s.done, sleep(20000)]); await sleep(100); if (r?.c === 0 && s.out === want) { kinds.ended = (kinds.ended ?? 0) + 1; continue; } bad++; console.log('SEED', seed, 'no connection', e.message, JSON.stringify(r)); s?.kill(); continue; }
  const send = async (m, p) => { trace.push(m.replace('Debugger.', 'D.')); const r = await Promise.race([s.send(m, p), sleep(15000).then(() => ({ error: { message: 'TIMEOUT ' + m } }))]); if (/^TIMEOUT|process exited/.test(r.error?.message ?? '')) throw new Error(r.error.message); return r; };
  let locs;
  try {
    for (let c = 0; c < 12 && !s.exited; c++) {
      clients++; s.events.length = 0; await send('Debugger.enable'); const sc = [...s.scripts.values()].find((q) => q.url === s.url);
      if (sc) {
        locs ??= (await send('Debugger.getPossibleBreakpoints', { start: { scriptId: sc.scriptId, lineNumber: 0, columnNumber: 0 } })).result?.locations ?? [];
        const from = rnd(locs.length), many = 1 + rnd(40), every = 1 + rnd(3); const ps = [];
        for (let i = 0; i < many; i++) { const l = locs[(from + i * every) % locs.length]; trace.push('bp@' + (l.lineNumber + 1) + ':' + l.columnNumber); ps.push(send('Debugger.setBreakpointByUrl', { url: s.url, lineNumber: l.lineNumber, columnNumber: l.columnNumber, condition: rnd(4) ? undefined : 'typeof x === "number" && x > 2' })); }
        await Promise.all(ps);
      }
      const stop = Date.now() + 10 + rnd(50);
      while (Date.now() < stop && !s.exited && !s.closed) {
        const i = s.events.findIndex((e) => e.method === 'Debugger.paused'); if (i < 0) { await sleep(2); continue; }
        const p = s.events.splice(i, 1)[0].params; pauses++; const f = p.callFrames[rnd(p.callFrames.length)];
        if (rnd(3) === 0) await send('Debugger.evaluateOnCallFrame', { callFrameId: f.callFrameId, expression: ['typeof r', 'this', 'new D2(1).x', 'new F3(2).f'][rnd(4)] });
        await send('Debugger.' + ['resume', 'resume', 'stepOver', 'stepOut', 'stepInto'][rnd(5)]);
      }
      if (rnd(3) === 0) { await send('Debugger.disable'); await sleep(rnd(20)); } else { trace.push('CLOSE'); s.ws.close(); await sleep(20 + rnd(30)); if (s.exited) break; s.closed = false; await s.connect(); }
    }
    if (!s.exited && !s.closed) s.ws.close();
    const r = await Promise.race([s.done, sleep(20000)]); if (!r) throw new Error('HANG at the end'); if (r.c !== 0 || s.out !== want) throw new Error('RESULT ' + JSON.stringify(r) + ' out ' + s.out.slice(0, 200));
  } catch (e) {
    await Promise.race([s.done, sleep(1500)]); if (s.exited?.c === 0 && s.out === want) { s.kill(); continue; }
    if (!s.exited && /ws error|409/.test(e.message)) { kinds.ws = (kinds.ws ?? 0) + 1; s.kill(); continue; }
    bad++; const why = (/internal error.*|panicked.*/.exec(s.err)?.[0] ?? e.message).slice(0, 220); kinds[why] = (kinds[why] ?? 0) + 1; if (kinds[why] <= 2) console.log('SEED', seed, why, '| exit', JSON.stringify(s.exited), '| ... ', trace.slice(-6).join(' '));
  }
  s.kill();
}
if (tos) kinds.setTypeOfService = tos; console.log('done', count, 'bad', bad, 'clients', clients, 'pauses', pauses, JSON.stringify(kinds)); process.exit(0);
