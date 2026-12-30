import p, { config } from './p.cjs';
print('q runs', Object.keys(p));
export const port = config?.port;
