import type { Port } from './none.cts';
export type Name = string;
export interface Server { port: Port }
exports.port = 80 as Port;
module.exports.name = 'x' as Name;
