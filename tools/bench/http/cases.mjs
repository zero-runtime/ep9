// ep9 code (R40 W4-0/W4-1): the 5 cases of the HTTP bench kit (R40 3.7), read by B0 (b0.mjs,
// b0-run.mjs) and N0 (n0.mjs). Fixed: a change needs a new prereg row.
export const CASES = Object.freeze({
  HR1: Object.freeze({ method: 'GET', path: '/', body: null, contentType: null }),
  HR2: Object.freeze({ method: 'GET', path: '/json', body: null, contentType: null }),
  HR3: Object.freeze({ method: 'GET', path: '/id/1?name=bun', body: null, contentType: null }),
  HR4: Object.freeze({ method: 'POST', path: '/json', body: '{"hello":"world"}', contentType: 'application/json' }),
  HR5: Object.freeze({ method: 'GET', path: '/mw/user/1', body: null, contentType: null }),
});

export const CASE_IDS = Object.freeze(Object.keys(CASES));
