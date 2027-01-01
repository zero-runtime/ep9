// Modules with cycles: live bindings, a use before the declaration ran, export *, a namespace object, import().
import { evenA, count, bump, late, readLate } from './a.mjs';
import * as all from './all.mjs';
import def, { named as renamed } from './b.mjs';

console.log('even 10', evenA(10), 'even 7', evenA(7));
console.log('count', count); bump(); bump(); console.log('count', count);
console.log('late', late, readLate());
console.log('default', def(4), 'named', renamed);
console.log('namespace', Object.keys(all).join(), Object.prototype.toString.call(all), all.evenA === evenA);
try { all.count = 9; } catch (e) { console.log(e.name, 'on a write to a namespace'); }
const lazy = await import('./lazy.mjs');
console.log('lazy', lazy.value, lazy.seen());
console.log('again', (await import('./lazy.mjs')) === lazy);
await import('./missing.mjs').catch((e) => console.log('missing:', e.code));
await import('./throws.mjs').catch((e) => console.log('throws:', e.message));
await import('./throws.mjs').catch((e) => console.log('throws again:', e.message));
console.log('meta', new URL('.', import.meta.url).pathname.split('/').at(-2), import.meta.filename.endsWith('main.mjs'));
