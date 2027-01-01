// stress-every: 3
// HTTPParser of node:_http_common: the events, the codes and the places of llhttp as node uses it.
'use strict';
const { HTTPParser, methods, parsers, freeParser } = require('_http_common');
const { REQUEST, RESPONSE, kOnMessageBegin, kOnHeaders, kOnHeadersComplete, kOnBody, kOnMessageComplete, kLenientAll } = HTTPParser;
const slots = [kOnMessageBegin, kOnHeaders, kOnHeadersComplete, kOnBody, kOnMessageComplete];
const bytes = (s) => Buffer.from(s, 'latin1');
const code = (r) => (r instanceof Error ? `${r.message} ${r.code} "${r.reason}"` : String(r)); // (the place is a random number in node: a pointer into another buffer)
const show = (r) => (r instanceof Error ? `${r.message} ${r.code} "${r.reason}" ${r.bytesParsed} ${Object.keys(r)}` : String(r));
function make(kind, { answer = 0, max, flags, skip = [], limit } = {}) {
  const log = [], p = new HTTPParser(); p.initialize(kind, {}, max ?? 0, flags ?? 0); if (limit !== undefined) p.maxHeaderPairs = limit;
  const on = { [kOnMessageBegin]: () => { log.push('begin'); }, [kOnHeaders]: (h, url) => { log.push(`headers ${h.length} ${h.slice(0, 4).join('|')} url=${url}`); },
    [kOnHeadersComplete]: (...a) => { log.push('head ' + JSON.stringify(a.map((x) => (x === undefined ? null : x)))); return answer; },
    [kOnBody]: (b) => { log.push(`body ${b.constructor.name} ${b.latin1Slice().replace(/\r/g, '<CR>').replace(/\n/g, '<LF>')}`); }, [kOnMessageComplete]: () => { log.push('end'); } };
  for (const s of slots) if (!skip.includes(s)) p[s] = on[s];
  return { p, log };
}
function run(name, kind, text, options = {}) {
  const { p, log } = make(kind, options); const b = bytes(text); const r = p.execute(b); const f = r instanceof Error ? 'no finish' : show(p.finish());
  console.log(`-- ${name}\n   ${log.join('\n   ')}\n   = ${show(r)}; ${f}`);
  // the same, byte by byte: the same texts, other places
  if (b.length > 400) return; const one = make(kind, options); let last; let at = 0; for (; at < b.length; at++) { last = one.p.execute(b.subarray(at, at + 1)); if (last instanceof Error) break; if (last !== 1) break; }
  const join = (l) => { const out = []; for (const x of l) { const y = out.at(-1); if (x.startsWith('body') && y?.startsWith('body')) out[out.length - 1] = y + x.slice(12); else out.push(x); } return out.join('\n'); };
  console.log('   in bytes:', join(one.log) === join(log) ? 'same' : one.log, at === b.length ? 'all' : `${at} ${show(last)}`);
}
run('get', REQUEST, 'GET /a?b=1 HTTP/1.1\r\nHost: x\r\nX-Y:  spaces \t \r\n\r\n');
run('pipelined', REQUEST, 'GET /1 HTTP/1.1\r\n\r\nPOST /2 HTTP/1.1\r\nContent-Length: 5\r\n\r\nhelloGET /3 HTTP/1.0\r\n\r\n');
run('chunks', REQUEST, 'POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5;name=v;q="a b"\r\nhello\r\n6\r\n world\r\n0\r\nVary: *\r\nContent-Type: text/plain\r\n\r\n');
run('response', RESPONSE, 'HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nbodyHTTP/1.1 404 Not Found \xe9\r\nContent-Length: 0\r\n\r\n');
run('1xx', RESPONSE, 'HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.1 204 No Content\r\n\r\nHTTP/1.1 304 Not Modified\r\nContent-Length: 7\r\n\r\n');
run('to the end', RESPONSE, 'HTTP/1.0 200 OK\r\n\r\nall of this\r\n\r\n');
run('no body', RESPONSE, 'HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n', { answer: 1 });
run('upgrade', REQUEST, 'GET /ws HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n\x01\x02rest');
run('connect', REQUEST, 'CONNECT a.example:443 HTTP/1.1\r\nHost: a.example\r\n\r\nhead bytes');
run('101', RESPONSE, 'HTTP/1.1 101 Switching Protocols\r\nConnection: upgrade\r\nUpgrade: x\r\n\r\nrest', { answer: 0 });
run('keep-alive 1.0', REQUEST, 'GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n');
run('close', REQUEST, 'GET / HTTP/1.1\r\nConnection: close\r\n\r\nGET / HTTP/1.1\r\n\r\n');
run('fold', REQUEST, 'GET / HTTP/1.1\r\nA: b\r\n c\r\n\r\n', { flags: kLenientAll });
const wrong = { 'method': 'GOT / HTTP/1.1\r\n\r\n', 'lower case': 'get / HTTP/1.1\r\n\r\n', 'no version': 'GET / HTTX/1.1\r\n\r\n', 'version 3': 'GET / HTTP/3.0\r\n\r\n', 'target': 'GET \x01 HTTP/1.1\r\n\r\n', 'tab behind the target': 'GET / \tHTTP/1.1\r\n\r\n',
  'space in a name': 'GET / HTTP/1.1\r\nA B: c\r\n\r\n', 'space before the colon': 'GET / HTTP/1.1\r\nA : c\r\n\r\n', 'no colon': 'GET / HTTP/1.1\r\nABC\r\n\r\n', 'NUL in a value': 'GET / HTTP/1.1\r\nA: b\0c\r\n\r\n', 'LF alone': 'GET / HTTP/1.1\nA: b\n\n', 'CR alone': 'GET / HTTP/1.1\r\nA: b\rC: d\r\n\r\n',
  'two lengths': 'POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n', 'length': 'POST / HTTP/1.1\r\nContent-Length: 1x\r\n\r\n', 'large length': 'POST / HTTP/1.1\r\nContent-Length: 18446744073709551616\r\n\r\n', 'both': 'POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n',
  'encoding': 'POST / HTTP/1.1\r\nTransfer-Encoding: chunked, gzip\r\n\r\n', 'chunk size': 'POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n', 'chunk end': 'POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nabc\r\n', 'http2': 'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n' };
