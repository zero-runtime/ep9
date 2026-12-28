// node:querystring and node:url (legacy): replaced members, getter/Proxy order, constructibility,
// descriptors, prototype setters, reused Url, vm contexts and worker isolation.
// node: 24.22.1
// stress-every: 40
'use strict';
const url = require('node:url');
const qs = require('node:querystring');
const vm = require('node:vm');
const { Worker } = require('node:worker_threads');

const log = (...a) => console.log(...a);
const during = (o, k, desc, f) => {
  const old = Object.getOwnPropertyDescriptor(o, k);
  Object.defineProperty(o, k, { configurable: true, enumerable: true, ...desc });
  try { return f(); } finally {
    if (old) Object.defineProperty(o, k, old);
    else delete o[k];
  }
};
const descStr = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  if (!d) return 'none';
  const f = (d.writable ? 'w' : '') + (d.enumerable ? 'e' : '') + (d.configurable ? 'c' : '');
  return `${String(k)}[${f}:${d.get || d.set ? 'acc' : typeof d.value}]`;
};

// 1. Export descriptors, names, lengths, aliases, prototypes.
log('qs.keys', Reflect.ownKeys(qs).map((k) => descStr(qs, k)).join(' '));
log('qs.meta', Object.keys(qs).map((k) => `${k}:${qs[k].name}/${qs[k].length}`).join(' '), qs.encode === qs.stringify, qs.decode === qs.parse);
log('url.legacy', ['Url', 'parse', 'resolve', 'resolveObject', 'format', 'fileURLToPathBuffer'].map((k) => `${descStr(url, k)}:${url[k].name}/${url[k].length}`).join(' '));
log('Url.proto', Reflect.ownKeys(url.Url.prototype).map((k) => descStr(url.Url.prototype, k)).join(' '));
log('Url.inst', Reflect.ownKeys(new url.Url()).map((k) => descStr(new url.Url(), k)).join(' '));

// 2. Replaced members on querystring.
{
  const hits = [];
  during(qs, 'unescape', { value(s, d) { hits.push(`u:${s}:${d}`); return `[${s}]`; } }, () => {
    log('patch qs.unescape', JSON.stringify(qs.parse('a=%41&b=2+3')), hits.join(','));
  });
  hits.length = 0;
  during(qs, 'escape', { value(s) { hits.push(`e:${s}`); return `<${s}>`; } }, () => {
    log('patch qs.escape', qs.stringify({ a: 1, b: 'x y' }), hits.join(','));
  });
  hits.length = 0;
  during(qs, 'unescapeBuffer', { value(s, d) { hits.push(`ub:${s}:${d}`); return Buffer.from('FB'); } }, () => {
    log('patch qs.unescapeBuffer', qs.unescape('%ZZ', true), hits.join(','));
  });
  hits.length = 0;
  during(qs, 'parse', { value(s) { hits.push(`qp:${s}`); return { custom: s }; } }, () => {
    during(qs, 'stringify', { value(o) { hits.push(`qs:${JSON.stringify(o)}`); return 'k=v'; } }, () => {
      const u = url.parse('http://example.com/?a=1', true);
      log('patch qs in url', JSON.stringify(u.query), u.href, url.format({ host: 'h', query: { x: 1 } }), hits.join(','));
    });
  });
  // Patched qs.stringify must still fire when url.parse(s, true) has no query string.
  hits.length = 0;
  during(qs, 'stringify', { value(o) { hits.push(`qs0:${Object.keys(o).length}`); return 'z=1'; } }, () => {
    const u = url.parse('http://example.com/', true);
    log('patch qs0 in url', u.href, hits.join(','));
  });
}

