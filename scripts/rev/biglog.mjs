import { S } from './cdp.mjs';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/biglog.js');
await s.start(); await s.go(); await Promise.race([s.done, new Promise((ok) => setTimeout(ok, 60000))]); console.log(s.err.split('\n').filter((l) => /ms/.test(l)).join('\n'), s.exited); s.kill(); process.exit(0);
