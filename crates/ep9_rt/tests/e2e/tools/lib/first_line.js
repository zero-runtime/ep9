'use strict'; const ässört = require('assert'); ässört(true); module.exports = [() => ässört.ok(''), () => ässört(null)]; try { ässört.ok(0); } catch (e) { module.exports.top = e.message; }