// 3. Replaced members on Url.prototype, Buffer, Array.prototype.pop, Object.prototype setters.
{
  during(url.Url.prototype, 'parseHost', { value() { this.hostname = 'patched.host'; this.port = '99'; } }, () => {
    log('patch parseHost', url.parse('http://example.com/a').host);
  });
  const origParse = url.Url.prototype.parse;
  during(url.Url.prototype, 'parse', { value(u) { this.href = 'CUSTOM:' + u; return this; } }, () => {
    log('patch proto.parse', url.parse('http://example.com/a').href);
  });
  const origFmt = url.Url.prototype.format;
  during(url.Url.prototype, 'format', { value() { return `<${origFmt.call(this)}>`; } }, () => {
    log('patch proto.format', url.format({ host: 'h' }), url.resolve('http://a/b', 'c'));
  });
  during(url.Url.prototype, 'resolveObject', { value() { return { format: () => 'RO!' }; } }, () => {
    log('patch proto.resolveObject', url.resolve('http://a/b', 'c'));
  });
  // Patched Buffer.allocUnsafe / Buffer.from / Buffer.concat.
  const bHits = [];
  const origAlloc = Buffer.allocUnsafe;
  during(Buffer, 'allocUnsafe', { value(n) { bHits.push(`alloc:${n}`); return origAlloc.call(this, n); } }, () => {
    log('patch Buffer.allocUnsafe', qs.unescapeBuffer('a%20b', true).toString(), bHits.join(','));
  });
  bHits.length = 0;
  const origFrom = Buffer.from;
  const origConcat = Buffer.concat;
  during(Buffer, 'from', { value(...a) { bHits.push(`from:${typeof a[0]}`); return origFrom.apply(this, a); } }, () => {
    during(Buffer, 'concat', { value(l) { bHits.push(`concat:${l.length}`); return origConcat.call(this, l); } }, () => {
      log('patch Buffer f2pb', url.fileURLToPathBuffer('file://xn--g6w251d.test/s/a%20b', { windows: true }).toString(), bHits.join(','));
    });
  });
  // Deleted Array.prototype.pop -> nested arrays.
  const origPop = Array.prototype.pop;
  delete Array.prototype.pop;
  try { log('no Array.pop', JSON.stringify(qs.parse('a=1&a=2&a=3'))); }
  finally { Array.prototype.pop = origPop; }

  // Prototype setter on Url field triggers slow path.
  const setVals = [];
  during(Object.prototype, 'pathname', {
    get() { return this._pn; },
    set(v) { setVals.push(v); this._pn = v; },
  }, () => {
    const u = url.parse('http://example.com/hello');
    log('proto setter', u.pathname, JSON.stringify(setVals));
  });

  // Primordial decodeURIComponent & URL immunity.
  during(globalThis, 'decodeURIComponent', { value: () => 'HIJACK' }, () => {
    during(globalThis, 'URL', { value: function() { throw new Error('HIJACK'); } }, () => {
      const OrigURL = Object.getPrototypeOf(url.pathToFileURL('/a')).constructor;
      log('primordial', qs.unescape('%41'), url.parse('http://u%41@a/').auth,
        url.format(new OrigURL('http://a/b?c=1#d'), { fragment: false }),
        url.fileURLToPathBuffer('file:///a%20b', { windows: false }).toString());
    });
  });
}

// 4. Proxy / getter read order & count.
{
  const r1 = [];
  const sep = { toString() { r1.push('sep'); return '&'; } };
  const eq = { toString() { r1.push('eq'); return '='; } };
  const opts = new Proxy({ maxKeys: 2, decodeURIComponent: (s) => { r1.push('dec:' + s); return s; } }, {
    get(t, k) { r1.push('opt.' + String(k)); return t[k]; },
  });
  qs.parse('a=1&b=2', sep, eq, opts);
  log('order qs.parse', r1.join(','));

  const r2 = [];
  const sep2 = { toString() { r2.push('sep'); return ';'; } };
  const eq2 = { toString() { r2.push('eq'); return ':'; } };
  const opts2 = new Proxy({ encodeURIComponent: (s) => { r2.push('enc:' + s); return s; } }, {
    get(t, k) { r2.push('opt.' + String(k)); return t[k]; },
  });
  const obj2 = new Proxy({ a: 1, b: [], c: [2, 3] }, {
    get(t, k) { r2.push('obj.' + String(k)); return t[k]; },
  });
  log('order qs.stringify', qs.stringify(obj2, sep2, eq2, opts2), r2.join(','));

  const r3 = [];
  const p3 = new Proxy({ protocol: 'http:', slashes: true, auth: 'u', host: '', hostname: '::1', port: '80', hash: '#h', search: '', query: { a: 1 }, pathname: '/p' }, {
    get(t, k) { r3.push(String(k)); return t[k]; },
  });
  log('order url.format legacy', url.format(p3), r3.join(','));

  const r4 = [];
  const opts4 = new Proxy({ fragment: false, unicode: true, search: false, auth: false }, {
    get(t, k) { r4.push(String(k)); return t[k]; },
  });
  log('order url.format whatwg', url.format(new URL('http://u:p@xn--mnchen-3ya.de/a?b=1#c'), opts4), r4.join(','));
}

