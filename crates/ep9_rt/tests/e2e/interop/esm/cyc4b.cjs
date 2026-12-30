try { print('cyc4b', require('./cyc4c.mjs').c) } catch (e) { print('cyc4b', e.name, e.code, clean(e.message)) }
