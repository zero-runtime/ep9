// Scratch (branch m3m17/hono-hot, never merged). A ladder of one B0 call: each step is the B0 loop of b0.mjs with one more
// piece of the request, so the differences of the steps add up to the whole call.
//   <engine> lad.mjs <mode> <step> <calls>      <engine> lad.mjs list <mode>
// mode: native | lib (ep9's fetch.js text with JS host functions, any engine) | shim |
//       serve (ep9rt of the serve branch + the hook patch: the Request and the answer as Ep9.serve makes and takes them)
const [mode, step, callsArg] = process.argv.slice(2);
const argMode = mode === 'list' ? step : mode;
if (argMode === 'shim') (await import('../shim.mjs')).install(globalThis);
if (argMode === 'lib') (await import('../hhr/lib.mjs')).install(globalThis);
Request; // the first read of the lazy global
if (argMode === 'serve' && !globalThis.__hhr) (await import('../hhr/lib.mjs')).install(globalThis); // node: the patched fetch.js text
const { Hono } = await import('hono');
const { cors } = await import('hono/cors');
const { secureHeaders } = await import('hono/secure-headers');
const { Context } = await import('../node_modules/hono/dist/context.js');
const kitApp = (await import('../app.mjs')).default;
Request; // the first read of the lazy global
const hook = globalThis.__hhr;
const serve = argMode === 'serve';
if (serve && !hook) throw new Error('no hook');

const ok = (c) => c.text('ok');
const jsonId = (c) => c.json({ id: c.req.param('id') });
const mk = (mws) => {
  const app = new Hono();
  app.get('/health', ok); app.get('/user', ok); app.get('/user/comments', ok); app.get('/user/avatar', ok);
  app.get('/user/lookup/username/:username', ok); app.get('/user/lookup/email/:address', ok);
  app.get('/event/:id', ok); app.get('/event/:id/comments', ok); app.post('/event/:id/comment', ok);
  app.get('/map/:location/events', ok); app.get('/status', ok); app.get('/very/deeply/nested/route/hello/there', ok);
  app.get('/static/*', ok); app.get('/posts', ok); app.get('/posts/:id', ok); app.put('/posts/:id', ok);
  app.delete('/posts/:id', ok); app.get('/posts/:id/comments', ok); app.post('/posts/:id/comments', ok);
  app.get('/api/v1/items/:itemId', ok); app.get('/api/v1/search', ok);
  app.get('/', ok); app.get('/json', ok); app.get('/id/:id', ok); app.post('/json', ok);
  for (const m of mws) app.use('/mw/*', m);
  app.get('/mw/user/:id', jsonId);
  return app;
};
const e1 = async (_c, next) => { await next(); };
const mSet = async (c, next) => { c.set('t', 1); await next(); };
const mHdr = async (c, next) => { await next(); c.header('x-mw', '3'); };

