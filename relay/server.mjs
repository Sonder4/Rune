// Node.js 22+, no npm dependencies. Only the download listener is public.
import { createHash, createPublicKey, randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer as httpsServer, get } from 'node:https';
import { createServer as tcpServer, isIPv4 } from 'node:net';
import { pipeline } from 'node:stream';
import { pathToFileURL } from 'node:url';

const packageUrl = version =>
  `https://persistent.oaistatic.com/codex-app-prod/releases/${version}/ChatGPT-x64.msix`;

export function createRelay({ ip, port, key, cert }, fetch = get, now = Date.now) {
  if (!isIPv4(ip) || !Number.isInteger(port) || port < 1 || port > 65535) {
    throw Error('Configure RUNE_PUBLIC_IP and RUNE_DOWNLOAD_PORT');
  }
  const pin = createHash('sha256')
    .update(createPublicKey(cert).export({ type: 'spki', format: 'der' })).digest('base64');
  const tickets = new Map();

  // The existing proxy authenticates the Rune key before opening this connection.
  const control = tcpServer(socket => {
    socket.setTimeout(5000, () => socket.destroy());
    socket.on('error', () => socket.destroy());
    let line = '';
    socket.on('data', function receive(data) {
      line += data.toString('utf8');
      if (line.length > 64) return socket.destroy();
      if (!line.includes('\n')) return;
      socket.off('data', receive);
      const match = /^RUNE\/1 ([0-9]{1,5}(?:\.[0-9]{1,5}){3})\n$/.exec(line);
      for (const [id, t] of tickets) if (t.expires <= now()) tickets.delete(id);
      if (!match || tickets.size >= 256) return socket.destroy();
      const token = randomBytes(32).toString('hex');
      tickets.set(token, { version: match[1], expires: now() + 60_000 });
      socket.end(JSON.stringify({ ip, port, pin, token }) + '\n');
    });
  });
  control.maxConnections = 32;

  const download = httpsServer({ key, cert, minVersion: 'TLSv1.2', handshakeTimeout: 10000 },
    (req, res) => {
      const deny = code => res.writeHead(code, { Connection: 'close' }).end();
      const token = /^Bearer ([0-9a-f]{64})$/.exec(req.headers.authorization)?.[1];
      const ticket = tickets.get(token);
      if (!ticket || ticket.expires <= now() || req.method !== 'GET' ||
          req.url !== '/chatgpt.msix') return deny(403);
      tickets.delete(token);
      const range = req.headers.range;
      if (range && !/^bytes=[0-9]{1,12}-$/.test(range)) return deny(416);
      // No client-supplied host, URL, credentials or redirect destination.
      const upstream = fetch(packageUrl(ticket.version), {
        headers: range ? { Range: range } : {}, timeout: 30000,
      }, body => {
        if (body.statusCode !== (range ? 206 : 200)) {
          body.destroy();
          return deny(502);
        }
        res.setHeader('Cache-Control', 'no-store');
        for (const name of ['content-length', 'content-range', 'content-type']) {
          if (body.headers[name]) res.setHeader(name, body.headers[name]);
        }
        res.writeHead(body.statusCode);
        pipeline(body, res, () => upstream.destroy());
      });
      upstream.on('timeout', () => upstream.destroy());
      upstream.on('error', () => {
        if (!res.headersSent) deny(502);
        else res.destroy();
      });
      res.on('close', () => upstream.destroy());
    });
  download.maxConnections = 64;
  download.setTimeout(60000);
  return { control, download };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const port = Number(process.env.RUNE_DOWNLOAD_PORT || 18446);
  const { control, download } = createRelay({
    ip: process.env.RUNE_PUBLIC_IP, port,
    key: readFileSync('relay.key'), cert: readFileSync('relay.crt'),
  });
  control.listen(18445, '127.0.0.1');
  download.listen(port, '0.0.0.0');
}
