// ep9 code (R40 W4-4): module files that the default-export rule leaves as they are.
export const fetch = () => new Response('never');
export default { fetch: 'not a function' };
print('a plain run');
