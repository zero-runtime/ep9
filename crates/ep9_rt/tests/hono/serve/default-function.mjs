// ep9 code (R40 W4-4): the default-export rule (ep9rt --port) with a function that has `fetch`.
export default function app() {}

app.fetch = async (req) => {
  if (req.url.endsWith('/stop')) setImmediate(() => process.exit(0));
  return new Response('stopping');
};
