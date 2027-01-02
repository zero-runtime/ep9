// --import of own_options.js
import fs from 'fs';
import { threadId } from 'worker_threads';
fs.writeSync(1, 'y in ' + threadId + '\n');
