// stress-every: 100
// A program that looks at everything it can reach, and keeps it in a Map, a Set, a WeakMap and a WeakSet, changes
// nothing: ports, workers, clones and the classes of the web work as before. (ep9 keeps values of its own at a symbol
// of the global object; the count is not printed.)
const { Worker, isMainThread, parentPort, workerData, MessageChannel, BroadcastChannel, receiveMessageOnPort } = require('worker_threads');
const list = ['assert', 'buffer', 'child_process', 'crypto', 'events', 'fs', 'os', 'path', 'perf_hooks', 'querystring',
  'stream', 'string_decoder', 'timers', 'timers/promises', 'url', 'util', 'vm'];

// (the environment and the report of the process are not read)
const closed = new Set([process.env, Object.getOwnPropertyDescriptor(process, 'report')?.value]);
function walk(...roots) {
  const map = new Map(), set = new Set(), weak = new WeakMap(), weakSet = new WeakSet(), refs = [];
  const gone = new FinalizationRegistry(() => {});
  const todo = roots;
  const see = (v) => {
    if (v === null || (typeof v !== 'object' && typeof v !== 'function') || map.has(v) || closed.has(v)) return;
    map.set(v, map.size);
    set.add(v);
    weak.set(v, 1);
    weakSet.add(v);
    if (refs.length < 100) refs.push(new WeakRef(v));
    gone.register(v, 1);
    todo.push(v);
  };
  roots.splice(0).forEach(see);
  for (let i = 0; i < todo.length; i++) {
    const o = todo[i];
    see(Object.getPrototypeOf(o));
    Object.isExtensible(o);
    for (const k of Reflect.ownKeys(o)) {
      const d = Reflect.getOwnPropertyDescriptor(o, k);
      if (d === undefined) continue;
      if ('value' in d) see(d.value);
      else { see(d.get); see(d.set); }
    }
    if (o instanceof Map) for (const [k, v] of Map.prototype.entries.call(o)) { see(k); see(v); }
  }
  return map.size;
}

const everything = () => {
  // (the classes of the web are made at their first use)
  const first = [new Response('x'), new Headers({ a: 'b' }).entries(), new Request('http://a.test/'), new URL('http://a.test/?b=c').searchParams.entries(),
    new AbortController(), new MessageChannel(), new MessageEvent('message', { data: 1 }), new TextDecoder(), new URLPattern({ pathname: '/:a' })];
  const channel = first[5];
  const n = walk(globalThis, ...list.map((name) => require(name)), require('worker_threads'), module, require, ...first);
  channel.port1.close();
  return n > 2000;
};

const once = (target, name) => new Promise((resolve) => target.once(name, resolve));
async function use(say) {
  const { port1, port2 } = new MessageChannel();
  port2.postMessage({ a: 1 });
  say('receive', receiveMessageOnPort(port1).message);
  const moved = new MessageChannel();
  const buffer = new ArrayBuffer(8);
  port2.postMessage({ port: moved.port2, buffer }, [moved.port2, buffer]);
  const m = await once(port1, 'message');
  m.port.postMessage('through a moved port');
  say('message', m.buffer.byteLength, buffer.byteLength, await once(moved.port1, 'message'));
  moved.port1.close();
  try { port2.postMessage(() => {}); } catch (e) { say(e.name, e instanceof DOMException); }
  try { structuredClone(port1); } catch (e) { say(e.name, e.message); }
  port1.close();
  await once(port1, 'close');
  const [a, b] = [new BroadcastChannel('walk'), new BroadcastChannel('walk')];
  const heard = new Promise((resolve) => { b.onmessage = (e) => resolve(e.data); });
  a.postMessage('to all');
  say('broadcast', await heard);
  a.close();
  b.close();

  const h = new Headers([['b', '1'], ['a', '2']]);
  h.append('a', '3');
  say('headers', [...h].join(' '), [...h.keys()].join());
  const r = new Response('body', { status: 201, headers: h });
  say('response', r.status, r.headers.get('a'), await r.clone().text(), await r.text());
  const q = new Request('http://a.test/b', { method: 'POST', body: new URLSearchParams('c=d') });
  say('request', q.method, q.url, q.headers.get('content-type'), await q.text());
  const u = new URL('http://a.test/b?c=d&e=f');
  u.searchParams.append('g', 'h');
  say('url', u.href, [...u.searchParams].join(' '), URL.canParse('x'));
  say('pattern', new URLPattern({ pathname: '/:a' }).exec('http://a.test/b').pathname.groups.a);
  say('text', new TextDecoder().decode(new TextEncoder().encode('\u00e9')), atob(btoa('x')));

  const stop = new AbortController();
  stop.signal.addEventListener('abort', (e) => say('abort', e.type, stop.signal.aborted));
  stop.abort();
  say('clone', structuredClone(new Map([[{ a: 1 }, new Date(0)]])));
  await new Promise((resolve) => setTimeout(resolve, 1));
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => process.nextTick(resolve));
  say('timers');
  const parts = [];
  for await (const part of require('stream').Readable.from(['a', 'b'])) parts.push(part + part);
  say('stream', parts);
  say('vm', require('vm').runInNewContext('[1, 2].map((x) => x * y)', { y: 2 }).join());
  say('import', (await import('node:path')).basename('/a/b'), typeof performance.now());
}

(async () => {
  if (!isMainThread) {
    parentPort.postMessage(['walked', everything()]);
    await use((...line) => parentPort.postMessage(line));
    parentPort.postMessage(workerData);
    parentPort.on('message', (m) => { parentPort.postMessage(m); setTimeout(() => { parentPort.close(); throw new RangeError('the end'); }, 50); });
    return;
  }
  console.log('walked', everything());
  await use((...line) => console.log(...line));
  const w = new Worker(__filename, { workerData: new Set(['data']) });
  w.on('message', (line) => {
    console.log('worker:', ...(line instanceof Set || typeof line === 'string' ? [line] : line));
    if (line instanceof Set) w.postMessage('and back');
  });
  w.on('error', (e) => console.log(`${e.name}: ${e.message}`, e instanceof RangeError));
  console.log('exit', await once(w, 'exit'));
})();
