// Ep9.serve of ep9_rt (R40 W4-4): the JS side of the HTTP bridge (src/serve.rs). Own code.
//
// The file is one function expression; src/serve.rs runs it at the first read of the global
// `Ep9` and calls it with `n`:
//   n.listen(port, hostname, maxBodyBytes, headerTimeoutMs, idleTimeoutMs)
//                     a new server that listens: { id, port } (the real port); a listen error
//                     is an Error with node's code
//   n.stop(id)        stops the server `id`
//   n.respond(token, status, body, list, length)   the answer of the request `token`, with the
//                     header list [name, value, ...] and its length; nothing when that request
//                     waits for no answer
//   n.fail(token, text)   one line on stderr and the 500 answer; only the line when that request
//                     waits for no answer
//   n.serveRequest, n.takeResponse   entries of the record of lib/fetch.js: a Request on
//                     checked values; the record of a Response with its body taken
// It runs after user code, so it reads no global and no prototype that user code can change
// after this point.
//
//  servers[id] = { run, fetch, owner }     fetch is read once, at serve(); owner is its `this`;
//                                          run is fetch bound to owner: 1 call with no host
//                                          function. It is null when bind throws (a trap of a
//                                          Proxy, a getter of `name` or `length`)
//  lastId, lastServer                      the server of the last request
//
//  dispatch(token, id, method, url, body, text)     one request (the request turn)
//    fetch(req) ─► a Response    ─► n.respond ─► undefined
//               ─► a throw       ─► n.fail    ─► undefined
//               ─► a primitive   ─► n.fail    ─► undefined
//               ─► other object  ─► it is the result: src/serve.rs waits for it as a promise
//  settle(token, v)          the value of that promise
//  failed(token, what, e)    its rejection
//  serveDefault(fetch, owner, port)   the default-export rule (ep9rt --port)
//  forget(id)                the server `id` is stopped and its last connection closed
//
// The record functions other than `Ep9` are reached through K.mods["ep9:serve"], so user code can
// call them: a token that is no token is a TypeError of the host functions.
(function (n) {
  'use strict';

  const NumberIsInteger = Number.isInteger;
  const ReflectApply = Reflect.apply;
  const FunctionBind = Function.prototype.bind;
  const StringCtor = String;
  const TypeErrorCtor = TypeError;

  // In the order of ep9_http::Method; `Other` (8) has its text.
  const METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'DELETE', 'OPTIONS', 'PATCH', 'TRACE'];

  // The defaults of both forms: Ep9.serve and the default-export rule (its port is the one of
  // ep9rt --port).
  const PORT = 3000;
  const HOSTNAME = '127.0.0.1';
  const MAX_BODY = 1048576;
  const HEADER_MS = 60000;
  const IDLE_MS = 5000;

  const { serveRequest, takeResponse, respond } = n;

  const servers = { __proto__: null };
  let lastId = -1;
  let lastServer = null;

  function isObject(v) {
    return (typeof v === 'object' && v !== null) || typeof v === 'function';
  }

  // The text of a thrown value: the stack of an error, else its string.
  function textOf(e) {
    try {
      if (isObject(e)) {
        const stack = e.stack;
        if (typeof stack === 'string' && stack !== '') return stack;
      }
      return StringCtor(e);
    } catch {
      return 'a value with no text';
    }
  }

  function failed(token, what, e) {
    n.fail(token, `${what}: ${textOf(e)}`);
  }

  // Sends `v` if it is a Response: true. False: it is not one.
  function send(token, v) {
    let s;
    try {
      s = takeResponse(v);
    } catch (e) {
      failed(token, 'the Response cannot be sent', e);
      return true;
    }
    if (s === null) return false;
    const list = s.hlist;
    respond(token, s.status, s.src, list, list.length);
    return true;
  }

  function notResponse(token, v) {
    n.fail(token, `fetch gave no Response: ${isObject(v) ? `a value of type ${typeof v}` : textOf(v)}`);
  }

  function serverOf(id) {
    const server = servers[id];
    if (server === undefined) throw new TypeErrorCtor('ep9_rt: Ep9.serve has no such server');
    lastId = id;
    lastServer = server;
    return server;
  }

  function dispatch(token, id, method, url, body, text) {
    const server = id === lastId ? lastServer : serverOf(id);
    const name = method === 0 ? 'GET' : method < 8 ? METHODS[method] : text;
    const req = serveRequest(name, url, body, token);
    const run = server.run;
    let res;
    try {
      res = run !== null ? run(req) : ReflectApply(server.fetch, server.owner, [req]);
    } catch (e) {
      failed(token, 'fetch threw', e);
      return undefined;
    }
    if (send(token, res)) return undefined;
    if (isObject(res)) return res;
    notResponse(token, res);
    return undefined;
  }

  function settle(token, v) {
    if (!send(token, v)) notResponse(token, v);
  }

  // An option that is an integer from `min` to `max`.
  function integer(v, name, min, max, value) {
    if (v === undefined) return value;
    if (!NumberIsInteger(v) || v < min || v > max) {
      throw new TypeErrorCtor(`Ep9.serve: ${name} must be an integer from ${min} to ${max}`);
    }
    return v;
  }

  // A server that listens, with checked options: { id, port }.
  function start(fetch, owner, port, hostname, maxBody, headerMs, idleMs) {
    const s = n.listen(port, hostname, maxBody, headerMs, idleMs);
    let run = null;
    try {
      run = ReflectApply(FunctionBind, fetch, [owner]);
    } catch {
      // dispatch calls `fetch` itself.
    }
    servers[s.id] = { __proto__: null, run, fetch, owner };
    noLast();
    return s;
  }

  // The id of a server is given again, and a server that is gone must not be held.
  function noLast() {
    lastId = -1;
    lastServer = null;
  }

  // The default-export rule (K.serveMain of src/serve.rs): `owner` is the default export, `fetch`
  // its function. It gives the real port.
  function serveDefault(fetch, owner, port) {
    return start(fetch, owner, port, HOSTNAME, MAX_BODY, HEADER_MS, IDLE_MS).port;
  }

  function forget(id) {
    delete servers[id];
    noLast();
  }

  const Ep9 = {
    serve(options) {
      if (!isObject(options)) throw new TypeErrorCtor('Ep9.serve: the options must be an object');
      const fetch = options.fetch;
      if (typeof fetch !== 'function') throw new TypeErrorCtor('Ep9.serve: fetch must be a function');
      const port = integer(options.port, 'port', 0, 65535, PORT);
      const hostIn = options.hostname;
      const hostname = hostIn === undefined ? HOSTNAME : hostIn;
      if (typeof hostname !== 'string') throw new TypeErrorCtor('Ep9.serve: hostname must be a string');
      const maxBody = integer(options.maxBodyBytes, 'maxBodyBytes', 0, 1073741824, MAX_BODY);
      const headerMs = integer(options.headerTimeoutMs, 'headerTimeoutMs', 1, 2147483647, HEADER_MS);
      const idleMs = integer(options.idleTimeoutMs, 'idleTimeoutMs', 1, 2147483647, IDLE_MS);
      const s = start(fetch, options, port, hostname, maxBody, headerMs, idleMs);
      let open = true;
      return {
        port: s.port,
        hostname,
        stop() {
          if (open) {
            open = false;
            n.stop(s.id);
          }
        },
      };
    },
  };

  return { __proto__: null, Ep9, dispatch, settle, failed, serveDefault, forget };
});
