// stress-every: 20
// StatWatcher class shape, watchFile/unwatchFile transitions, multiple listeners, ref/unref,
// bigint stats, stop event timing, and argument validation.
'use strict';

const EventEmitter = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-watch-'));
const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

async function main() {
  const f1 = path.join(root, 'watched.txt');
  fs.writeFileSync(f1, 'one');

  // 1. StatWatcher shape & prototype keys
  const dummy = () => {};
  const sw = fs.watchFile(f1, { interval: 25 }, dummy);
  const StatWatcher = sw.constructor;
  say('sw.name', StatWatcher.name, sw instanceof EventEmitter, Object.getPrototypeOf(StatWatcher.prototype) === EventEmitter.prototype);
  const protoKeys = Reflect.ownKeys(StatWatcher.prototype).map((k) =>
    typeof k === 'symbol' ? k.toString() : k,
  );
  say('sw.proto.keys', protoKeys.join(','));

  // 2. Multiple listeners share the same StatWatcher; unwatchFile(path, listener) removes one
  const seenA = [];
  const seenB = [];
  const lA = (c, p) => seenA.push(`${p.size}->${c.size}`);
  const lB = (c, p) => seenB.push(`${p.size}->${c.size}`);
  const sw2 = fs.watchFile(f1, { interval: 25 }, lA);
  const sw3 = fs.watchFile(f1, { interval: 25 }, lB);
  say('shared', sw === sw2, sw === sw3, sw.listenerCount('change'));

  // Remove dummy and lA, keep lB, then trigger file change
  fs.unwatchFile(f1, dummy);
  fs.unwatchFile(f1, lA);
  say('after.remove', sw.listenerCount('change'));

  await new Promise((resolve) => {
    const doneListener = (c, p) => {
      if (c.size === 9) {
        say('change.hit', p.size, c.size, c.isFile());
        fs.unwatchFile(f1, doneListener);
        resolve();
      }
    };
    fs.watchFile(f1, { interval: 25 }, doneListener);
    setImmediate(() => setTimeout(() => fs.writeFileSync(f1, '123456789'), 60));
  });
  say('listeners.seen', seenA.length, seenB.length > 0);

  // 3. Stop event emitted asynchronously on nextTick when last listener removed
  let stopOrder = [];
  sw.on('stop', () => stopOrder.push('stop'));
  fs.unwatchFile(f1);
  stopOrder.push('after-unwatch');
  await new Promise((r) => process.nextTick(r));
  say('stop.order', stopOrder.join(','));

  // 4. Missing file -> created -> deleted with bigint: true
  const f2 = path.join(root, 'missing.txt');
  const transitions = [];
  await new Promise((resolve) => {
    let stage = 0;
    const onCh = (curr, prev) => {
      transitions.push(`${typeof curr.size}:${prev.size}->${curr.size}:nlink=${curr.nlink}`);
      if (stage === 0 && curr.nlink === 0n) {
        stage = 1;
        setTimeout(() => fs.writeFileSync(f2, 'hello'), 40);
      } else if (stage === 1 && curr.size === 5n) {
        stage = 2;
        setTimeout(() => fs.unlinkSync(f2), 40);
      } else if (stage === 2 && curr.nlink === 0n) {
        fs.unwatchFile(f2);
        resolve();
      }
    };
    fs.watchFile(f2, { interval: 20, bigint: true }, onCh);
  });
  say('bigint.trans', transitions.join('|'));

  // 5. ref() / unref() return `this` and stay chainable
  {
    const w = fs.watchFile(f1, { interval: 50, persistent: false }, () => {});
    say('chain', w.ref() === w, w.unref() === w);
    fs.unwatchFile(f1);
  }

  // 6. Throwing inside watchFile change listener propagates original error as uncaughtException
  //    and keeps polling for subsequent changes
  {
    const f3 = path.join(root, 'throw_watch.txt');
    fs.writeFileSync(f3, '1');
    let calls = 0;
    let uncaughtMsg = '';
    const onUncaught = (e) => {
      uncaughtMsg = e.message;
    };
    process.once('uncaughtException', onUncaught);
    await new Promise((resolve) => {
      fs.watchFile(f3, { interval: 20 }, (curr) => {
        calls++;
        if (calls === 1) {
          setTimeout(() => fs.writeFileSync(f3, '333'), 40);
          throw new Error('watch-listener-boom');
        }
        if (curr.size === 3) {
          fs.unwatchFile(f3);
          resolve();
        }
      });
      setImmediate(() => setTimeout(() => fs.writeFileSync(f3, '22'), 60));
    });
    say('listener.throw', calls, uncaughtMsg);
  }

  // 7. Validation errors
  for (const [label, fn] of [
    ['no.listener', () => fs.watchFile(f1)],
    ['bad.listener', () => fs.watchFile(f1, { interval: 20 }, 123)],
    ['buf.path', () => fs.watchFile(Buffer.from(f1), () => {})],
    ['bad.interval', () => fs.watchFile(f1, { interval: -1 }, () => {})],
  ]) {
    try {
      fn();
      say(label, 'ok');
    } catch (e) {
      say(label, e.code);
    }
  }

  console.log(out.join('\n'));
}

main()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });
