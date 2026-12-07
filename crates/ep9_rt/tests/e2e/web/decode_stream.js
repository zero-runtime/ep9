// TextDecoder.decode with { stream: true } (the Encoding Standard as node 24): a sequence cut
// between calls, the BOM only at the start of a stream, a call with no stream option ends the
// stream (a cut sequence gives U+FFFD) and the next call starts a new one, fatal errors in a
// stream, every split of UTF-8 and UTF-16 text.
const units = (s) => Array.from(s, (c) => c.codePointAt(0).toString(16)).join(' ');
const run = (label, opts, chunks) => {
  const td = new TextDecoder(label, opts);
  const out = [];
  for (const [bytes, stream] of chunks) {
    try {
      const s = stream === undefined ? td.decode(new Uint8Array(bytes)) : td.decode(new Uint8Array(bytes), { stream });
      out.push(units(s) || '-');
    } catch (e) {
      out.push(`${e.name}:${e.code}`);
    }
  }
  print(label, JSON.stringify(opts), '|', out.join(' | '));
};
run('utf-8', {}, [[[0xe2], true], [[0x82], true], [[0xac], true], [[], undefined]]);
run('utf-8', {}, [[[0xf0, 0x9f], true], [[0x98], true], [[], undefined]]);
run('utf-8', {}, [[[0xf0, 0x9f], true], [[0x41], true]]);
run('utf-8', {}, [[[0xef, 0xbb], true], [[0xbf, 0x61], true], [[0xef, 0xbb, 0xbf], true], [[], false]]);
run('utf-8', {}, [[[0xef, 0xbb, 0xbf, 0x61], false], [[0xef, 0xbb, 0xbf, 0x62], undefined]]);
run('utf-8', { ignoreBOM: true }, [[[0xef, 0xbb], true], [[0xbf, 0x61], undefined]]);
run('utf-8', {}, [[[0xef], true], [[0xbb], true], [[0x61], true]]);
run('utf-8', {}, [[[], true], [[0xef, 0xbb, 0xbf], true], [[0x61], true]]);
run('utf-8', { fatal: true }, [[[0xe2, 0x82], true], [[0xac], true], [[0xe2], true], [[], undefined], [[0x61], undefined]]);
run('utf-8', { fatal: true }, [[[0x61, 0xff], true], [[0x62], true]]);
run('utf-8', { fatal: true }, [[[0xef, 0xbb], true], [[0xff], true], [[0xbf, 0x62], true]]);
run('utf-16le', {}, [[[0x61], true], [[0x00, 0x3d], true], [[0xd8, 0x00], true], [[0xde], true], [[], undefined]]);
run('utf-16le', {}, [[[0x3d, 0xd8], true], [[0x61, 0x00], true]]);
run('utf-16le', {}, [[[0x3d, 0xd8], true], [[], undefined], [[0x00, 0xde], undefined]]);
run('utf-16le', {}, [[[0xff], true], [[0xfe, 0x61], true], [[0x00], true], [[0xff, 0xfe], undefined]]);
run('utf-16le', {}, [[[0x61], true], [[], false]]);
run('utf-16be', {}, [[[0xfe, 0xff, 0x00], true], [[0x61, 0xd8], true], [[0x3d, 0xde, 0x00], true], [[], undefined]]);
run('utf-16be', { ignoreBOM: true }, [[[0xfe], true], [[0xff, 0x00, 0x61], undefined]]);
run('utf-16le', { fatal: true }, [[[0x3d, 0xd8], true], [[0x00, 0xde], true], [[0x61], true], [[0x00], undefined]]);
// "BOM seen" stays after a fatal error in a stream (node's rule; the standard starts a new
// decoder there, so it would drop the second BOM).
run('utf-8', { fatal: true }, [[[0xef, 0xbb, 0xbf, 0x41], true], [[0xff], true], [[0xef, 0xbb, 0xbf, 0x42], true], [[], undefined]]);
run('utf-16le', { fatal: true }, [[[0xff, 0xfe, 0x41, 0x00], true], [[0x00, 0xdc], true], [[0xff, 0xfe, 0x42, 0x00], true], [[], undefined]]);
run('utf-16be', { fatal: true }, [[[0xfe, 0xff, 0x00, 0x41], true], [[0xdc, 0x00], true], [[0xfe, 0xff, 0x00, 0x42], true], [[], undefined]]);
// Every split point of a text in 1, 2 and 3 byte pieces gives the text.
const text = 'a\u00e9\u4e2d\u{1f600}\ufeffz\u{10ffff}';
const te = new TextEncoder();
const encodings = {
  'utf-8': te.encode(text),
  'utf-16le': new Uint8Array(Array.from(text, (c) => c).join('').split('').flatMap((c) => [c.charCodeAt(0) & 0xff, c.charCodeAt(0) >> 8])),
  'utf-16be': new Uint8Array(text.split('').flatMap((c) => [c.charCodeAt(0) >> 8, c.charCodeAt(0) & 0xff])),
};
for (const [label, bytes] of Object.entries(encodings)) {
  const results = [];
  for (const size of [1, 2, 3, 5]) {
    const td = new TextDecoder(label);
    let s = '';
    for (let i = 0; i < bytes.length; i += size) s += td.decode(bytes.subarray(i, i + size), { stream: true });
    s += td.decode();
    results.push(s === text);
  }
  // 3 bytes in a stream, then the whole input with no stream: the code points of each call (in
  // UTF-16 the third byte waits, so the last call starts one byte off).
  const td = new TextDecoder(label);
  const once = td.decode(bytes.subarray(0, 3), { stream: true });
  print('splits', label, bytes.length, results.join(' '), '|', units(once), '|', units(td.decode(bytes)));
}
