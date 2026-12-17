// Scratch. More Headers and Response checks against node: 2 errors in 2 entries, side effects, patched Array.
const out = [];
const t = (name, f) => { let r; try { r = f(); } catch (e) { r = `${e.name}: ${e.message}`; } out.push(`${name}: ${typeof r === 'string' ? r : JSON.stringify(r)}`); };
const all = (h) => [...h];
t('record: wide value, then a symbol value', () => new Headers({ a: '\u0100', b: Symbol('v') }));
t('record: wide key, then a symbol value', () => new Headers({ '\u0100': 'a', b: Symbol('v') }));
t('record: bad name, then a wide value', () => new Headers({ 'a b': 'x', c: '\u0100' }));
t('record: wide value stops the reads', () => { const l = []; try { new Headers({ a: '\u0100', get b() { l.push('read b'); return 'x'; } }); } catch (e) { l.push(e.message); } return l; });
t('record: wide key stops the reads', () => { const l = []; try { new Headers({ '\u0100': 'a', get b() { l.push('read b'); return 'x'; } }); } catch (e) { l.push(e.message); } return l; });
t('record: wide value stops a toString', () => { const l = []; try { new Headers({ a: '\u0100', b: { toString() { l.push('str b'); return 'x'; } } }); } catch (e) { l.push(e.message); } return l; });
t('c.json shape with a wide header', () => { const r = new Response('{}', { headers: { 'content-type': 'a\u0100', x: 'y' } }); return all(r.headers); });
t('set wide then ok', () => { const h = new Headers(); h.set('a', '1'); try { h.set('a', '\u0100'); } catch (e) { out.push(e.message); } return all(h); });
t('set bad value keeps', () => { const h = new Headers({ a: '1' }); try { h.set('a', 'x\0y'); } catch (e) { out.push(e.message); } return all(h); });
t('set object', () => { const h = new Headers(); h.set({ toString: () => 'N' }, { toString: () => ' v ' }); return all(h); });
t('copy with a patched species', () => { const h = new Headers({ a: '1', b: '2' }); const C = Array.prototype.constructor; let n = 0; Array.prototype.constructor = { get [Symbol.species]() { n++; return undefined; } }; let c; try { c = new Headers(h); } finally { Array.prototype.constructor = C; } return [n, all(c)]; });
t('copy in a frozen loop', () => { const h = new Headers({ b: '2', a: '1' }); const c = new Headers(new Headers(new Headers(h))); c.append('a', '9'); return [all(h), all(c)]; });
t('copy of a joined list', () => { const h = new Headers([['a', '1'], ['b', 'x'], ['a', '2']]); const c = new Headers(h); c.set('a', '3'); return [all(h), all(c)]; });
t('init twice with one Headers', () => { const h = new Headers({ a: '1' }); const r1 = new Response('x', { headers: h }); const r2 = new Response('y', { headers: h }); r1.headers.set('a', '2'); r2.headers.append('a', '3'); return [all(h), all(r1.headers), all(r2.headers)]; });
console.log(out.join('\n'));
