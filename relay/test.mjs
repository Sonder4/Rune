// Exercise the real Rust client and HTTPS listener, with a local package fixture.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { EventEmitter, once } from 'node:events';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { connect, createServer } from 'node:net';
import { Readable } from 'node:stream';
import { createRelay } from './server.mjs';

const tmp = mkdtempSync(join(tmpdir(), 'rune-relay-'));
let calls = 0;
function fixture(url, { headers }, onResponse) {
  calls++;
  assert.equal(url, 'https://persistent.oaistatic.com/codex-app-prod/releases/26.1.2.3/ChatGPT-x64.msix');
  assert.deepEqual(headers, { Range: 'bytes=5-' });
  const body = Readable.from([Buffer.from('-end')]);
  body.statusCode = 206;
  body.headers = { 'content-range': 'bytes 5-8/9', 'content-length': '4' };
  setImmediate(() => onResponse(body));
  return Object.assign(new EventEmitter(), { destroy() {} });
}
try {
  execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes',
    '-keyout', 'key', '-out', 'cert', '-subj', '/CN=local-test', '-days', '1'],
    { cwd: tmp, stdio: 'ignore' });
  const { control, download } = createRelay({
    ip: '1.1.1.1', port: 18446,
    key: readFileSync(join(tmp, 'key')), cert: readFileSync(join(tmp, 'cert')),
  }, fixture);
  download.listen(0, '127.0.0.1');
  await once(download, 'listening');
  control.listen(0, '127.0.0.1');
  await once(control, 'listening');
  const port = control.address().port;
  let authenticated = 0;
  // Simulate only the CF-side authenticated HTTP CONNECT proxy.
  const proxy = createServer(socket => {
    let head = '';
    socket.on('data', function read(data) {
      head += data.toString();
      if (!head.endsWith('\r\n\r\n')) return;
      socket.off('data', read);
      assert.ok(head.startsWith('CONNECT 127.0.0.1:18445 HTTP/1.1\r\n'));
      const auth = Buffer.from('test:fixture').toString('base64');
      if (!head.includes('Proxy-Authorization: Basic ' + auth + '\r\n')) {
        return socket.end('HTTP/1.1 407 Proxy Authentication Required\r\n\r\n');
      }
      authenticated++;
      const service = connect(port, '127.0.0.1', () => {
        socket.write('HTTP/1.1 200 OK\r\n\r\n');
        socket.pipe(service).pipe(socket);
      });
    });
  });
  proxy.listen(0, '127.0.0.1');
  await once(proxy, 'listening');
  try {
    const bad = connect(port, '127.0.0.1');
    bad.write('RUNE/1 https://example.org/\n');
    for await (const _ of bad) assert.fail('control accepted arbitrary URL');
    const child = spawn('cargo', ['test', '--locked', 'relay_smoke_test', '--', '--ignored'],
      { stdio: 'inherit', env: { ...process.env, RUNE_TEST_PORT: proxy.address().port,
        RUNE_TEST_TLS: download.address().port } });
    assert.equal((await once(child, 'exit'))[0], 0);
    assert.equal(calls, 1);
    assert.equal(authenticated, 1);
  } finally {
    proxy.close();
    control.close();
    download.close();
  }
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