// 5. Edge cases: constructibility, surrogates, maxKeys, reused Url, case-sensitive proto,
//    overridden invalid href, duck-typed URL, vm context.
log('new fns', JSON.stringify(new qs.parse('a=1')), new url.parse('http://a/b') instanceof url.Url,
  Object.getPrototypeOf(new qs.stringify({ a: 1 })) === qs.stringify.prototype,
  Object.getPrototypeOf(new url.format({ host: 'a' })) === url.format.prototype,
  Buffer.isBuffer(new qs.unescapeBuffer('a%20b')),
  Buffer.isBuffer(new url.fileURLToPathBuffer('file:///a', { windows: false })));
log('qs edge', qs.escape('\ud800a'), qs.escape('\udc00a'),
  Object.keys(qs.parse('a=1&b=2&c=3', '&', '=', { maxKeys: 1.5 })).join(','),
  Object.keys(qs.parse('a=1&b=2&c=3', '&', '=', { maxKeys: NaN })).join(','),
  JSON.stringify(qs.parse('a=1&b=2', { toString: () => '' })),
  JSON.stringify(qs.parse('a=1&b=2', '&', { toString: () => '' })),
  JSON.stringify(qs.parse('a=%4+1&b=c+d')));
{
  const u = new url.Url();
  u.parse('http://u:p@example.com:8080/a/b?c=1#d');
  u.parse('/only/path');
  log('reuse Url', JSON.stringify(u));
  log('proto case', url.parse('HTTP:foo').host, url.parse('http:foo').pathname, url.parse('http://\u0130.example/').hostname);
  const w = new URL('http://example.com/');
  Object.defineProperty(w, 'href', { value: 'not a url', configurable: true });
  log('bad href', url.format(w));
  log('duck f2pb', url.fileURLToPathBuffer({ href: 'file:///a%20b', protocol: 'file:', hostname: '', pathname: '/a%20b' }, { windows: false }).toString());
  const ctx = vm.createContext({ qs, url });
  log('vm', vm.runInContext('url.parse("https://a.b/c?d=1", true).query.d + ":" + qs.stringify({ x: 1 })', ctx));
}

