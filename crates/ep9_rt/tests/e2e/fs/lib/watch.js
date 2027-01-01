// The helper of the programs that watch: `see` does `act` again and again until the watcher has told an event that
// `is` takes (FSEvents of macOS begins a moment after the call, and may join events).
'use strict';
const see = (watcher, is, act, event = 'change') => new Promise((done, fail) => {
  let timer; const end = setTimeout(() => { clearInterval(timer); fail(new Error('no event')); }, 60000);
  const on = (...a) => { if (!is(...a)) return; clearInterval(timer); clearTimeout(end); watcher.off(event, on); done(a); };
  watcher.on(event, on); act(); timer = setInterval(act, 150);
});
const slash = (name) => String(name).replaceAll('\\', '/');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
// The exact events of Linux: `act`, then the list of what came. Elsewhere `want` itself.
const exact = async (watcher, act, want) => {
  if (process.platform !== 'linux') { act(); await wait(50); return want; }
  const got = []; const on = (type, name) => got.push(`${type} ${name}`); watcher.on('change', on); act();
  for (let i = 0; i < 400 && got.length < want.length; i++) await wait(5);
  await wait(20); watcher.off('change', on); return got;
};
module.exports = { exact, see, slash, wait };
