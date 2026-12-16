// Many fetch objects (R40 W2-1): 300 Requests, Responses and Headers in 3 rounds with gc()
// between; each keeps its own state across the collections. The sums are printed.
(async () => {
  const kept = [];
  for (let round = 0; round < 3; round++) {
    for (let i = 0; i < 100; i++) {
      const n = round * 100 + i;
      const h = new Headers({ 'X-N': String(n) });
      h.append('set-cookie', `c${n}`);
      const q = new Request(`http://h${n % 7}.example/p/${n}?q=${n}`, { method: n % 2 ? 'POST' : 'PUT', headers: h, body: `body ${n}` });
      const r = new Response(n % 3 ? `text ${n}` : new Uint8Array([n & 255, 1, 2]), { status: 200 + (n % 4), headers: q.headers });
      kept[kept.length] = [n, h, q, r];
    }
    gc();
  }
  let bad = 0;
  let sum = 0;
  for (const [n, h, q, r] of kept) {
    if (h.get('x-n') !== String(n) || q.headers.get('x-n') !== String(n) || r.status !== 200 + (n % 4)) bad++;
    if (q.url !== `http://h${n % 7}.example/p/${n}?q=${n}`) bad++;
    const qt = await q.text();
    if (qt !== `body ${n}`) bad++;
    const rb = await r.bytes();
    sum += rb.length + qt.length + r.headers.getSetCookie()[0].length;
  }
  gc();
  print('objects', kept.length * 3, 'bad', bad, 'sum', sum);
})();
