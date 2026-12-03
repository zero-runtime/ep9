// A JSON module, by a static import and by import(), with the import attribute type: 'json';
// both give the same module.
import data from './lib/data.json' with { type: 'json' };
print('static', data.name, data.list.length);
const m = await import('./lib/data.json', { with: { type: 'json' } });
print('dynamic', m.default === data, JSON.stringify(m.default));
