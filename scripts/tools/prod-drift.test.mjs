import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import { normalizar } from './prod-drift.mjs';

const script = fileURLToPath(new URL('./prod-drift.mjs', import.meta.url));

function json(res, status, body) {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
}

async function run(handler, expected) {
  const server = createServer(handler);
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const { port } = server.address();

  const child = spawn(
    process.execPath,
    [script, '--url', `http://127.0.0.1:${port}`, '--expected', expected],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );
  let output = '';
  child.stdout.on('data', (chunk) => {
    output += chunk;
  });
  child.stderr.on('data', (chunk) => {
    output += chunk;
  });

  try {
    const [code] = await once(child, 'exit');
    return { code, output };
  } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
}

test('normaliza el prefijo v del tag', () => {
  assert.equal(normalizar('v1.16.2'), '1.16.2');
  assert.equal(normalizar(' 1.16.2 '), '1.16.2');
});

test('pasa cuando producción ejecuta la última release', async () => {
  const { code, output } = await run(
    (req, res) => {
      assert.equal(req.url, '/version');
      json(res, 200, { servicio: 'api-gateway', version: 'v1.16.2' });
    },
    'v1.16.2',
  );
  assert.equal(code, 0);
  assert.match(output, /Producción al día/);
});

test('falla cuando producción quedó en una release anterior', async () => {
  const { code, output } = await run(
    (_req, res) => json(res, 200, { servicio: 'api-gateway', version: 'v1.16.1' }),
    'v1.16.2',
  );
  assert.equal(code, 1);
  assert.match(output, /DRIFT/);
  assert.match(output, /v1\.16\.1/);
});

test('falla cuando la imagen no expone /version', async () => {
  const { code, output } = await run(
    (_req, res) => json(res, 404, { codigo: 'NO_ENCONTRADO' }),
    'v1.16.2',
  );
  assert.equal(code, 1);
  assert.match(output, /no expone la versión/);
});
