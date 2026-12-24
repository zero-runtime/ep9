// ep9 code (R40 W4-4): the program of crates/ep9_rt/tests/serve.rs. One Ep9.serve server with a
// route for each case; argv[2] is a JSON object of more options. It prints "listening <port>".
const extra = JSON.parse(process.argv[2] ?? '{}');

// Requests of /hold: each waits for the next /release.
let held = [];
const release = () => {
  const list = held;
  held = [];
  for (const answer of list) answer(new Response('released'));
  return list.length;
};

let lateText;
const late = new Promise((resolve) => {
  lateText = resolve;
});
const kept = new Response('once');
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const big = 'abcdefghijklmnop'.repeat(4 << 16); // 4 MiB
let bigs = 0;

const routes = {
  __proto__: null,
  '/hi': () => new Response('Hi'),
  '/echo': async (req) => new Response(await req.arrayBuffer()),
  '/text': async (req) => new Response(await req.text()),
  '/json': async (req) => Response.json({ got: await req.json() }),
  '/n': (req, url) => new Response(`n${url.search}`),

  // Async handlers (E7).
  '/timer': async () => {
    await sleep(5);
    return new Response('timer');
  },
  '/sleep': async (req, url) => {
    await sleep(Number(url.search.slice(1)));
    return new Response('slept');
  },
  '/ready': () => Promise.resolve(new Response('ready')),
  '/micro': async () => {
    for (let i = 0; i < 10; i++) await null;
    return new Response('micro');
  },
  '/tick': () => new Promise((resolve) => process.nextTick(() => resolve(new Response('tick')))),
  '/thenable': () => ({ then: (ok) => ok(new Response('thenable')) }),

  // Errors (E8 to E10).
  '/reject': () => Promise.reject(new Error('boom reject')),
  '/reject-late': async () => {
    await sleep(2);
    throw new RangeError('boom late');
  },
  '/throw': () => {
    throw new TypeError('boom throw');
  },
  '/throw-odd': () => {
    throw {
      get stack() {
        throw 1;
      },
      toString() {
        throw 2;
      },
    };
  },
  '/throw-text': () => {
    throw 'boom text';
  },
  '/bad-then': () => ({
    get then() {
      throw new Error('boom then');
    },
  }),
  '/exit': () => process.exit(3),
  '/undefined': () => undefined,
  '/string': () => 'a string',
  '/object': () => ({ status: 200 }),
  '/p42': async () => 42,

  // E11, E16.
  '/hold': () => new Promise((resolve) => held.push(resolve)),
  '/hold-throw': async () => {
    await new Promise((resolve) => held.push(resolve));
    throw new Error('boom gone');
  },
  '/held': () => new Response(String(held.length)),
  '/release': () => new Response(String(release())),
  '/big': (req, url) => {
    bigs++;
    return new Response(big.repeat(Number(url.search.slice(1)) || 1));
  },
  '/big-late': async (req, url) => {
    await sleep(5);
    return routes['/big'](req, url);
  },
  '/bigs': () => new Response(String(bigs)),
  // No other JS and no IO for so many ms (E15).
  '/block': (req, url) => {
    const end = Date.now() + Number(url.search.slice(1));
    while (Date.now() < end);
    return new Response('blocked');
  },
  '/stop': () => {
    server.stop();
    server.stop();
    return new Response('stopping');
  },
  '/stop-then-release': () => {
    server.stop();
    setTimeout(release, 5);
    return new Response('stopping');
  },

  // Request data (E18).
  '/info': async (req) => {
    const before = req.bodyUsed;
    const body = await req.text();
    return Response.json({
      method: req.method, url: req.url, headers: [...req.headers], before, after: req.bodyUsed, body,
    });
  },
  '/get': (req) => new Response([
    req.headers.get('X-ONE'), req.headers.get('x-two'), req.headers.has('nope'), req.headers.get('x-latin'),
    req.headers === req.headers, req instanceof Request,
  ].join('|')),
  '/clone': async (req) => {
    const c = req.clone();
    const r = new Request(c, { method: 'PUT' });
    const a = [c.headers.get('x-one'), r.headers.get('x-one'), r.method, r.url === req.url, c.bodyUsed];
    return new Response([...a, await req.text(), await r.text()].join('|'));
  },
  '/twice': async (req) => {
    await req.text();
    return new Response(await req.text().catch((e) => e.name));
  },
  '/late-headers': (req) => {
    setTimeout(() => {
      try {
        lateText(`no error: ${[...req.headers].length}`);
      } catch (e) {
        lateText(`${e.name}: ${e.message}`);
      }
    }, 2);
    return new Response('now');
  },
  '/late': async () => new Response(await late),
  '/early-headers': async (req) => {
    const { headers } = req;
    await sleep(2);
    return new Response(headers.get('x-one'));
  },

  // Response forms (E19).
  '/null': () => new Response(null),
  '/null-length': (req, url) => new Response(null, { headers: { 'content-length': url.search.slice(1) } }),
  '/empty': () => new Response(''),
  '/utf8': () => new Response('h\u00e9 \u20ac \u{1f600} \ud800'),
  '/latin1-body': () => new Response('caf\u00e9'),
  '/bytes': () => new Response(new Uint8Array([0, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9]).subarray(1)),
  '/buffer': () => new Response(new Uint8Array([104, 105]).buffer),
  '/204': () => new Response(null, { status: 204 }),
  '/304': () => new Response(null, { status: 304, headers: { etag: '"x"' } }),
  '/418': () => new Response('teapot', { status: 418, statusText: 'not sent' }),
  '/cookies': () => {
    const r = new Response('c');
    r.headers.append('Set-Cookie', 'a=1');
    r.headers.append('set-cookie', 'b=2');
    r.headers.append('X-Join', '1');
    r.headers.append('x-join', '2');
    r.headers.set('x-latin', 'caf\u00e9');
    return r;
  },
  '/owned': () => new Response('owned', {
    headers: {
      'content-length': '999', 'transfer-encoding': 'chunked', date: 'never', 'keep-alive': 'timeout=9',
      connection: 'upgrade', 'x-mine': 'yes',
    },
  }),
  '/close': () => new Response('close', { headers: { connection: 'x, Close' } }),
  '/many': () => new Response('many', {
    headers: Array.from({ length: 40 }, (_, i) => [`x-h${i}`, `v${i}`]),
  }),
  '/plain': () => new Response('plain', { headers: { 'content-type': 'text/plain' } }),
  '/used': async () => {
    const r = new Response('used');
    await r.text();
    return r;
  },
  '/kept': () => kept,
  '/fake': () => ({ __proto__: Response.prototype }),
};

const server = Ep9.serve({
  fetch(req) {
    const url = new URL(req.url);
    const f = routes[url.pathname];
    return f === undefined ? new Response('no route', { status: 404 }) : f(req, url);
  },
  port: 0,
  ...extra,
});
process.stdout.write(`listening ${server.port}\n`);
