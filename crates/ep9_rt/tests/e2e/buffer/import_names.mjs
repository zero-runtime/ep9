// The functions of node:buffer as names of an import.
// node: 24.22.1
import buffer, { Buffer, INSPECT_MAX_BYTES, SlowBuffer, atob, btoa, constants, isAscii, isUtf8, kMaxLength, kStringMaxLength, transcode } from 'node:buffer';
import * as all from 'buffer';
const names = { Buffer, INSPECT_MAX_BYTES, SlowBuffer, atob, btoa, constants, isAscii, isUtf8, kMaxLength, kStringMaxLength, transcode };
for (const k in names) console.log(k, typeof names[k], names[k] === buffer[k], names[k] === all[k]);
// (each own key of the module is a name of the import)
console.log(Object.keys(buffer).filter((k) => !(k in all)).join() || 'all');
