import { createServer } from 'node:http';

// Synthetic SKUs map to a stable quantity. No external data or mutable state.
createServer((req, res) => {
  const item = req.url?.match(/^\/items\/(\d+)$/);
  if (req.method !== 'GET' || !item) return res.writeHead(404).end();
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ units: 1 + Number(item[1]) % 10 }));
}).listen(48082, '0.0.0.0');
