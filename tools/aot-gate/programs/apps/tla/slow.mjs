import { log } from './log.mjs';
log('slow starts');
export const slow = await new Promise((r) => setTimeout(r, 5, 'slow value'));
log('slow ends');
