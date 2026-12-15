// An import of a directory is ERR_UNSUPPORTED_DIR_IMPORT, also when its package.json has a
// main that names a file (Codex rt-s2 F4); the file itself loads. Until HH-9 gives an import
// error a code property, ep9rt has the code at the end of the message.
const code = (e) => e.code ?? e.message.slice(e.message.lastIndexOf('[') + 1, -1);
for (const spec of ['../cjs/lib/withmain', '../cjs/lib/withmain/', '../cjs/lib/dir', '../cjs/lib/withmain/start.js']) {
  try {
    const ns = await import(spec);
    print(spec, 'loaded', ns.default.where);
  } catch (e) {
    print(spec, e.name, code(e));
  }
}
