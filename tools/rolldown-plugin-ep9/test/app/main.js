import { label, base } from './shared.js';
console.log(label('main', base + 1));
import('./lazy.js').then((m) => {
  console.log(m.late());
});
