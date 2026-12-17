// ep9 code (R40 W4-4): the default-export rule (ep9rt --port) with an object and a top-level await.
// The entry also exports `then`: it must not be called.
export const then = () => print('then was called');

await new Promise((resolve) => setTimeout(resolve, 5));

export default {
  name: 'the object',
  fetch(req) {
    if (req.url.endsWith('/stop')) {
      setImmediate(() => process.exit(0));
      return new Response('stopping');
    }
    return new Response(`${this.name} ${arguments.length}`);
  },
};
print('the entry ran');
