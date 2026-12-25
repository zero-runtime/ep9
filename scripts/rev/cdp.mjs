import { spawn } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';
export class S {
  constructor() { this.id = 0; this.wait = new Map(); this.events = []; this.waiters = []; this.out = ''; this.err = ''; this.scripts = new Map(); this.exited = null; }
  static async launch(bin, args, file, brk = true, more = []) {
    const s = new S(); s.file = resolve(file); s.url = pathToFileURL(s.file).href;
    s.p = spawn(bin, [...args, brk ? '--inspect-brk=0' : '--inspect=0', s.file, ...more], { stdio: ['ignore', 'pipe', 'pipe'] });
    s.done = new Promise((ok) => s.p.on('exit', (c, sig) => { s.exited = { c, sig }; for (const w of s.waiters) w.no(new Error('exit ' + c + ' ' + sig)); s.waiters = []; for (const [, ok2] of s.wait) ok2({ error: { message: 'process exited' } }); ok(s.exited); }));
    s.p.stdout.on('data', (d) => { s.out += d; });
    const url = await new Promise((ok, no) => { s.p.stderr.on('data', (d) => { s.err += d; const m = /ws:\/\/\S+/.exec(s.err); if (m) ok(m[0]); }); s.p.on('exit', (c) => no(new Error('exit ' + c + s.err))); });
    s.wsurl = url; try { await s.connect(); } catch (e) { e.s = s; throw e; } return s;
  }
  async connect() {
    this.ws = new WebSocket(this.wsurl); await new Promise((ok, no) => { this.ws.onopen = ok; this.ws.onerror = () => no(new Error('ws error')); setTimeout(() => no(new Error('ws error (time)')), 20000).unref(); });
    this.ws.onclose = () => { this.closed = true; for (const [, ok2] of this.wait) ok2({ error: { message: 'closed' } }); this.wait.clear(); };
    this.ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id) { this.wait.get(d.id)?.(d); this.wait.delete(d.id); return; }
      if (d.method === 'Debugger.scriptParsed') this.scripts.set(d.params.scriptId, d.params);
      if (d.method === 'Runtime.executionContextDestroyed' && !this.stay) this.ws.close();
      const i = this.waiters.findIndex((w) => w.method === d.method); if (i >= 0) { const [w] = this.waiters.splice(i, 1); w.ok(d.params); } else this.events.push(d); };
  }
  send(method, params = {}) { return new Promise((ok) => { this.wait.set(++this.id, ok); this.ws.send(JSON.stringify({ id: this.id, method, params })); }); }
  next(method, ms = 10000) { const i = this.events.findIndex((e) => e.method === method); if (i >= 0) return Promise.resolve(this.events.splice(i, 1)[0].params); if (this.exited) return Promise.reject(new Error('exited')); return new Promise((ok, no) => { const w = { method, ok: (v) => { clearTimeout(t); ok(v); }, no: (e) => { clearTimeout(t); no(e); } }; const t = setTimeout(() => { this.waiters.splice(this.waiters.indexOf(w), 1); no(new Error('no ' + method)); }, ms); this.waiters.push(w); }); }
  async start() { await this.send('Runtime.enable'); await this.send('Debugger.enable'); await this.send('Runtime.runIfWaitingForDebugger'); return this.next('Debugger.paused'); }
  // the first pause in the file itself
  async startIn() { let p = await this.start(); return p; }
  bp(line, column = 0, condition) { return this.send('Debugger.setBreakpointByUrl', { url: this.url, lineNumber: line - 1, columnNumber: column, condition }); }
  at(p) { const f = p.callFrames[0]; return `${p.hitBreakpoints?.length ? 'bp' : p.reason} ${f.functionName || '-'} ${f.location.lineNumber + 1}:${f.location.columnNumber}`; }
  async ev(p, expression, frame = 0, extra = {}) { const r = await this.send('Debugger.evaluateOnCallFrame', { callFrameId: p.callFrames[frame].callFrameId, expression, returnByValue: false, ...extra }); return r; }
  async go(how = 'resume') { await this.send('Debugger.' + how); }
  async scope(p, frame = 0) { const o = []; for (const s of p.callFrames[frame].scopeChain) { if (s.type === 'global') continue; const r = await this.send('Runtime.getProperties', { objectId: s.object.objectId, ownProperties: true }); o.push(s.type + '{' + (r.result?.result ?? []).map((x) => x.name + '=' + (x.value?.description ?? JSON.stringify(x.value?.value) ?? x.value?.type)).join(',') + '}'); } return o.join(' '); }
  kill() { this.p.kill('SIGKILL'); }
}
export const val = (r) => r.error ? 'ERR ' + r.error.message : (r.result.exceptionDetails ? 'THROW ' : '') + (r.result.result.description ?? JSON.stringify(r.result.result.value) ?? r.result.result.type);
