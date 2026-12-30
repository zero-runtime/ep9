import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const find = (id) => {
  try {
    return require.resolve(id, {}).split(/[/\\]/).pop();
  } catch (e) {
    return e.code;
  }
};
const ids = ['pkg-self', 'pkg-self/sub/a', 'pkg-self/none', 'pkg-self/other', '#inner', '#os', '#nope', 'pkg-self/sub/zz'];
export default ids.map(find).join();