// 6. Review regression cases (getters, Win32 UNC, BigInt, Array.prototype[0], primitives).
{
  // #1: qs.stringify getter must NOT fire on simple path; must fire after qs.parse on full URL.
  const order1 = [];
  const origParse = qs.parse;
  const origStringify = qs.stringify;
  during(qs, 'stringify', { get() { order1.push('get:stringify'); return origStringify; } }, () => {
    url.parse('/a/b?c=1', true);
    order1.push('|');
    during(qs, 'parse', { get() { order1.push('get:parse'); return origParse; } }, () => {
      url.parse('http://example.com/?a=1', true);
    });
  });
  log('rev #1 getters', order1.join(','));
  const u1 = [];
  during(qs, 'unescape', { value(s) { u1.push(s); return `[${s}]`; } }, () => {
    log('rev #1 unescape', JSON.stringify(url.parse('http://example.com/?a=%41', true).query), u1.join(','));
  });

  // #2: fileURLToPathBuffer Win32 UNC uses domainToUnicode.
  for (const h of ['EXAMPLE.COM', 'XN--G6W251D.TEST', '0x7f.1', '[::0:1]', 'a b']) {
    log('rev #2 unc', h, url.fileURLToPathBuffer(
      { href: 'file:///s/p', protocol: 'file:', hostname: h, pathname: '/s/p' },
      { windows: true },
    ).toString());
  }

  // #3: huge length caps & deep dot-segments do not hang.
  log('rev #3 format', url.format({ pathname: { length: 10000, toString: () => 'a#b?c' } }));
  log('rev #3 resolve', url.resolve('http://a.b/' + 'x/'.repeat(1000), '../'.repeat(1000) + 'z'));

  // #4: keyEncoded must not leak into valEncoded; empty val not decoded.
  const u4 = [];
  during(qs, 'unescape', { value(s) { u4.push(s); return s; } }, () => {
    qs.parse('a%41=1&b%42=&c=2');
  });
  const ub4 = [];
  during(qs, 'unescapeBuffer', { value(s) { ub4.push(s); return Buffer.from('BAD'); } }, () => {
    log('rev #4 noLeak', JSON.stringify(qs.parse('a%41=%4&b%42=&c=2')), ub4.join(','));
  });
  log('rev #4 valEnc', u4.join(','));

  // #5: duplicate key with custom decoder returning primitive must throw (not box) when pop exists.
  during(Number.prototype, 'pop', { value() { return 0; } }, () => {
    try {
      qs.parse('a=1&a=2', '&', '=', {
        decodeURIComponent: (s) => (s === 'a' ? s : Number(s)),
      });
      log('rev #5 prim', 'NO_THROW');
    } catch (e) {
      log('rev #5 prim', e.name);
    }
  });

  // #6: raw decodeSpaces object passed to qs.unescapeBuffer on fallback.
  const tag = { flag: 'RAW' };
  let seenTag = null;
  during(qs, 'unescapeBuffer', { value(s, d) { seenTag = d; return Buffer.from('OK'); } }, () => {
    log('rev #6 raw', qs.unescape('%ZZ', tag), seenTag === tag);
  });

  // #7: encodeStr non-string tail bound (reached via url.format auth).
  let authFrac = 'NO_THROW';
  try { url.format({ auth: { length: 1.5, toString: () => 'a b' }, host: 'h' }); }
  catch (e) { authFrac = e.code; }
  log('rev #7 auth',
    url.format({ auth: { length: 2, toString: () => 'a b' }, host: 'h' }),
    authFrac,
    url.format({ auth: { length: 0, toString: () => 'a b' }, host: 'h' }),
    url.format({ auth: { toString: () => 'a b' }, host: 'h' }),
  );

  // #8: url.format non-string protocol charCodeAt ToIntegerOrInfinity.
  log('rev #8 proto',
    url.format({ protocol: { toString: () => ':' }, pathname: '/a' }),
    url.format({ protocol: { length: 0.5, toString: () => ':' }, pathname: '/a' }),
    url.format({ protocol: { length: 0, toString: () => ':' }, pathname: '/a' }),
  );

  // #9: stringify BigInt + BigInt via custom encodeURIComponent & BigInt eq/sep.
  log('rev #9 bigint',
    qs.stringify({ a: 1 }, '', 3n, { encodeURIComponent: () => 2n }),
    qs.stringify({ a: [1, 2] }, 5n, 3n, { encodeURIComponent: () => 2n }),
    qs.stringify({ a: 1, b: 2 }, 3n, 4n),
  );

  // #10: Array.prototype[0] setter must not break fileURLToPathBuffer Win32 UNC.
  during(Array.prototype, 0, {
    get() { return undefined; },
    set() { throw new Error('ARR0_SETTER'); },
  }, () => {
    log('rev #10 arr0', url.fileURLToPathBuffer('file://example.com/s/p', { windows: true }).toString());
  });

  // #11: BigInt strict equality in resolveObject.
  const u11 = Object.assign(new url.Url(), {
    protocol: 'http:', slashes: true, host: 2n, hostname: 2n, auth: 'keep', pathname: '/a',
  });
  const r11 = u11.resolveObject({
    protocol: 'http:', slashes: true, host: 2n, hostname: 2n, pathname: '/b',
  });
  log('rev #11 bigint', r11.auth, r11.pathname);

  // #12: unescapeBuffer read order & per-char toString.
  const o12 = [];
  const s12 = {
    get length() { o12.push('len'); return 3; },
    toString() { o12.push('str'); return 'a+b'; },
  };
  const d12 = { valueOf() { o12.push('dec'); return true; } };
  log('rev #12 order', qs.unescapeBuffer(s12, d12).toString(), o12.join(','));

  // R2 #1: long hex run after %XX in key must not overflow u8 counter in fast or general path.
  const hexKey = '%41' + 'a'.repeat(260);
  const expKey = 'A' + 'a'.repeat(260);
  log('rev R2 hexrun',
    qs.parse(hexKey + '=1')[expKey],
    qs.parse(hexKey + '=2', ';', '=')[expKey],
    url.parse('http://example.com/?' + hexKey + '=3', true).query[expKey],
  );

  // R3 #2: qs.parse Symbol sep / eq use String(...) (SymbolDescriptiveString).
  log('rev R3 sym',
    JSON.stringify(qs.parse('a=1Symbol(s)b=2', Symbol('s'))),
    JSON.stringify(qs.parse('aSymbol(e)1&bSymbol(e)2', '&', Symbol('e'))),
    JSON.stringify(qs.parse('a=1Symbol()b=2', Symbol())),
  );

  // R3 #3: url.parse(..., true) runs this.format()/qs.stringify when JS ran during query parse.
  {
    let fired = 0;
    const origPop = Array.prototype.pop;
    const origStr = qs.stringify;
    let errMsg = 'NO_THROW';
    during(Array.prototype, 'pop', {
      get() {
        qs.stringify = () => { fired++; throw new Error('BOOM_STRINGIFY'); };
        return origPop;
      },
    }, () => {
      try {
        url.parse('http://a/?x=1&x=2&x=3', true);
      } catch (e) {
        errMsg = e.message;
      } finally {
        qs.stringify = origStr;
      }
    });
    log('rev R3 pop-stringify', errMsg, fired);

    let loneCode = 'NO_THROW';
    during(Buffer.prototype, 'toString', { value: () => '\uD800' }, () => {
      try { url.parse('http://example.com/?a=%80', true); }
      catch (e) { loneCode = `${e.name}:${e.code}`; }
    });
    log('rev R3 buf-lone', loneCode);
  }

  // R3 #4: resolveObject invokes .charAt/.split/.indexOf on non-string truthy pathname/host.
  {
    const u = url.parse('http://a.com/old');
    const tryName = (fn) => { try { return fn(); } catch (e) { return e.name; } };
    log('rev R3 ro-nonstr',
      tryName(() => u.resolveObject({ pathname: 42 }).href),
      tryName(() => url.Url.prototype.resolveObject.call({ protocol: 'http:', host: 'a.com', pathname: 42 }, 'b').href),
      tryName(() => u.resolveObject({ protocol: 'https:', pathname: 42 }).href),
      tryName(() => url.Url.prototype.resolveObject.call({ protocol: 'mailto:', host: 42, pathname: '' }, '?q=1').href),
      u.resolveObject({ pathname: { charAt: () => '/', split: () => ['', 'custom', 'p'] } }).href,
      url.Url.prototype.resolveObject.call({
        protocol: 'mailto:',
        host: { indexOf: () => 1, split: () => ['usr', 'dom.test'], toString: () => 'usr@dom.test' },
        pathname: '',
      }, '?q=1').href,
    );
  }

  // R3 #5: proto.parse validates post-setter observable this.hostname.
  for (const [label, repl] of [['empty', ''], ['forbid', 'bad[host]']]) {
    let writes = 0;
    let res = 'NO_THROW';
    during(url.Url.prototype, 'hostname', {
      get() { return this._hn; },
      set(v) { writes++; this._hn = (writes >= 4 ? repl : v); },
    }, () => {
      try { url.parse('http://example.com/'); }
      catch (e) { res = `${e.name}:${e.code}`; }
    });
    log('rev R3 hn-' + label, res);
  }

  // R3 #6: protocol-relative resolveObject snapshots Object.keys before reading getters.
  {
    const u = url.parse('http://a.com/old');
    const rel = { slashes: true, protocol: null };
    Object.defineProperty(rel, 'host', {
      enumerable: true,
      configurable: true,
      get() {
        Object.defineProperty(rel, 'pathname', { enumerable: false });
        return 'b.com';
      },
    });
    rel.pathname = '/next';
    const r = u.resolveObject(rel);
    log('rev R3 protoRel-snap', r.href, r.pathname);
  }

  // R3 #7: qs.parse defers non-number maxKeys coercion until a separator triggers --pairs.
  {
    let n1 = 0;
    const o1 = { get maxKeys() { n1++; return n1 < 3 ? 1 : 1n; } };
    let n2 = 0;
    let vo = 0;
    const o2 = { get maxKeys() { n2++; return n2 < 3 ? 1 : { valueOf() { vo++; return 1; } }; } };
    log('rev R3 maxKeys',
      JSON.stringify(qs.parse('a=1&b=2', '&', '=', o1)),
      JSON.stringify(qs.parse('a=1', '&', '=', o2)),
      vo,
    );
  }

  // R3 #8: qs.stringify Proxy array .length valueOf order/count and non-number lengths.
  {
    const ord = [];
    const p = new Proxy([10, 20], {
      get(t, k) {
        if (k === 'length') return { valueOf() { ord.push('len'); return 2; } };
        return t[k];
      },
    });
    const sep = { toString() { ord.push('sep'); return ';'; } };
    const extras = [0n, -3, NaN, '0'].map((lv) => {
      const px = new Proxy([1], { get(t, k) { return k === 'length' ? lv : t[k]; } });
      return qs.stringify({ a: 1, b: px });
    });
    log('rev R3 proxy-len', qs.stringify({ a: 1, b: p }, sep), ord.join(','), extras.join('|'));
  }

  // R4 #1: qs.stringify fast path bounds buffer growth and throws RangeError (no OOM).
  {
    const big = 'a'.repeat(16 * 1024 * 1024);
    let err = 'NO_THROW';
    try { qs.stringify({ a: Array(64).fill(big) }); }
    catch (e) { err = `${e.name}:${e.message}`; }
    log('rev R4 qs-oom', err);
  }

  // R4 #2: protocol-relative resolveObject stages through a plain object so own `__proto__: null`
  // does not strip `Url.prototype` off `result`.
  {
    const rel = { slashes: true, protocol: null, host: 'b.com', pathname: '/p' };
    Object.defineProperty(rel, '__proto__', { value: null, enumerable: true, configurable: true, writable: true });
    const r = url.parse('http://a.com/old').resolveObject(rel);
    log('rev R4 protoRel-dunder', r.href, Object.getPrototypeOf(r) === url.Url.prototype, Object.hasOwn(r, '__proto__'));
  }

  // R4 #3: empty auth before `@` (`http://@example.com/a` and `http://@example.com`) strips `@` in href.
  {
    const u1 = url.parse('http://@example.com/a');
    const u2 = url.parse('http://@example.com');
    log('rev R4 empty-auth', JSON.stringify(u1.auth), u1.href, JSON.stringify(u2.auth), u2.href);
  }
}

// 7. Worker thread isolation.
{
  const origEsc = qs.escape;
  qs.escape = () => 'MAIN';
  const w = new Worker(`
    const { parentPort } = require('node:worker_threads');
    const qs = require('node:querystring');
    const url = require('node:url');
    parentPort.postMessage([
      qs.stringify({ a: 'b c' }),
      url.parse('https://example.com/a?x=1', true).query.x,
      url.format(new URL('http://xn--mnchen-3ya.de/'), { unicode: true }),
    ]);
  `, { eval: true });
  w.on('message', (msg) => {
    qs.escape = origEsc;
    log('worker', JSON.stringify(msg));
  });
}
