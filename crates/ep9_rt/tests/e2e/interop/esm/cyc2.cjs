exports.before = 1; try { require('./cyc2.mjs') } catch (e) { print('cyc2.cjs', e.name, e.code, clean(e.message)) } exports.after = 1
