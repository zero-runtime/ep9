// The helper of the HONO-SET programs (tests/e2e.rs runs tests/hono/*.mjs; this file sits under
// lib/, so it is not a program). Each call prints one line: the method and the path, the
// status, the response headers as name=value;... in iteration order, and the body text as JSON.
//   show(app, path, init, env, ctx)    app.request(path, init, env, ctx) (hono builds
//                                      http://localhost<path>)
//   showFetch(app, request)            app.fetch(request)
//   showBytes(app, path, init)         as show, but the body as <length> <sum> <first 16 bytes
//                                      in hex>: the text of a body hides a BOM and bad UTF-8

function headerText(res) {
  const headers = [];
  for (const [name, value] of res.headers) headers[headers.length] = `${name}=${value}`;
  return headers.join(';');
}

function label(path, init) {
  return `${init && init.method ? init.method : 'GET'} ${path}`;
}

export async function printResponse(name, res) {
  print(name, res.status, headerText(res), JSON.stringify(await res.text()));
}

export async function show(app, path, init, env, ctx) {
  await printResponse(label(path, init), await app.request(path, init, env, ctx));
}

export async function showFetch(app, request) {
  const url = new URL(request.url);
  await printResponse(`${request.method} ${url.pathname}${url.search}`, await app.fetch(request));
}

export async function showBytes(app, path, init) {
  const res = await app.request(path, init);
  const bytes = new Uint8Array(await res.arrayBuffer());
  let sum = 0;
  for (const b of bytes) sum = (sum * 31 + b) >>> 0;
  const first = Array.from(bytes.subarray(0, 16), (b) => b.toString(16).padStart(2, '0')).join('');
  print(label(path, init), res.status, headerText(res), bytes.length, sum, first);
}
