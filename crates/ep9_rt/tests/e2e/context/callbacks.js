// stress-every: 200
// The store of an AsyncLocalStorage in the callbacks of the runtime: timers, ticks, files, streams, events, ports, workers.
'use strict';
const { AsyncLocalStorage, AsyncResource } = require('node:async_hooks');
const A = new AsyncLocalStorage();
const B = new AsyncLocalStorage({ defaultValue: 'b0', name: 'B' });
const s = () => `${A.getStore()}/${B.getStore()}`;
const log = (...x) => console.log(...x, s());
const sleep = (n) => new Promise((r) => setTimeout(r, n));
const fs = require('fs');
const fsp = require('fs/promises');
const os = require('os');
const path = require('path');
const util = require('util');
const { EventEmitter, once } = require('events');
const { Readable, Writable, Transform, finished } = require('stream');
const sp = require('stream/promises');
const tp = require('timers/promises');
const { Worker, MessageChannel } = require('worker_threads');
const tests = {
  async timers() { await new Promise((r) => { setTimeout(() => { log("timeout"); r(); }, 1); }); await new Promise((r) => { let n = 0; const t = setInterval(() => { log("interval"); A.enterWith("i" + n); if (++n === 3) { clearInterval(t); r(); } }, 1); }); await new Promise((r) => setImmediate(() => { log("immediate"); r(); })); await new Promise((r) => { const t = A.run("made", () => setTimeout(() => { log("refresh"); if (t.k) r(); else { t.k = 1; A.run("refresher", () => t.refresh()); } }, 1)); }); },
  async timers_promises() { await tp.setTimeout(1); log("tp timeout"); await tp.setImmediate(); log("tp immediate"); let n = 0; for await (const _ of tp.setInterval(1)) { log("tp interval"); if (++n === 2) break; } await tp.scheduler.wait(1); log("wait"); await util.promisify(setTimeout)(1); log("promisified"); },
  async ticks() { await new Promise((r) => { process.nextTick((a) => { log("tick", a); A.enterWith("t"); process.nextTick(() => { log("tick in tick"); r(); }); }, 5); process.nextTick(() => log("second tick")); }); await new Promise((r) => queueMicrotask(() => { log("microtask"); r(); })); },
  async fs_cb() { await new Promise((r) => fs.readFile(__filename, () => { log("readFile"); r(); })); await new Promise((r) => fs.stat("nope", (e) => { log("stat", e.code); r(); })); await new Promise((r) => fs.readdir(__dirname, () => { log("readdir"); r(); })); const f = path.join(os.tmpdir(), "actx" + process.pid); await new Promise((r) => fs.writeFile(f, "x", () => { log("writeFile"); fs.unlink(f, () => { log("unlink"); r(); }); })); await new Promise((r) => fs.open(__filename, (e, fd) => { log("open"); fs.read(fd, Buffer.alloc(4), 0, 4, 0, () => { log("read"); fs.close(fd, () => { log("close"); r(); }); }); })); await new Promise((r) => fs.realpath(__dirname, () => { log("realpath"); r(); })); await new Promise((r) => fs.exists(".", () => { log("exists"); r(); })); },
  async fs_promises() { await fsp.readFile(__filename); log("fsp readFile"); const h = await fsp.open(__filename); log("fsp open"); await h.read(Buffer.alloc(3), 0, 3, 0); log("h read"); await h.close(); log("h close"); await fsp.stat("nope").catch(() => log("fsp catch")); const d = await fsp.opendir(__dirname); let n = 0; for await (const e of d) if (n++ < 1) log("opendir"); },
  async streams() { await new Promise((r) => { const st = fs.createReadStream(__filename, { highWaterMark: 1 << 20 }); A.run("on data", () => st.on("data", () => log("data"))); st.on("open", () => log("open")).on("end", () => log("end")).on("close", () => { log("close"); r(); }); }); const c = []; await sp.pipeline(Readable.from(["a", "b"]), new Transform({ transform(x, e, cb) { log("transform"); setTimeout(cb, 1, null, x); } }), new Writable({ write(x, e, cb) { log("write"); setImmediate(cb); }, final(cb) { log("final"); cb(); } })); log("pipeline"); await new Promise((r) => { const w = new Writable({ write(x, e, cb) { setTimeout(cb, 1); } }); finished(w, () => { log("finished"); r(); }); A.run("writer", () => w.write("x", () => log("write cb"))); w.end(() => log("end cb")); }); for await (const x of Readable.from([1, 2])) log("readable it"); },
  async events() { const e = new EventEmitter(); A.run("listener", () => e.on("x", () => log("on x"))); A.run("emitter", () => e.emit("x")); const p = once(e, "y"); A.run("emitter", () => setTimeout(() => e.emit("y"), 1)); await p; log("once"); const t = new EventTarget(); A.run("l", () => t.addEventListener("z", () => log("et"))); A.run("d", () => t.dispatchEvent(new Event("z"))); const ac = new AbortController(); A.run("l", () => ac.signal.addEventListener("abort", () => log("abort"))); A.run("aborter", () => ac.abort()); await new Promise((r) => { const live = setTimeout(() => {}, 5000); AbortSignal.timeout(1).addEventListener("abort", () => { log("signal timeout"); clearTimeout(live); r(); }); }); },
  async resource() { const r = A.run("res", () => new AsyncResource("R")); r.runInAsyncScope(() => log("in scope")); const f = A.run("bound", () => AsyncResource.bind(() => log("bound fn"))); f(); const sn = A.run("snap", () => AsyncLocalStorage.snapshot()); sn(() => log("snapshot")); A.run("other", () => sn(() => log("snapshot 2"))); const g = A.run("albind", () => AsyncLocalStorage.bind((x) => { log("als bind", x); return 3; })); log("ret", g(1)); },
  async ports() { const { port1, port2 } = new MessageChannel(); await new Promise((r) => { A.run("receiver", () => port2.on("message", () => log("port on"))); port2.once("message", r); A.run("sender", () => port1.postMessage(1)); }); await new Promise((r) => { port2.on("close", () => { log("port close"); r(); }); port1.close(); }); const w = new Worker("const {parentPort:p}=require('worker_threads'); p.postMessage(1); p.once('message',()=>p.close())", { eval: true }); w.on("online", () => log("online")); await new Promise((r) => w.once("message", () => { log("worker message"); w.postMessage(1); r(); })); await new Promise((r) => w.on("exit", () => { log("worker exit"); r(); })); },
  async structured() { log("clone"); const { port1, port2 } = new MessageChannel(); await new Promise((r) => { port2.onmessage = () => { log("onmessage"); r(); }; port1.postMessage(2); }); port1.close(); },
};
(async () => {
  for (const [k, f] of Object.entries(tests)) {
    console.log('--', k, s());
    await A.run(k, f);
    console.log('  end', s());
  }
  A.enterWith('top');
  await (async () => { log('f1'); })();
})().then(() => { log('last'); process.on('exit', () => log('exit')); });
log('main');
