import { createRequire, Module } from 'node:module';
const { main, cache } = createRequire(import.meta.url);
export const show = (what) => {
  const cached = Object.values(cache).filter((m) => m.id === '.');
  console.log(what, cached.length, cached[0] === main, main.loaded, Object.keys(main.exports).join(), main.filename.split(/[\\/]/).pop(), main.children.length, main.parent, main instanceof Module, main.paths.length > 2);
  console.log(Object.getOwnPropertySymbols(main).map((s) => `${s.description}=${String(main[s])}`).join());
};
