'use strict';
// The engine jitless of the test: a slow JSON.stringify.
const { stringify } = JSON;
JSON.stringify = (v) => { for (let i = 0; i < 40; i++) stringify(v); return stringify(v); };
