#!/usr/bin/env node
// ep9 code (R40 W4-1): a fake oha for n0.test.mjs. It takes oha's arguments
// (... -z <n>s ... -o FILE ... URL), reads GET /__fake of the server (fake-server.mjs) and writes
// an oha 1.17.0 JSON (the form of oha-1.17.0.json, a real output) with the server's numbers:
// requestsPerSec = rps; statusCodeDistribution 200: rps x z - non2xx and 500: non2xx;
// errorDistribution with "connection closed" (socket) and "aborted due to deadline". With the
// server's oha-hang it waits 20 s (the time limit test of n0.mjs). It reads /__fake with
// node:http, not fetch: fetch refuses the "bad ports" of the Fetch standard, and 3659, 4045,
// 4190, 5060 and 5061 are in the port range of the tests (oha has no such list).
import { readFileSync, writeFileSync } from 'node:fs';
import http from 'node:http';

const args = process.argv.slice(2);
const at = (flag) => {
  const i = args.indexOf(flag);
  return i < 0 ? null : args[i + 1];
};
const url = new URL(args[args.length - 1]);
const z = Number(String(at('-z')).replace(/s$/, ''));
const out = at('-o');
const cfg = await new Promise((resolve, reject) => {
  http
    .get(`${url.origin}/__fake`, (res) => {
      let b = '';
      res.setEncoding('utf8');
      res.on('data', (d) => (b += d));
      res.on('end', () => {
        try {
          resolve(JSON.parse(b));
        } catch (e) {
          reject(e);
        }
      });
    })
    .on('error', reject);
});
if (cfg.hang) await new Promise((r) => setTimeout(r, 20_000));
const j = JSON.parse(readFileSync(new URL('./oha-1.17.0.json', import.meta.url), 'utf8'));
const n = Math.round(cfg.rps * z);
j.summary.requestsPerSec = cfg.rps;
j.summary.total = z;
j.statusCodeDistribution = { 200: n - cfg.non2xx };
if (cfg.non2xx) j.statusCodeDistribution[500] = cfg.non2xx;
j.errorDistribution = {};
if (cfg.socket) j.errorDistribution['connection closed'] = cfg.socket;
if (cfg.deadline) j.errorDistribution['aborted due to deadline'] = cfg.deadline;
j.fake = { method: at('-m') ?? 'GET', body: at('-d'), type: at('-T'), path: url.pathname, wait: args.includes('-w'), conns: Number(at('-c')) };
writeFileSync(out, JSON.stringify(j));
