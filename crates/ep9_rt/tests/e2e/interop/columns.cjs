function place(e) { return e.stack.split('\n').filter((l) => l.includes('columns.cjs:')).map((l) => l.replace(/.*columns\.cjs/, '').replace(')', '')).join(' ') } const first = () => { throw new Error('one') }; try { first() } catch (e) { print(place(e)) }
// The columns of line 1 of a CommonJS file (HH-5): the wrapper of the file is not in them. This program
// has its code on line 1, so its directives cannot stand there.
exports.second = () => { try { first() } catch (e) { print(place(e)) } }; exports.second();
try { require('./cjs/bad.js') } catch (e) { print(JSON.stringify(e.stack.split('\n').slice(1, 5))) }
