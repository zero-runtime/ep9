// stress-every: 300
// The files that a worker leaves open are closed at its end, however it ends: their numbers are free again.
const { run, HEAD } = require('./lib/run.js');
const fs = require('fs');

const number = () => {
  const fd = fs.openSync(__filename);
  fs.closeSync(fd);
  return fd;
};
const ends = { 'the last turn': '', exit: 'process.exit(0)', error: 'throw 1', terminate: 'setInterval(() => {}, 1000)' };

(async () => {
  const first = number();
  for (const [name, end] of Object.entries(ends)) {
    for (let i = 0; i < 3; i++) {
      const code = `${HEAD} const fs = require('fs'); const all = [];
        for (let i = 0; i < 50; i++) all.push(fs.openSync(d, 'r')); p.postMessage(new Set(all).size); ${end}`;
      const events = await run(code, { eval: true, workerData: __filename }, (w) => name === 'terminate' && w.once('message', () => w.terminate()));
      if (i === 0) console.log(name, events.filter((e) => e !== 'online').join(' | '));
    }
    // (600 files at the end; the system takes a few numbers for itself)
    console.log(number() < first + 40);
  }
})();
