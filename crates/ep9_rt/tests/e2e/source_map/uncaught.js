// exit: 1
// stderr: shop.ts:6
// stderr: throw new Error(`${this.name}: closed for ${guest}`);
// stderr: U: closed for x
// stderr: shop.ts:14:8)
// The report of an uncaught error shows the source.
'use strict';
process.setSourceMapsEnabled(true);
const { visit, Shop } = require('./maps/shop.js');
visit(new Shop('U'));
