// stress-every: 14
// module.registerHooks() for `require` and `require.resolve`.
const { registerHooks, createRequire } = require('node:module');
const { pathToFileURL } = require('node:url');
const path = require('node:path');
const dir = pathToFileURL(__dirname).href;
const clean = (s) => String(s).replaceAll('\\\\', '\\').replaceAll(dir, '<url>').replaceAll(__dirname, '<dir>').replaceAll('\\', '/');
const attempt = (what, f) => {
  try {
    print(what, clean(f()));
  } catch (e) {
    print(what, e.name, e.code, clean(e.message).split('\n')[0]);
  }
};
const lib = (name) => path.join(__dirname, 'lib', name);
const forget = (name) => delete require.cache[lib(name)];

// What the 2 hooks see.
const log = [];
// (ep9 loads no addons, so it has no condition for them.)
const show = (o) => clean(JSON.stringify(o, (k, v) => (v === undefined ? 'undefined' :
  k === 'conditions' ? v.filter((name) => name !== 'node-addons') : v)));
let hook = registerHooks({
  resolve(specifier, context, nextResolve) {
    const result = nextResolve(specifier, context);
    log.push(`resolve ${specifier} ${context.constructor.name} ${show(context)} ${nextResolve.name} -> ${show(result)}`);
    return result;
  },
  load(url, context, nextLoad) {
    const result = nextLoad(url, context);
    const source = result.source === null ? 'null' : `${typeof result.source} ${result.source.length}`;
    log.push(`load ${clean(url)} ${context.constructor.name} ${show(context)} -> ${result.format} ${source}`);
    return result;
  },
});
print(typeof hook.deregister, Object.isFrozen(hook), Object.keys(hook).join(), hook.constructor.name);
print(require('./lib/nested.js').value);
print(JSON.stringify(require('./lib/data.json')));
print(typeof require('node:os'), typeof require('path'));
print(clean(require.resolve('./lib/child.cjs')), require.resolve('node:fs'), require.resolve('fs'));
hook.deregister();
hook.deregister();
print(log.join('\n'));
log.length = 0;
forget('nested.js');
print(require('./lib/nested.js').value, log.length);

// A module with no file, with 3 formats.
hook = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith('virtual:')) {
      return { url: specifier, format: specifier.endsWith('json') ? 'json' : 'commonjs', shortCircuit: true };
    }
    return nextResolve(specifier);
  },
  load(url, context, nextLoad) {
    if (url === 'virtual:json') {
      return { format: 'json', source: '{"virtual": true}', shortCircuit: true };
    }
    if (url === 'virtual:esm') {
      return { format: 'module', source: 'export const x = 1; export default 2;', shortCircuit: true };
    }
    if (url.startsWith('virtual:')) {
      const source = 'module.exports = [__filename, module.id, typeof require, module.paths.length > 0].join();';
      return { source: new TextEncoder().encode(source), format: context.format, shortCircuit: true };
    }
    return nextLoad(url);
  },
});
attempt('virtual:cjs', () => require('virtual:cjs'));
attempt('virtual:json', () => JSON.stringify(require('virtual:json')));
attempt('virtual:esm', () => JSON.stringify(require('virtual:esm')));
attempt('again', () => require('virtual:cjs') === require('virtual:cjs'));
attempt('resolve', () => require.resolve('virtual:cjs'));
attempt('createRequire', () => createRequire(__filename)('virtual:cjs'));
attempt('cache', () => Object.keys(require.cache).filter((name) => name.startsWith('virtual:')).join());
hook.deregister();
attempt('cached', () => require('virtual:cjs'));

// The order of the hooks, and the texts that they change.
const order = [];
const named = (name) => registerHooks({
  resolve(specifier, context, next) {
    order.push(`${name} resolve`);
    return next(specifier, context);
  },
  load(url, context, next) {
    order.push(`${name} load`);
    const result = next(url, context);
    return { ...result, source: `${result.source}\nexports.${name} = Object.keys(exports).length;` };
  },
});
const [a, b, c] = [named('a'), named('b'), named('c')];
forget('value.js');
print(JSON.stringify(require('./lib/value.js')), order.join());
order.length = 0;
b.deregister();
forget('value.js');
print(JSON.stringify(require('./lib/value.js')), order.join());
a.deregister();
c.deregister();
forget('value.js');
print(JSON.stringify(require('./lib/value.js')));

// Wrong results.
const wrong = (what, hooks, request = './lib/value.js') => {
  const hook = registerHooks(hooks);
  attempt(what, () => {
    forget('value.js');
    return JSON.stringify(require(request));
  });
  hook.deregister();
};
wrong('no shortCircuit', { resolve: () => ({ url: 'virtual:x' }) });
wrong('no url', { resolve: () => ({ shortCircuit: true }) });
wrong('format', { resolve: (s, c, next) => ({ ...next(s, c), format: 1 }) });
wrong('importAttributes', { resolve: (s, c, next) => ({ ...next(s, c), importAttributes: 1 }) });
wrong('no source', { load: () => ({ shortCircuit: true, format: 'commonjs' }) });
wrong('load without shortCircuit', { load: () => ({ format: 'commonjs', source: '' }) });
wrong('load format', { load: (u, c, next) => ({ ...next(u, c), format: 1 }) });
wrong('undefined', { resolve() {} });
wrong('a throw', { resolve() { throw new RangeError('from the hook'); } });
wrong('not there', { resolve: (s, c, next) => next('./lib/not-there.js', c) });
wrong('conditions', { resolve: (s, c, next) => next(s, { ...c, conditions: 'x' }) });
wrong('unknown builtin', { resolve: (s, c, next) => next(s, c) }, 'node:nope');
wrong('unknown format', { load: (u, c, next) => next(u, { format: 'nope' }) });
for (const hooks of [undefined, null, {}, { resolve: 1 }, { load: 'x' }]) {
  attempt('registerHooks', () => typeof registerHooks(hooks));
}

// Other conditions for `exports`, and a built-in module with another text.
const conditional = createRequire(path.join(__dirname, 'conditions', 'x.js'));
hook = registerHooks({
  resolve: (specifier, context, next) => next(specifier, { ...context, conditions: ['my-condition', ...context.conditions] }),
});
print(conditional('conditional'));
hook.deregister();
hook = registerHooks({
  load(url, context, next) {
    if (url === 'node:zlib') {
      return { format: 'commonjs', source: 'exports.mine = true;', shortCircuit: true };
    }
    return next(url, context);
  },
});
print(JSON.stringify(require('zlib')), JSON.stringify(require('node:zlib')));
hook.deregister();
