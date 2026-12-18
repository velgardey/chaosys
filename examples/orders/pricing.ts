import { createServer } from 'node:http';

createServer((req, res) => {
  if (req.method !== 'GET' || req.url !== '/price/book') return res.writeHead(404).end();
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ cents: 1200 }));
}).listen(48081, '0.0.0.0');
