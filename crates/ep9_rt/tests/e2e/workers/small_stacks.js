// stress-every: 1500
// Short eval texts, new Function and first calls on threads with small and large stacks: the answers are the same, and
// a recursion that uses the stack up between them ends with a RangeError.
const { Worker } = require('worker_threads');

function program() {
  const { parentPort } = require('worker_threads');
  const out = [];
  const say = (f) => {
    try {
      out.push(String(f()));
    } catch (e) {
      out.push(e.name);
    }
  };
  const run = (0, eval);
  const nest = (n, open, middle, close) => open.repeat(n) + middle + close.repeat(n);
  const texts = () => {
    say(() => run('1 + 1'));
    say(() => run('var a = ;'));
    say(() => run('({ m() { return (x) => x + 1; } })').m()(4));
    say(() => run(nest(60, '[', '7', ']')).flat(60)[0]);
    say(() => run(nest(100, '(', '8', ')')));
    say(() => run('1' + ' + 1'.repeat(3000)));
    say(() => run('/(' + 'a|'.repeat(200) + 'b)/').source.length);
    say(() => new Function('a', 'b', 'return a * b')(6, 7));
    say(() => new Function('a', '*/', 'return a'));
    say(() => new Function('return typeof anonymous')());
    say(() => new Function('return 1' + ' + 1'.repeat(2500))());
    say(() => {
      let local = 5;
      return eval('local += 1; (() => local)()');
    });
    say(() => {
      class C {
        #p = 9;
        get() {
          return eval('this.#p');
        }
      }
      return new C().get();
    });
  };
  texts();
  // Through a function of the engine, so each level takes some of the stack of the thread.
  let deepest = 0;
  const down = (i) => {
    deepest = i;
    if (i % 25 === 0) run(`[${i}, function () { return ${i}; }]`)[1]();
    return [i + 1].map(down)[0] + 1;
  };
  say(() => down(0));
  out.push(deepest > 50); // a build with no optimization has fewer than 500 levels
  texts();
  parentPort.postMessage(out);
}

const answers = (stackSizeMb) =>
  new Promise((resolve, reject) => {
    const worker = new Worker(`(${program})()`, { eval: true, resourceLimits: { stackSizeMb } });
    worker.on('message', resolve);
    worker.on('error', reject);
  });

(async () => {
  const first = await answers(4);
  console.log(first.slice(0, 15).join('\n'));
  // The same texts before and after the recursion.
  console.log(first.slice(0, 13).join() === first.slice(15).join());
  // Around the room of a compile on the thread itself: 6.2 MiB in a release build, 15.1 MiB in a debug build.
  for (const size of [2, 6, 7, 15, 16, 24]) console.log((await answers(size)).join() === first.join());
})();
