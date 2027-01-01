'use strict';
// A client with no node:http: bytes in, bytes out.
const net = require('node:net');

/** The text of an answer with no date in it. */
const plain = (s) => s.replace(/Date: [^\r]*GMT/g, 'Date: D');

/**
 * Sends the parts, one after the other (null: the end of the client side,
 * `{ after }`: waits for this text, `{ when }`: until this function gives true),
 * and gives all that came until the server closes. `ends(text)`: true ends the client side.
 */
exports.talk = (port, parts, ends) =>
  new Promise((done) => {
    let got = '';
    let over = false;
    const socket = net.connect(port, '127.0.0.1');
    const next = () => {
      const part = parts.shift();
      if (part?.after || part?.when) {
        if (part.when ? part.when() : got.includes(part.after)) next();
        else setTimeout(() => (parts.unshift(part), next()), 5);
      } else if (part === null) socket.end();
      // (The server is in this process. It reads a part before the next one goes: two parts never arrive as one.)
      else if (part !== undefined) socket.write(part, () => setTimeout(() => setImmediate(() => setImmediate(next)), 1));
    };
    socket.setNoDelay(true);
    socket.on('connect', next);
    socket.on('data', (d) => {
      got += d.toString('latin1');
      if (!over && ends && ends(got)) {
        over = true;
        socket.end();
      }
    });
    socket.on('error', (e) => (got += `[${e.code}]`));
    socket.on('close', () => done(plain(got)));
  });

/** A server on a free port, `f(port)`, and the end of the server. */
exports.serve = async (server, f) => {
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  try {
    return await f(server.address().port);
  } finally {
    await new Promise((done) => {
      server.close(done);
      server.closeAllConnections();
    });
  }
};

exports.show = (name, text) => console.log(`--- ${name}\n${JSON.stringify(text).replace(/\\r\\n/g, '\\r\\n\n')}`);
exports.plain = plain;
