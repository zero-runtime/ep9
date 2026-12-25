try { require('./cyc1.mjs') } catch (e) { exports.e = e.code + ' ' + e.message } print('cyc1.cjs', clean(exports.e))
