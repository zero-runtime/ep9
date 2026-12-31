'use strict';
// The engine t0 of the test: a slow JSON.parse, no structuredClone.
const { parse } = JSON;
JSON.parse = (t) => { for (let i = 0; i < 40; i++) parse(t); return parse(t); };
delete globalThis.structuredClone;