const CASES = {
  HR1: ['GET', 'http://localhost/', null], HR2: ['GET', 'http://localhost/json', null],
  HR3: ['GET', 'http://localhost/id/1?name=bun', null], HR4: ['POST', 'http://localhost/json', '{"hello":"world"}'],
  HR5: ['GET', 'http://localhost/mw/user/1', null],
};
const TXT = Promise.resolve('');
const DUMMY = { status: 200 };
const enc = new TextEncoder();
function build(id, cut, app = kitApp, handler) {
  const [method, url, body] = CASES[id];
  const init = { method };
  if (body !== null) { init.body = body; init.headers = { 'content-type': 'application/json' }; }
  const bytes = body === null ? null : enc.encode(body);
  const mkReq = serve ? () => hook.serveRequest(method, url, bytes, -1) : () => new Request(url, init);
  let sink = 0;
  // The pieces of hono-base.js #dispatch, cut after a piece.
  const cutCall = {
    skel: () => DUMMY,
    req: () => { mkReq(); return DUMMY; },
    route: () => { const r = mkReq(); const path = app.getPath(r, { env: undefined }); app.router.match(r.method, path); return DUMMY; },
    ctx: () => {
      const r = mkReq(); const path = app.getPath(r, { env: undefined }); const matchResult = app.router.match(r.method, path);
      new Context(r, { path, matchResult, env: undefined, executionCtx: undefined, notFoundHandler: ok, errorHandler: ok });
      return DUMMY;
    },
    hnd: () => {
      const r = mkReq(); const path = app.getPath(r, { env: undefined }); const matchResult = app.router.match(r.method, path);
      const c = new Context(r, { path, matchResult, env: undefined, executionCtx: undefined, notFoundHandler: ok, errorHandler: ok });
      return handler !== undefined ? handler(c) : matchResult[0][0][0][0](c);
    },
    app: () => app.fetch(mkReq()),
  };
  const call = cutCall[cut === 'hdr' || cut === 'all' || cut === 'take' ? 'app' : cut];
  if (cut === 'hdr') {
    return async () => { const res = await call(); let size = res.status; for (const [k, v] of res.headers) size += k.length + v.length; return size + (await TXT).length; };
  }
  if (cut === 'all') {
    return async () => { const res = await call(); let size = res.status; for (const [k, v] of res.headers) size += k.length + v.length; return size + (await res.text()).length; };
  }
  if (cut === 'take') { // the respond step of Ep9.serve: the record of the answer
    return async () => { const res = await call(); const s = hook.takeResponse(res); return s.status + s.hlist.length + s.src.length + (await TXT).length; };
  }
  return async () => { const res = await call(); return res.status + (await TXT).length; };
}
const steps = {};
const S = ['skel', 'req', 'route', 'ctx', 'hnd', 'app'];
const end = serve ? ['take'] : ['hdr', 'all'];
for (const id of ['HR1', 'HR2', 'HR3']) for (const s of [...S, ...end]) steps[`${id}.${s}`] = () => build(id, s);
for (const s of S.slice(0, 4)) steps[`HR4.${s}`] = () => build('HR4', s);
steps['HR4.body'] = () => build('HR4', 'hnd', kitApp, async (c) => { await c.req.json(); return DUMMY; });
for (const s of ['hnd', 'app', ...end]) steps[`HR4.${s}`] = () => build('HR4', s);
for (const s of S.slice(0, 4)) steps[`HR5.${s}`] = () => build('HR5', s, mk([]));
const L5 = { hnd0: ['hnd', () => []], app0: ['app', () => []], lev5: ['app', () => [e1, e1, e1, e1, e1]], set: ['app', () => [e1, mSet, e1, e1, e1]],
  hdr3: ['app', () => [e1, mSet, mHdr, e1, e1]],
  // hhn: the same 2 steps with no c.header after next(): sec0 - cors0 = secureHeaders alone; sec - sec0 = the c.header and its copy
  cors0: ['app', () => [e1, mSet, e1, cors(), e1]], sec0: ['app', () => [e1, mSet, e1, cors(), secureHeaders()]], cors: ['app', () => [e1, mSet, mHdr, cors(), e1]], sec: ['app', () => [e1, mSet, mHdr, cors(), secureHeaders()]] };
for (const k in L5) steps[`HR5.${k}`] = () => build('HR5', L5[k][0], mk(L5[k][1]()));
for (const s of end) steps[`HR5.${s}`] = () => build('HR5', s);

async function main() {
  if (mode === 'list') { process.stdout.write(`${Object.keys(steps).join(' ')}\n`); return; }
  const f = steps[step]();
  const calls = Number(callsArg);
  const first = await f();
  let sink = 0;
  let bad = 0;
  for (let i = 0; i < calls; i++) {
    const n = await f();
    sink += n;
    if (n !== first) bad++;
  }
  process.stderr.write(`lad ${step} ${mode} calls=${calls} one=${first} sink=${sink} bad=${bad}\n`);
}
await main();
