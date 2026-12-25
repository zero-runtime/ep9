let hits = 0;
const server = Ep9.serve({ port: 0, hostname: '127.0.0.1', fetch(req) {
  hits++;
  const x = 1;
  const body = 'hello ' + hits;
  return new Response(body);
} });
console.log('port ' + server.port);
setInterval(() => { hits += 0; }, 1000);
