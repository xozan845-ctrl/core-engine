#!/usr/bin/env node
/**
 * alert-delivery-check.mjs — verifica de extremo a extremo que una alerta
 * enviada a Alertmanager se entrega al webhook configurado (R-OB-1/R-CD-12).
 *
 * Requiere Docker. Levanta Alertmanager con el mismo `alertmanager.yml` del
 * repo (expandiendo `ALERTMANAGER_WEBHOOK_URL`), envía una alerta por la API v2
 * y comprueba que el receptor HTTP local recibe el payload.
 */
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { repoRoot } from '../engine/lib/paths.mjs';

const IMAGE = process.env.ALERTMANAGER_IMAGE ?? 'prom/alertmanager:v0.27.0';
const CONFIG = join(repoRoot, 'infra', 'alertmanager', 'alertmanager.yml');
const API_PORT = 19093;
const receiver = createServer(async (req, res) => {
  let body = '';
  for await (const chunk of req) body += chunk;
  receiver.ultimo = body;
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end('{}');
});
receiver.ultimo = null;
receiver.listen(0, '127.0.0.1');
await once(receiver, 'listening');
const receiverPort = receiver.address().port;
const webhook = `http://127.0.0.1:${receiverPort}/alerts`;
const tmp = mkdtempSync(join(tmpdir(), 'alertmanager-check-'));
const name = `alertmanager-check-${process.pid}`;
let containerStarted = false;
try {
  const child = spawn(
    'docker',
    [
      'run', '--rm', '--name', name, '--network', 'host',
      '--entrypoint', '/bin/sh',
      '-e', `ALERTMANAGER_WEBHOOK_URL=${webhook}`,
      '-v', `${CONFIG}:/etc/alertmanager/alertmanager.yml:ro`,
      '-v', `${join(repoRoot, 'infra', 'alertmanager', 'render-config.sh')}:/etc/alertmanager/render-config.sh:ro`,
      IMAGE,
      '/etc/alertmanager/render-config.sh',
      `--web.listen-address=127.0.0.1:${API_PORT}`,
      '--cluster.listen-address=',
    ],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );
  containerStarted = true;
  let logs = '';
  child.stdout.on('data', (chunk) => { logs += chunk; });
  child.stderr.on('data', (chunk) => { logs += chunk; });
  let ready = false;
  for (let i = 0; i < 40; i += 1) {
    try {
      const res = await fetch(`http://127.0.0.1:${API_PORT}/-/ready`);
      if (res.ok) { ready = true; break; }
    } catch { /* todavía arrancando */ }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  if (!ready) throw new Error(`Alertmanager no arrancó:\n${logs}`);
  const alerta = [{
    labels: { alertname: 'WebhookDeliveryCheck', severity: 'warning', servicio: 'api-gateway', instancia: 'ci' },
    annotations: { summary: 'Prueba de entrega de Alertmanager' },
    startsAt: new Date().toISOString(),
  }];
  const envio = await fetch(`http://127.0.0.1:${API_PORT}/api/v2/alerts`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(alerta),
  });
  if (!envio.ok) throw new Error(`Alerta rechazada por Alertmanager: ${envio.status} ${await envio.text()}`);
  let entregada = null;
  // group_wait de la configuración real es 30 s; se espera con margen.
  for (let i = 0; i < 180; i += 1) {
    if (receiver.ultimo) { entregada = receiver.ultimo; break; }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  if (!entregada) throw new Error('El webhook no recibió la alerta en 45 s');
  const payload = JSON.parse(entregada);
  if (!JSON.stringify(payload).includes('WebhookDeliveryCheck')) {
    throw new Error(`Payload inesperado en el webhook: ${entregada}`);
  }
  console.log('✅ Alertmanager entregó la alerta de prueba al webhook configurado.');
} finally {
  try {
    const { execFileSync } = await import('node:child_process');
    execFileSync('docker', ['rm', '-f', name], { stdio: 'ignore' });
  } catch { /* el contenedor ya terminó */ }
  receiver.close();
  rmSync(tmp, { recursive: true, force: true });
  void containerStarted;
}
