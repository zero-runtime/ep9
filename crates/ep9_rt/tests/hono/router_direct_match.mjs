// HONO-SET 22: add() and match() of the 4 routers with no app: one route table gives the same
// handlers and parameters on each router that takes it; the paths that a router refuses
// (UnsupportedPathError).
import { LinearRouter } from 'hono/router/linear-router';
import { PatternRouter } from 'hono/router/pattern-router';
import { RegExpRouter } from 'hono/router/reg-exp-router';
import { TrieRouter } from 'hono/router/trie-router';

const ROUTERS = [RegExpRouter, TrieRouter, PatternRouter, LinearRouter];

// A match result is [[handler, params], ...] or [[handler, indexes], ...] with the list of the
// captures. The text is "handler{name=value ...}" for each handler, in order; the parameters
// are sorted, because their order differs between the routers.
function text([handlers, captures]) {
  if (handlers.length === 0) return '-';
  return handlers
    .map(([handler, params]) => {
      const pairs = Object.entries(params).map(([k, v]) => `${k}=${captures ? captures[v] : v}`);
      return `${handler}{${pairs.sort().join(' ')}}`;
    })
    .join(' ');
}

const TABLE = [
  ['ALL', '*', 'all'],
  ['GET', '/', 'root'],
  ['GET', '/users/:id', 'user'],
  ['GET', '/users/:id/books/:b{[0-9]+}', 'book'],
  ['POST', '/users', 'create'],
  ['GET', '/static/*', 'static'],
  ['GET', '/opt/:a?', 'opt'],
  ['ALL', '/any/x', 'any'],
];
const REQUESTS = [
  ['GET', '/'],
  ['GET', '/users/7'],
  ['GET', '/users/7/books/12'],
  ['GET', '/users/7/books/x'],
  ['POST', '/users'],
  ['GET', '/static/a/b'],
  ['GET', '/static'],
  ['GET', '/opt'],
  ['GET', '/opt/1'],
  ['PUT', '/any/x'],
  ['DELETE', '/none'],
];

const results = [];
for (const Router of ROUTERS) {
  const router = new Router();
  for (const [method, path, handler] of TABLE) router.add(method, path, handler);
  results.push(REQUESTS.map(([method, path]) => text(router.match(method, path))));
}
REQUESTS.forEach(([method, path], i) => {
  print(method, path, results[0][i], results.every((r) => r[i] === results[0][i]));
});

// Paths that some routers refuse.
for (const path of ['/:__proto__', '/a/*/:b', '/x/:a{^a}', '/x/:a{(a)b}', '/x/:a{a*}', '/x/:a{a+}']) {
  const line = ROUTERS.map((Router) => {
    const router = new Router();
    try {
      router.add('GET', path, 'h');
    } catch (e) {
      return `${router.name} ${e.constructor.name} ${e.message}`;
    }
    return `${router.name} ${text(router.match('GET', '/x/aa'))}`;
  });
  print(path, line.join('; '));
}

// After a match, the TrieRouter takes a new route and the RegExpRouter does not.
for (const Router of [RegExpRouter, TrieRouter]) {
  const router = new Router();
  router.add('GET', '/a', 'a');
  router.match('GET', '/a');
  try {
    router.add('GET', '/b', 'b');
    print(router.name, 'takes a late route', text(router.match('GET', '/b')));
  } catch (e) {
    print(router.name, e.name, e.message);
  }
}
