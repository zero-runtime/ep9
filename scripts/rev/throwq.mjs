import { S } from './cdp.mjs';
const [bin, file, state, ...more] = process.argv.slice(2); const s = await S.launch(bin, [], file, true, more); await s.start(); await s.send('Debugger.setPauseOnExceptions', { state });
await s.go(); await s.done; console.log(state, more.join(' '), s.err.split('\n').filter((l) => /ms/.test(l)).join(' ')); process.exit(0);
