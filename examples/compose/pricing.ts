import { createServer } from 'node:http';

createServer((req, res) => {
  if (req.method !== 'GET' || req.url !== '/price') {
    return res.writeHead(404).end();
  }
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ price_cents: 10000 }));
}).listen(48081, '0.0.0.0');
