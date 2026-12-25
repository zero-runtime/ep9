const http = require('node:http');
let hits = 0;
const server = http.createServer((req, res) => {
  hits++;
  const body = 'hello ' + hits;
  res.end(body);
});
server.listen(0, '127.0.0.1', () => {
  console.log('port ' + server.address().port);
});
setInterval(() => { hits += 0; }, 1000);
