// The helper of the HONO-SET programs (tests/e2e.rs runs tests/hono/*.mjs; this file sits under
// lib/, so it is not a program). Each call prints one line: the method and the path, the
// status, the response headers as name=value;... in iteration order, and the body text as JSON.
//   show(app, path, init)    app.request(path, init) (hono builds http://localhost<path>)
//   showFetch(app, request)  app.fetch(request)

export async function printResponse(label, res) {
  const headers = [];
  for (const [name, value] of res.headers) headers[headers.length] = `${name}=${value}`;
  print(label, res.status, headers.join(';'), JSON.stringify(await res.text()));
}

export async function show(app, path, init) {
  const method = init && init.method ? init.method : 'GET';
  await printResponse(`${method} ${path}`, await app.request(path, init));
}

export async function showFetch(app, request) {
  const url = new URL(request.url);
  await printResponse(`${request.method} ${url.pathname}${url.search}`, await app.fetch(request));
}