for (const [name, text] of Object.entries(wrong)) { run(name, REQUEST, text); run(name + ', lenient', REQUEST, text, { flags: kLenientAll }); }
run('a request to a response parser', RESPONSE, 'GET / HTTP/1.1\r\n\r\n'); run('status', RESPONSE, 'HTTP/1.1 20 OK\r\n\r\n'); run('cut', REQUEST, 'POST / HTTP/1.1\r\nContent-Length: 5\r\n\r\nab'); run('cut head', RESPONSE, 'HTTP/1.1 200 OK\r\nA: ');
const many = (n) => Array.from({ length: n }, (_, i) => `H${i}: ${i}\r\n`).join('');
run('31 headers', REQUEST, `GET /p HTTP/1.1\r\n${many(31)}\r\n`); run('70 headers', REQUEST, `GET /p HTTP/1.1\r\n${many(70)}\r\n`); run('limit of the count', REQUEST, `GET /p HTTP/1.1\r\n${many(5)}\r\n`, { limit: 8 }); run('no limit for a response', RESPONSE, `HTTP/1.1 200 OK\r\n${many(5)}\r\n`, { limit: 8 });
run('head too long', REQUEST, `GET /p HTTP/1.1\r\nA: ${'x'.repeat(200)}\r\n\r\n`, { max: 100 }); run('head too long for the default', REQUEST, `GET /p HTTP/1.1\r\nA: ${'x'.repeat(17000)}\r\n\r\n`); run('extensions', REQUEST, `POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2;${'e'.repeat(17000)}\r\nab\r\n`);
run('no functions', REQUEST, 'POST /x HTTP/1.1\r\nContent-Length: 2\r\n\r\nab', { skip: slots }); run('only the end', REQUEST, 'POST /x HTTP/1.1\r\nContent-Length: 2\r\n\r\nab', { skip: slots.slice(0, 4) });

// a throw goes out, and the parser is at its end
{ const { p } = make(REQUEST); p[kOnHeadersComplete] = () => { throw new TypeError('from the program'); }; try { p.execute(bytes('GET / HTTP/1.1\r\n\r\n')); } catch (e) { console.log(e.name, e.message); } console.log(code(p.execute(bytes('GET / HTTP/1.1\r\n\r\n')))); }
{ const { p } = make(REQUEST); p[kOnBody] = () => { throw new RangeError('body'); }; try { p.execute(bytes('POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\nab')); } catch (e) { console.log(e.name, e.message); } console.log(code(p.execute(bytes('x')))); }
// the bytes of now
{ const { p, log } = make(REQUEST); p[kOnHeadersComplete] = () => { log.push(p.getCurrentBuffer().latin1Slice(0, 5)); }; const b = bytes('GET /now HTTP/1.1\r\n\r\n'); console.log(p.execute(b), log.join()); }
// remove: no function runs any more; initialize: it does
{ const { p, log } = make(REQUEST); p.remove(); console.log(p.execute(bytes('GET / HTTP/1.1\r\n\r\n')), log.length); p.initialize(RESPONSE, {}); console.log(p.execute(bytes('HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n')), log.join('; ')); p.free(); p.close(); }
{ const { p } = make(REQUEST); p.pause(); console.log(code(p.execute(bytes('GET / HTTP/1.1\r\n\r\n')))); p.resume(); console.log(show(p.execute(bytes('GET / HTTP/1.1\r\n\r\n')))); }
// a pause in a callback: this input goes on to its end, and the next one is refused
{ const { p, log } = make(REQUEST), body = p[kOnBody], text = bytes('POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n1\r\nb\r\n0\r\n\r\n'); p[kOnBody] = (b) => { body(b); p.pause(); };
  console.log(show(p.execute(text)), show(p.finish()), code(p.execute(text)), code(p.execute(text))); p.resume(); console.log(show(p.execute(text)), log.filter((l) => !l.startsWith('head'))); }
// the pool (node reads a pointer that nobody set if a parser with no `initialize` is given back: a crash on Linux)
{ console.log(parsers.name, parsers.max, parsers.list.length, parsers.constructor.name, parsers.ctor.name); const p = parsers.alloc(); p.initialize(REQUEST, {}); const socket = { parser: p }, req = { parser: p }; p.socket = socket; p.incoming = req; freeParser(p, req, socket); console.log(socket.parser, req.parser, p.socket, p.incoming, parsers.list.length, parsers.alloc() === p, parsers.list.length, parsers.free(1), parsers.list.pop()); }
console.log(methods.length, methods.join());
