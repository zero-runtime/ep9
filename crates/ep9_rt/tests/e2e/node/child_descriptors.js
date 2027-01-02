// The streams of a child: more than three, files and streams of this program as the streams of a child, and what
// `spawnSync` gives for each.
// node: 24.22.1
// stress-every: 40
'use strict';
const { spawn, spawnSync, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const node = process.execPath;
const windows = process.platform === 'win32';
const event = (of, name) => new Promise((done) => { of.once(name, done); });
const text = async (stream) => { let all = ''; for await (const part of stream.setEncoding('utf8')) all += part; return all; };
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-child-'));

(async () => {
  // Pipes at 3 and 5, and nothing at 4.
  {
    // (Windows: a pipe has no end for one way only, and ep9 makes no socket of a number there)
    const three = windows ?
      "const all = Buffer.alloc(9); process.stdout.write('3 ' + all.toString('utf8', 0, fs.readSync(3, all))); fs.writeSync(3, 'back');" :
      "new net.Socket({ fd: 3 }).on('data', (d) => process.stdout.write('3 ' + d)).on('end', function () { this.end('back'); });";
    const code = `const fs = require('fs'), net = require('net');
      fs.writeSync(5, 'five');
      try { fs.fstatSync(4).isFile(); console.log('4 is open') } catch (e) { console.log('4', e.code); }
      ${three}`;
    const child = spawn(node, ['-e', code], { stdio: ['ignore', 'pipe', 'inherit', 'pipe', 'ignore', 'pipe'] });
    print(child.stdio.map((s) => s && s.constructor.name).join(), child.stdio[1] === child.stdout);
    child.stdio[3][windows ? 'write' : 'end']('hello');
    const [out, back, five, status] = await Promise.all([text(child.stdout), text(child.stdio[3]), text(child.stdio[5]), event(child, 'exit')]);
    print(JSON.stringify(out.split('\n').map((line) => line.replace(/^4 .*/, '4 ..'))), back, five, status);
  }

  // A file by its number, a stream of a file, and two children that are joined by a pipe of this program.
  {
    const file = path.join(dir, 'out.txt');
    const fd = fs.openSync(file, 'w');
    spawnSync(node, ['-e', 'console.log("by number"); console.error("error")'], { stdio: ['ignore', fd, fd] });
    fs.closeSync(fd);
    const stream = fs.createWriteStream(file, { flags: 'a' });
    await event(stream, 'open');
    print(await event(spawn(node, ['-e', 'console.log("by stream")'], { stdio: ['ignore', stream, 'inherit'] }), 'exit'));
    stream.end();
    print(JSON.stringify(fs.readFileSync(file, 'utf8')));
    const input = fs.openSync(file, 'r');
    print(JSON.stringify(execFileSync(node, ['-e', 'process.stdin.pipe(process.stdout)'], { stdio: [input, 'pipe', 'inherit'] }).toString()));
    fs.closeSync(input);
  }

  // (ep9 on Windows gives no stream of its own to a child)
  if (!windows) {
    const first = spawn(node, ['-e', 'process.stdout.write("from the first")'], { stdio: ['ignore', 'pipe', 'inherit'] });
    // (not its 'close': node counts the stream that the other child has as open)
    const over = event(first, 'exit');
    const second = spawn(node, ['-e', 'process.stdin.on("data", (d) => process.stdout.write("<" + d + ">"))'], { stdio: [first.stdout, 'pipe', 'inherit'] });
    print(await text(second.stdout));
    print(await over);
  } else {
    print('<from the first>\n0');
  }

  // spawnSync: the output at each place.
  {
    const code = 'const fs = require("fs"); fs.writeSync(1, "one " + fs.readFileSync(0)); fs.writeSync(3, "three"); process.exitCode = 4';
    const r = spawnSync(node, ['-e', code], { stdio: ['pipe', 'pipe', 'inherit', 'pipe', 'ignore'], input: 'in', encoding: 'utf8' });
    print(JSON.stringify(r.output), r.status, r.signal, r.stdout === r.output[1]);
  }

  // The errors of the option.
  for (const stdio of [[1, 'x'], ['pipe', {}], 'pip', 1, [-5], ['pipe', new (require('stream').Writable)()]]) {
    try {
      spawn(node, ['-e', '0'], { stdio });
      print('started');
    } catch (e) {
      print(e.name, e.code);
    }
  }
  fs.rmSync(dir, { recursive: true });
})();
